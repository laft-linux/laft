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
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use laft_build::{BuildGraph, BuildRoot, Builder, Buildinfo, Mode, Repos, SourceCache, view};
use laft_core::{Blake3Hash, Dep, Name, OptionConstraint, OptionValue, PkgRef, Provide, Variant};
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
    overlay_inputs: Option<Blake3Hash>,
}

impl Routed {
    fn item(&self) -> laft_build::Item {
        laft_build::Item::new(self.origin.clone(), self.request.variant)
    }
}

type Roots = Vec<(Name, PathBuf)>;
type GroupKey = (Roots, BTreeMap<String, OptionValue>);

/// The snapshot routes and merged routes available for one build round.
pub(crate) struct Sources<'a> {
    /// The ordinary routes, masked for overlay-owned names.
    snapshots: &'a SnapshotMap,
    /// The routes and name ownership of the enabled overlays.
    overlays: overlays::Routes<'a>,
    /// Which packaged outputs may satisfy dependencies of this build round.
    admission: view::StoreAdmission,
}

impl<'a> Sources<'a> {
    /// Indexes the available origins and separates ownership from variants.
    ///
    /// # Errors
    ///
    /// Fails if merged origins disagree about ownership of an output.
    pub(crate) fn new(
        snapshots: &'a SnapshotMap,
        merged: &'a BTreeMap<Name, overlays::Overlaid>,
        indexes: &[RepoIndex],
    ) -> Result<Self, Failure> {
        let overlays = overlays::Routes::of(merged, indexes)?;
        let admission = view::StoreAdmission {
            owned: overlays.owned_names().clone(),
            ..view::StoreAdmission::default()
        };
        Ok(Self {
            snapshots,
            overlays,
            admission,
        })
    }

    #[cfg(test)]
    /// Snapshot-only routing, without overlay ownership.
    pub(crate) fn snapshots(snapshots: &'a SnapshotMap) -> Self {
        Self {
            snapshots,
            overlays: overlays::Routes::default(),
            admission: view::StoreAdmission::default(),
        }
    }

    fn restricts_store(&self) -> bool {
        !self.admission.owned.is_empty() || !self.admission.hidden.is_empty()
    }

    fn get(&self, name: &Name, variant: Variant) -> Option<Source<'a>> {
        if self.overlays.owns(name) {
            self.overlays.get(name, variant).map(Source::Merged)
        } else {
            self.snapshots
                .get(&(name.clone(), variant))
                .map(Source::Snapshot)
        }
    }

    fn missing_owned(&self, name: &Name, item: impl std::fmt::Display) -> Option<Failure> {
        self.overlays.owns(name).then(|| {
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
    sources: Sources<'_>,
    indexes: &[RepoIndex],
    options: &laft_config::Build,
    values: &BTreeMap<Name, laft_config::OptionValues>,
    publication: &Publication,
) -> Result<Built, Failure> {
    let root = ensure_build_root(env)?;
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
    let mut waiting: BTreeMap<GroupKey, BTreeSet<GroupKey>> = BTreeMap::new();
    let mut queued = BTreeSet::new();
    let mut queue: Vec<Request> = requests.to_vec();
    let mut rounds = 0;
    while let Some(request) = queue.pop() {
        rounds += 1;
        if rounds > LIMIT {
            return Err(Failure::new(
                exit::FAILURE,
                "the builds the configuration needs keep asking for new dependencies, \
                 which is an internal error",
            ));
        }
        let Some(source) = run.sources.get(&request.name, request.variant) else {
            if let Some(error) = run.sources.missing_owned(&request.name, request.item()) {
                return Err(error);
            }
            return Err(Failure::new(
                exit::FAILURE,
                format!(
                    "{} is not published, and no recipe snapshot builds it",
                    request.item()
                ),
            )
            .hint("add a repository that publishes it, or a recipe snapshot for it"));
        };
        let here = (run.roots(source), request.values.clone());
        let key = (
            request.name.clone(),
            request.variant,
            request.values.clone(),
            request.view.clone(),
        );
        if !queued.insert(key) {
            continue;
        }
        let view = request.view.clone();
        let routed = run.route(source, request)?;
        let scan = run.scan(&here.0, std::slice::from_ref(&routed), &root)?;
        groups.entry(here.clone()).or_default().push(routed);
        for reference in scan.missing {
            match run.depends_on(&reference, &view)? {
                Where::Published => {}
                Where::Group { dependency, roots } => {
                    // The edge must point to the exact roots and option
                    // values of the dependency's group.
                    let before = (roots, dependency.values.clone());
                    if before != here {
                        waiting.entry(here.clone()).or_default().insert(before);
                    }
                    queue.push(dependency);
                }
                Where::Nothing => {
                    return Err(Failure::new(
                        exit::FAILURE,
                        format!(
                            "{reference} is neither published nor built by any recipe snapshot"
                        ),
                    ));
                }
            }
        }
    }
    for key in order(&groups, &waiting)? {
        let requests = &groups[&key];
        run.group(&key.0, requests, &root)?;
    }
    Ok(run.built)
}

/// Where a dependency of a build graph comes from.
#[derive(Debug)]
enum Where {
    /// A repository publishes it, so the group seeds it.
    Published,
    /// Another snapshot of this run builds it, as `dependency`, whose
    /// recipe roots are `roots`.
    Group { dependency: Request, roots: Roots },
    /// Nothing provides it.
    Nothing,
}

struct Scan {
    missing: Vec<PkgRef>,
    entries: Vec<view::StoreEntry>,
    options: view::ViewOptions,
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
        let overlay_inputs = match source {
            Source::Snapshot(snapshot) => {
                self.unpack(snapshot)?;
                None
            }
            Source::Merged(route) => {
                let evaluation = overlays::merged(&route.source.roots, &origin, &request.values)?;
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
                if !overlays::output_names(recipe)?.contains(&request.name) {
                    return Err(Failure::general(format!(
                        "the merged recipe {origin} does not declare {}",
                        request.item()
                    )));
                }
                Some(recipe.recipe_inputs.ok_or_else(|| {
                    Failure::general(format!("the merged recipe {origin} has no recipe inputs"))
                })?)
            }
        };
        Ok(Routed {
            request,
            origin,
            overlay_inputs,
        })
    }

    /// Where `reference` comes from, with the request for it when another
    /// snapshot builds it. A reference a repository publishes is not
    /// marked here: it is recorded only once it is actually seeded, so
    /// that the group that needs it seeds it.
    fn depends_on(&mut self, reference: &PkgRef, view: &str) -> Result<Where, Failure> {
        if self.candidate(reference, view).is_some() {
            return Ok(Where::Published);
        }
        match self.sources.get(reference.name(), reference.variant()) {
            None => match self.sources.missing_owned(reference.name(), reference) {
                Some(error) => Err(error),
                None => Ok(Where::Nothing),
            },
            Some(source) => {
                let dependency = self.dependency(reference, source, view)?;
                Ok(Where::Group {
                    dependency,
                    roots: self.roots(source),
                })
            }
        }
    }

    /// The request for the package `source` builds, with the values the
    /// option context of `view` gives it.
    fn dependency(
        &self,
        reference: &PkgRef,
        source: Source<'_>,
        view: &str,
    ) -> Result<Request, Failure> {
        let mut values = source.defaults().clone();
        let mut fixed = BTreeSet::new();
        if self.options.dep_options == laft_config::DepOptions::Context
            && let Some(context) = view_values(self.values, view)
        {
            if let Some(set) = context.fixed.get(source.origin()) {
                for (option, setting) in set {
                    values.insert(option.clone(), setting.value.clone());
                    fixed.insert(option.clone());
                }
            }
            if let Some(preferred) = context.preferred.get(source.origin()) {
                for (option, value) in preferred {
                    values
                        .entry(option.clone())
                        .or_insert_with(|| value.clone());
                }
            }
        }
        for constraint in reference.options().as_slice() {
            constrain(constraint, &mut values, &fixed, reference)?;
        }
        Ok(Request {
            name: reference.name().clone(),
            variant: reference.variant(),
            values,
            view: view.to_owned(),
            reasons: vec![format!("{reference}, which no repository publishes")],
        })
    }

    fn admits_index(&self, entry: &laft_index::IndexEntry, index: &RepoIndex) -> bool {
        let admission = &self.sources.admission;
        admission.admits(&entry.meta.name, entry.id)
            && (!admission.owned.contains(&entry.meta.name) || index.implicit_local)
    }

    /// The best published package of `reference`: the newest entry whose
    /// options hold every constraint of the reference and, with
    /// `dep_options = context`, every fixed value of `view`.
    fn candidate(
        &self,
        reference: &PkgRef,
        view: &str,
    ) -> Option<(&laft_index::IndexEntry, &RepoIndex)> {
        self.candidate_matching(reference, view, |_| true)
    }

    fn candidate_matching(
        &self,
        reference: &PkgRef,
        view: &str,
        accepts: impl Fn(&laft_pkg::Meta) -> bool,
    ) -> Option<(&laft_index::IndexEntry, &RepoIndex)> {
        fn rank<'a>(
            e: &'a laft_index::IndexEntry,
            index: &'a RepoIndex,
        ) -> (&'a laft_core::Version, u32, i64) {
            (&e.meta.version, e.meta.rev, index.repo.priority)
        }
        let mut best: Option<(&laft_index::IndexEntry, &RepoIndex)> = None;
        for index in self.indexes {
            for entry in &index.accepted.index.packages {
                if entry.meta.name != *reference.name()
                    || entry.meta.variant != reference.variant()
                    || !self.admits_index(entry, index)
                    || !accepts(&entry.meta)
                {
                    continue;
                }
                if let Some(prefix) = reference.prefix()
                    && !prefix.matches(&entry.meta.version)
                {
                    continue;
                }
                if !entry.meta.options.iter().all(|(option, value)| {
                    reference
                        .options()
                        .as_slice()
                        .iter()
                        .all(|c| c.name() != option.as_str() || c.matches(value))
                }) {
                    continue;
                }
                if self.options.dep_options == laft_config::DepOptions::Context
                    && let Some(context) = view_values(self.values, view)
                    && [reference.name(), &entry.meta.origin]
                        .into_iter()
                        .filter_map(|name| context.fixed.get(name))
                        .flatten()
                        .any(|(option, setting)| {
                            entry.meta.options.get(option) != Some(&setting.value)
                        })
                {
                    continue;
                }
                if best.is_none_or(|(current, current_index)| {
                    rank(entry, index) > rank(current, current_index)
                }) {
                    best = Some((entry, index));
                }
            }
        }
        best
    }

    fn group_admission(&self, requests: &[Routed]) -> view::StoreAdmission {
        let mut admission = self.sources.admission.clone();
        for routed in requests.iter().filter(|r| r.overlay_inputs.is_some()) {
            for name in self
                .sources
                .overlays
                .outputs_of(&routed.origin, routed.request.variant)
            {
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
    fn scan(&self, roots: &Roots, requests: &[Routed], root: &BuildRoot) -> Result<Scan, Failure> {
        let repos = Repos::open_as(roots).map_err(usage)?;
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
        builder.admission = self.group_admission(requests);
        builder.options.values = self.group_context(requests);
        let options = builder.view_options().map_err(build_failure)?;
        let entries = builder.usable_entries().map_err(build_failure)?;
        let (graph, _, mut unsatisfied) = builder
            .plan_open(recipes, &root.db(), &BTreeSet::new(), &BTreeSet::new())
            .map_err(build_failure)?;
        unsatisfied.extend(Self::view_requests(
            &builder.admission,
            &entries,
            &graph,
            &options,
        ));
        let mut seen = BTreeSet::new();
        unsatisfied.retain(|reference| seen.insert(reference.to_string()));
        Ok(Scan {
            missing: unsatisfied,
            entries,
            options,
        })
    }

    /// Build view requests that neither a usable resident nor an authorized
    /// producer that the build waits for can satisfy.
    fn view_requests(
        admission: &view::StoreAdmission,
        entries: &[view::StoreEntry],
        graph: &BuildGraph,
        options: &view::ViewOptions,
    ) -> Vec<PkgRef> {
        let resident = |reference: &PkgRef| {
            entries
                .iter()
                .any(|entry| holds_ref(&entry.meta, reference, &admission.owned, options))
        };
        let mut out = Vec::new();
        let names: BTreeSet<Name> = entries.iter().map(|e| e.meta.name.clone()).collect();
        for item in graph.items() {
            let Some(recipe) = graph.recipe(item) else {
                continue;
            };
            let producers: Vec<_> = graph
                .deps(item)
                .into_iter()
                .flat_map(|deps| deps.all())
                .filter(|dep| *dep != item)
                .filter_map(|dep| graph.recipe(dep))
                .collect();
            for reference in view::requests(recipe, recipe.options.check, &names) {
                let produced = producers.iter().any(|recipe| {
                    admission.supplies(&reference, recipe)
                        && options.accepts(reference.name(), &recipe.option_values)
                });
                if !resident(&reference) && !produced {
                    out.push(reference);
                }
            }
        }
        out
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

    /// Builds the requests of one set of recipe roots and option values. It
    /// seeds the published dependencies of its graph, the
    /// packages its build view asks for and the runtime dependencies of
    /// everything it seeds, then builds, then publishes and seeds the
    /// results.
    fn group(
        &mut self,
        roots: &Roots,
        requests: &[Routed],
        root: &BuildRoot,
    ) -> Result<(), Failure> {
        // Several views may need the same build. The published
        // dependencies are chosen with the context of the first view of
        // the group that accepts a candidate.
        let mut views: Vec<&str> = Vec::new();
        for request in requests {
            if !views.contains(&request.request.view.as_str()) {
                views.push(request.request.view.as_str());
            }
        }
        for _ in 0..LIMIT {
            let Scan {
                missing,
                entries,
                options,
            } = self.scan(roots, requests, root)?;
            if missing.is_empty() {
                return self.build(roots, requests, root);
            }
            // Without admission, preserve the historical seed check against all
            // residents, even seeds that would not be selected in a build view.
            let entries = if self.sources.restricts_store() {
                entries
            } else {
                view::store_entries(&root.store()).map_err(build_failure)?
            };
            let mut pending: Vec<Need> = missing.into_iter().map(Need::View).collect();
            let mut seen: BTreeSet<String> = BTreeSet::new();
            let mut fresh = false;
            while let Some(need) = pending.pop() {
                if !seen.insert(need.key()) {
                    continue;
                }
                if held(&entries, &need, &self.sources.admission.owned, &options) {
                    continue;
                }
                let Some((entry, mirrors)) = self.need_entry(&need, &views, &options)? else {
                    return Err(Failure::new(
                        exit::FAILURE,
                        format!("{need} is neither published nor built by any recipe snapshot"),
                    ));
                };
                if self.seeded.insert(entry.id) {
                    self.seed(root, &entry, &mirrors)?;
                    fresh = true;
                }
                pending.extend(entry.meta.depends.iter().cloned().map(Need::Dep));
            }
            if !fresh {
                break;
            }
        }
        Err(Failure::new(
            exit::FAILURE,
            "the dependencies of the builds do not settle, which is an internal error",
        ))
    }

    /// The published entry that satisfies `need`, with its mirrors: for
    /// a view request, the package a view of the group accepts; for a
    /// runtime dependency, the package that provides it.
    fn need_entry(
        &self,
        need: &Need,
        views: &[&str],
        options: &view::ViewOptions,
    ) -> Result<Option<(laft_index::IndexEntry, laft_fetch::Mirrors)>, Failure> {
        let found = match need {
            Need::View(reference) => views.iter().find_map(|view| {
                self.candidate_matching(reference, view, |meta| {
                    !self.sources.admission.owned.contains(reference.name())
                        || options.matches(reference, meta)
                })
                .map(|(entry, index)| (entry.clone(), index.mirrors.clone()))
            }),
            Need::Dep(dep) => self
                .provider(dep)
                .map(|(entry, index)| (entry.clone(), index.mirrors.clone())),
        };
        Ok(found)
    }

    /// The newest published package that satisfies the dependency `dep`:
    /// the package of its name, or the provider of the shared object,
    /// pkg-config module or virtual capability it asks for. A dynamic
    /// package wins over a static one, because the build views link
    /// dynamically. Version constraints are left to the view resolution,
    /// which refuses a build whose providers are too old instead of
    /// seeding older packages silently.
    fn provider(&self, dep: &Dep) -> Option<(&laft_index::IndexEntry, &RepoIndex)> {
        fn rank<'a>(
            entry: &'a laft_index::IndexEntry,
            index: &'a RepoIndex,
        ) -> (&'a laft_core::Version, u32, i64, u8) {
            (
                &entry.meta.version,
                entry.meta.rev,
                index.repo.priority,
                u8::from(entry.meta.variant == laft_core::Variant::Dynamic),
            )
        }
        let mut best: Option<(&laft_index::IndexEntry, &RepoIndex)> = None;
        for index in self.indexes {
            for entry in &index.accepted.index.packages {
                if !self.admits_index(entry, index) || !satisfies(&entry.meta, dep) {
                    continue;
                }
                if best.is_none_or(|(current, current_index)| {
                    rank(entry, index) > rank(current, current_index)
                }) {
                    best = Some((entry, index));
                }
            }
        }
        best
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
        roots: &Roots,
        requests: &[Routed],
        root: &BuildRoot,
    ) -> Result<(), Failure> {
        let names = item_labels(requests.iter());
        let source = if requests
            .iter()
            .any(|routed| routed.overlay_inputs.is_some())
        {
            "merged recipes"
        } else {
            "a recipe snapshot"
        };
        self.env
            .ui
            .phase("building", format!("{names} from {source}"));
        let policy = self.group_admission(requests);
        let policy_file = self.admission_file(&policy)?;
        let admission = policy_file.as_ref().map(tempfile::NamedTempFile::path);
        let arguments = self.build_arguments(roots, requests.iter(), root, admission, false);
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
            let stale: Vec<_> = requests
                .iter()
                .filter(|r| stale_items.contains(&r.item()))
                .collect();
            let names = item_labels(stale.iter().copied());
            let again = self.build_arguments(roots, stale.iter().copied(), root, admission, true);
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
                self.sources
                    .overlays
                    .get(&output.name, output.variant)
                    .is_some_and(|route| route.recipe.name == output.origin)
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
                .admission
                .allowed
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
        let parent = self.env.path("/laft");
        let failure = |error: &dyn std::fmt::Display| {
            Failure::general(format!(
                "{}: cannot pass the build store policy: {error}",
                parent.display()
            ))
        };
        // In a privileged run the child can read, but must not be able to
        // replace, the file in the system root's Laft directory.
        let directory = fs::symlink_metadata(&parent).map_err(|e| failure(&e))?;
        if !directory.is_dir() {
            return Err(failure(
                &"the policy directory must be a directory, not a symbolic link",
            ));
        }
        if directory.uid() != rustix::process::geteuid().as_raw() || directory.mode() & 0o022 != 0 {
            return Err(failure(
                &"the policy directory must be owned by the caller and not writable by its group or others",
            ));
        }
        let bytes = policy.to_json().map_err(|e| failure(&e))?;
        let mut file = tempfile::Builder::new()
            .prefix(".build-admission-")
            .tempfile_in(&parent)
            .map_err(|e| failure(&e))?;
        file.as_file_mut()
            .write_all(&bytes)
            .and_then(|()| {
                file.as_file()
                    .set_permissions(fs::Permissions::from_mode(0o644))
            })
            .map_err(|e| failure(&e))?;
        Ok(Some(file))
    }

    fn build_arguments<'r>(
        &self,
        roots: &Roots,
        routed: impl Iterator<Item = &'r Routed>,
        root: &BuildRoot,
        admission: Option<&Path>,
        rebuild: bool,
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
        let mut views = BTreeSet::new();
        for r in routed {
            items.insert(r.item());
            views.insert(r.request.view.as_str());
            for (option, value) in &r.request.values {
                sets.insert(format!("{}.{option}={value}", r.origin));
            }
        }
        for set in sets {
            arguments.extend(["--set".into(), set.into()]);
        }
        arguments.extend(
            Self::context_arguments(self.options.dep_options, self.values, &views)
                .into_iter()
                .map(OsString::from),
        );
        arguments.push("build".into());
        if let Some(file) = admission {
            arguments.extend(["--store-admission".into(), file.into()]);
        }
        if rebuild {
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
                overlay_inputs: routed.overlay_inputs,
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
                .overlay_inputs
                .is_none_or(|inputs| info.recipe_inputs == Some(inputs))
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
            });
        }
        Ok(Some(pairs))
    }

    fn group_context(&self, requests: &[Routed]) -> view::OptionContext {
        if self.options.dep_options != laft_config::DepOptions::Context {
            return view::OptionContext::new();
        }
        let mut options = view::OptionContext::new();
        let mut views = BTreeSet::new();
        for routed in requests {
            views.insert(routed.request.view.as_str());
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
        for (name, request) in Self::context_values(self.values, &views) {
            let entry = options.entry(name).or_default();
            entry.fixed.extend(request.fixed);
            entry.preferred.extend(request.preferred);
        }
        options
    }

    fn context_values(
        values: &BTreeMap<Name, laft_config::OptionValues>,
        views: &BTreeSet<&str>,
    ) -> view::OptionContext {
        let mut context = view::OptionContext::new();
        for values in views.iter().filter_map(|view| view_values(values, view)) {
            for (name, request) in crate::resolve::option_request(values) {
                let entry = context.entry(name).or_default();
                entry.fixed.extend(request.fixed);
                entry.preferred.extend(request.preferred);
            }
        }
        context
    }

    /// The arguments that carry the option context of `views` to
    /// `laft-build`, so that their build views resolve with the features
    /// the views use. With `dep_options = defaults` no context is passed
    /// and the views resolve with the declared defaults instead.
    fn context_arguments(
        dep_options: laft_config::DepOptions,
        values: &BTreeMap<Name, laft_config::OptionValues>,
        views: &BTreeSet<&str>,
    ) -> Vec<String> {
        if dep_options != laft_config::DepOptions::Context {
            return vec!["--dep-options".to_owned(), "defaults".to_owned()];
        }
        let mut out = Vec::new();
        for (package, request) in Self::context_values(values, views) {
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

/// The option values of the view called `view`.
fn view_values<'a>(
    values: &'a BTreeMap<Name, laft_config::OptionValues>,
    view: &str,
) -> Option<&'a laft_config::OptionValues> {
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

/// One package the store must hold before a group builds: a request of
/// the build view, or a runtime dependency of an entry the run seeds.
#[derive(Debug)]
enum Need {
    /// A request of the build view.
    View(PkgRef),
    /// A runtime dependency of a seeded entry.
    Dep(Dep),
}

impl Need {
    /// The written form, which deduplicates the worklist.
    fn key(&self) -> String {
        match self {
            Self::View(reference) => reference.to_string(),
            Self::Dep(dep) => dep.to_string(),
        }
    }
}

impl std::fmt::Display for Need {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::View(reference) => write!(f, "{reference}"),
            Self::Dep(dep) => write!(f, "{dep}"),
        }
    }
}

/// Whether the metadata `meta` satisfies the dependency `dep`, by its
/// name and option values, or by one of its provides.
fn satisfies(meta: &laft_pkg::Meta, dep: &Dep) -> bool {
    match dep {
        Dep::Pkg(name, _, options) => &meta.name == name && options.hold(&meta.options),
        Dep::So(soname) => meta
            .provides
            .iter()
            .any(|p| matches!(p, Provide::So(got) if got == soname)),
        Dep::Pc(name, _) => meta
            .provides
            .iter()
            .any(|p| matches!(p, Provide::Pc(got, _) if got == name)),
        Dep::Virtual(name) => meta
            .provides
            .iter()
            .any(|p| matches!(p, Provide::Virtual(got) if got == name)),
    }
}

/// Whether the usable packages `entries` hold what `need` asks for.
fn held(
    entries: &[view::StoreEntry],
    need: &Need,
    owned: &BTreeSet<Name>,
    options: &view::ViewOptions,
) -> bool {
    match need {
        Need::View(reference) => entries
            .iter()
            .any(|entry| holds_ref(&entry.meta, reference, owned, options)),
        Need::Dep(dep) => entries.iter().any(|entry| satisfies(&entry.meta, dep)),
    }
}

fn holds_ref(
    meta: &laft_pkg::Meta,
    reference: &PkgRef,
    owned: &BTreeSet<Name>,
    options: &view::ViewOptions,
) -> bool {
    if owned.contains(reference.name()) {
        options.matches(reference, meta)
    } else {
        meta.name == *reference.name()
            && meta.variant == reference.variant()
            && reference.options().hold(&meta.options)
    }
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
/// Fails when `repo` has no index among `indexes`, when no mirror serves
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
    let staging = dir.with_file_name(format!(
        "{}.part",
        dir.file_name().and_then(|n| n.to_str()).unwrap_or_default()
    ));
    let _ = fs::remove_dir_all(&staging);
    let archive = fetch_snapshot(env, indexes, repo, snapshot, subject)?;
    if let Err(e) = laft_build::unpack_normalized_tarball(&archive, &staging) {
        let _ = fs::remove_dir_all(&staging);
        return Err(Failure::new(
            exit::FAILURE,
            format!("{}: {e}", dir.display()),
        ));
    }
    if let Err(e) = fs::rename(&staging, &dir) {
        let _ = fs::remove_dir_all(&staging);
        if !dir.is_dir() {
            return Err(Failure::new(
                exit::FAILURE,
                format!("{}: {e}", dir.display()),
            ));
        }
    }
    readable_by_build_account(&dir)?;
    Ok(snapshot.size)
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
        .find(|index| index.name == *repo)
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
    fs::read(path).is_ok_and(|bytes| {
        bytes.len() as u64 == snapshot.size && Blake3Hash::of(&bytes) == snapshot.blake3
    })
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
