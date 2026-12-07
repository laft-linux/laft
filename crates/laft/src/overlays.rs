//! System overlays: the recipes of the enabled overlays, merged into the
//! recipe snapshots of the repositories that own their names.
//!
//! A path overlay is a recipe repository in the configuration directory.
//! A URL overlay is a repository that is synced and verified like a
//! `repo` block, whose recipe snapshot is used and whose packages never
//! reach the resolver.
//!
//! For every name an overlay has a recipe for, the base recipe comes from
//! the repository that owns the name in resolution, opened under the name
//! of its `repo` block. An overlay contributes to the name only when it
//! extends that owner. A name that no repository lists is added by every
//! overlay that has a recipe for it.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use laft_build::{Evaluation, Recipe, Report, Repos};
use laft_config::{OptionValues, OverlaySource};
use laft_core::{Blake3Hash, Name, OptionValue, OverlayIdentity, StoreId, Variant};
use laft_index::{OptionDecl, OptionType};
use laft_pkg::Meta;

use laft_store::Lock;

use crate::builds;
use crate::env::{Env, RepoIndex, SyncMode};
use crate::failure::{Failure, exit};
use crate::local::{Local, overlay_names};

/// Cached overlay inspection commands.
#[path = "overlay_commands.rs"]
pub(crate) mod overlay_commands;

/// An overlaid name: who contributes to its recipe, and what merging
/// gave.
#[derive(Debug, Clone)]
pub(crate) struct Overlaid {
    /// Who contributes to the recipe.
    pub(crate) contributors: Contributors,
    /// The exact named roots used to evaluate this origin, lowest priority first.
    pub(crate) roots: Vec<(Name, PathBuf)>,
    /// The declared option defaults, independent of the values used to evaluate it.
    pub(crate) defaults: BTreeMap<String, OptionValue>,
    /// The merged recipe of every variant the name builds.
    pub(crate) recipes: Vec<Recipe>,
    /// The warnings of the language about the merged recipe.
    pub(crate) warnings: Report,
    dependency_options: DependencyOptions,
}

impl Overlaid {
    /// Reevaluates the origin with the same route and dependency declarations.
    ///
    /// # Errors
    ///
    /// Fails if the recorded recipe roots cannot be opened or evaluated.
    pub(crate) fn evaluate(
        &self,
        name: &Name,
        values: &BTreeMap<String, OptionValue>,
    ) -> Result<Evaluation, Failure> {
        Repos::open_as(&self.roots)
            .and_then(|repos| {
                repos
                    .with_dependency_options(Arc::clone(&self.dependency_options))
                    .evaluate_with(name, values)
            })
            .map_err(recipe_failure)
    }
}

/// The winning option declarations of replaced dependency origins.
pub(crate) type DependencyOptions = Arc<BTreeMap<Name, Vec<OptionDecl>>>;

/// Evaluated merged recipes, by their origin package name.
pub(crate) type Merged = BTreeMap<Name, Overlaid>;

/// The retained recipe evaluations for the system and its named views.
#[derive(Debug, Default)]
pub(crate) struct ViewMerges {
    /// The system evaluation, also used by the initrd.
    pub(crate) system: Merged,
    named: BTreeMap<Name, Merged>,
}

/// The merged recipe and source stack for one output and variant.
#[derive(Clone, Copy)]
pub(crate) struct Route<'a> {
    /// The merged origin and its named roots.
    pub(crate) source: &'a Overlaid,
    /// The recipe of the output's variant.
    pub(crate) recipe: &'a Recipe,
}

/// Whether the published buildinfo still matches the merged recipe under
/// the artifact's own options. Its output ID and provenance must have
/// been checked against the local sidecar before this comparison.
pub(crate) fn matches_artifact(
    source: &Overlaid,
    meta: &laft_pkg::Meta,
    info: &laft_build::Buildinfo,
) -> bool {
    let Some(inputs) = info.recipe_inputs else {
        return false;
    };
    let Ok(evaluation) = source.evaluate(&meta.origin, &meta.options) else {
        return false;
    };
    evaluation.recipes.iter().any(|recipe| {
        recipe.variant == meta.variant
            && recipe.version == meta.version
            && recipe.rev == meta.rev
            && recipe.option_values == meta.options
            && recipe.recipe_inputs == Some(inputs)
            && output_names(recipe).is_ok_and(|names| names.contains(&meta.name))
    })
}

/// Exact reusable IDs by output in one consuming route context.
pub(crate) type ReusableArtifacts = BTreeMap<Name, BTreeSet<StoreId>>;

/// Label evidence for the metadata verified against each published sidecar.
pub(crate) type ArtifactLabels<'a> = BTreeMap<StoreId, (&'a Meta, Vec<Name>)>;

/// Published provenance and the exact outputs each consuming context can reuse.
#[derive(Default)]
pub(crate) struct ArtifactEvidence<'a> {
    /// All IDs with verified overlay provenance, even without a current route.
    pub(crate) classified: BTreeSet<StoreId>,
    /// Contributors from verified sidecars, independent of current routes.
    pub(crate) labels: ArtifactLabels<'a>,
    /// Reusable IDs per output, keyed by consuming context (None for system).
    pub(crate) reusable: BTreeMap<Option<Name>, ReusableArtifacts>,
}

impl<'a> ArtifactEvidence<'a> {
    /// Reads only published sidecars for accepted implicit-local entries and
    /// additional candidates whose metadata the caller verified for their IDs.
    /// `repo_names` includes disabled repositories, not just accepted indexes.
    pub(crate) fn collect(
        routes: &ViewRoutes<'_>,
        local: &Local,
        repo_names: &BTreeSet<Name>,
        indexes: &'a [RepoIndex],
        candidates: impl IntoIterator<Item = (StoreId, &'a Meta)>,
    ) -> Self {
        let indexed = indexes
            .iter()
            .filter(|index| index.implicit_local)
            .flat_map(|index| &index.accepted.index.packages)
            .map(|entry| (entry.id, &entry.meta));
        let contexts = std::iter::once((None, routes.system())).chain(
            routes
                .named()
                .iter()
                .map(|(view, routes)| (Some(view), routes)),
        );
        let mut checked = BTreeSet::new();
        let mut evidence = Self::default();
        for (id, meta) in candidates.into_iter().chain(indexed) {
            if !checked.insert(id) {
                continue;
            }
            let Some(info) = local.overlay_buildinfo(meta, id, repo_names) else {
                continue;
            };
            evidence.classified.insert(id);
            evidence.labels.insert(
                id,
                (meta, overlay_names(&info, repo_names).cloned().collect()),
            );
            for (scope, routes) in contexts.clone() {
                if routes.matches_artifact(meta, &info) {
                    evidence
                        .reusable
                        .entry(scope.cloned())
                        .or_default()
                        .entry(meta.name.clone())
                        .or_default()
                        .insert(id);
                }
            }
        }
        evidence
    }
}

/// The optional text suffix for an overlay label.
pub(crate) fn label(names: &[Name]) -> String {
    recipe_label(None, names)
}

/// Describes the kind and verified contributors of an overlay recipe.
pub(crate) fn recipe_label(kind: Option<OverlayKind>, names: &[Name]) -> String {
    if names.is_empty() {
        String::new()
    } else {
        let names = names
            .iter()
            .map(Name::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let prefix = match kind {
            None => "overlay",
            Some(OverlayKind::Added) => "added by",
            Some(OverlayKind::Replaced) => "replaced by",
        };
        format!(" ({prefix} {names})")
    }
}

/// Executable routes by view, with a single checked owner for each output.
#[derive(Default)]
pub(crate) struct ViewRoutes<'a> {
    origins: BTreeMap<Name, &'a Name>,
    system: Routes<'a>,
    named: BTreeMap<Name, Routes<'a>>,
    dependency_options: DependencyOptions,
}

impl<'a> ViewRoutes<'a> {
    /// Indexes retained evaluations, including owner-indexed removed outputs.
    ///
    /// # Errors
    ///
    /// Fails on invalid output names or conflicting owners across views.
    pub(crate) fn of(merges: &'a ViewMerges, indexes: &[RepoIndex]) -> Result<Self, Failure> {
        Self::from_views(&merges.system, merges.named(), indexes)
    }

    /// Indexes just the system evaluation for a single-context fixture.
    #[cfg(test)]
    pub(crate) fn system_only(system: &'a Merged, indexes: &[RepoIndex]) -> Result<Self, Failure> {
        Self::from_views(system, std::iter::empty(), indexes)
    }

    fn from_views(
        system: &'a Merged,
        views: impl IntoIterator<Item = (&'a Name, &'a Merged)>,
        indexes: &[RepoIndex],
    ) -> Result<Self, Failure> {
        let system_routes = Routes::of(system, indexes)?;
        let mut origins = system_routes.origins().clone();
        let mut named = BTreeMap::new();
        for (view, overrides) in views {
            let routes = Routes::for_view(system, overrides)?;
            for (name, &origin) in routes.origins() {
                claim(&mut origins, name.clone(), origin)?;
            }
            named.insert(view.clone(), routes);
        }
        Ok(Self {
            origins,
            system: system_routes,
            named,
            dependency_options: system
                .values()
                .next()
                .map(|source| Arc::clone(&source.dependency_options))
                .unwrap_or_default(),
        })
    }

    /// The declarations shared by all route contexts for replaced dependencies.
    pub(crate) fn dependency_options(&self) -> &DependencyOptions {
        &self.dependency_options
    }

    /// The globally reserved outputs and their exact owning origins.
    pub(crate) fn origins(&self) -> &BTreeMap<Name, &'a Name> {
        &self.origins
    }

    /// The table used by system, initrd and views without overrides.
    pub(crate) fn system(&self) -> &Routes<'a> {
        &self.system
    }

    /// Tables with retained view-specific overrides.
    pub(crate) fn named(&self) -> &BTreeMap<Name, Routes<'a>> {
        &self.named
    }

    /// Selects a named route context, or the shared system context.
    pub(crate) fn scope(&self, view: &str) -> Option<Name> {
        if view == crate::resolve::INITRD {
            return None;
        }
        view.parse::<Name>()
            .ok()
            .filter(|name| self.named.contains_key(name))
    }

    /// Selects one table without filling missing routes from other views.
    pub(crate) fn routes(&self, scope: Option<&Name>) -> &Routes<'a> {
        scope
            .and_then(|view| self.named.get(view))
            .unwrap_or(&self.system)
    }
}

/// Ownership by output name and executable routes by output and variant.
#[derive(Default)]
pub(crate) struct Routes<'a> {
    origins: BTreeMap<Name, &'a Name>,
    outputs: BTreeMap<(Name, Variant), Route<'a>>,
}

impl<'a> Routes<'a> {
    /// Indexes merged origins and their explicit and automatic split outputs.
    /// An indexed base split remains owned when no merged variant emits it.
    ///
    /// # Errors
    ///
    /// Fails when a split has an invalid name or two merged origins own a name.
    pub(crate) fn of(
        merged: &'a BTreeMap<Name, Overlaid>,
        indexes: &[RepoIndex],
    ) -> Result<Self, Failure> {
        let mut routes = Self::from_sources(merged.iter())?;
        if merged.is_empty() {
            return Ok(routes);
        }
        for index in indexes.iter().filter(|index| !index.implicit_local) {
            for package in &index.accepted.index.packages {
                let meta = &package.meta;
                if let Some((origin, source)) = merged.get_key_value(&meta.origin)
                    && source.contributors.owner.as_ref() == Some(&index.name)
                {
                    claim(&mut routes.origins, meta.name.clone(), origin)?;
                }
            }
        }
        Ok(routes)
    }

    /// Indexes the executable outputs of a named view from its overrides
    /// and the unchanged system origins. Indexed ownership is added once
    /// from the system merge, not from each view's evaluations.
    ///
    /// # Errors
    ///
    /// Fails when a split has an invalid name or two origins claim an output.
    pub(crate) fn for_view(system: &'a Merged, overrides: &'a Merged) -> Result<Self, Failure> {
        Self::from_sources(
            system
                .iter()
                .map(|(origin, source)| (origin, overrides.get(origin).unwrap_or(source))),
        )
    }

    fn from_sources(
        sources: impl IntoIterator<Item = (&'a Name, &'a Overlaid)>,
    ) -> Result<Self, Failure> {
        let mut routes = Self::default();
        for (origin, source) in sources {
            claim(&mut routes.origins, origin.clone(), origin)?;
            for recipe in &source.recipes {
                for name in output_names(recipe)? {
                    claim(&mut routes.origins, name.clone(), origin)?;
                    routes
                        .outputs
                        .insert((name, recipe.variant), Route { source, recipe });
                }
            }
        }
        Ok(routes)
    }

    /// The executable routes, keyed by output name and variant.
    pub(crate) fn outputs(&self) -> &BTreeMap<(Name, Variant), Route<'a>> {
        &self.outputs
    }

    /// The merged origin of every owned output, even without a buildable variant.
    pub(crate) fn origins(&self) -> &BTreeMap<Name, &'a Name> {
        &self.origins
    }

    /// Whether a name is owned even if no route builds the requested variant.
    #[cfg(test)]
    pub(crate) fn owns(&self, name: &Name) -> bool {
        self.origins.contains_key(name)
    }

    /// Tests reuse in this table after the exact published sidecar is verified.
    fn matches_artifact(&self, meta: &Meta, info: &laft_build::Buildinfo) -> bool {
        self.get(&meta.name, meta.variant).is_some_and(|route| {
            route.recipe.name == meta.origin && matches_artifact(route.source, meta, info)
        })
    }

    /// The merged origin route for the requested output and variant.
    pub(crate) fn get(&self, name: &Name, variant: Variant) -> Option<Route<'a>> {
        self.outputs.get(&(name.clone(), variant)).copied()
    }
}

/// Reserves an overlay output, rejecting a different origin even when
/// its claim comes from another view or an index rather than a route.
///
/// # Errors
///
/// Fails if a different origin already owns `name`.
pub(crate) fn claim<'a>(
    origins: &mut BTreeMap<Name, &'a Name>,
    name: Name,
    origin: &'a Name,
) -> Result<(), Failure> {
    if let Some(previous) = origins.insert(name.clone(), origin)
        && previous != origin
    {
        return Err(Failure::general(format!(
            "the overlaid recipes {previous} and {origin} both own {name}"
        )));
    }
    Ok(())
}

/// The package names a recipe can emit. Empty splits may not be emitted.
pub(crate) fn output_names(recipe: &Recipe) -> Result<BTreeSet<Name>, Failure> {
    let origin = &recipe.name;
    let mut names = BTreeSet::from([origin.clone()]);
    for suffix in recipe
        .outputs
        .subpackages
        .keys()
        .map(String::as_str)
        .chain(recipe.outputs.split.iter().map(|split| split.as_str()))
    {
        let name = format!("{origin}-{suffix}");
        names.insert(
            name.parse()
                .map_err(|error| Failure::general(format!("{error}")))?,
        );
    }
    Ok(names)
}

/// One enabled overlay, as its descriptor and its recipes describe it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Overlay {
    /// The overlay name, the label of its `overlay` block.
    pub(crate) name: Name,
    /// The recipe repository: the directory of a path overlay, or the
    /// unpacked recipe snapshot of a URL overlay.
    pub(crate) path: PathBuf,
    /// The `repo` blocks it extends.
    pub(crate) extends: Vec<Name>,
    /// The origins it explicitly replaces.
    pub(crate) replace: BTreeSet<Name>,
    /// The names it has a recipe for.
    pub(crate) names: BTreeSet<Name>,
}

/// Who contributes to the recipe of an overlaid name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Contributors {
    /// The repository that owns the name and provides the base recipe, or
    /// `None` when overlays add the name.
    pub(crate) owner: Option<Name>,
    /// The overlays whose recipes merge, in the order they apply.
    pub(crate) overlays: Vec<Name>,
    /// Whether a contributor explicitly replaces this recipe.
    pub(crate) replaced: bool,
}

/// How overlays supply a recipe rather than merging into its base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OverlayKind {
    /// No base repository lists the name.
    Added,
    /// Only the last contributor supplies the recipe.
    Replaced,
}

impl OverlayKind {
    /// The machine-readable category.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Replaced => "replaced",
        }
    }
}

impl Contributors {
    /// The display category and only the repositories that supply the recipe.
    pub(crate) fn display(&self) -> (Option<OverlayKind>, &[Name]) {
        if self.replaced {
            let winner = self.overlays.last().map_or(&[][..], std::slice::from_ref);
            (Some(OverlayKind::Replaced), winner)
        } else {
            (
                self.owner.is_none().then_some(OverlayKind::Added),
                &self.overlays,
            )
        }
    }
}

/// A recipe of an overlay that takes no part, because the overlay does
/// not extend the repository that owns its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ignored {
    /// The overlay.
    pub(crate) overlay: Name,
    /// The name its recipe is for.
    pub(crate) name: Name,
    /// The repository that owns the name.
    pub(crate) owner: Name,
}

/// Captured overlay roots, retained until every apply build and retry finishes.
#[derive(Default)]
pub(crate) struct Stage {
    directory: Option<tempfile::TempDir>,
    identities: BTreeMap<Name, (PathBuf, Option<OverlayIdentity>)>,
}

impl Stage {
    fn directory(&mut self, env: &Env) -> Result<&Path, Failure> {
        if self.directory.is_none() {
            let parent = env.path("/laft");
            let failure = |e| {
                Failure::general(format!(
                    "cannot stage overlay recipes in {}: {e}",
                    parent.display()
                ))
            };
            builds::check_build_staging_parent(&parent).map_err(failure)?;
            let dir = tempfile::Builder::new()
                .prefix(".overlay-recipes-")
                .tempdir_in(&parent)
                .map_err(failure)?;
            builds::expose_overlay_stage(dir.path()).map_err(failure)?;
            self.directory = Some(dir);
        }
        Ok(self
            .directory
            .as_ref()
            .expect("a staging directory was opened")
            .path())
    }

    /// Looks up evidence only by the exact captured tree passed to the builder.
    pub(crate) fn identity(&self, name: &Name, path: &Path) -> Option<&Option<OverlayIdentity>> {
        self.identities
            .get(name)
            .and_then(|(root, identity)| (root == path).then_some(identity))
    }

    fn paths(
        &mut self,
        env: &Env,
        name: &Name,
    ) -> Result<(tempfile::NamedTempFile, PathBuf), Failure> {
        let dir = self.directory(env)?;
        let archive = tempfile::NamedTempFile::new_in(dir).map_err(|e| {
            Failure::general(format!(
                "overlay {name}: cannot stage its recipe archive: {e}"
            ))
        })?;
        Ok((archive, dir.join(name.as_str())))
    }

    fn path(&mut self, env: &Env, name: &Name, path: &Path) -> Result<Overlay, Failure> {
        let (archive, tree) = self.paths(env, name)?;
        let captured = (|| -> Result<_, Failure> {
            let failure = |e| Failure::general(format!("overlay {name}: {e}"));
            laft_build::normalized_tarball(path, archive.path()).map_err(failure)?;
            laft_build::unpack_plain_normalized_tarball(archive.path(), &tree).map_err(failure)?;
            builds::protect_overlay_tree(&tree)?;
            let hash = fs::File::open(archive.path())
                .and_then(Blake3Hash::read)
                .map_err(|e| {
                    Failure::general(format!("overlay {name}: cannot hash its recipe tree: {e}"))
                })?;
            Ok((open(name, &tree)?, OverlayIdentity::Tree { blake3: hash }))
        })();
        match captured {
            Ok((overlay, identity)) => {
                self.identities.insert(name.clone(), (tree, Some(identity)));
                Ok(overlay)
            }
            Err(error) => {
                // A valid local root can use paths that the normalized archive cannot carry.
                let _ = fs::remove_dir_all(&tree);
                let overlay = open(name, path)?;
                env.ui.warn(format!(
                    "using the original recipe tree without captured content identity: {}",
                    error.message
                ));
                self.identities
                    .insert(overlay.name.clone(), (overlay.path.clone(), None));
                Ok(overlay)
            }
        }
    }

    fn snapshot(
        &mut self,
        env: &Env,
        indexes: &[RepoIndex],
        index: &RepoIndex,
    ) -> Result<PathBuf, Failure> {
        let snapshot = recipe_snapshot(index, &format!("overlay {}", index.name))?;
        let (mut archive, tree) = self.paths(env, &index.name)?;
        builds::capture_overlay_snapshot(env, indexes, &index.name, snapshot, &mut archive, &tree)?;
        builds::protect_overlay_tree(&tree)?;
        self.identities.insert(
            index.name.clone(),
            (
                tree.clone(),
                Some(OverlayIdentity::Snapshot {
                    blake3: snapshot.blake3,
                }),
            ),
        );
        Ok(tree)
    }
}

/// Opens all enabled overlays in merge order. URL indexes follow `mode` and
/// their verified snapshots are only fetched or unpacked under `lock`.
pub(crate) fn open_enabled(
    env: &Env,
    discovery: &laft_config::Discovery,
    mode: SyncMode,
    lock: Option<&Lock>,
) -> Result<Vec<Overlay>, Failure> {
    open_enabled_with_stage(env, discovery, mode, lock, None)
}

/// Opens all enabled overlays, capturing the roots first for an apply.
pub(crate) fn open_enabled_with_stage(
    env: &Env,
    discovery: &laft_config::Discovery,
    mode: SyncMode,
    lock: Option<&Lock>,
    stage: Option<&mut Stage>,
) -> Result<Vec<Overlay>, Failure> {
    let configured = discovery.overlays();
    let mut stage = stage;
    let mut opened = Vec::new();
    if let Some(stage) = stage.as_deref_mut() {
        for (name, overlay) in configured {
            if let OverlaySource::Path(path) = &overlay.source
                && overlay.enable
            {
                opened.push((overlay.order, stage.path(env, name, path)?));
            }
        }
    } else {
        opened = path_overlays(configured)?;
    }
    let urls = url_repos(configured);
    let synced = env.overlay_indexes(&urls, mode, lock)?;
    for index in &synced {
        let path = if let Some(stage) = stage.as_deref_mut() {
            stage.snapshot(env, &synced, index)?
        } else {
            snapshot(
                env,
                &synced,
                index,
                lock.is_some(),
                &format!("overlay {}", index.name),
            )?
        };
        let overlay = open(&index.name, &path)?;
        check_extends(&overlay, discovery.repos())?;
        opened.push((configured[&index.name].order, overlay));
    }
    Ok(ordered(opened))
}

/// The contributing and ignored recipes after checking published ownership.
#[derive(Default)]
pub(crate) struct Selection {
    /// The exact owner and contributor aliases for each overlaid origin.
    pub(crate) origins: BTreeMap<Name, Contributors>,
    /// The verified winning declarations after options preparation, including empty lists.
    pub(crate) replacements: BTreeMap<Name, Vec<OptionDecl>>,
    ignored: Vec<Ignored>,
}

impl Selection {
    /// Selects the overlay contributors in application order.
    ///
    /// # Errors
    ///
    /// Fails for standalone collisions, ambiguous owners or invalid replacement owners.
    pub(crate) fn of(overlays: &[Overlay], indexes: &[RepoIndex]) -> Result<Self, Failure> {
        if overlays.is_empty() {
            return Ok(Self::default());
        }
        let owners = owners_of(overlays, indexes)?;
        let (origins, ignored) = contributors(overlays, &owners);
        Ok(Self {
            origins,
            ignored,
            replacements: BTreeMap::new(),
        })
    }
}

/// Evaluates the selected recipes from the opened overlays and base snapshots.
/// Reports ignored recipes and the contributors to each name.
/// Without `lock`, only snapshots already in the cache are used.
///
/// # Errors
///
/// Fails when a needed recipe snapshot is unavailable or a recipe cannot be evaluated.
pub(crate) fn evaluate(
    env: &Env,
    options: &OptionValues,
    indexes: &[RepoIndex],
    overlays: &[Overlay],
    selection: Selection,
    lock: Option<&Lock>,
) -> Result<Merged, Failure> {
    let Selection {
        origins,
        replacements,
        ignored,
    } = selection;
    for skip in &ignored {
        env.ui.warn_code(
            "C1709",
            format!(
                "overlay {}: its recipe for {} takes no part, because {} belongs to repo {}, \
                 which the overlay does not extend",
                skip.overlay, skip.name, skip.name, skip.owner
            ),
        );
    }
    let bases = base_snapshots(env, indexes, origins.values(), lock.is_some())?;
    let merged = merge_selected(
        overlays,
        origins,
        &bases,
        &|name| values(options, name),
        Arc::new(replacements),
    )?;
    for (name, overlaid) in &merged {
        crate::report::emit(&env.ui, &overlaid.warnings);
        let version = overlaid
            .recipes
            .first()
            .map(|r| r.version.to_string())
            .unwrap_or_default();
        let who = &overlaid.contributors;
        let over = match &who.owner {
            Some(owner) => format!("over {owner}"),
            None => "added".to_owned(),
        };
        let by: Vec<&str> = who.overlays.iter().map(Name::as_str).collect();
        env.ui.phase(
            "overlaying",
            format!("{name} {version}  {} {over}", by.join(", ")),
        );
    }
    Ok(merged)
}

/// Merges fixture recipes without a dependency declaration catalog.
///
/// # Errors
///
/// Fails when a recipe root cannot be opened or evaluated.
#[cfg(test)]
pub(crate) fn merge_all(
    overlays: &[Overlay],
    names: BTreeMap<Name, Contributors>,
    bases: &BTreeMap<Name, PathBuf>,
    values: &dyn Fn(&Name) -> BTreeMap<String, OptionValue>,
) -> Result<Merged, Failure> {
    merge_selected(overlays, names, bases, values, Arc::default())
}

/// Merges every name of `names` from the recipe snapshot in `bases` of
/// its owner, opened under the owner's name, and then the recipes of its
/// overlays of `overlays` in the order they apply, evaluated with the
/// option values `values` gives for the name. All origins share the same
/// declarations for replaced dependencies.
///
/// # Errors
///
/// Fails with the location of the recipe when a merged recipe does not
/// evaluate.
pub(crate) fn merge_selected(
    overlays: &[Overlay],
    names: BTreeMap<Name, Contributors>,
    bases: &BTreeMap<Name, PathBuf>,
    values: &dyn Fn(&Name) -> BTreeMap<String, OptionValue>,
    dependency_options: DependencyOptions,
) -> Result<Merged, Failure> {
    let paths = overlay_paths(overlays);
    let mut out = BTreeMap::new();
    for (name, who) in names {
        let repos = recipe_roots(&who, &paths, bases)?;
        let loaded = Repos::open_as(&repos)
            .map_err(recipe_failure)?
            .with_dependency_options(Arc::clone(&dependency_options));
        let evaluation = loaded
            .evaluate_with(&name, &values(&name))
            .map_err(recipe_failure)?;
        let defaults = if let Some(declarations) = dependency_options.get(&name) {
            declarations
                .iter()
                .map(|decl| (decl.name.clone(), decl.default.clone()))
                .collect()
        } else {
            loaded
                .options(&name)
                .map_err(recipe_failure)?
                .map(|options| {
                    options
                        .declarations
                        .into_iter()
                        .map(|decl| (decl.name, decl.default))
                        .collect()
                })
                .unwrap_or_default()
        };
        out.insert(
            name,
            Overlaid {
                contributors: who,
                roots: repos,
                defaults,
                recipes: evaluation.recipes,
                warnings: evaluation.warnings,
                dependency_options: Arc::clone(&dependency_options),
            },
        );
    }
    Ok(out)
}

fn overlay_paths(overlays: &[Overlay]) -> BTreeMap<&Name, &Path> {
    overlays
        .iter()
        .map(|o| (&o.name, o.path.as_path()))
        .collect()
}

fn recipe_roots(
    who: &Contributors,
    paths: &BTreeMap<&Name, &Path>,
    bases: &BTreeMap<Name, PathBuf>,
) -> Result<Vec<(Name, PathBuf)>, Failure> {
    let mut roots = Vec::new();
    if let Some(owner) = &who.owner {
        let base = bases
            .get(owner)
            .ok_or_else(|| Failure::general(format!("repo {owner} has no recipe snapshot")))?;
        roots.push((owner.clone(), base.clone()));
    }
    roots.extend(
        who.overlays
            .iter()
            .map(|name| (name.clone(), paths[name].to_path_buf())),
    );
    Ok(roots)
}

/// Sets declarations for replaced origins from their winning recipes. Only
/// those origins need their base snapshots before configuration is prepared.
/// Without `lock`, only snapshots already in the cache are used.
///
/// # Errors
///
/// Fails when a needed snapshot is unavailable, a replacement has no matching
/// base recipe, or its winning declarations cannot be read.
pub(crate) fn replacement_options(
    env: &Env,
    indexes: &[RepoIndex],
    overlays: &[Overlay],
    selection: &mut Selection,
    lock: Option<&Lock>,
    options: &mut laft_config::IndexOptions,
) -> Result<(), Failure> {
    let replaced: BTreeSet<_> = overlays
        .iter()
        .flat_map(|overlay| &overlay.replace)
        .collect();
    if replaced.is_empty() {
        return Ok(());
    }
    let origins = selection
        .origins
        .iter()
        .filter(|(name, _)| replaced.contains(*name));
    let bases = base_snapshots(
        env,
        indexes,
        origins.clone().map(|(_, who)| who),
        lock.is_some(),
    )?;
    let paths = overlay_paths(overlays);
    for (name, who) in origins {
        let roots = recipe_roots(who, &paths, &bases)?;
        let declarations = Repos::open_as(&roots)
            .and_then(|repos| repos.options(name))
            .map_err(recipe_failure)?
            .map(|declared| declared.declarations)
            .unwrap_or_default();
        if declarations.is_empty() {
            options.options.remove(name);
            options.profile.remove(name);
        } else {
            if let Some(profile) = options.profile.get_mut(name) {
                retain_declared(profile, &declarations);
            }
            options.options.insert(name.clone(), declarations.clone());
        }
        selection.replacements.insert(name.clone(), declarations);
    }
    Ok(())
}

fn retain_declared(values: &mut BTreeMap<String, OptionValue>, declarations: &[OptionDecl]) {
    values.retain(|key, value| {
        declarations.iter().any(|decl| {
            &decl.name == key
                && match (&decl.kind, &*value) {
                    (OptionType::Bool(_), OptionValue::Bool(_)) => true,
                    (OptionType::Tags(tags), OptionValue::Tag(tag)) => tags.contains(tag),
                    _ => false,
                }
        })
    });
}

/// Adds declarations for recipes supplied only by enabled overlays.
pub(crate) fn added_options(
    discovery: &laft_config::Discovery,
    overlays: &[Overlay],
    indexes: &[RepoIndex],
    options: &mut laft_config::IndexOptions,
) -> Result<(), Failure> {
    if overlays.is_empty() {
        return Ok(());
    }
    let mut published = BTreeSet::new();
    for index in indexes
        .iter()
        .filter(|index| !index.implicit_local && discovery.repos().contains_key(&index.name))
    {
        let index = &index.accepted.index;
        published.extend(
            index
                .packages
                .iter()
                .flat_map(|p| [&p.meta.name, &p.meta.origin]),
        );
        published.extend(index.yanked.iter().map(|p| &p.name));
        published.extend(index.options.keys());
    }
    let mut added: BTreeMap<&Name, Vec<(Name, PathBuf)>> = BTreeMap::new();
    for overlay in overlays {
        for name in overlay
            .names
            .iter()
            .filter(|name| !published.contains(*name))
        {
            added
                .entry(name)
                .or_default()
                .push((overlay.name.clone(), overlay.path.clone()));
        }
    }
    for (name, repos) in added {
        let declarations = Repos::open_as(&repos)
            .and_then(|repos| repos.options(name))
            .map_err(|error| Failure::new(exit::CONFIG, error))?;
        if let Some(declarations) = declarations {
            options
                .options
                .insert(name.clone(), declarations.declarations);
        }
    }
    Ok(())
}

/// The enabled path overlays of `configured`, each with its `order`.
///
/// # Errors
///
/// Fails when the recipe repository of an overlay cannot be opened.
pub(crate) fn path_overlays(
    configured: &BTreeMap<Name, laft_config::Overlay>,
) -> Result<Vec<(i64, Overlay)>, Failure> {
    let mut out = Vec::new();
    for (name, overlay) in configured {
        if let OverlaySource::Path(path) = &overlay.source
            && overlay.enable
        {
            out.push((overlay.order, open(name, path)?));
        }
    }
    Ok(out)
}

/// The overlays of `opened`, in the order they apply: by `order`, then by
/// name.
pub(crate) fn ordered(mut opened: Vec<(i64, Overlay)>) -> Vec<Overlay> {
    opened.sort_by(|(a, x), (b, y)| (a, &x.name).cmp(&(b, &y.name)));
    opened.into_iter().map(|(_, overlay)| overlay).collect()
}

/// The overlay `name` whose recipe repository is at `path`.
///
/// # Errors
///
/// Fails when the recipe repository cannot be opened.
fn open(name: &Name, path: &Path) -> Result<Overlay, Failure> {
    let failure = |e: laft_build::Error| {
        Failure::new(
            exit::CONFIG,
            format!("overlay {name}: {}", e.to_string().trim_end()),
        )
    };
    let repos = Repos::open_as(&[(name.clone(), path.to_path_buf())]).map_err(failure)?;
    let repo = &repos.repos()[0];
    Ok(Overlay {
        name: name.clone(),
        path: path.to_path_buf(),
        extends: repo.extends.clone(),
        replace: repo.replace.clone(),
        names: repos.packages().cloned().collect(),
    })
}

/// The repositories of the enabled URL overlays of `configured`, by
/// overlay name, each following the `current` channel.
pub(crate) fn url_repos(
    configured: &BTreeMap<Name, laft_config::Overlay>,
) -> BTreeMap<Name, laft_config::Repo> {
    configured
        .iter()
        .filter(|(_, overlay)| overlay.enable)
        .filter_map(|(name, overlay)| match &overlay.source {
            OverlaySource::Url { url, key } => Some((
                name.clone(),
                laft_config::Repo {
                    url: url.clone(),
                    mirrors: Vec::new(),
                    key: key.clone(),
                    keys: Vec::new(),
                    channel: "current".parse().expect("`current` is a name"),
                    profile: None,
                    priority: 0,
                    enable: true,
                    allow_http: false,
                },
            )),
            OverlaySource::Path(_) => None,
        })
        .collect()
}

/// Checks that `overlay` extends only repositories of enabled `repo`
/// blocks of `repos`.
///
/// # Errors
///
/// Fails with `C1702` for the first repository it extends that no
/// enabled `repo` block declares.
pub(crate) fn check_extends(
    overlay: &Overlay,
    repos: &BTreeMap<Name, laft_config::Repo>,
) -> Result<(), Failure> {
    match overlay
        .extends
        .iter()
        .find(|base| !repos.get(*base).is_some_and(|repo| repo.enable))
    {
        Some(base) => Err(Failure::new(
            exit::CONFIG,
            format!(
                "overlay {} extends {base}, which no enabled repo block declares",
                overlay.name
            ),
        )
        .code("C1702")
        .hint(format!("declare or enable `repo {base} {{ ... }}`"))),
        None => Ok(()),
    }
}

/// The published repository that owns each name the overlays have a recipe
/// for, as the resolver decides it from the published `indexes`.
///
/// # Errors
///
/// Fails with `R024` when a standalone overlay shares a recipe name with a
/// configured package repository, `S008` for an ambiguous owner, or `R023`
/// when an explicit replacement does not extend the repository that owns it.
fn owners_of(overlays: &[Overlay], indexes: &[RepoIndex]) -> Result<BTreeMap<Name, Name>, Failure> {
    let published = indexes.iter().filter(|index| !index.implicit_local);
    let repos: Vec<_> = published
        .clone()
        .map(|index| laft_resolve::Repository {
            index: &index.accepted.index,
            priority: index.repo.priority,
            local: false,
        })
        .collect();
    let universe = laft_resolve::Universe::new(&repos);
    // A standalone collision does not depend on whether resolution can pick
    // an owner. Report it even if another overlay hits the same priority tie.
    for overlay in overlays.iter().filter(|overlay| overlay.extends.is_empty()) {
        for name in &overlay.names {
            let Some(owner) = universe.owners(name.as_str()).first() else {
                continue;
            };
            return Err(Failure::new(
                exit::CONFIG,
                format!(
                    "standalone overlay {} defines {name}, which repo {owner} already lists",
                    overlay.name
                ),
            )
            .code("R024")
            .hint(format!(
                "rename {name} or extend {owner} and list {name} in replace"
            )));
        }
    }
    let mut out = BTreeMap::new();
    for (overlay, name) in overlays
        .iter()
        .flat_map(|overlay| overlay.names.iter().map(move |name| (overlay, name)))
    {
        match universe.owners(name.as_str()) {
            [] if overlay.replace.contains(name) => {
                return Err(Failure::new(
                    exit::CONFIG,
                    format!(
                        "overlay {} replaces {name}, but no repo owns it",
                        overlay.name
                    ),
                )
                .code("R023"));
            }
            [] => {}
            [owner] => {
                if overlay.replace.contains(name) && !overlay.extends.contains(owner) {
                    return Err(Failure::new(
                        exit::CONFIG,
                        format!(
                            "overlay {} replaces {name}, but does not extend its owner, repo {owner}",
                            overlay.name
                        ),
                    )
                    .code("R023"));
                }
                out.insert(name.clone(), (*owner).clone());
            }
            tied => {
                let priority = published
                    .clone()
                    .find(|index| index.name == *tied[0])
                    .map_or(0, |index| index.repo.priority);
                let kind = laft_resolve::ErrorKind::EqualPriority {
                    name: name.clone(),
                    repos: tied.iter().map(|repo| (*repo).clone()).collect(),
                    priority,
                };
                return Err(laft_resolve::Error {
                    view: crate::resolve::SYSTEM.to_owned(),
                    kind: Box::new(kind),
                }
                .into());
            }
        }
    }
    Ok(out)
}

/// The overlaid names of `overlays`, which apply in the order given, when
/// `owners` names the repository that owns each listed name, and the
/// recipes that take no part.
pub(crate) fn contributors(
    overlays: &[Overlay],
    owners: &BTreeMap<Name, Name>,
) -> (BTreeMap<Name, Contributors>, Vec<Ignored>) {
    let mut names: BTreeMap<Name, Contributors> = BTreeMap::new();
    let mut ignored = Vec::new();
    for overlay in overlays {
        for name in &overlay.names {
            let owner = owners.get(name);
            if let Some(owner) = owner
                && !overlay.extends.contains(owner)
            {
                ignored.push(Ignored {
                    overlay: overlay.name.clone(),
                    name: name.clone(),
                    owner: owner.clone(),
                });
                continue;
            }
            let who = names.entry(name.clone()).or_insert_with(|| Contributors {
                owner: owner.cloned(),
                overlays: Vec::new(),
                replaced: false,
            });
            who.overlays.push(overlay.name.clone());
            who.replaced |= overlay.replace.contains(name);
        }
    }
    (names, ignored)
}

/// Opens only the base snapshots of the owners of the selected origins.
fn base_snapshots<'a>(
    env: &Env,
    indexes: &[RepoIndex],
    origins: impl Iterator<Item = &'a Contributors>,
    fetch: bool,
) -> Result<BTreeMap<Name, PathBuf>, Failure> {
    let mut bases = BTreeMap::new();
    for owner in origins.filter_map(|who| who.owner.as_ref()) {
        if bases.contains_key(owner) {
            continue;
        }
        let index = indexes
            .iter()
            .find(|index| !index.implicit_local && index.name == *owner)
            .ok_or_else(|| Failure::general(format!("repo {owner} has no index")))?;
        let dir = snapshot(env, indexes, index, fetch, &format!("repo {owner}"))?;
        check_base(owner, &dir)?;
        bases.insert(owner.clone(), dir);
    }
    Ok(bases)
}

/// Checks that the recipe snapshot of the repository `owner` at `dir`
/// holds complete recipes, not the files of an overlay of other
/// repositories, which an overlay cannot merge into.
///
/// # Errors
///
/// Fails when the snapshot cannot be opened, and with `C1711` when its
/// `recipes.stav` extends other repositories.
fn check_base(owner: &Name, dir: &Path) -> Result<(), Failure> {
    let repos = Repos::open_as(&[(owner.clone(), dir.to_path_buf())]).map_err(|e| {
        Failure::new(
            exit::FAILURE,
            format!("repo {owner}: {}", e.to_string().trim_end()),
        )
    })?;
    let extends = &repos.repos()[0].extends;
    if extends.is_empty() {
        return Ok(());
    }
    let list: Vec<&str> = extends.iter().map(Name::as_str).collect();
    Err(Failure::new(
        exit::CONFIG,
        format!(
            "repo {owner}: its recipe snapshot extends {}, so it holds the files of an overlay \
             rather than complete recipes, and an overlay cannot merge into another overlay",
            list.join(", ")
        ),
    )
    .code("C1711"))
}

/// The unpacked recipe snapshot of the index `owner` among `indexes`,
/// fetched first when `fetch` is set. `subject` names the repository or
/// overlay in messages, such as `repo core` or `overlay friends`.
fn snapshot(
    env: &Env,
    indexes: &[RepoIndex],
    owner: &RepoIndex,
    fetch: bool,
    subject: &str,
) -> Result<PathBuf, Failure> {
    let snapshot = recipe_snapshot(owner, subject)?;
    let dir = builds::snapshot_dir(env, &snapshot.blake3);
    if fetch {
        builds::unpack_snapshot(env, indexes, &owner.name, snapshot, subject)?;
    } else if !dir.is_dir() {
        return Err(Failure::new(
            exit::CONFIG,
            format!("the recipe snapshot of {subject} is not in the cache"),
        )
        .code("C1712")
        .hint("`laft check --refresh`, `laft plan --refresh` or `laft apply` as root fetches it"));
    }
    Ok(dir)
}

fn recipe_snapshot<'a>(
    owner: &'a RepoIndex,
    subject: &str,
) -> Result<&'a laft_index::RecipeSnapshot, Failure> {
    owner.accepted.index.recipes.as_ref().ok_or_else(|| {
        Failure::new(
            exit::FAILURE,
            format!("{subject}: its index has no recipe snapshot, which merging overlays needs"),
        )
        .code("S016")
        .hint("publish the repository with `laft-repo index --recipes`")
    })
}

impl ViewMerges {
    /// Retains the system merge and reevaluates only origins whose option
    /// values change in a named view, using the same ordered recipe roots.
    ///
    /// # Errors
    ///
    /// Fails when a named view's merged recipe cannot be evaluated.
    pub(crate) fn of(
        system: Merged,
        system_options: &OptionValues,
        options: &BTreeMap<Name, OptionValues>,
    ) -> Result<Self, Failure> {
        let mut named = BTreeMap::<Name, Merged>::new();
        for (origin, source) in &system {
            let system_values = values(system_options, origin);
            for (view_name, options) in options {
                if view_name.as_str() == crate::resolve::SYSTEM {
                    continue;
                }
                let selected = values(options, origin);
                if selected == system_values {
                    continue;
                }
                let evaluation = source
                    .evaluate(origin, &selected)
                    .map_err(|e| e.context(format!("evaluating {origin} for view {view_name}")))?;
                named.entry(view_name.clone()).or_default().insert(
                    origin.clone(),
                    Overlaid {
                        contributors: source.contributors.clone(),
                        roots: source.roots.clone(),
                        defaults: source.defaults.clone(),
                        recipes: evaluation.recipes,
                        warnings: evaluation.warnings,
                        dependency_options: Arc::clone(&source.dependency_options),
                    },
                );
            }
        }
        Ok(Self { system, named })
    }

    /// Evaluations at different option values, by named view and origin.
    /// The system view is not a key. An absent origin uses the system evaluation.
    pub(crate) fn named(&self) -> &BTreeMap<Name, Merged> {
        &self.named
    }

    /// The names declared in any retained evaluation. The catalog does not
    /// assign ownership or promise a route in a particular view.
    ///
    /// # Errors
    ///
    /// Fails when a split name is invalid.
    pub(crate) fn output_catalog(&self) -> Result<BTreeSet<Name>, Failure> {
        let sources = self
            .system
            .values()
            .chain(self.named.values().flat_map(Merged::values));
        let mut outputs = BTreeSet::new();
        for recipe in sources.flat_map(|source| &source.recipes) {
            outputs.extend(output_names(recipe)?);
        }
        Ok(outputs)
    }
}

/// The option values the view sets for `name`, with fixed values taking
/// precedence over preferences.
fn values(view: &OptionValues, name: &Name) -> BTreeMap<String, OptionValue> {
    let mut out = view.preferred.get(name).cloned().unwrap_or_default();
    if let Some(fixed) = view.fixed.get(name) {
        out.extend(fixed.iter().map(|(k, v)| (k.clone(), v.value.clone())));
    }
    out
}

/// Evaluates fixture recipes directly from the ordered roots.
///
/// # Errors
///
/// Fails with the locations of the recipe files when the merged recipe
/// does not evaluate, and with the problem codes otherwise.
#[cfg(test)]
pub(crate) fn merged(
    repos: &[(Name, PathBuf)],
    name: &Name,
    set: &BTreeMap<String, OptionValue>,
) -> Result<Evaluation, Failure> {
    Repos::open_as(repos)
        .and_then(|repos| repos.evaluate_with(name, set))
        .map_err(recipe_failure)
}

fn recipe_failure(e: laft_build::Error) -> Failure {
    match e {
        laft_build::Error::Report(report) => Failure::config(report),
        laft_build::Error::Problems(problems) => {
            let code = problems.first().map(|p| p.code).unwrap_or_default();
            let text: Vec<String> = problems.iter().map(ToString::to_string).collect();
            Failure::new(exit::CONFIG, text.join("\n")).code(code)
        }
    }
}

#[cfg(test)]
#[path = "overlays_tests.rs"]
mod tests;
