//! Building the packages that no repository publishes, from the recipe
//! snapshots of their indexes, and publishing the results in the local
//! repository.
//!
//! One run proceeds in three steps:
//!
//! 1. Every request is assigned to the recipe snapshot that builds it,
//!    which is fetched, checked against the hash its index records and
//!    unpacked below the recipe cache. Planning one snapshot with
//!    `laft-build` resolves the recipes of that snapshot itself; every
//!    dependency of its graph that no recipe of the snapshot builds is
//!    either published, and then seeded from a repository, or buildable
//!    by another snapshot, and then becomes a build request of its own.
//! 2. The snapshot groups build in an order in which every group builds
//!    after the groups whose packages it waits for, through the
//!    `laft-build` binary, as the build account. A group seeds the
//!    published dependencies of its graph first, so it sees the packages
//!    that earlier groups built.
//! 3. The package files of every group are verified and published in the
//!    local repository, and seeded into the build-side store for the
//!    groups that follow.
//!
//! Everything that writes into the build root runs through the
//! `laft-build` binary, which a root caller starts as the build account,
//! `uid` 43; only the step that publishes runs as root, because it writes
//! the local repository and its key. A caller that is not root, as the
//! tests are, runs `laft-build` with its own ids and a build root below
//! the `--root` directory.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use laft_build::{BuildGraph, BuildRoot, Builder, Buildinfo, Mode, Repos, SourceCache, view};
use laft_core::{
    Blake3Hash, Dep, Name, OptionConstraint, OptionValue, PkgRef, Provide, StoreId, Variant,
};
use laft_resolve::{Buildable, ErrorKind, Reason};
use laft_store::read_regular;
use serde_json::Value;

use crate::env::{Env, RepoIndex};
use crate::failure::{Failure, exit};
use crate::local::{
    BUILDINFO_MAX_BYTES, ExpectedOutput, Local, PackageFile, Publication, Published, write_new,
};
use crate::overlays;
use crate::resolve::{SnapshotMap, SnapshotSource};

/// The account local builds run as, `laft-build` of the system accounts.
const BUILD_UID: u32 = 43;
const BUILD_GID: u32 = 43;

/// The most requests one run discovers, and the most rounds one group
/// plans for.
const LIMIT: usize = 256;

/// How often `laft apply` builds what a resolution asks for and resolves
/// again, before it gives up.
pub(crate) const ROUNDS: usize = 8;

/// What a run built.
#[derive(Debug, Default)]
pub(crate) struct Built {
    /// The names that entered the local repository.
    pub(crate) names: Vec<Name>,
    /// The bytes downloaded for recipe snapshots.
    pub(crate) bytes: u64,
}

/// One package a run builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Request {
    /// The package.
    pub(crate) name: Name,
    /// The variant the snapshot builds.
    pub(crate) variant: laft_core::Variant,
    /// The option values the build gets.
    pub(crate) values: BTreeMap<String, OptionValue>,
    /// The view that needs the package.
    pub(crate) view: String,
    /// Why the view needs it, one line per reason.
    pub(crate) reasons: Vec<String>,
}

impl Request {
    /// The request of a resolution, for the view called `view`.
    pub(crate) fn of(build: &laft_resolve::BuildRequest, view: &str) -> Self {
        Self {
            name: build.buildable.name.clone(),
            variant: build.buildable.variant,
            values: build.values.clone(),
            view: view.to_owned(),
            reasons: build.reasons.iter().map(reason_text).collect(),
        }
    }

    /// Written like a package reference: `mesa` or `mesa:static`.
    pub(crate) fn item(&self) -> String {
        match self.variant {
            laft_core::Variant::Dynamic => self.name.to_string(),
            variant => format!("{}:{variant}", self.name),
        }
    }

    /// What sets one build apart from another build of the same package:
    /// the values, as `option=value`, joined.
    pub(crate) fn signature(&self) -> String {
        self.values
            .iter()
            .map(|(option, value)| format!("{option}={value}"))
            .collect::<Vec<_>>()
            .join(",")
    }
}

struct Routed {
    request: Request,
    origin: Name,
    merged: Option<MergedBuild>,
}

struct MergedBuild {
    inputs: Blake3Hash,
    owned_outputs: BTreeSet<Name>,
}

impl Routed {
    fn item(&self) -> laft_build::Item {
        laft_build::Item::new(self.origin.clone(), self.request.variant)
    }
}

type Roots = Vec<(Name, PathBuf)>;
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct GroupKey {
    roots: Roots,
    values: BTreeMap<String, OptionValue>,
    dependencies: BTreeMap<Name, DependencyOptions>,
    route_view: Option<Name>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct DependencyOptions {
    fixed: BTreeMap<String, OptionValue>,
    preferred: BTreeMap<String, OptionValue>,
}

/// The snapshot routes and merged routes available for one build round.
pub(crate) struct Sources<'a> {
    /// The ordinary routes, masked for overlay-owned names.
    snapshots: &'a SnapshotMap,
    /// The routes and name ownership of the enabled overlays.
    overlays: overlays::ViewRoutes<'a>,
    overlay_stage: Option<&'a overlays::Stage>,
    /// Restrictions common to every group in this round.
    admission: view::StoreAdmission,
    /// Raw published overlay evidence, before exceptions for ordinary offers.
    classified: BTreeSet<StoreId>,
    /// Verified exact IDs, keyed by consuming route context (None for system).
    allowed: BTreeMap<Option<Name>, BTreeSet<StoreId>>,
}

impl<'a> Sources<'a> {
    /// Combines ordinary routes with the globally checked overlay inventory.
    pub(crate) fn new(snapshots: &'a SnapshotMap, overlays: overlays::ViewRoutes<'a>) -> Self {
        let admission = view::StoreAdmission {
            owned: overlays.origins().keys().cloned().collect(),
            ..view::StoreAdmission::default()
        };
        Self {
            snapshots,
            overlays,
            overlay_stage: None,
            admission,
            classified: BTreeSet::new(),
            allowed: BTreeMap::new(),
        }
    }

    /// Supplies captured overlay identities for this apply, not resolver evidence.
    pub(crate) fn with_overlay_stage(mut self, stage: &'a overlays::Stage) -> Self {
        self.overlay_stage = Some(stage);
        self
    }

    #[cfg(test)]
    /// Snapshot-only routing, without overlay ownership.
    pub(crate) fn snapshots(snapshots: &'a SnapshotMap) -> Self {
        Self::new(snapshots, overlays::ViewRoutes::default())
    }

    fn qualify(
        &mut self,
        local: &Local,
        root: &BuildRoot,
        indexes: &[RepoIndex],
        repo_names: &BTreeSet<Name>,
    ) -> Result<(), Failure> {
        let residents = view::store_entries(&root.store()).map_err(build_failure)?;
        let evidence = overlays::ArtifactEvidence::collect(
            &self.overlays,
            local,
            repo_names,
            indexes,
            residents.iter().map(|entry| (entry.id, &entry.meta)),
        );
        self.classified = evidence.classified;
        self.admission.hidden.clone_from(&self.classified);
        // A resident has no index source. An ordinary listing makes the exact
        // ID usable for an unowned name, not its stale implicit-local listing.
        for index in indexes.iter().filter(|index| !index.implicit_local) {
            for entry in &index.accepted.index.packages {
                if !self.admission.owned.contains(&entry.meta.name) {
                    self.admission.hidden.remove(&entry.id);
                }
            }
        }
        for (scope, outputs) in evidence.reusable {
            self.allowed
                .entry(scope)
                .or_default()
                .extend(outputs.into_values().flatten());
        }
        Ok(())
    }

    fn admission_for(&self, route_view: Option<&Name>) -> view::StoreAdmission {
        let mut policy = self.admission.clone();
        if let Some(allowed) = self.allowed.get(&route_view.cloned()) {
            policy.allowed.clone_from(allowed);
        }
        policy
    }

    fn restricts_store(&self) -> bool {
        !self.admission.owned.is_empty() || !self.admission.hidden.is_empty()
    }

    fn get(&self, route_view: Option<&Name>, name: &Name, variant: Variant) -> Option<Source<'a>> {
        if self.overlays.origins().contains_key(name) {
            self.overlays
                .routes(route_view)
                .get(name, variant)
                .map(Source::Merged)
        } else {
            self.snapshots
                .get(&(name.clone(), variant))
                .map(Source::Snapshot)
        }
    }

    fn missing_owned(&self, name: &Name, item: impl std::fmt::Display) -> Option<Failure> {
        self.overlays.origins().contains_key(name).then(|| {
            Failure::general(format!("the merged recipes do not build {item}"))
                .hint("adjust or disable the overlay that owns this package")
        })
    }
}

#[derive(Clone, Copy)]
enum Source<'a> {
    Snapshot(&'a SnapshotSource),
    Merged(overlays::Route<'a>),
}

impl Source<'_> {
    fn origin(&self) -> &Name {
        match self {
            Self::Snapshot(source) => &source.origin,
            Self::Merged(route) => &route.recipe.name,
        }
    }

    fn defaults(&self) -> &BTreeMap<String, OptionValue> {
        match self {
            Self::Snapshot(source) => &source.defaults,
            Self::Merged(route) => &route.source.defaults,
        }
    }
}

/// The build requests of one resolution: the system view's, then the
/// initrd closure's, then the views' in name order.
pub(crate) fn requests_of(resolved: &crate::resolve::Resolved<'_>) -> Vec<Request> {
    let mut out: Vec<Request> = resolved
        .system
        .builds
        .iter()
        .map(|build| Request::of(build, crate::resolve::SYSTEM))
        .collect();
    out.extend(
        resolved
            .initrd
            .builds
            .iter()
            .map(|build| Request::of(build, crate::resolve::INITRD)),
    );
    for (name, resolution) in &resolved.views {
        out.extend(
            resolution
                .builds
                .iter()
                .map(|build| Request::of(build, &name.to_string())),
        );
    }
    out
}

/// Runs every build `requests` needs and publishes the results.
///
/// `sources` routes each output and variant to a recipe origin and its roots,
/// `options` carries the build settings of the configuration, and
/// `values` holds the fixed and preferred option values of every view.
/// `publication` carries repository and ownership evidence for the local index.
///
/// # Errors
///
/// Fails when a snapshot cannot be fetched or unpacked, when a dependency
/// is neither published nor buildable, when `laft-build` fails, or when a
/// package cannot be published.
pub(crate) fn run(
    env: &Env,
    requests: &[Request],
    mut sources: Sources<'_>,
    indexes: &[RepoIndex],
    options: &laft_config::Build,
    values: &BTreeMap<Name, laft_config::OptionValues>,
    publication: &Publication,
) -> Result<Built, Failure> {
    let root = ensure_build_root(env)?;
    sources.qualify(
        &Local::of(env.root.path()),
        &root,
        indexes,
        &publication.repo_names,
    )?;
    let mut run = Run {
        env,
        sources,
        indexes,
        options,
        values,
        publication,
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let mut groups: BTreeMap<GroupKey, Vec<Routed>> = BTreeMap::new();
    let mut roots = BTreeSet::new();
    let mut queued = BTreeSet::new();
    let mut queue: Vec<Request> = requests.to_vec();
    let mut initial = true;
    let waiting = loop {
        for request in queue.drain(..) {
            if !queued.insert(request_key(&request)) {
                continue;
            }
            if queued.len() > LIMIT {
                return Err(Failure::general(
                    "the builds the configuration needs keep asking for new dependencies",
                ));
            }
            let route_view = run.sources.overlays.scope(&request.view);
            let Some(source) = run
                .sources
                .get(route_view.as_ref(), &request.name, request.variant)
            else {
                if let Some(error) = run.sources.missing_owned(&request.name, request.item()) {
                    return Err(error);
                }
                return Err(Failure::general(format!(
                    "{} is not published, and no recipe snapshot builds it",
                    request.item()
                ))
                .hint("add a repository that publishes it, or a recipe snapshot for it"));
            };
            let here = run.group_key(source, &request);
            if initial {
                roots.insert(here.clone());
            }
            let routed = run.route(source, request)?;
            groups.entry(here).or_default().push(routed);
        }
        initial = false;
        let mut waiting = BTreeMap::<GroupKey, BTreeSet<GroupKey>>::new();
        let mut reachable = BTreeSet::new();
        let mut todo: Vec<_> = roots.iter().cloned().collect();
        while let Some(key) = todo.pop() {
            if !reachable.insert(key.clone()) {
                continue;
            }
            let Some(requests) = groups.get(&key) else {
                continue;
            };
            let plan = run.group_plan(&key, requests, &root, true)?;
            for dependency in plan.in_group {
                if !queued.contains(&request_key(&dependency)) {
                    queue.push(dependency);
                }
            }
            for (before, dependency) in plan.upstream {
                if !queued.contains(&request_key(&dependency)) {
                    queue.push(dependency);
                }
                todo.push(before.clone());
                waiting.entry(key.clone()).or_default().insert(before);
            }
        }
        if queue.is_empty() {
            groups.retain(|key, _| reachable.contains(key));
            break waiting;
        }
    };
    for key in order(&groups, &waiting)? {
        let requests = &groups[&key];
        run.group(&key, requests, &root)?;
    }
    Ok(run.built)
}

fn request_key(request: &Request) -> (Name, Variant, BTreeMap<String, OptionValue>, String) {
    (
        request.name.clone(),
        request.variant,
        request.values.clone(),
        request.view.clone(),
    )
}

struct Scan {
    entries: Vec<view::StoreEntry>,
    options: view::ViewOptions,
    graph: BuildGraph,
    admission: view::StoreAdmission,
    seeds: BTreeSet<StoreId>,
}

#[derive(Default)]
struct GroupPlan {
    imports: BTreeMap<StoreId, (laft_index::IndexEntry, laft_fetch::Mirrors)>,
    upstream: Vec<(GroupKey, Request)>,
    in_group: Vec<Request>,
}

struct ViewPlan<'a> {
    refs: &'a [PkgRef],
    label: &'a str,
    producers: Vec<&'a laft_build::Recipe>,
    consumer: Option<&'a laft_build::Recipe>,
    key: &'a GroupKey,
    context: &'a str,
    discover: bool,
}

impl ViewPlan<'_> {
    fn has_ordering_request(&self, name: &Name, variant: Variant) -> bool {
        self.consumer.is_some_and(|recipe| {
            recipe
                .build_deps
                .iter()
                .chain(&recipe.link_deps)
                .chain(&recipe.check_deps)
                .any(|r| r.name() == name && r.variant() == variant)
        })
    }

    fn no_predecessor(&self, name: &Name) -> Failure {
        Failure::general(format!(
            "{} needs {name} from its own build group, but no predecessor supplies it",
            self.label
        ))
    }
}

struct Offer<'a> {
    buildable: Buildable,
    // With no route, the child already waits for this exact producer.
    source: Option<Source<'a>>,
}

/// The state of one run.
struct Run<'a> {
    env: &'a Env,
    sources: Sources<'a>,
    indexes: &'a [RepoIndex],
    options: &'a laft_config::Build,
    values: &'a BTreeMap<Name, laft_config::OptionValues>,
    publication: &'a Publication,
    built: Built,
    /// The store ids of the packages seeded into the build-side store.
    seeded: BTreeSet<laft_core::StoreId>,
}

impl<'a> Run<'a> {
    fn group_key(&self, source: Source<'_>, request: &Request) -> GroupKey {
        let dependencies = if self.options.dep_options == laft_config::DepOptions::Context {
            Self::context_values(self.values, &request.view)
                .into_iter()
                .map(|(name, options)| {
                    let fixed = options
                        .fixed
                        .into_iter()
                        .map(|(option, setting)| (option, setting.value))
                        .collect();
                    (
                        name,
                        DependencyOptions {
                            fixed,
                            preferred: options.preferred,
                        },
                    )
                })
                .collect()
        } else {
            BTreeMap::new()
        };
        GroupKey {
            roots: self.roots(source),
            values: request.values.clone(),
            dependencies,
            route_view: self.sources.overlays.scope(&request.view),
        }
    }

    fn roots(&self, source: Source<'_>) -> Roots {
        match source {
            Source::Snapshot(source) => vec![(
                source.repo.clone(),
                snapshot_dir(self.env, &source.snapshot.blake3),
            )],
            Source::Merged(route) => route.source.roots.clone(),
        }
    }

    fn route(&mut self, source: Source<'_>, request: Request) -> Result<Routed, Failure> {
        let origin = source.origin().clone();
        let merged = match source {
            Source::Snapshot(snapshot) => {
                self.unpack(snapshot)?;
                None
            }
            Source::Merged(route) => {
                let evaluation = route.source.evaluate(&origin, &request.values)?;
                let Some(recipe) = evaluation
                    .recipes
                    .iter()
                    .find(|r| r.variant == request.variant)
                else {
                    return Err(Failure::general(format!(
                        "the merged recipe {origin} does not build {}",
                        request.variant
                    )));
                };
                let mut outputs = overlays::output_names(recipe)?;
                if !outputs.contains(&request.name) {
                    return Err(Failure::general(format!(
                        "the merged recipe {origin} does not declare {}",
                        request.item()
                    )));
                }
                let inputs = recipe.recipe_inputs.ok_or_else(|| {
                    Failure::general(format!("the merged recipe {origin} has no recipe inputs"))
                })?;
                let owners = self.sources.overlays.origins();
                outputs.retain(|name| owners.get(name).copied() == Some(&origin));
                Some(MergedBuild {
                    inputs,
                    owned_outputs: outputs,
                })
            }
        };
        Ok(Routed {
            request,
            origin,
            merged,
        })
    }

    fn group_admission(
        &self,
        route_view: Option<&Name>,
        requests: &[Routed],
    ) -> view::StoreAdmission {
        let mut admission = self.sources.admission_for(route_view);
        for routed in requests {
            let Some(merged) = &routed.merged else {
                continue;
            };
            for name in &merged.owned_outputs {
                admission
                    .producers
                    .entry(name.clone())
                    .or_default()
                    .insert(routed.request.variant, routed.origin.clone());
            }
        }
        admission
    }

    /// The dependencies of `requests` that no recipe of the snapshot
    /// builds and no package in the store satisfies, together with the
    /// requests of the build views themselves, which the store must also
    /// hold: the base packages, the build and link dependencies and, in
    /// a static build, the static toolchain.
    fn scan(&self, key: &GroupKey, requests: &[Routed], root: &BuildRoot) -> Result<Scan, Failure> {
        let repos = self.open_repos(&key.roots)?;
        let cache = SourceCache::new(root.sources(), self.env.fetcher());
        let mut recipes = Vec::new();
        let mut evaluated = BTreeSet::new();
        for routed in requests {
            let item = routed.item();
            if !evaluated.insert(item.clone()) {
                continue;
            }
            let evaluation = repos
                .evaluate_with(&item.name, &routed.request.values)
                .map_err(usage)?;
            let recipe = evaluation
                .recipes
                .into_iter()
                .find(|r| r.variant == item.variant)
                .ok_or_else(|| {
                    Failure::general(format!(
                        "recipe {} does not build {}",
                        item.name, item.variant
                    ))
                })?;
            recipes.push(recipe);
        }
        let mut builder = Builder::new(&repos, &cache, root, Mode::Store);
        builder.admission = self.group_admission(key.route_view.as_ref(), requests);
        builder.options.values = self.group_context(requests);
        let options = builder.view_options().map_err(build_failure)?;
        let entries = builder.usable_entries().map_err(build_failure)?;
        let (graph, _, _) = builder
            .plan_open(recipes, &root.db(), &BTreeSet::new(), &BTreeSet::new())
            .map_err(build_failure)?;
        Ok(Scan {
            entries,
            options,
            graph,
            seeds: builder.seeds().map_err(build_failure)?,
            admission: builder.admission,
        })
    }

    /// Fetches the snapshot of `source` and unpacks it into the recipe
    /// cache, unless that already happened, and counts what it
    /// downloaded.
    fn unpack(&mut self, source: &SnapshotSource) -> Result<(), Failure> {
        self.built.bytes += unpack_snapshot(
            self.env,
            self.indexes,
            &source.repo,
            &source.snapshot,
            &format!("repo {}", source.repo),
        )?;
        Ok(())
    }

    /// Resolve each build view against real metadata before choosing which
    /// groups to run. Offers can make a plan, but never a usable store entry.
    fn group_plan(
        &mut self,
        key: &GroupKey,
        requests: &[Routed],
        root: &BuildRoot,
        discover: bool,
    ) -> Result<GroupPlan, Failure> {
        let scan = self.scan(key, requests, root)?;
        let names: BTreeSet<_> = scan.entries.iter().map(|e| e.meta.name.clone()).collect();
        let mut plan = GroupPlan::default();
        let mut in_views = std::collections::HashSet::new();
        let context = group_view(requests);
        for item in scan.graph.items() {
            let recipe = scan.graph.recipe(item).expect("a graph item has a recipe");
            let refs = view::requests(recipe, recipe.options.check, &names);
            in_views.extend(refs.iter().cloned());
            let producers = scan
                .graph
                .deps(item)
                .into_iter()
                .flat_map(|deps| deps.all())
                .filter(|dep| *dep != item)
                .filter_map(|dep| scan.graph.recipe(dep))
                .collect();
            let label = format!("build view of {item}");
            self.plan_view(
                &scan,
                ViewPlan {
                    refs: &refs,
                    label: &label,
                    producers,
                    consumer: Some(recipe),
                    key,
                    context,
                    discover,
                },
                &mut plan,
            )?;
        }
        // Graph-only references, such as output metadata dependencies,
        // are not roots of the recipe's build view.
        for reference in scan.graph.unsatisfied() {
            if !in_views.contains(reference) {
                self.plan_view(
                    &scan,
                    ViewPlan {
                        refs: std::slice::from_ref(reference),
                        label: "build graph",
                        producers: Vec::new(),
                        consumer: None,
                        key,
                        context,
                        discover,
                    },
                    &mut plan,
                )?;
            }
        }
        Ok(plan)
    }

    fn plan_view(
        &mut self,
        scan: &Scan,
        input: ViewPlan<'_>,
        plan: &mut GroupPlan,
    ) -> Result<(), Failure> {
        let mut offers = BTreeMap::<(Name, Variant), Offer>::new();
        let mut imports = BTreeMap::<StoreId, (laft_index::IndexEntry, laft_fetch::Mirrors)>::new();
        let mut looked_up = Vec::new();
        'select: for _ in 0..LIMIT {
            let mut seed_ids = scan.seeds.clone();
            seed_ids.extend(imports.keys().copied());
            let mut entries = scan.entries.clone();
            entries.extend(imports.values().map(|(entry, _)| view::StoreEntry {
                dir: String::new(),
                id: entry.id,
                meta: entry.meta.clone(),
            }));
            let entries = view::usable(entries, &seed_ids);
            match view::select(
                &entries,
                input.refs,
                input.label,
                None,
                &scan.options,
                offers
                    .values()
                    .map(|offer| offer.buildable.clone())
                    .collect(),
            ) {
                Ok(selected) => {
                    // Resolver constraints can refine the values used to
                    // evaluate an offer. Do not order by its old metadata.
                    for build in &selected.builds {
                        let name = &build.buildable.name;
                        let key = (name.clone(), build.buildable.variant);
                        let offer = offers.get_mut(&key).expect("selected builds were offered");
                        if build.values == offer.buildable.defaults {
                            continue;
                        }
                        if let Some(source) = offer.source {
                            let evaluated = self
                                .evaluate_offer(source, name, key.1, &build.values, &scan.options)?
                                .filter(|b| b.defaults == build.values)
                                .ok_or_else(|| {
                                    Failure::general(format!(
                                        "{name} does not build with the options {} needs",
                                        input.label
                                    ))
                                })?;
                            offer.buildable = evaluated;
                            continue 'select;
                        }
                        if !input
                            .refs
                            .iter()
                            .filter(|r| r.name() == name)
                            .all(|r| Need::View(r.clone()).build_matches(&offer.buildable))
                            || !build.reasons.iter().all(|reason| match reason {
                                Reason::Dependency { dep, .. } => {
                                    Need::Dep(dep.clone()).build_matches(&offer.buildable)
                                }
                                _ => true,
                            })
                        {
                            return Err(Failure::general(format!(
                                "{} needs different option values for its predecessor's output {name}",
                                input.label
                            )));
                        }
                    }
                    for id in selected.packages {
                        if let Some(import) = imports.remove(&id) {
                            plan.imports.insert(id, import);
                        }
                    }
                    for build in selected.builds {
                        let name = &build.buildable.name;
                        let variant = build.buildable.variant;
                        let offer = &offers[&(name.clone(), variant)];
                        if let Some(source) = offer.source {
                            let dependency = Request::of(&build, input.context);
                            let before = self.group_key(source, &dependency);
                            if &before != input.key {
                                plan.upstream.push((before, dependency));
                            } else if scan
                                .graph
                                .recipe(&laft_build::Item::new(source.origin().clone(), variant))
                                .is_none()
                                && input.has_ordering_request(name, variant)
                            {
                                plan.in_group.push(dependency);
                            } else {
                                return Err(input.no_predecessor(name));
                            }
                        }
                    }
                    return Ok(());
                }
                Err(error) => {
                    let Some(need) = Need::from_error(&error) else {
                        return Err(view_failure(input.label, error));
                    };
                    if !looked_up.contains(&need) {
                        looked_up.push(need.clone());
                        let old = imports.len();
                        for (entry, index) in
                            self.index_offers(&need, &scan.options, &scan.admission)
                        {
                            if !scan.entries.iter().any(|resident| resident.id == entry.id) {
                                imports
                                    .entry(entry.id)
                                    .or_insert_with(|| (entry.clone(), index.mirrors.clone()));
                            }
                        }
                        if imports.len() != old {
                            continue;
                        }
                    }
                    let old = offers.len();
                    self.build_offers(&need, scan, &input, &mut offers)?;
                    if offers.len() == old {
                        if let Need::View(reference) = need {
                            return Err(self.sources.missing_owned(reference.name(), &reference).filter(|_| {
                                self.sources.get(input.key.route_view.as_ref(), reference.name(), reference.variant()).is_none()
                            }).unwrap_or_else(|| Failure::general(format!(
                                "{reference} is neither published nor built by any recipe snapshot"
                            ))));
                        }
                        return Err(view_failure(input.label, error));
                    }
                }
            }
        }
        Err(Failure::general(format!("{} does not settle", input.label)))
    }

    /// Seed only packages selected for a build view, and check the plan
    /// again using what is actually present before starting the child.
    fn group(
        &mut self,
        key: &GroupKey,
        requests: &[Routed],
        root: &BuildRoot,
    ) -> Result<(), Failure> {
        for _ in 0..LIMIT {
            let plan = self.group_plan(key, requests, root, false)?;
            if plan.imports.is_empty() {
                return self.build(key, requests, root);
            }
            let mut fresh = false;
            for (id, (entry, mirrors)) in plan.imports {
                if self.seeded.insert(id) {
                    self.seed(root, &entry, &mirrors)?;
                    fresh = true;
                }
            }
            if !fresh {
                break;
            }
        }
        Err(Failure::general(
            "the dependencies of the builds do not settle",
        ))
    }

    fn index_offers(
        &self,
        need: &Need,
        options: &view::ViewOptions,
        admission: &view::StoreAdmission,
    ) -> Vec<(&laft_index::IndexEntry, &RepoIndex)> {
        let mut out: Vec<_> = self
            .indexes
            .iter()
            .flat_map(|index| {
                index
                    .accepted
                    .index
                    .packages
                    .iter()
                    .filter(move |entry| {
                        let eligible_source = if admission.owned.contains(&entry.meta.name) {
                            index.implicit_local
                        } else {
                            !index.implicit_local || !self.sources.classified.contains(&entry.id)
                        };
                        eligible_source
                            && admission.admits(&entry.meta.name, entry.id)
                            && need.matches(&entry.meta, options)
                    })
                    .map(move |entry| (entry, index))
            })
            .collect();
        out.sort_by_key(|(_, index)| std::cmp::Reverse(index.repo.priority));
        let mut identities = BTreeSet::new();
        out.retain(|(entry, _)| {
            let m = &entry.meta;
            identities.insert((&m.name, &m.origin, &m.version, m.rev, m.variant, &m.options))
        });
        out
    }

    fn build_offers(
        &mut self,
        need: &Need,
        scan: &Scan,
        input: &ViewPlan<'_>,
        offers: &mut BTreeMap<(Name, Variant), Offer<'a>>,
    ) -> Result<(), Failure> {
        let Some(name) = need.name() else {
            return Ok(());
        };
        for variant in [Variant::Dynamic, Variant::Static] {
            let key = (name.clone(), variant);
            if offers.contains_key(&key) || !need.variant_matches(variant) {
                continue;
            }
            let mut local = None;
            for recipe in input
                .producers
                .iter()
                .filter(|_| input.has_ordering_request(name, variant))
            {
                if recipe.variant == variant
                    && (!scan.admission.owned.contains(name)
                        || scan
                            .admission
                            .authorizes(name, &laft_build::Item::of(recipe)))
                    && overlays::output_names(recipe)?.contains(name)
                    && scan
                        .options
                        .accepts_output(&recipe.name, name, &recipe.option_values)
                {
                    let b = buildable(name, recipe);
                    if need.build_matches(&b) {
                        local = Some(b);
                        break;
                    }
                }
            }
            if let Some(buildable) = local {
                offers.insert(
                    key,
                    Offer {
                        buildable,
                        source: None,
                    },
                );
                continue;
            }
            if !input.discover {
                continue;
            }
            let Some(source) = self
                .sources
                .get(input.key.route_view.as_ref(), name, variant)
            else {
                continue;
            };
            if let Source::Snapshot(snapshot) = source {
                self.unpack(snapshot)?;
            }
            let values = offer_values(source, name, variant, need, &scan.options)?;
            if let Some(buildable) =
                self.evaluate_offer(source, name, variant, &values, &scan.options)?
                && need.build_matches(&buildable)
            {
                offers.insert(
                    key,
                    Offer {
                        buildable,
                        source: Some(source),
                    },
                );
            }
        }
        Ok(())
    }

    fn open_repos(&self, roots: &Roots) -> Result<Repos, Failure> {
        Repos::open_as(roots)
            .map(|repos| {
                repos.with_dependency_options(self.sources.overlays.dependency_options().clone())
            })
            .map_err(usage)
    }

    fn evaluate_offer(
        &self,
        source: Source<'_>,
        name: &Name,
        variant: Variant,
        values: &BTreeMap<String, OptionValue>,
        options: &view::ViewOptions,
    ) -> Result<Option<Buildable>, Failure> {
        let repos = self.open_repos(&self.roots(source))?;
        let evaluation = repos
            .evaluate_with(source.origin(), values)
            .map_err(usage)?;
        let Some(recipe) = evaluation.recipes.iter().find(|r| r.variant == variant) else {
            return Ok(None);
        };
        Ok((overlays::output_names(recipe)?.contains(name)
            && options.accepts_output(&recipe.name, name, &recipe.option_values))
        .then(|| buildable(name, recipe)))
    }

    /// Downloads the package of `entry` from `mirrors` and seeds it into
    /// the build-side store.
    fn seed(
        &mut self,
        root: &BuildRoot,
        entry: &laft_index::IndexEntry,
        mirrors: &laft_fetch::Mirrors,
    ) -> Result<(), Failure> {
        let path = self
            .env
            .fetcher()
            .download_package(mirrors, entry, &mut |progress| {
                self.env
                    .ui
                    .progress("fetching", progress.done, progress.total.unwrap_or(0));
            })
            .map_err(|e| Failure::new(exit::NETWORK, format!("{}: {e}", entry.meta.name)))?;
        self.exec_seed(root, &[path.as_path()])
    }

    /// Builds from `roots` through the `laft-build` binary,
    /// then verifies and publishes the package files of the build. Only
    /// the outputs that `laft-build` names for the requested items are
    /// published, with the buildinfo that names them; when an item is up
    /// to date, its recorded outputs are published, and when those no
    /// longer match the record, the item is built again.
    fn build(
        &mut self,
        key: &GroupKey,
        requests: &[Routed],
        root: &BuildRoot,
    ) -> Result<(), Failure> {
        let names = item_labels(requests.iter());
        let source = if requests.iter().any(|routed| routed.merged.is_some()) {
            "merged recipes"
        } else {
            "a recipe snapshot"
        };
        self.env
            .ui
            .phase("building", format!("{names} from {source}"));
        let policy = self.group_admission(key.route_view.as_ref(), requests);
        let policy_file = self.admission_file(&policy)?;
        let admission = policy_file.as_ref().map(tempfile::NamedTempFile::path);
        let options_file = self.dependency_options_file()?;
        let dependency_options = options_file.as_ref().map(tempfile::NamedTempFile::path);
        let arguments = self.build_arguments(
            &key.roots,
            requests,
            root,
            admission,
            dependency_options,
            &BTreeSet::new(),
        );
        let report = self.build_once(&arguments, &names)?;
        let mut pairs = self.reported(root, &report)?;
        let mut checked = BTreeSet::new();
        let mut stale_items = BTreeSet::new();
        for routed in requests {
            let item = routed.item();
            if report.contains_key(&item.to_string()) || !checked.insert(item.clone()) {
                continue;
            }
            match self.recorded(root, routed)? {
                Some(more) => pairs.extend(more),
                None => {
                    stale_items.insert(item);
                }
            }
        }
        if !stale_items.is_empty() {
            // Retrying a merged group must also rebuild its own producers. A
            // partial first report did not authorize their outputs for reuse.
            if !policy.producers.is_empty() {
                stale_items.extend(requests.iter().map(Routed::item));
                pairs.clear();
            }
            let names = item_labels(requests.iter().filter(|r| stale_items.contains(&r.item())));
            let again = self.build_arguments(
                &key.roots,
                requests,
                root,
                admission,
                dependency_options,
                &stale_items,
            );
            let report = self.build_once(&again, &names)?;
            for item in stale_items {
                if !report.contains_key(&item.to_string()) {
                    return Err(Failure::general(format!(
                        "the rebuild of {item} reports nothing"
                    )));
                }
            }
            pairs.extend(self.reported(root, &report)?);
        }
        let published = self.publish_outputs(&pairs, requests)?;
        let refs: Vec<&Path> = pairs.iter().map(|pair| pair.path.as_path()).collect();
        self.exec_seed(root, &refs)?;
        let merged = published
            .merged
            .into_iter()
            .filter(|output| {
                policy.authorizes(
                    &output.name,
                    &laft_build::Item::new(output.origin.clone(), output.variant),
                )
            })
            .collect::<Vec<_>>();
        if !merged.is_empty() {
            let entries = view::store_entries(&root.store()).map_err(build_failure)?;
            for output in &merged {
                if !entries.iter().any(|entry| entry.id == output.id) {
                    return Err(Failure::general(format!(
                        "the verified output {} ({}) did not enter the build store",
                        output.name, output.id
                    )));
                }
            }
            self.sources
                .allowed
                .entry(key.route_view.clone())
                .or_default()
                .extend(merged.into_iter().map(|output| output.id));
        }
        let mut names: Vec<Name> = Vec::new();
        for routed in requests {
            if !names.contains(&routed.request.name) {
                names.push(routed.request.name.clone());
            }
        }
        self.built.names.extend(names);
        Ok(())
    }

    fn admission_file(
        &self,
        policy: &view::StoreAdmission,
    ) -> Result<Option<tempfile::NamedTempFile>, Failure> {
        if !self.sources.restricts_store() {
            return Ok(None);
        }
        let bytes = policy.to_json().map_err(Failure::general)?;
        self.runner_file(".build-admission-", "build store policy", &bytes)
            .map(Some)
    }

    fn dependency_options_file(&self) -> Result<Option<tempfile::NamedTempFile>, Failure> {
        let options = self.sources.overlays.dependency_options();
        if options.is_empty() {
            return Ok(None);
        }
        let bytes = laft_core::to_canonical_json(options.as_ref()).map_err(Failure::general)?;
        self.runner_file(".build-dependency-options-", "dependency options", &bytes)
            .map(Some)
    }

    fn runner_file(
        &self,
        prefix: &str,
        description: &str,
        bytes: &[u8],
    ) -> Result<tempfile::NamedTempFile, Failure> {
        let parent = self.env.path("/laft");
        let failure = |error: &dyn std::fmt::Display| {
            Failure::general(format!(
                "{}: cannot pass the {description}: {error}",
                parent.display()
            ))
        };
        check_build_staging_parent(&parent).map_err(|e| failure(&e))?;
        let mut file = tempfile::Builder::new()
            .prefix(prefix)
            .tempfile_in(&parent)
            .map_err(|e| failure(&e))?;
        file.as_file_mut()
            .write_all(bytes)
            .and_then(|()| {
                file.as_file()
                    .set_permissions(fs::Permissions::from_mode(0o644))
            })
            .map_err(|e| failure(&e))?;
        Ok(file)
    }

    fn build_arguments(
        &self,
        roots: &Roots,
        requests: &[Routed],
        root: &BuildRoot,
        admission: Option<&Path>,
        dependency_options: Option<&Path>,
        retry: &BTreeSet<laft_build::Item>,
    ) -> Vec<OsString> {
        let mut arguments = vec!["--json".into(), "--root".into(), root.path().into()];
        for (name, path) in roots {
            let mut named = OsString::from(name.as_str());
            named.push("=");
            named.push(path);
            arguments.extend(["--recipes".into(), named]);
        }
        let mut items = BTreeSet::new();
        let mut sets = BTreeSet::new();
        for r in requests {
            let item = r.item();
            if retry.is_empty() || retry.contains(&item) {
                items.insert(item);
            }
            for (option, value) in &r.request.values {
                sets.insert(format!("{}.{option}={value}", r.origin));
            }
        }
        for set in sets {
            arguments.extend(["--set".into(), set.into()]);
        }
        arguments.extend(
            Self::context_arguments(self.options.dep_options, self.values, group_view(requests))
                .into_iter()
                .map(OsString::from),
        );
        arguments.push("build".into());
        if let Some(file) = admission {
            arguments.extend(["--store-admission".into(), file.into()]);
        }
        if let Some(file) = dependency_options {
            arguments.extend(["--dependency-options".into(), file.into()]);
        }
        if let Some(stage) = self.sources.overlay_stage {
            for (name, path) in roots {
                if let Some(identity) = stage.identity(name, path) {
                    let evidence = serde_json::json!(identity);
                    arguments.extend([
                        "--overlay-identity".into(),
                        format!("{name}={evidence}").into(),
                    ]);
                }
            }
        }
        if !retry.is_empty() {
            arguments.push("--rebuild".into());
        }
        arguments.extend(
            items
                .into_iter()
                .map(|i| OsString::from(format!("{}:{}", i.name, i.variant))),
        );
        arguments
    }

    fn publish_outputs(
        &self,
        pairs: &[PackageFile],
        requests: &[Routed],
    ) -> Result<Published, Failure> {
        let expected: Vec<_> = requests
            .iter()
            .map(|routed| ExpectedOutput {
                name: &routed.request.name,
                origin: &routed.origin,
                variant: routed.request.variant,
                values: &routed.request.values,
                overlay_inputs: routed.merged.as_ref().map(|merged| merged.inputs),
            })
            .collect();
        Local::of(self.env.root.path()).add(pairs, &expected, self.publication)
    }

    /// Runs `laft-build` with `arguments` and parses its JSON report,
    /// which names what it built. Standard output is the report; the
    /// progress lines stay on standard error.
    fn build_once(
        &self,
        arguments: &[OsString],
        names: &str,
    ) -> Result<BTreeMap<String, Reported>, Failure> {
        let output = self.exec_captured(arguments)?;
        if !output.status.success() {
            let mut message = format!(
                "the build of {names} failed with {}; its logs are below {}",
                output.status,
                self.env.path("/laft/build/logs").display()
            );
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stderr = stderr.trim();
            if !stderr.is_empty() {
                let tail: Vec<&str> = stderr.lines().rev().take(40).collect();
                message.push('\n');
                message.push_str(&tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
            }
            return Err(Failure::new(exit::FAILURE, message));
        }
        parse_report(&output.stdout)
    }

    /// The package files and buildinfo of every item `report` names.
    fn reported(
        &self,
        root: &BuildRoot,
        report: &BTreeMap<String, Reported>,
    ) -> Result<Vec<PackageFile>, Failure> {
        let mut pairs = Vec::new();
        for entry in report.values() {
            let buildinfo = self.output_file(root, &entry.buildinfo)?;
            for name in &entry.packages {
                pairs.push(PackageFile {
                    path: self.output_file(root, name)?,
                    buildinfo: buildinfo.clone(),
                    built_now: true,
                });
            }
        }
        Ok(pairs)
    }

    /// The path of the file `name` of the output directory of `root`.
    /// Only plain file names are accepted.
    fn output_file(&self, root: &BuildRoot, name: &str) -> Result<PathBuf, Failure> {
        let plain = !name.is_empty()
            && name
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if !plain {
            return Err(Failure::new(
                exit::FAILURE,
                format!("the build reports a file name this run cannot publish: {name}"),
            ));
        }
        Ok(root.out().join(name))
    }

    /// The package files the build database records for `request`, when
    /// the buildinfo in the output directory still names the recorded
    /// outputs. `None` when there is no record, or when the output
    /// directory holds other files there, which means the request must be
    /// built again.
    fn recorded(
        &self,
        root: &BuildRoot,
        routed: &Routed,
    ) -> Result<Option<Vec<PackageFile>>, Failure> {
        let item = routed.item();
        let stored = root.db().latest(&item).map_err(build_failure)?;
        let Some(stored) = stored else {
            return Ok(None);
        };
        if stored.record.item != item || stored.record.inputs.options != routed.request.values {
            return Ok(None);
        }
        let path = self.output_file(root, &stored.buildinfo)?;
        let bytes = read_regular(&path, BUILDINFO_MAX_BYTES)
            .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", path.display())))?;
        let info = Buildinfo::from_json(&bytes)
            .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", path.display())))?;
        let named = info.package.name == item.name
            && info.package.variant == item.variant
            && info.build_key == stored.record.key
            && routed
                .merged
                .as_ref()
                .is_none_or(|merged| info.recipe_inputs == Some(merged.inputs))
            && stored.record.outputs.len() == info.outputs.len()
            && stored.files.len() == info.outputs.len()
            && stored.record.outputs.iter().all(|(name, id)| {
                info.outputs
                    .iter()
                    .any(|o| &o.name == name && &o.id == id && o.variant == item.variant)
            })
            && info.outputs.iter().all(|o| stored.files.contains(&o.file));
        if !named {
            return Ok(None);
        }
        let mut pairs = Vec::new();
        for name in &stored.files {
            pairs.push(PackageFile {
                path: self.output_file(root, name)?,
                buildinfo: path.clone(),
                built_now: false,
            });
        }
        Ok(Some(pairs))
    }

    fn group_context(&self, requests: &[Routed]) -> view::OptionContext {
        if self.options.dep_options != laft_config::DepOptions::Context {
            return view::OptionContext::new();
        }
        let mut options = view::OptionContext::new();
        for routed in requests {
            let entry = options.entry(routed.origin.clone()).or_default();
            for (option, value) in &routed.request.values {
                entry.fixed.insert(
                    option.clone(),
                    laft_resolve::FixedValue {
                        value: value.clone(),
                        origin: "--set".to_owned(),
                    },
                );
            }
        }
        for (name, request) in Self::context_values(self.values, group_view(requests)) {
            let entry = options.entry(name).or_default();
            entry.fixed.extend(request.fixed);
            entry.preferred.extend(request.preferred);
        }
        options
    }

    fn context_values(
        values: &BTreeMap<Name, laft_config::OptionValues>,
        view: &str,
    ) -> view::OptionContext {
        let mut options =
            view_values(values, view).map_or_else(BTreeMap::new, crate::resolve::option_request);
        options.retain(|_, values| !values.fixed.is_empty() || !values.preferred.is_empty());
        options
    }

    /// The arguments that carry the target view's option context to
    /// `laft-build`, so build dependencies resolve with the features
    /// the target view uses. With `dep_options = defaults` no context is passed
    /// and the views resolve with the declared defaults instead.
    fn context_arguments(
        dep_options: laft_config::DepOptions,
        values: &BTreeMap<Name, laft_config::OptionValues>,
        view: &str,
    ) -> Vec<String> {
        if dep_options != laft_config::DepOptions::Context {
            return vec!["--dep-options".to_owned(), "defaults".to_owned()];
        }
        let mut out = Vec::new();
        for (package, request) in Self::context_values(values, view) {
            for (option, setting) in request.fixed {
                out.push("--option".to_owned());
                out.push(format!("{package}.{option}={}", setting.value));
            }
            for (option, value) in request.preferred {
                out.push("--prefer".to_owned());
                out.push(format!("{package}.{option}={value}"));
            }
        }
        out
    }

    /// Runs `laft-build seed` on `files`, against the store of `root`.
    fn exec_seed(&mut self, root: &BuildRoot, files: &[&Path]) -> Result<(), Failure> {
        if files.is_empty() {
            return Ok(());
        }
        let arguments = seed_arguments(root.path(), files);
        let status = self.exec(&arguments)?;
        if !status.success() {
            return Err(Failure::new(
                exit::FAILURE,
                "the build-side store cannot take the packages",
            ));
        }
        Ok(())
    }

    /// Runs the `laft-build` binary next to this program with
    /// `arguments`, capturing its standard output, as the build account
    /// when this process is root.
    fn exec_captured(&self, arguments: &[OsString]) -> Result<std::process::Output, Failure> {
        let exe = std::env::current_exe()
            .map_err(|e| Failure::new(exit::FAILURE, format!("the program directory: {e}")))?
            .parent()
            .map(|dir| dir.join("laft-build"))
            .ok_or_else(|| Failure::new(exit::FAILURE, "the program has no directory"))?;
        let mut command = Command::new(&exe);
        command.args(arguments);
        command.env_clear();
        command.env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        );
        command.env("HOME", self.env.path("/laft/build"));
        command.stdout(std::process::Stdio::piped());
        // `run_as` switches to the build account when this process is
        // root; a caller that is not root, as the tests are, runs the
        // build with its own ids.
        let output = if rustix::process::getuid().is_root() {
            laft_sandbox::run_as_output(&mut command, BUILD_UID, BUILD_GID)
        } else {
            command.output()
        };
        output.map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", exe.display())))
    }

    /// Runs the `laft-build` binary next to this program with
    /// `arguments`, as the build account when this process is root.
    fn exec(&self, arguments: &[String]) -> Result<std::process::ExitStatus, Failure> {
        let exe = std::env::current_exe()
            .map_err(|e| Failure::new(exit::FAILURE, format!("the program directory: {e}")))?
            .parent()
            .map(|dir| dir.join("laft-build"))
            .ok_or_else(|| Failure::new(exit::FAILURE, "the program has no directory"))?;
        let mut command = Command::new(&exe);
        command.args(arguments);
        command.env_clear();
        command.env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        );
        command.env("HOME", self.env.path("/laft/build"));
        // `run_as` switches to the build account when this process is
        // root; a caller that is not root, as the tests are, runs the
        // build with its own ids.
        let status = if rustix::process::getuid().is_root() {
            laft_sandbox::run_as(&mut command, BUILD_UID, BUILD_GID)
        } else {
            command.status()
        };
        status.map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", exe.display())))
    }
}

/// The arguments of `laft-build seed`: the build root the store lives
/// under, then the files.
fn seed_arguments(root: &Path, files: &[&Path]) -> Vec<String> {
    let mut arguments = vec![
        "--root".to_owned(),
        root.to_string_lossy().into_owned(),
        "seed".to_owned(),
    ];
    arguments.extend(files.iter().map(|f| f.to_string_lossy().into_owned()));
    arguments
}

/// What `laft-build` reports for one item it built: the file names of its
/// packages and of its buildinfo in the output directory.
#[derive(Debug)]
struct Reported {
    packages: Vec<String>,
    buildinfo: String,
}

/// Parses the JSON report of `laft-build --json build`: an object with a
/// `built` array that names, per item, the packages and the buildinfo in
/// the output directory.
fn parse_report(bytes: &[u8]) -> Result<BTreeMap<String, Reported>, Failure> {
    let value: Value = serde_json::from_slice(bytes).map_err(|e| {
        Failure::new(
            exit::FAILURE,
            format!("the build report cannot be read: {e}"),
        )
    })?;
    let built = value
        .get("built")
        .and_then(|built| built.as_array())
        .ok_or_else(|| Failure::new(exit::FAILURE, "the build report has no built list"))?;
    let mut out = BTreeMap::new();
    for entry in built {
        let text = |key: &str| {
            entry
                .get(key)
                .and_then(|value| value.as_str())
                .map(str::to_owned)
                .ok_or_else(|| {
                    Failure::new(
                        exit::FAILURE,
                        format!("the build report has no {key} for an item"),
                    )
                })
        };
        let packages = entry
            .get("packages")
            .and_then(|value| value.as_array())
            .ok_or_else(|| Failure::new(exit::FAILURE, "the build report has no packages"))?
            .iter()
            .map(|value| {
                value.as_str().map(str::to_owned).ok_or_else(|| {
                    Failure::new(exit::FAILURE, "the build report names a package strangely")
                })
            })
            .collect::<Result<Vec<_>, Failure>>()?;
        out.insert(
            text("item")?,
            Reported {
                packages,
                buildinfo: text("buildinfo")?,
            },
        );
    }
    Ok(out)
}

fn item_labels<'r>(requests: impl Iterator<Item = &'r Routed>) -> String {
    requests
        .map(Routed::item)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The groups in an order in which every group comes after the groups
/// whose packages it waits for. The edges are the group keys `waiting`
/// carries.
fn order(
    groups: &BTreeMap<GroupKey, Vec<Routed>>,
    waiting: &BTreeMap<GroupKey, BTreeSet<GroupKey>>,
) -> Result<Vec<GroupKey>, Failure> {
    let mut out = Vec::new();
    let mut left: BTreeSet<GroupKey> = groups.keys().cloned().collect();
    while !left.is_empty() {
        let next = left
            .iter()
            .find(|candidate| {
                waiting
                    .get(*candidate)
                    .is_none_or(|before| before.iter().all(|b| !left.contains(b)))
            })
            .cloned();
        match next {
            Some(key) => {
                left.remove(&key);
                out.push(key);
            }
            None => {
                return Err(Failure::new(
                    exit::FAILURE,
                    "the snapshots the builds need depend on each other in a cycle",
                ));
            }
        }
    }
    Ok(out)
}

/// Requests in a group agree on dependency options. Pick one view for
/// diagnostics and to label requests discovered while planning the group.
fn group_view(requests: &[Routed]) -> &str {
    requests
        .iter()
        .map(|r| r.request.view.as_str())
        .min()
        .unwrap_or(crate::resolve::SYSTEM)
}

/// The option values of `view`. The initrd closure uses the system view's options.
fn view_values<'a>(
    values: &'a BTreeMap<Name, laft_config::OptionValues>,
    view: &str,
) -> Option<&'a laft_config::OptionValues> {
    let view = if view == crate::resolve::INITRD {
        crate::resolve::SYSTEM
    } else {
        view
    };
    values.get(&view.parse::<Name>().ok()?)
}

/// Applies `constraint` to `values`. A fixed value wins; a constraint
/// that contradicts one is refused.
fn constrain(
    constraint: &OptionConstraint,
    values: &mut BTreeMap<String, OptionValue>,
    fixed: &BTreeSet<String>,
    reference: &PkgRef,
) -> Result<(), Failure> {
    let value = match constraint {
        OptionConstraint::True { .. } => OptionValue::Bool(true),
        OptionConstraint::False { .. } => OptionValue::Bool(false),
        OptionConstraint::Tag { tag, .. } => OptionValue::Tag(tag.clone()),
    };
    let name = constraint.name();
    match values.get(name) {
        Some(previous) if previous == &value => Ok(()),
        Some(previous) if fixed.contains(name) => Err(Failure::new(
            exit::FAILURE,
            format!(
                "{reference} needs {} = {value}, but the configuration fixes it to {previous}",
                name
            ),
        )),
        _ => {
            values.insert(name.to_owned(), value);
            Ok(())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Need {
    View(PkgRef),
    Dep(Dep),
    Bounds(Name, Vec<Dep>),
}

impl Need {
    fn from_error(error: &laft_resolve::Error) -> Option<Self> {
        match error.kind.as_ref() {
            ErrorKind::NoCandidate { target, .. } => Some(Self::View(target.clone())),
            ErrorKind::Unsatisfied { dep, .. } | ErrorKind::WrongProvider { dep, .. } => {
                Some(Self::Dep(dep.clone()))
            }
            ErrorKind::Unsatisfiable {
                name, constraints, ..
            } => Some(Self::Bounds(
                name.clone(),
                constraints.iter().map(|c| c.dep.clone()).collect(),
            )),
            _ => None,
        }
    }

    fn name(&self) -> Option<&Name> {
        match self {
            Self::View(reference) => Some(reference.name()),
            Self::Dep(Dep::Pkg(name, ..)) | Self::Bounds(name, _) => Some(name),
            Self::Dep(_) => None,
        }
    }

    fn variant_matches(&self, variant: Variant) -> bool {
        !matches!(self, Self::View(reference) if reference.variant() != variant)
    }

    fn constraints(&self) -> impl Iterator<Item = &OptionConstraint> {
        let deps = match self {
            Self::View(_) => &[][..],
            Self::Dep(dep) => std::slice::from_ref(dep),
            Self::Bounds(_, deps) => deps,
        };
        let reference = match self {
            Self::View(r) => r.options().as_slice(),
            _ => &[],
        };
        reference.iter().chain(
            deps.iter()
                .filter_map(|dep| match dep {
                    Dep::Pkg(_, _, opts) => Some(opts.as_slice()),
                    _ => None,
                })
                .flatten(),
        )
    }

    fn matches(&self, meta: &laft_pkg::Meta, options: &view::ViewOptions) -> bool {
        let accepts = || options.accepts_output(&meta.origin, &meta.name, &meta.options);
        match self {
            Self::View(reference) => options.matches(reference, meta),
            Self::Dep(dep) => accepts() && satisfies(meta, dep),
            Self::Bounds(name, deps) => {
                *name == meta.name && accepts() && deps.iter().all(|dep| satisfies(meta, dep))
            }
        }
    }

    fn build_matches(&self, b: &Buildable) -> bool {
        match self {
            Self::View(reference) => {
                reference.prefix().is_none_or(|p| p.matches(&b.version))
                    && reference
                        .options()
                        .as_slice()
                        .iter()
                        .all(|c| b.defaults.get(c.name()).is_some_and(|v| c.matches(v)))
            }
            Self::Dep(Dep::Pkg(_, req, opts)) => {
                req.matches(&b.version, b.rev) && opts.hold(&b.defaults)
            }
            Self::Bounds(_, deps) => deps.iter().all(|dep| match dep {
                Dep::Pkg(_, req, opts) => req.matches(&b.version, b.rev) && opts.hold(&b.defaults),
                _ => false,
            }),
            Self::Dep(_) => false,
        }
    }
}

fn offer_values(
    source: Source<'_>,
    name: &Name,
    variant: Variant,
    need: &Need,
    options: &view::ViewOptions,
) -> Result<BTreeMap<String, OptionValue>, Failure> {
    let mut values = source.defaults().clone();
    let mut fixed = BTreeSet::new();
    for label in [source.origin(), name] {
        if let Some(request) = options.values.get(label) {
            for (option, value) in &request.preferred {
                if values.contains_key(option) && !fixed.contains(option) {
                    values.insert(option.clone(), value.clone());
                }
            }
            for (option, setting) in &request.fixed {
                if label == source.origin() || values.contains_key(option) {
                    let reference = PkgRef::new(name.clone(), None, variant);
                    if fixed.contains(option) && values.get(option) != Some(&setting.value) {
                        return Err(Failure::general(format!(
                            "{reference} has conflicting fixed values for {option}"
                        )));
                    }
                    values.insert(option.clone(), setting.value.clone());
                    fixed.insert(option.clone());
                }
            }
        }
    }
    let reference = PkgRef::new(name.clone(), None, variant);
    for constraint in need.constraints() {
        if values.contains_key(constraint.name()) {
            constrain(constraint, &mut values, &fixed, &reference)?;
        }
    }
    Ok(values)
}

fn buildable(name: &Name, recipe: &laft_build::Recipe) -> Buildable {
    Buildable {
        name: name.clone(),
        origin: recipe.name.clone(),
        version: recipe.version.clone(),
        rev: recipe.rev,
        variant: recipe.variant,
        defaults: recipe.option_values.clone(),
        replaces: Vec::new(),
    }
}

fn view_failure(label: &str, error: laft_resolve::Error) -> Failure {
    Failure::general(format!("{label} cannot be resolved: {error}"))
}

fn satisfies(meta: &laft_pkg::Meta, dep: &Dep) -> bool {
    match dep {
        Dep::Pkg(name, req, opts) => {
            *name == meta.name && req.matches(&meta.version, meta.rev) && opts.hold(&meta.options)
        }
        _ => meta.provides.iter().any(|p| match (dep, p) {
            (Dep::So(a), Provide::So(b)) => a == b,
            (Dep::Virtual(a), Provide::Virtual(b)) => a == b,
            (Dep::Pc(a, req), Provide::Pc(b, version)) => {
                a == b
                    && (req.is_empty()
                        || version
                            .as_ref()
                            .is_some_and(|v| req.iter().all(|c| c.matches(v, None))))
            }
            _ => false,
        }),
    }
}

/// Ensures the build account cannot replace a staging directory or policy file.
pub(crate) fn check_build_staging_parent(path: &Path) -> std::io::Result<()> {
    let directory = fs::symlink_metadata(path)?;
    if !directory.is_dir()
        || directory.uid() != rustix::process::geteuid().as_raw()
        || directory.mode() & 0o022 != 0
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the staging parent must be a directory owned by the caller and not writable by its group or others",
        ));
    }
    Ok(())
}

/// Lets the build account traverse a staging directory without giving it write access.
pub(crate) fn expose_overlay_stage(dir: &Path) -> std::io::Result<()> {
    if rustix::process::getuid().is_root() {
        let gid = rustix::process::Gid::from_raw(BUILD_GID);
        match rustix::fs::chown(dir, None, Some(gid)) {
            Ok(()) => fs::set_permissions(dir, fs::Permissions::from_mode(0o710))?,
            Err(rustix::io::Errno::INVAL) => (), // No build group mapped in a user namespace.
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// Makes a fresh recipe tree readable to the build account, without granting it write access.
pub(crate) fn protect_overlay_tree(dir: &Path) -> Result<(), Failure> {
    fn protect(dir: &Path) -> std::io::Result<()> {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.is_dir() {
                protect(&entry.path())?;
            } else if meta.is_file() {
                let mode = (meta.mode() & 0o711) | 0o444;
                fs::set_permissions(entry.path(), fs::Permissions::from_mode(mode))?;
            }
        }
        Ok(())
    }
    protect(dir).map_err(|e| {
        Failure::general(format!(
            "{}: cannot protect captured overlay recipes: {e}",
            dir.display()
        ))
    })
}

/// Fetches the recipe snapshot `snapshot` of the repository `repo` and
/// unpacks it into the recipe cache, unless that already happened, and
/// returns the bytes it downloaded. `subject` names the repository in
/// messages, such as `repo core`. The archive goes into a sibling
/// staging tree that is renamed into place, so an unpack that is
/// interrupted leaves no tree a later run takes for complete.
///
/// # Errors
///
/// Fails when `repo` has no published index among `indexes`, when no mirror serves
/// an archive with the size and hash the index records, or when the
/// archive cannot be unpacked.
pub(crate) fn unpack_snapshot(
    env: &Env,
    indexes: &[RepoIndex],
    repo: &Name,
    snapshot: &laft_index::RecipeSnapshot,
    subject: &str,
) -> Result<u64, Failure> {
    let dir = snapshot_dir(env, &snapshot.blake3);
    if dir.is_dir() {
        return Ok(0);
    }
    let archive = fetch_snapshot(env, indexes, repo, snapshot, subject)?;
    unpack_snapshot_cache(&dir, &archive)?;
    Ok(snapshot.size)
}

fn unpack_snapshot_cache(dir: &Path, archive: &Path) -> Result<(), Failure> {
    if dir.is_dir() {
        return Ok(());
    }
    let staging = dir.with_file_name(format!(
        "{}.part",
        dir.file_name().and_then(|n| n.to_str()).unwrap_or_default()
    ));
    let _ = fs::remove_dir_all(&staging);
    if let Err(e) = laft_build::unpack_normalized_tarball(archive, &staging) {
        let _ = fs::remove_dir_all(&staging);
        return Err(Failure::new(
            exit::FAILURE,
            format!("{}: {e}", dir.display()),
        ));
    }
    if let Err(e) = fs::rename(&staging, dir) {
        let _ = fs::remove_dir_all(&staging);
        if !dir.is_dir() {
            return Err(Failure::new(
                exit::FAILURE,
                format!("{}: {e}", dir.display()),
            ));
        }
    }
    readable_by_build_account(dir)
}

/// Stages a fresh extraction from protected, verified archive bytes. The
/// legacy extracted cache is maintained for queries, but never used here.
pub(crate) fn capture_overlay_snapshot(
    env: &Env,
    indexes: &[RepoIndex],
    repo: &Name,
    snapshot: &laft_index::RecipeSnapshot,
    archive: &mut tempfile::NamedTempFile,
    dest: &Path,
) -> Result<(), Failure> {
    let subject = format!("overlay {repo}");
    let cache = fetch_snapshot(env, indexes, repo, snapshot, &subject)?;
    let mut capture = || -> std::io::Result<bool> {
        let mut source =
            snapshot_file(&cache, snapshot.size)?.take(snapshot.size.saturating_add(1));
        if std::io::copy(&mut source, archive.as_file_mut())? != snapshot.size {
            return Ok(false);
        }
        Ok(Blake3Hash::read(archive.reopen()?)? == snapshot.blake3)
    };
    if !capture().map_err(|e| {
        Failure::general(format!(
            "{subject}: cannot capture its recipe snapshot: {e}"
        ))
    })? {
        return Err(Failure::general(format!(
            "{subject}: its recipe snapshot changed during capture"
        )));
    }
    laft_build::unpack_normalized_tarball(archive.path(), dest)
        .map_err(|e| Failure::general(format!("{subject}: {e}")))?;
    unpack_snapshot_cache(&snapshot_dir(env, &snapshot.blake3), archive.path())
}

/// The downloaded, hash-checked archive of the recipe snapshot
/// `snapshot` of the repository `repo`, which `subject` names in
/// messages.
fn fetch_snapshot(
    env: &Env,
    indexes: &[RepoIndex],
    repo: &Name,
    snapshot: &laft_index::RecipeSnapshot,
    subject: &str,
) -> Result<PathBuf, Failure> {
    let cache = env
        .path("/laft/cache/recipes")
        .join(format!("{}.tar.zst", snapshot.blake3));
    if verified(&cache, snapshot) {
        return Ok(cache);
    }
    let index = indexes
        .iter()
        .find(|index| !index.implicit_local && index.name == *repo)
        .ok_or_else(|| {
            Failure::new(
                exit::FAILURE,
                format!("{subject} is not enabled, but its recipe snapshot is needed"),
            )
        })?;
    let _ = fs::remove_file(&cache);
    let mut failures = Vec::new();
    for base in index.mirrors.bases() {
        let url = format!("{}/{}", base.as_str().trim_end_matches('/'), snapshot.file);
        let fetched = env.fetcher().fetch(
            base,
            &snapshot.file,
            laft_fetch::ObjectKind::Index,
            &mut |_| {},
        );
        let bytes = match fetched {
            Ok(bytes) => bytes,
            Err(error) => {
                failures.push(format!("{url}: {error}"));
                continue;
            }
        };
        if bytes.len() as u64 != snapshot.size || Blake3Hash::of(&bytes) != snapshot.blake3 {
            failures.push(format!("{url} does not match the hash the index records"));
            continue;
        }
        write_new(&cache, &bytes)?;
        return Ok(cache);
    }
    let mut message = String::new();
    for failure in failures {
        message.push_str(&format!("\n  {failure}"));
    }
    Err(Failure::new(
        exit::NETWORK,
        format!("the recipe snapshot of {subject} cannot be fetched:{message}"),
    ))
}

/// Whether `path` has the size and hash `snapshot` names.
fn verified(path: &Path, snapshot: &laft_index::RecipeSnapshot) -> bool {
    snapshot_file(path, snapshot.size)
        .and_then(|file| Blake3Hash::read(file.take(snapshot.size.saturating_add(1))))
        .is_ok_and(|digest| digest == snapshot.blake3)
}

fn snapshot_file(path: &Path, size: u64) -> std::io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOFOLLOW).bits() as i32)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != size {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "unexpected snapshot size or file type",
        ));
    }
    Ok(file)
}

/// The directory the unpacked snapshot `blake3` lives in, below the
/// recipe cache.
pub(crate) fn snapshot_dir(env: &Env, blake3: &Blake3Hash) -> PathBuf {
    env.path("/laft/cache/recipes").join(blake3.to_string())
}

/// Makes the unpacked snapshot tree of `dir` usable by the build
/// account: the fetch cache is root-private, but `laft-build` opens the
/// recipes of a snapshot as that account, so the cache directories above
/// the tree become traversable and the tree itself readable. When this
/// process is root, the tree also changes to the build account.
pub(crate) fn readable_by_build_account(dir: &Path) -> Result<(), Failure> {
    for ancestor in dir.ancestors().skip(1).take(2) {
        fs::set_permissions(ancestor, fs::Permissions::from_mode(0o711))
            .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", ancestor.display())))?;
    }
    let uid = rustix::process::Uid::from_raw(BUILD_UID);
    let gid = rustix::process::Gid::from_raw(BUILD_GID);
    let root = rustix::process::getuid().is_root();
    // Inside a build sandbox this process is root of a user namespace
    // that maps no build account, and chown reports that as EINVAL,
    // which real root never sees for any id. Ownership there stays with
    // the sandbox account, which the permissions below already make the
    // tree readable for.
    let chown = |path: &Path| -> Result<(), Failure> {
        match rustix::fs::chown(path, Some(uid), Some(gid)) {
            Ok(()) => Ok(()),
            Err(rustix::io::Errno::INVAL) => Ok(()),
            Err(e) => Err(Failure::new(
                exit::FAILURE,
                format!("{}: {e}", path.display()),
            )),
        }
    };
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))
            .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", dir.display())))?;
        if root {
            chown(&dir)?;
        }
        for entry in fs::read_dir(&dir)
            .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", dir.display())))?
        {
            let entry = entry
                .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", dir.display())))?;
            let path = entry.path();
            let meta = entry
                .metadata()
                .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", path.display())))?;
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            if meta.is_file() {
                let mode = meta.permissions().mode() | 0o444;
                fs::set_permissions(&path, fs::Permissions::from_mode(mode & 0o777))
                    .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", path.display())))?;
                if root {
                    chown(&path)?;
                }
            }
        }
    }
    Ok(())
}

/// The build root at `/laft/build`, owned by the build account with mode
/// `0700` when this process is root.
fn ensure_build_root(env: &Env) -> Result<BuildRoot, Failure> {
    let path = env.path("/laft/build");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(&path)
        .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", path.display())))?;
    if rustix::process::getuid().is_root() {
        rustix::fs::chown(
            &path,
            Some(rustix::process::Uid::from_raw(BUILD_UID)),
            Some(rustix::process::Gid::from_raw(BUILD_GID)),
        )
        .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", path.display())))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
            .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", path.display())))?;
    }
    Ok(BuildRoot::new(path))
}

/// A failure about `laft-build` refusing its arguments.
fn usage(error: impl std::fmt::Display) -> Failure {
    Failure::new(exit::USAGE, error.to_string())
}

/// A failure of a build.
fn build_failure(error: impl std::fmt::Display) -> Failure {
    Failure::new(exit::FAILURE, error.to_string())
}

#[cfg(test)]
#[path = "builds_tests.rs"]
mod tests;

/// One line for a reason of a build request: the request as written, or
/// the dependency that requires the package.
pub(crate) fn reason_text(reason: &laft_resolve::Reason) -> String {
    match reason {
        laft_resolve::Reason::Requested { text, .. } => text.clone(),
        laft_resolve::Reason::Dependency { by, dep } => format!("a dependency of {by}: {dep}"),
        laft_resolve::Reason::OptionMoved { .. } => String::new(),
    }
}
