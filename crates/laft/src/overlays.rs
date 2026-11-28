//! System overlays: the recipes of the enabled path overlays, merged into
//! the recipe snapshots of the repositories that own their names.
//!
//! For every name an overlay has a recipe for, the base recipe comes from
//! the repository that owns the name in resolution, opened under the name
//! of its `repo` block. An overlay contributes to the name only when it
//! extends that owner. A name that no repository lists is added by every
//! overlay that has a recipe for it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use laft_build::{Evaluation, RecipeRepo, Repos};
use laft_config::{Loaded, OverlaySource};
use laft_core::{Name, OptionValue};

use crate::builds;
use crate::env::{Env, RepoIndex};
use crate::failure::{Failure, exit};

/// One enabled path overlay, as its descriptor and its recipes describe
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Overlay {
    /// The overlay name, the label of its `overlay` block.
    pub(crate) name: Name,
    /// The recipe repository.
    pub(crate) path: PathBuf,
    /// The `repo` blocks it extends.
    pub(crate) extends: Vec<Name>,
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

/// Evaluates every overlaid name of the enabled path overlays of
/// `loaded`, and returns who contributes to each.
///
/// The recipe snapshot of every owner that an overlay contributes to is
/// fetched and unpacked when `fetch` is set. Otherwise only snapshots
/// already in the cache are used. Every recipe that takes no part is
/// reported as warning `C1709`, and every overlaid name as a phase line.
///
/// # Errors
///
/// Fails when an overlay cannot be opened, with `S016` when an owner's
/// index has no recipe snapshot, when a snapshot cannot be fetched or is
/// missing from the cache, and with the location of the recipe when a
/// merged recipe does not evaluate.
pub(crate) fn evaluate(
    env: &Env,
    loaded: &Loaded,
    indexes: &[RepoIndex],
    fetch: bool,
) -> Result<BTreeMap<Name, Contributors>, Failure> {
    let overlays = path_overlays(&loaded.config.overlays)?;
    if overlays.is_empty() {
        return Ok(BTreeMap::new());
    }
    let owning = crate::resolve::owners(indexes);
    let owners = owning
        .iter()
        .map(|(name, repo)| ((*name).clone(), repo.name.clone()))
        .collect();
    let (names, ignored) = contributors(&overlays, &owners);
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
    let paths: BTreeMap<&Name, &Path> = overlays
        .iter()
        .map(|o| (&o.name, o.path.as_path()))
        .collect();
    let mut out = BTreeMap::new();
    for (name, who) in names {
        let mut repos = Vec::new();
        if let Some(owner) = &who.owner {
            repos.push((owner.clone(), base(env, indexes, owning[&name], fetch)?));
        }
        repos.extend(
            who.overlays
                .iter()
                .map(|o| (o.clone(), paths[o].to_path_buf())),
        );
        let evaluation = merged(&repos, &name, &values(loaded, &name))?;
        crate::report::emit(&env.ui, &evaluation.warnings);
        let version = evaluation
            .recipes
            .first()
            .map(|r| r.version.to_string())
            .unwrap_or_default();
        let over = match &who.owner {
            Some(owner) => format!("over {owner}"),
            None => "added".to_owned(),
        };
        let by: Vec<&str> = who.overlays.iter().map(Name::as_str).collect();
        env.ui.phase(
            "overlaying",
            format!("{name} {version}  {} {over}", by.join(", ")),
        );
        out.insert(name, who);
    }
    Ok(out)
}

/// The enabled path overlays of `configured`, in the order they apply:
/// by `order`, then by name.
///
/// # Errors
///
/// Fails when the recipe repository of an overlay cannot be opened.
pub(crate) fn path_overlays(
    configured: &BTreeMap<Name, laft_config::Overlay>,
) -> Result<Vec<Overlay>, Failure> {
    let mut out = Vec::new();
    for (name, overlay) in configured {
        let OverlaySource::Path(path) = &overlay.source else {
            continue;
        };
        if !overlay.enable {
            continue;
        }
        let failure = |e: laft_build::Error| {
            Failure::new(
                exit::CONFIG,
                format!("overlay {name}: {}", e.to_string().trim_end()),
            )
        };
        let extends = RecipeRepo::open(path).map_err(failure)?.extends;
        let names = Repos::open_as(&[(name.clone(), path.clone())])
            .map_err(failure)?
            .packages()
            .cloned()
            .collect();
        out.push((
            overlay.order,
            Overlay {
                name: name.clone(),
                path: path.clone(),
                extends,
                names,
            },
        ));
    }
    out.sort_by(|(a, x), (b, y)| (a, &x.name).cmp(&(b, &y.name)));
    Ok(out.into_iter().map(|(_, overlay)| overlay).collect())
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
            names
                .entry(name.clone())
                .or_insert_with(|| Contributors {
                    owner: owner.cloned(),
                    overlays: Vec::new(),
                })
                .overlays
                .push(overlay.name.clone());
        }
    }
    (names, ignored)
}

/// The unpacked recipe snapshot of `owner`, fetched first when `fetch`
/// is set.
fn base(
    env: &Env,
    indexes: &[RepoIndex],
    owner: &RepoIndex,
    fetch: bool,
) -> Result<PathBuf, Failure> {
    let Some(snapshot) = &owner.accepted.index.recipes else {
        return Err(Failure::new(
            exit::FAILURE,
            format!(
                "an overlay extends repo {}, whose index has no recipe snapshot",
                owner.name
            ),
        )
        .code("S016"));
    };
    let dir = builds::snapshot_dir(env, &snapshot.blake3);
    if fetch {
        builds::unpack_snapshot(env, indexes, &owner.name, snapshot)?;
    } else if !dir.join("recipes").is_dir() {
        return Err(Failure::new(
            exit::FAILURE,
            format!(
                "the recipe snapshot of repo {} that an overlay extends is not in the cache",
                owner.name
            ),
        )
        .hint("`laft check --refresh`, `laft plan --refresh` or `laft apply` as root fetches it"));
    }
    Ok(dir)
}

/// The option values the configuration sets for `name` in the system
/// view: the preferred values, with the fixed values over them.
fn values(loaded: &Loaded, name: &Name) -> BTreeMap<String, OptionValue> {
    let system = crate::resolve::SYSTEM.parse::<Name>().ok();
    let Some(view) = system.and_then(|system| loaded.options.get(&system)) else {
        return BTreeMap::new();
    };
    let mut out = view.preferred.get(name).cloned().unwrap_or_default();
    if let Some(fixed) = view.fixed.get(name) {
        out.extend(fixed.iter().map(|(k, v)| (k.clone(), v.value.clone())));
    }
    out
}

/// The recipe of `name`, evaluated from `repos` in the order given, each
/// under the name it is paired with, with the option values `set`.
///
/// # Errors
///
/// Fails with the locations of the recipe files when the merged recipe
/// does not evaluate, and with the problem codes otherwise.
pub(crate) fn merged(
    repos: &[(Name, PathBuf)],
    name: &Name,
    set: &BTreeMap<String, OptionValue>,
) -> Result<Evaluation, Failure> {
    Repos::open_as(repos)
        .and_then(|repos| repos.evaluate_with(name, set))
        .map_err(|e| match e {
            laft_build::Error::Report(report) => Failure::config(report),
            laft_build::Error::Problems(problems) => {
                let code = problems.first().map(|p| p.code).unwrap_or_default();
                let text: Vec<String> = problems.iter().map(ToString::to_string).collect();
                Failure::new(exit::CONFIG, text.join("\n")).code(code)
            }
        })
}

#[cfg(test)]
#[path = "overlays_tests.rs"]
mod tests;
