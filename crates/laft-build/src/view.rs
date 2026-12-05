//! Build views: the `usr` tree a build sees, assembled from the build-side
//! store.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use laft_core::{Dep, Name, OptionValue, PkgRef, Provide, Soname, StoreId, Timestamp, Variant};
use laft_index::{Defaults, Index, IndexEntry, OptionDecl};
use laft_pkg::{Arch, Meta, StaticDep};
use laft_resolve::{
    Installed, OptionRequest, Repository, Request, ResolveInput, Universe, compare_options,
};
use laft_store::{PackageInput, Store};
use serde::{Deserialize, Serialize};

use crate::error::BuildError;
use crate::{Item, KeyInputs, LinkInput, Recipe, StaticInput, ViewPackage};

/// The packages every build view holds: the POSIX shell that runs the
/// phases as `/bin/sh`, the core utilities, the
/// compression tools, `make`, the compiler, the binary tools, the C
/// library with its headers, the kernel headers and `pkgconf`.
pub const BUILD_BASE: &[&str] = &[
    "binutils",
    "bzip2",
    "coreutils",
    "dash",
    "diffutils",
    "file",
    "findutils",
    "gawk",
    "gcc",
    "glibc",
    "glibc-dev",
    "grep",
    "gzip",
    "linux-headers",
    "make",
    "patch",
    "pkgconf",
    "sed",
    "tar",
    "xz",
    "zstd",
];

/// The package that brings the musl cross toolchain into the view of
/// every `static` build.
pub const STATIC_TOOLCHAIN: &str = "toolchain-musl";

/// The packages that a smoke test's view holds besides the package and its
/// runtime dependencies.
pub const SMOKE_BASE: &[&str] = &["coreutils", "dash"];

/// The package references the build view of `recipe` is resolved from:
///
/// 1. every package of [`BUILD_BASE`],
/// 2. the `build_deps`, always `dynamic`,
/// 3. the `link_deps`: in a `dynamic` build each package and its `-dev`
///    subpackage, when `available` has one, and in a `static` build their
///    `static` variant, which the recipe already selected,
/// 4. [`STATIC_TOOLCHAIN`] for a `static` build, when `available` holds
///    it, so the first static builds of a root work before the cross
///    toolchain they themselves produce exists,
/// 5. the `check_deps` when the check phase runs.
///
/// The resolver adds the runtime dependencies of all of them.
pub fn requests(recipe: &Recipe, check: bool, available: &BTreeSet<Name>) -> Vec<PkgRef> {
    let dynamic = |r: &PkgRef| {
        PkgRef::new_with_options(
            r.name().clone(),
            r.prefix().cloned(),
            Variant::Dynamic,
            r.options().clone(),
        )
    };
    let named = |n: &str| {
        n.parse::<Name>()
            .ok()
            .map(|n| PkgRef::new(n, None, Variant::Dynamic))
    };
    let mut refs: Vec<PkgRef> = BUILD_BASE.iter().filter_map(|n| named(n)).collect();
    refs.extend(recipe.build_deps.iter().map(dynamic));
    for link in &recipe.link_deps {
        refs.push(link.clone());
        if recipe.variant == Variant::Dynamic
            && let Ok(dev) = format!("{}-dev", link.name()).parse::<Name>()
            && available.contains(&dev)
        {
            refs.push(PkgRef::new_with_options(
                dev,
                link.prefix().cloned(),
                Variant::Dynamic,
                link.options().clone(),
            ));
        }
    }
    if recipe.variant == Variant::Static
        && let Some(toolchain) = named(STATIC_TOOLCHAIN)
        && available.contains(toolchain.name())
    {
        refs.push(toolchain);
    }
    if check {
        refs.extend(recipe.check_deps.iter().map(dynamic));
    }
    let mut seen = BTreeSet::new();
    refs.retain(|r| seen.insert(r.to_string()));
    refs
}

/// The fixed and preferred option values a build view resolves with,
/// by package name. They come from the option context of the view the
/// build is for (`dep_options = context`), so the build sees the same
/// features the running system has.
pub type OptionContext = BTreeMap<Name, OptionRequest>;

/// The option knowledge a build view resolves with: the fixed and
/// preferred values of the option context of the view the build is for,
/// and the option declarations of the recipe repository, which rank the
/// candidates the values leave free, as `dep_options = defaults` asks
/// for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewOptions {
    /// The fixed and preferred values, by package name.
    pub values: OptionContext,
    /// The option declarations of the recipe repository, by package name.
    pub declarations: BTreeMap<Name, Vec<OptionDecl>>,
}

impl ViewOptions {
    /// Whether a packaged candidate meets a direct build view request.
    pub fn matches(&self, reference: &PkgRef, meta: &Meta) -> bool {
        meta.name == *reference.name()
            && meta.variant == reference.variant()
            && reference.prefix().is_none_or(|p| p.matches(&meta.version))
            && reference
                .options()
                .as_slice()
                .iter()
                .all(|c| meta.options.get(c.name()).is_some_and(|v| c.matches(v)))
            && self.accepts_output(&meta.origin, &meta.name, &meta.options)
    }

    /// Whether the recorded values meet the fixes for both the recipe origin
    /// and the output name. Conflicting fixes cannot both match.
    pub fn accepts_output(
        &self,
        origin: &Name,
        output: &Name,
        options: &BTreeMap<String, OptionValue>,
    ) -> bool {
        self.accepts(output, options) && (origin == output || self.accepts(origin, options))
    }

    /// Whether the package records each option value fixed for its name.
    pub fn accepts(&self, name: &Name, options: &BTreeMap<String, OptionValue>) -> bool {
        self.values.get(name).is_none_or(|request| {
            request
                .fixed
                .iter()
                .all(|(option, fixed)| options.get(option) == Some(&fixed.value))
        })
    }
}

/// The caller's eligibility rules for packages in the build-side store.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StoreAdmission {
    /// Owned output names, whose entries must be explicitly allowed.
    pub owned: BTreeSet<Name>,
    /// Eligible store ids of owned outputs.
    pub allowed: BTreeSet<StoreId>,
    /// Ineligible store ids of unowned outputs.
    pub hidden: BTreeSet<StoreId>,
    /// Authorized producer origin by owned output name and variant.
    pub producers: BTreeMap<Name, BTreeMap<Variant, Name>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AdmissionRecord<A> {
    format: u32,
    admission: A,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdmissionV1 {
    owned: BTreeSet<Name>,
    allowed: BTreeSet<StoreId>,
    hidden: BTreeSet<StoreId>,
}

impl StoreAdmission {
    /// The JSON record for passing a policy to a builder process.
    ///
    /// # Errors
    ///
    /// Fails if the record cannot be serialized.
    pub fn to_json(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(&AdmissionRecord {
            format: 2,
            admission: self,
        })
    }

    /// Reads a versioned JSON record from bounded input supplied by the caller.
    ///
    /// # Errors
    ///
    /// Fails for a malformed record or an unsupported version.
    pub fn from_json(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        #[derive(Deserialize)]
        struct Header {
            format: u32,
        }

        match serde_json::from_slice::<Header>(bytes)?.format {
            1 => {
                let AdmissionRecord { admission, .. } =
                    serde_json::from_slice::<AdmissionRecord<AdmissionV1>>(bytes)?;
                Ok(Self {
                    owned: admission.owned,
                    allowed: admission.allowed,
                    hidden: admission.hidden,
                    producers: BTreeMap::new(),
                })
            }
            2 => Ok(serde_json::from_slice::<AdmissionRecord<Self>>(bytes)?.admission),
            format => Err(serde::de::Error::custom(format!(
                "unsupported store admission format {format}"
            ))),
        }
    }

    /// Whether an owned output may be admitted from this producer in the run.
    pub fn authorizes(&self, output: &Name, producer: &Item) -> bool {
        self.owned.contains(output)
            && self
                .producers
                .get(output)
                .and_then(|variants| variants.get(&producer.variant))
                == Some(&producer.name)
    }

    /// Whether the recipe is authorized and can produce the referenced output.
    /// A declared split can still be absent if its payload is empty.
    pub fn supplies(&self, reference: &PkgRef, recipe: &Recipe) -> bool {
        reference.variant() == recipe.variant
            && self.authorizes(reference.name(), &Item::of(recipe))
            && reference
                .prefix()
                .is_none_or(|p| p.matches(&recipe.version))
            && reference.options().as_slice().iter().all(|c| {
                recipe
                    .option_values
                    .get(c.name())
                    .is_some_and(|v| c.matches(v))
            })
            && (*reference.name() == recipe.name
                || reference
                    .name()
                    .as_str()
                    .strip_prefix(recipe.name.as_str())
                    .and_then(|suffix| suffix.strip_prefix('-'))
                    .is_some_and(|suffix| {
                        recipe.outputs.subpackages.contains_key(suffix)
                            || recipe.outputs.split.iter().any(|s| s.as_str() == suffix)
                    }))
    }

    /// Whether this package name and store id may satisfy a dependency.
    pub fn admits(&self, name: &Name, id: StoreId) -> bool {
        if self.owned.contains(name) {
            self.allowed.contains(&id)
        } else {
            !self.hidden.contains(&id)
        }
    }
}

/// A package of the build-side store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreEntry {
    /// The entry's directory name.
    pub dir: String,
    /// The store id.
    pub id: StoreId,
    /// The metadata.
    pub meta: Meta,
}

/// Every package of `store`.
///
/// # Errors
///
/// Fails when the store or an entry cannot be read.
pub fn store_entries(store: &Store) -> Result<Vec<StoreEntry>, BuildError> {
    let mut entries = Vec::new();
    for dir in store.list()? {
        let manifest = store.manifest(&dir)?;
        let meta = store.meta(&dir)?;
        entries.push(StoreEntry {
            dir,
            id: manifest.store_id(),
            meta,
        });
    }
    Ok(entries)
}

/// The packages of `entries`, which [`store_entries`] read, that builds
/// may use: every package that a build made, and every seed, a package
/// whose store id `seeds` holds, whose origin, variant and option values
/// no such package has. A seed stands in for the packages of its origin
/// only until a build made some of the same option set.
pub fn usable(mut entries: Vec<StoreEntry>, seeds: &BTreeSet<StoreId>) -> Vec<StoreEntry> {
    let built: BTreeSet<(Name, Variant, BTreeMap<String, OptionValue>)> = entries
        .iter()
        .filter(|e| !seeds.contains(&e.id))
        .map(|e| {
            (
                e.meta.origin.clone(),
                e.meta.variant,
                e.meta.options.clone(),
            )
        })
        .collect();
    entries.retain(|e| {
        !seeds.contains(&e.id)
            || !built.contains(&(
                e.meta.origin.clone(),
                e.meta.variant,
                e.meta.options.clone(),
            ))
    });
    entries
}

/// A build view, assembled by [`assemble`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildView {
    /// The `usr` tree.
    pub usr: PathBuf,
    /// Every package of the view, sorted by name.
    pub packages: Vec<ViewPackage>,
    /// Every soname the packages provide.
    pub sonames: BTreeSet<Soname>,
    /// The `static` packages that came in through the link dependencies of
    /// a `static` build, directly or as their dependencies.
    pub statics: Vec<StaticDep>,
}

/// Assembles the build view of `recipe` as `tree/usr` from the [`usable`]
/// packages of `store` with the seeds `seeds`: [`requests`] and their
/// runtime dependency closure, resolved like any view, with the
/// alternatives the resolution chooses. With `pinned`, the view holds
/// exactly the packages with those store ids, seeds or not, so that a
/// rebuild sees the view of an earlier build even after the store gained
/// newer packages, and whether or not it runs the check phase.
///
/// # Errors
///
/// Fails with `B050` when the requests cannot be resolved against the
/// store or a pinned package is no longer in it, and when the tree cannot
/// be assembled.
pub fn assemble(
    store: &Store,
    seeds: &BTreeSet<StoreId>,
    recipe: &Recipe,
    check: bool,
    tree: &Path,
    pinned: Option<&BTreeSet<StoreId>>,
    options: &ViewOptions,
) -> Result<BuildView, BuildError> {
    assemble_from(
        &store_entries(store)?,
        store,
        seeds,
        recipe,
        check,
        tree,
        pinned,
        options,
    )
}

/// [`assemble`] against `entries` as the pool the view is resolved from,
/// instead of the store, so that a build sees the entries its build key
/// was computed from and not the packages later builds have added since.
///
/// # Errors
///
/// Fails like [`assemble`].
#[allow(clippy::too_many_arguments)]
pub fn assemble_from(
    entries: &[StoreEntry],
    store: &Store,
    seeds: &BTreeSet<StoreId>,
    recipe: &Recipe,
    check: bool,
    tree: &Path,
    pinned: Option<&BTreeSet<StoreId>>,
    options: &ViewOptions,
) -> Result<BuildView, BuildError> {
    let entries = assembly_candidates(entries.to_vec(), seeds, pinned)?;
    assemble_candidates(
        &entries,
        store,
        recipe,
        check,
        tree,
        pinned.is_some(),
        options,
    )
}

/// Selects exact replay entries or applies seed replacement to the admitted pool.
pub(crate) fn assembly_candidates(
    mut entries: Vec<StoreEntry>,
    seeds: &BTreeSet<StoreId>,
    pinned: Option<&BTreeSet<StoreId>>,
) -> Result<Vec<StoreEntry>, BuildError> {
    if let Some(pinned) = pinned {
        entries.retain(|e| pinned.contains(&e.id));
        if let Some(gone) = pinned
            .iter()
            .find(|id| !entries.iter().any(|e| e.id == **id))
        {
            return Err(BuildError::problem(
                "B050",
                format!("package {gone} of the earlier build view is not available to this build"),
            ));
        }
    } else {
        entries = usable(entries, seeds);
    }
    Ok(entries)
}

/// Assembles from the same selected entries used to compute a build key.
pub(crate) fn assemble_candidates(
    entries: &[StoreEntry],
    store: &Store,
    recipe: &Recipe,
    check: bool,
    tree: &Path,
    pinned: bool,
    options: &ViewOptions,
) -> Result<BuildView, BuildError> {
    let refs = if pinned {
        entries
            .iter()
            .map(|e| PkgRef::new(e.meta.name.clone(), None, e.meta.variant))
            .collect()
    } else {
        let names = entries.iter().map(|e| e.meta.name.clone()).collect();
        requests(recipe, check, &names)
    };
    let origin = format!("build view of {}", Item::of(recipe));
    let chosen = resolve(entries, &refs, &origin, None, store, Some(tree), options)?;
    let mut statics = Vec::new();
    if recipe.variant == Variant::Static {
        let by_name: BTreeMap<&Name, &StoreEntry> = chosen
            .iter()
            .filter(|e| e.meta.variant == Variant::Static)
            .map(|e| (&e.meta.name, *e))
            .collect();
        let mut todo: Vec<&Name> = recipe.link_deps.iter().map(PkgRef::name).collect();
        let mut seen = BTreeSet::new();
        while let Some(name) = todo.pop() {
            let Some(entry) = by_name.get(name) else {
                continue;
            };
            if !seen.insert(name) {
                continue;
            }
            statics.push(StaticDep {
                name: name.clone(),
                version: entry.meta.version.clone(),
                rev: entry.meta.rev,
                id: entry.id,
            });
            todo.extend(entry.meta.depends.iter().filter_map(|d| match d {
                Dep::Pkg(name, _, _) => Some(name),
                _ => None,
            }));
        }
        statics.sort_by(|a, b| a.name.cmp(&b.name));
    }
    Ok(BuildView {
        usr: tree.join("usr"),
        packages: chosen.iter().map(|e| view_package(e)).collect(),
        sonames: chosen
            .iter()
            .flat_map(|e| &e.meta.provides)
            .filter_map(|p| match p {
                Provide::So(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        statics,
    })
}

/// Assembles the view of a smoke test as `tree/usr` from the [`usable`]
/// packages of `store` with the seeds `seeds`: the package `main`, which
/// must be in `store`, its runtime dependency closure and [`SMOKE_BASE`].
/// Returns the `usr` tree.
///
/// # Errors
///
/// Fails with `B050` when the closure cannot be resolved, and when the tree
/// cannot be assembled.
pub fn assemble_smoke(
    store: &Store,
    seeds: &BTreeSet<StoreId>,
    main: &StoreEntry,
    tree: &Path,
    options: &ViewOptions,
) -> Result<PathBuf, BuildError> {
    let entries = usable(store_entries(store)?, seeds);
    assemble_smoke_from(&entries, store, main, tree, options)
}

/// Assembles a smoke view from the admitted pool and the fresh outputs.
pub(crate) fn assemble_smoke_from(
    entries: &[StoreEntry],
    store: &Store,
    main: &StoreEntry,
    tree: &Path,
    options: &ViewOptions,
) -> Result<PathBuf, BuildError> {
    let mut refs = vec![PkgRef::new(main.meta.name.clone(), None, main.meta.variant)];
    refs.extend(
        SMOKE_BASE
            .iter()
            .filter_map(|n| n.parse().ok())
            .map(|n| PkgRef::new(n, None, Variant::Dynamic)),
    );
    let origin = format!("smoke test of {}", main.meta.name);
    resolve(
        entries,
        &refs,
        &origin,
        Some(main),
        store,
        Some(tree),
        options,
    )?;
    Ok(tree.join("usr"))
}

/// Assembles a view of `refs` and their runtime dependency closure as
/// `tree/usr` from the [`usable`] packages of `store` with the seeds
/// `seeds`, such as the view a checkpoint of a stage runs in, and returns
/// its packages, sorted by name. `origin` names the view in errors.
///
/// # Errors
///
/// Fails with `B050` when the store cannot satisfy `refs`, and when the
/// tree cannot be assembled.
pub fn assemble_view(
    store: &Store,
    seeds: &BTreeSet<StoreId>,
    refs: &[PkgRef],
    origin: &str,
    tree: &Path,
    options: &ViewOptions,
) -> Result<Vec<ViewPackage>, BuildError> {
    let entries = usable(store_entries(store)?, seeds);
    let chosen = resolve(&entries, refs, origin, None, store, Some(tree), options)?;
    Ok(chosen.iter().map(|e| view_package(e)).collect())
}

/// The packages that [`assemble_view`] would assemble for `refs`, sorted
/// by name, without assembling them.
///
/// # Errors
///
/// Fails with `B050` when the store cannot satisfy `refs`, and when the
/// store cannot be read.
pub fn view_packages(
    store: &Store,
    seeds: &BTreeSet<StoreId>,
    refs: &[PkgRef],
    origin: &str,
    options: &ViewOptions,
) -> Result<Vec<ViewPackage>, BuildError> {
    let entries = usable(store_entries(store)?, seeds);
    let chosen = resolve(&entries, refs, origin, None, store, None, options)?;
    Ok(chosen.iter().map(|e| view_package(e)).collect())
}

/// The [`ViewPackage`] that `entry` is in a view.
fn view_package(entry: &StoreEntry) -> ViewPackage {
    ViewPackage {
        name: entry.meta.name.clone(),
        version: entry.meta.version.clone(),
        rev: entry.meta.rev,
        variant: entry.meta.variant,
        id: entry.id,
    }
}

/// The metadata-only result of selecting packages for a build view.
pub struct Selection {
    /// The selected store IDs. Outputs that still need a build have no ID here.
    pub packages: BTreeSet<StoreId>,
    /// The selected member of each alternatives group in the view.
    pub alternatives: BTreeMap<Name, Name>,
    /// The selected build requests. Resolve again after publishing their outputs
    /// to include dependencies that are not yet known.
    pub builds: Vec<laft_resolve::BuildRequest>,
}

/// Selects a build view from a supplied package pool without accessing the store
/// or assembling files. Prefers the installed `pinned` entry when it satisfies
/// the requests, and considers build offers as a fallback to packaged candidates.
/// `origin` identifies the requests in resolver messages.
///
/// # Errors
///
/// Fails when the resolver cannot select a compatible set from the pool and build offers.
///
/// # Examples
///
/// ```
/// use laft_build::view::{Selection, StoreEntry, ViewOptions, select};
///
/// fn compiler_view(entries: &[StoreEntry]) -> Result<Selection, Box<dyn std::error::Error>> {
///     let gcc = "gcc".parse()?;
///     Ok(select(entries, &[gcc], "compiler view", None, &ViewOptions::default(), Vec::new())?)
/// }
/// ```
pub fn select(
    entries: &[StoreEntry],
    refs: &[PkgRef],
    origin: &str,
    pinned: Option<&StoreEntry>,
    options: &ViewOptions,
    buildable: Vec<laft_resolve::Buildable>,
) -> Result<Selection, laft_resolve::Error> {
    // Keep output-name fixes in the resolver so it can diagnose their conflicts.
    let origin_matches = |entry: &StoreEntry| {
        let meta = &entry.meta;
        meta.origin == meta.name || options.accepts(&meta.origin, &meta.options)
    };
    let mut declarations = BTreeMap::new();
    let mut packages: Vec<IndexEntry> = entries
        .iter()
        .filter(|entry| origin_matches(entry))
        .map(|e| {
            if let Some(decls) = options.declarations.get(&e.meta.name)
                && !declarations.contains_key(&e.meta.name)
            {
                declarations.insert(e.meta.name.clone(), decls.clone());
            }
            IndexEntry {
                meta: e.meta.clone(),
                id: e.id,
                file: format!("pool/{}.lpkg", e.id),
                size: 0,
                blake3: laft_core::Blake3Hash::of(b""),
            }
        })
        .collect();
    packages.sort_by(|a, b| {
        (&a.meta.name, &b.meta.version, b.meta.rev, a.meta.variant).cmp(&(
            &b.meta.name,
            &a.meta.version,
            a.meta.rev,
            b.meta.variant,
        ))
    });
    let index = Index {
        format: Index::FORMAT,
        repo: name("build"),
        channel: name("local"),
        arch: Arch::X86_64V3,
        generation: 1,
        timestamp: Timestamp::from_secs(0),
        expires: Timestamp::from_secs(1),
        defaults: Defaults::default(),
        packages,
        yanked: Vec::new(),
        options: declarations,
        recipes: None,
        profile: None,
    };
    let universe = Universe::new(&[Repository {
        index: &index,
        priority: 0,
        local: false,
    }]);
    let mut input = ResolveInput::new("build");
    input.options = options.values.clone();
    input.requests = refs
        .iter()
        .map(|r| Request {
            pkg: r.clone(),
            origin: origin.to_owned(),
        })
        .collect();
    if let Some(pinned) = pinned.filter(|entry| origin_matches(entry)) {
        input.installed.insert(
            pinned.meta.name.clone(),
            Installed {
                id: pinned.id,
                meta: &pinned.meta,
            },
        );
    }
    input.allow_builds = !buildable.is_empty();
    input.buildable = buildable;
    input.build_fallback = true;
    let resolution = universe.resolve(&input)?;
    Ok(Selection {
        packages: resolution
            .packages
            .values()
            .map(|s| s.candidate.id)
            .collect(),
        alternatives: resolution.alternatives,
        builds: resolution.builds,
    })
}

/// Resolves `refs` against `entries`, preferring the installed `pinned`
/// package, assembles the result into `tree` when one is given and returns
/// the chosen entries, sorted by name.
fn resolve<'e>(
    entries: &'e [StoreEntry],
    refs: &[PkgRef],
    origin: &str,
    pinned: Option<&StoreEntry>,
    store: &Store,
    tree: Option<&Path>,
    options: &ViewOptions,
) -> Result<Vec<&'e StoreEntry>, BuildError> {
    let selection = select(entries, refs, origin, pinned, options, Vec::new())
        .map_err(|e| BuildError::problem("B050", format!("{origin} cannot be resolved: {e}")))?;
    let mut chosen: Vec<&StoreEntry> = entries
        .iter()
        .filter(|e| selection.packages.contains(&e.id))
        .collect();
    if let Some(tree) = tree {
        let inputs: Vec<PackageInput> = chosen
            .iter()
            .map(|e| PackageInput {
                dir: e.dir.clone(),
                reasons: Vec::new(),
            })
            .collect();
        std::fs::create_dir_all(tree).map_err(crate::error::io(tree))?;
        store.assemble(&inputs, &selection.alternatives, tree)?;
    }
    chosen.sort_by(|a, b| a.meta.name.cmp(&b.meta.name));
    Ok(chosen)
}

fn name(text: &str) -> Name {
    text.parse().expect("the literal is a valid name")
}

/// The build key inputs of `recipe` against the [`usable`] packages of
/// `store` with the seeds `seeds` and the option knowledge `options`:
/// each link dependency's package of the right variant that the same rule
/// as the view resolution picks gives its `abi_epoch` and sonames, and in
/// a `static` build its store id. A link dependency the store does not
/// have yet contributes nothing, so its first build changes the key of its
/// dependents.
///
/// # Errors
///
/// Fails when the store cannot be read.
pub fn key_inputs(
    recipe: &Recipe,
    store: &Store,
    seeds: &BTreeSet<StoreId>,
    options: &ViewOptions,
) -> Result<KeyInputs, BuildError> {
    Ok(key_inputs_from(
        recipe,
        &usable(store_entries(store)?, seeds),
        options,
    ))
}

/// [`key_inputs`] against `entries`, the [`usable`] packages of the store,
/// so that planning many recipes reads the store once.
pub fn key_inputs_from(
    recipe: &Recipe,
    entries: &[StoreEntry],
    options: &ViewOptions,
) -> KeyInputs {
    let mut links = Vec::new();
    let mut statics = Vec::new();
    for link in &recipe.link_deps {
        let request = options.values.get(link.name());
        let decls = options
            .declarations
            .get(link.name())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let newest = entries
            .iter()
            .filter(|entry| options.matches(link, &entry.meta))
            .min_by(|a, b| {
                (&b.meta.version, b.meta.rev)
                    .cmp(&(&a.meta.version, a.meta.rev))
                    .then_with(|| compare_options(&a.meta.options, &b.meta.options, decls, request))
                    .then_with(|| a.id.cmp(&b.id))
            });
        let Some(entry) = newest else {
            continue;
        };
        links.push(LinkInput {
            name: entry.meta.name.clone(),
            abi_epoch: entry.meta.abi_epoch,
            sonames: entry
                .meta
                .provides
                .iter()
                .filter_map(|p| match p {
                    Provide::So(s) => Some(s.to_string()),
                    _ => None,
                })
                .collect(),
            options: entry.meta.options.clone(),
        });
        if entry.meta.variant == Variant::Static {
            statics.push(StaticInput {
                name: entry.meta.name.clone(),
                id: entry.id,
            });
        }
    }
    KeyInputs::new(recipe, links, statics)
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
