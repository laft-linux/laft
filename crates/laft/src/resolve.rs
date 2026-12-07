//! Turning the configuration into resolver inputs and resolving every view.

use std::collections::{BTreeMap, BTreeSet};

use laft_config::SystemConfig;
use laft_core::{Name, OptionValue, PkgRef, StoreId, Variant, Version};
use laft_pkg::Meta;
use laft_resolve::{
    Buildable, Candidate, Installed, OptionRequest, Repository, Request, Resolution, ResolveInput,
    Source, Universe, Upgrade,
};
use laft_store::{Generation, Root};
use laft_svc::ServiceSet;

use crate::env::RepoIndex;
use crate::failure::Failure;
use crate::overlays::{ArtifactEvidence, ArtifactLabels, ReusableArtifacts, Routes, ViewRoutes};

/// The view name of the system view.
pub(crate) const SYSTEM: &str = "system";

/// The name the initrd closure is resolved under.
pub(crate) const INITRD: &str = "initrd";

/// The metadata of installed packages, read from the store, by view and
/// package name.
#[derive(Debug, Default)]
pub(crate) struct InstalledMetas {
    views: BTreeMap<String, BTreeMap<Name, (StoreId, Meta)>>,
}

impl InstalledMetas {
    /// The installed packages of the system, initrd and declared views of
    /// `generation` whose records match their store entries.
    pub(crate) fn of(root: &Root, generation: Option<&Generation>) -> Self {
        let mut views = BTreeMap::new();
        let Some(generation) = generation else {
            return Self { views };
        };
        let store = root.store();
        let read = |records: &[laft_store::PackageRecord]| {
            records
                .iter()
                .filter_map(|p| {
                    let (manifest, meta) = store.load(&p.dir).ok()?;
                    (manifest.store_id() == p.id && meta.name == p.name)
                        .then(|| (p.name.clone(), (p.id, meta)))
                })
                .collect::<BTreeMap<_, _>>()
        };
        views.insert(SYSTEM.to_owned(), read(&generation.packages));
        views.insert(INITRD.to_owned(), read(&generation.initrd_packages));
        for (name, version) in &generation.views {
            if let Ok(view) = root.view(name, *version) {
                views.insert(name.to_string(), read(&view.packages));
            }
        }
        Self { views }
    }

    fn view(&self, view: &str) -> BTreeMap<Name, Installed<'_>> {
        self.views
            .get(view)
            .map(|packages| {
                packages
                    .iter()
                    .map(|(name, (id, meta))| (name.clone(), Installed { id: *id, meta }))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The resolution of the system view and of every declared view.
#[derive(Debug)]
pub(crate) struct Resolved<'a> {
    /// The system view.
    pub(crate) system: Resolution<'a>,
    /// The initrd closure, which belongs to no view.
    pub(crate) initrd: Resolution<'a>,
    /// The declared views, by name.
    pub(crate) views: BTreeMap<Name, Resolution<'a>>,
}

/// The universe of the accepted indexes. The implicit local repository is
/// never an owner: its packages join the candidates of the names other
/// repositories own and win only on the same identity.
pub(crate) fn universe(indexes: &[RepoIndex]) -> Universe<'_> {
    let repos: Vec<Repository<'_>> = indexes
        .iter()
        .map(|r| Repository {
            index: &r.accepted.index,
            priority: r.repo.priority,
            local: r.implicit_local,
        })
        .collect();
    Universe::new(&repos)
}

/// The packages the accepted indexes can build from their recipe
/// snapshots, one per name.
///
/// Where a package is built from: the repository that offered it and the
/// recipe snapshot of its index generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SnapshotSource {
    /// The repository name.
    pub(crate) repo: Name,
    /// The recipe snapshot of the index generation.
    pub(crate) snapshot: laft_index::RecipeSnapshot,
    /// The package the snapshot builds.
    pub(crate) name: Name,
    /// The recipe that emits this output.
    pub(crate) origin: Name,
    /// The version the recipes build.
    pub(crate) version: Version,
    /// The variant the recipes build.
    pub(crate) variant: Variant,
    /// The default value of every recipe option of the snapshot.
    pub(crate) defaults: BTreeMap<String, OptionValue>,
}

/// The recipe snapshot of every buildable package, one per name and
/// variant.
pub(crate) type SnapshotMap = BTreeMap<(Name, Variant), SnapshotSource>;

/// Only a repository that publishes a snapshot contributes. The buildable
/// of a name comes from the repository that owns it, as the resolver
/// decides: the highest priority that lists the name, as a package or as
/// withdrawn. A name that several repositories of that priority list has
/// no buildable, because resolving it is ambiguous. An owner without a
/// snapshot, or one that lists the name only as withdrawn, leaves the
/// name to no buildable at all, whatever lower priorities carry. Within
/// the owner, the newest entry wins. The declared defaults of the owner
/// are the values a build starts from. The implicit local repository is
/// never an owner, so the names it lists stay with their owners.
///
/// The second value maps every buildable name and variant to the recipe
/// snapshot that would build it, which [`crate::builds`] fetches and
/// unpacks.
pub(crate) fn buildables(indexes: &[RepoIndex]) -> (Vec<Buildable>, SnapshotMap) {
    let universe = universe(indexes);
    let owner = |name: &Name| match universe.owners(name.as_str()) {
        [only] => Some(*only),
        _ => None,
    };
    let mut newest: BTreeMap<(Name, Variant), (&laft_index::IndexEntry, &RepoIndex)> =
        BTreeMap::new();
    for repo in indexes.iter().filter(|repo| !repo.implicit_local) {
        for entry in &repo.accepted.index.packages {
            if owner(&entry.meta.name).is_none_or(|o| *o != repo.name) {
                continue;
            }
            // The owner builds the name only when it publishes a snapshot.
            if repo.accepted.index.recipes.is_none() {
                continue;
            }
            fn rank(e: &laft_index::IndexEntry) -> (&laft_core::Version, u32) {
                (&e.meta.version, e.meta.rev)
            }
            let key = (entry.meta.name.clone(), entry.meta.variant);
            match newest.entry(key) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert((entry, repo));
                }
                std::collections::btree_map::Entry::Occupied(mut slot) => {
                    if rank(entry) >= rank(slot.get().0) {
                        slot.insert((entry, repo));
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    let mut snapshots = BTreeMap::new();
    for ((name, variant), (entry, repo)) in newest {
        let snapshot = repo
            .accepted
            .index
            .recipes
            .clone()
            .expect("the repository publishes a snapshot");
        let defaults: BTreeMap<String, OptionValue> = repo
            .accepted
            .index
            .options
            .get(&entry.meta.origin)
            .map(|decls| {
                decls
                    .iter()
                    .map(|decl| (decl.name.clone(), decl.default.clone()))
                    .collect()
            })
            .unwrap_or_default();
        snapshots.insert(
            (name.clone(), variant),
            SnapshotSource {
                repo: repo.name.clone(),
                snapshot,
                name: name.clone(),
                origin: entry.meta.origin.clone(),
                version: entry.meta.version.clone(),
                variant,
                defaults: defaults.clone(),
            },
        );
        out.push(Buildable {
            name,
            origin: entry.meta.origin.clone(),
            version: entry.meta.version.clone(),
            rev: entry.meta.rev,
            variant,
            defaults,
            replaces: entry.meta.replaces.clone(),
        });
    }
    (out, snapshots)
}

/// The fixed and preferred values of one view, as the resolver asks for
/// them: by package name, for every package whose values the view sets,
/// fixed or preferred.
pub(crate) fn option_request(values: &laft_config::OptionValues) -> BTreeMap<Name, OptionRequest> {
    let mut out = BTreeMap::new();
    for pkg in values.fixed.keys().chain(values.preferred.keys()) {
        let entry = out.entry(pkg.clone()).or_insert_with(|| OptionRequest {
            fixed: BTreeMap::new(),
            preferred: Default::default(),
        });
        if let Some(opts) = values.fixed.get(pkg) {
            for (opt, setting) in opts {
                entry.fixed.insert(
                    opt.clone(),
                    laft_resolve::FixedValue {
                        value: setting.value.clone(),
                        origin: setting.origin.clone(),
                    },
                );
            }
        }
        if let Some(preferred) = values.preferred.get(pkg) {
            entry.preferred = preferred.clone();
        }
    }
    out
}

/// The services of `config`, validated.
pub(crate) fn services(config: &SystemConfig) -> Result<ServiceSet, Failure> {
    ServiceSet::new(&config.services).map_err(|errors| {
        let mut failure = Failure::general("the services are invalid");
        for error in errors {
            failure = failure.context(error.to_string());
        }
        failure
    })
}

/// The requests of the system view: the configured packages, the kernel
/// and the packages of enabled services.
///
/// # Panics
///
/// Panics when `boot.kernel` is not a package reference, which a loaded
/// configuration never holds.
pub(crate) fn system_requests(config: &SystemConfig, services: &ServiceSet) -> Vec<Request> {
    let mut requests = config.packages.clone();
    let mut add = |pkg: PkgRef, origin: &str| {
        if !requests.iter().any(|r| r.pkg.name() == pkg.name()) {
            requests.push(Request {
                pkg,
                origin: origin.to_owned(),
            });
        }
    };
    let kernel = config
        .boot
        .boot
        .kernel
        .parse::<PkgRef>()
        .expect("boot.kernel has the type Pkg, which loading the configuration checks");
    add(kernel, "boot.kernel");
    for name in services.packages() {
        add(
            PkgRef::new(name.clone(), None, Variant::default()),
            "services",
        );
    }
    requests
}

/// The requests and alternatives of view `name`, after inheritance from
/// the system's `system` requests.
pub(crate) fn view_requests(
    config: &SystemConfig,
    name: &Name,
    system: &[Request],
) -> (Vec<Request>, BTreeMap<Name, Name>) {
    let Some(view) = config.views.get(name) else {
        return (Vec::new(), BTreeMap::new());
    };
    if !view.inherit {
        return (view.packages.clone(), view.alternatives.clone());
    }
    let mut requests: Vec<Request> = system
        .iter()
        .filter(|r| !view.packages.iter().any(|v| v.pkg.name() == r.pkg.name()))
        .cloned()
        .collect();
    requests.extend(view.packages.iter().cloned());
    let mut alternatives = config.alternatives.clone();
    alternatives.extend(view.alternatives.clone());
    (requests, alternatives)
}

/// Global overlay ownership and the options for building or reusing each
/// owned output in a particular view.
#[derive(Default)]
pub(crate) struct OverlayInputs<'a> {
    origins: BTreeMap<Name, &'a Name>,
    system: BTreeMap<Name, laft_resolve::Overlaid>,
    named: BTreeMap<Name, BTreeMap<Name, laft_resolve::Overlaid>>,
    artifacts: BTreeSet<StoreId>,
    labels: ArtifactLabels<'a>,
}

impl<'a> OverlayInputs<'a> {
    /// Classifies verified overlay artifacts and projects reusable IDs into
    /// the offers of each consuming route context. `repo_names` must include
    /// disabled repositories so they do not count as overlay contributors.
    pub(crate) fn collect(
        routes: &ViewRoutes<'a>,
        indexes: &'a [RepoIndex],
        installed: &'a InstalledMetas,
        local: &crate::local::Local,
        repo_names: &BTreeSet<Name>,
    ) -> Self {
        let candidates = installed
            .views
            .values()
            .flat_map(|packages| packages.values())
            .map(|(id, meta)| (*id, meta));
        Self::project(
            routes,
            ArtifactEvidence::collect(routes, local, repo_names, indexes, candidates),
        )
    }

    /// Projects offers without any published artifact evidence for a fixture.
    #[cfg(test)]
    pub(crate) fn of(routes: &ViewRoutes<'a>) -> Self {
        Self::project(routes, ArtifactEvidence::default())
    }

    /// Returns the classified IDs masked for ordinary local publication.
    pub(crate) fn into_masked_overlays(self) -> BTreeSet<StoreId> {
        self.artifacts
    }

    /// The contributors verified for a selected implicit-local or installed-only package.
    pub(crate) fn artifact_overlays(&self, candidate: &Candidate<'_>) -> &[Name] {
        if matches!(candidate.source, Source::Index { local: false, .. }) {
            return &[];
        }
        let Some((verified, names)) = self.labels.get(&candidate.id) else {
            return &[];
        };
        // An ID can occur in several sources. Match the identity bound by the
        // sidecar, not just the ID that was checked first during collection.
        let meta = candidate.meta;
        if meta.name == verified.name
            && meta.origin == verified.origin
            && meta.version == verified.version
            && meta.rev == verified.rev
            && meta.variant == verified.variant
        {
            names
        } else {
            &[]
        }
    }

    fn project(routes: &ViewRoutes<'a>, evidence: ArtifactEvidence<'a>) -> Self {
        let ArtifactEvidence {
            classified,
            labels,
            mut reusable,
        } = evidence;
        Self {
            origins: routes.origins().clone(),
            system: Self::offers(routes.system(), reusable.remove(&None).unwrap_or_default()),
            named: routes
                .named()
                .iter()
                .map(|(name, view)| {
                    let builds = reusable.remove(&Some(name.clone())).unwrap_or_default();
                    (name.clone(), Self::offers(view, builds))
                })
                .collect(),
            artifacts: classified,
            labels,
        }
    }

    fn offers(
        routes: &Routes<'_>,
        mut reusable: ReusableArtifacts,
    ) -> BTreeMap<Name, laft_resolve::Overlaid> {
        let mut offers = BTreeMap::<_, laft_resolve::Overlaid>::new();
        for ((name, variant), route) in routes.outputs() {
            let overlaid = offers
                .entry(name.clone())
                .or_insert_with(|| laft_resolve::Overlaid {
                    overlays: route.source.contributors.overlays.clone(),
                    builds: reusable.remove(name).unwrap_or_default(),
                    ..Default::default()
                });
            overlaid.buildable.insert(
                *variant,
                Buildable {
                    name: name.clone(),
                    origin: route.recipe.name.clone(),
                    version: route.recipe.version.clone(),
                    rev: route.recipe.rev,
                    variant: *variant,
                    defaults: route.source.defaults.clone(),
                    replaces: Vec::new(),
                },
            );
        }
        offers
    }

    fn view(&self, name: &Name) -> BTreeMap<Name, laft_resolve::Overlaid> {
        let mut overlaid = self.named.get(name).unwrap_or(&self.system).clone();
        for output in self.origins.keys() {
            overlaid.entry(output.clone()).or_default();
        }
        overlaid
    }
}

/// What the views resolve with besides their requests.
pub(crate) struct ViewContext<'a> {
    /// The fixed and preferred option values, by view name, the system
    /// view included.
    pub(crate) options: &'a BTreeMap<Name, laft_config::OptionValues>,
    /// The packages a recipe snapshot can build.
    pub(crate) buildable: &'a [Buildable],
    /// Whether the views may select a package that a recipe snapshot
    /// builds after the resolution.
    pub(crate) allow_builds: bool,
    /// Global overlay ownership, per-view offers and exact artifact evidence.
    pub(crate) overlays: &'a OverlayInputs<'a>,
}

impl ViewContext<'_> {
    fn input<'a>(
        &self,
        view: &str,
        option_view: &Name,
        installed: &'a InstalledMetas,
        upgrade: &Upgrade,
    ) -> Result<ResolveInput<'a>, Failure> {
        let mut input = ResolveInput::new(view);
        input.installed = installed.view(view);
        input.upgrade = upgrade.clone();
        input.options = self
            .options
            .get(option_view)
            .map(option_request)
            .unwrap_or_default();
        input.overlaid = self.overlays.view(option_view);
        let mut aliases = Vec::new();
        for (name, &origin) in &self.overlays.origins {
            let overlay = &input.overlaid[name];
            if name == origin {
                continue;
            }
            let mut request = input.options.get(origin).cloned().unwrap_or_default();
            if let Some(output) = input.options.get(name) {
                for (option, fixed) in &output.fixed {
                    if let Some(previous) = request.fixed.get(option) {
                        if previous.value != fixed.value {
                            return Err(Failure::new(
                                crate::failure::exit::CONFIG,
                                format!("{name} has conflicting fixed values for {option} in {option_view}"),
                            )
                            .context(format!("{origin}.{option} was fixed at {}", previous.origin))
                            .context(format!("{name}.{option} was fixed at {}", fixed.origin)));
                        }
                    } else {
                        request.fixed.insert(option.clone(), fixed.clone());
                    }
                }
                request.preferred.extend(output.preferred.clone());
            }
            request.preferred.retain(|option, _| {
                overlay
                    .buildable
                    .values()
                    .any(|build| build.defaults.contains_key(option))
            });
            aliases.push((name.clone(), request));
        }
        input.options.extend(aliases);
        input.buildable = self.buildable.to_vec();
        input.allow_builds = self.allow_builds;
        input.overlay_artifacts = self.overlays.artifacts.clone();
        Ok(input)
    }
}

/// Resolves the system view and every declared view of `config`.
///
/// Every view resolves with its fixed and preferred option values from
/// `context`. The initrd closure resolves with the system view's values,
/// so that a package in both closures, the kernel included, is built the
/// same. When `allow_builds` is false, selecting a package that
/// `buildable` can build fails with S011, and when it is true, the
/// resolution carries the build requests to run. Each view uses its own
/// overlay offers and reusable IDs but masks base packages for all owned
/// names. The initrd uses system routes and its own installed state.
/// Overlay outputs inherit their origin's option settings. Merged builds
/// do not depend on `allow_builds`.
pub(crate) fn resolve<'a>(
    universe: &Universe<'a>,
    config: &SystemConfig,
    context: &ViewContext<'_>,
    services: &ServiceSet,
    installed: &'a InstalledMetas,
    upgrade: &Upgrade,
    host: &laft_activate::Host,
) -> Result<Resolved<'a>, Failure> {
    let system_name = SYSTEM.parse().expect("a valid name");
    let requests = system_requests(config, services);
    let mut input = context.input(SYSTEM, &system_name, installed, upgrade)?;
    input.requests = requests.clone();
    input.alternatives = config.alternatives.clone();
    let system = universe.resolve(&input)?;
    let mut input = context.input(INITRD, &system_name, installed, upgrade)?;
    input.requests = laft_activate::initrd_packages(&config.boot, host)
        .into_iter()
        .map(|p| Request {
            pkg: p.pkg,
            origin: p.origin,
        })
        .collect();
    let initrd = universe.resolve(&input)?;
    let mut views = BTreeMap::new();
    for name in config.views.keys() {
        let (requests, alternatives) = view_requests(config, name, &requests);
        let mut input = context.input(name.as_str(), name, installed, upgrade)?;
        input.requests = requests;
        input.alternatives = alternatives;
        views.insert(name.clone(), universe.resolve(&input)?);
    }
    Ok(Resolved {
        system,
        initrd,
        views,
    })
}

/// The store reasons of a resolver's reasons.
pub(crate) fn reasons(reasons: &[laft_resolve::Reason]) -> Vec<laft_store::Reason> {
    reasons
        .iter()
        .map(|reason| match reason {
            laft_resolve::Reason::Requested { origin, text } => laft_store::Reason::Requested {
                origin: origin.clone(),
                text: text.clone(),
            },
            laft_resolve::Reason::Dependency { by, dep } => laft_store::Reason::Dependency {
                by: by.clone(),
                dep: dep.to_string(),
            },
            laft_resolve::Reason::OptionMoved {
                option,
                chosen,
                preferred,
                why,
            } => laft_store::Reason::OptionMoved {
                option: option.clone(),
                chosen: chosen.clone(),
                preferred: preferred.clone(),
                why: why.clone(),
            },
        })
        .collect()
}

#[cfg(test)]
#[path = "resolve_tests.rs"]
mod tests;
