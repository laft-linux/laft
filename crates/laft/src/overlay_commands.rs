//! Read-only inspection of enabled overlays and their evaluated recipes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use laft_build::{Recipe, Repos};
use laft_config::Discovery;
use laft_core::{Name, OptionValue};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::{
    Contributors, Overlay, OverlayKind, Selection, base_snapshots, merge_selected, open_enabled,
    recipe_failure, recipe_label, retain_declared, values,
};
use crate::env::{Env, RepoIndex, SyncMode, config_options};
use crate::failure::{Failure, exit};
use crate::ui::table;

#[derive(Default)]
struct Inspection {
    indexes: Vec<RepoIndex>,
    overlays: Vec<Overlay>,
    selection: Selection,
}

impl Inspection {
    fn cached(env: &Env, discovery: &Discovery) -> Result<Self, Failure> {
        crate::report::emit(&env.ui, discovery.warnings());
        if !discovery.overlays().values().any(|overlay| overlay.enable) {
            return Ok(Self::default());
        }
        // The implicit local index declares no options, never owns an origin,
        // and opening it can create keys. Inspection reads published indexes only.
        let indexes = env.indexes_of(discovery.repos(), SyncMode::Cached, None, &|_| true)?;
        let overlays = open_enabled(env, discovery, SyncMode::Cached, None)?;
        let selection = Selection::of(&overlays, &indexes)?;
        Ok(Self {
            indexes,
            overlays,
            selection,
        })
    }
}

/// Lists enabled overlays in application order with their contributing origins.
///
/// # Errors
///
/// Fails if discovery, cached indexes or overlay recipes cannot be read, or
/// if the overlays collide with published names or have invalid owners.
pub(crate) fn list(env: &Env) -> Result<u8, Failure> {
    let discovery = env.discover()?;
    let inspection = Inspection::cached(env, &discovery)?;
    let mut packages = BTreeMap::<_, Vec<_>>::new();
    for (name, who) in &inspection.selection.origins {
        let (kind, contributors) = who.display();
        for overlay in contributors {
            packages.entry(overlay).or_default().push((name, kind));
        }
    }
    let mut docs = Vec::new();
    let mut rows = Vec::new();
    for overlay in &inspection.overlays {
        let packages = packages.remove(&overlay.name).unwrap_or_default();
        if env.ui.json {
            let names: Vec<_> = packages.iter().map(|(name, _)| name).collect();
            let mut row =
                json!({"name": overlay.name, "extends": overlay.extends, "packages": names});
            for kind in [OverlayKind::Added, OverlayKind::Replaced] {
                let names: Vec<_> = packages
                    .iter()
                    .filter(|(_, tag)| *tag == Some(kind))
                    .map(|(name, _)| name)
                    .collect();
                if !names.is_empty() {
                    row[kind.as_str()] = json!(names);
                }
            }
            docs.push(row);
        } else {
            let recipes = packages
                .into_iter()
                .map(|(name, kind)| {
                    let label = kind.map_or_else(String::new, |kind| {
                        recipe_label(Some(kind), std::slice::from_ref(&overlay.name))
                    });
                    format!("{name}{label}")
                })
                .collect::<Vec<_>>()
                .join(", ");
            rows.push(vec![
                overlay.name.to_string(),
                names_cell(overlay.extends.iter()),
                if recipes.is_empty() {
                    "-".into()
                } else {
                    recipes
                },
            ]);
        }
    }
    if env.ui.json {
        env.ui.doc(json!({"overlays": docs}));
    } else {
        env.ui
            .out(table(&["NAME", "EXTENDS", "RECIPES"], &rows).trim_end());
    }
    Ok(0)
}

fn names_cell<'a>(names: impl Iterator<Item = &'a Name>) -> String {
    let names: Vec<_> = names.map(Name::as_str).collect();
    if names.is_empty() {
        "-".to_owned()
    } else {
        names.join(", ")
    }
}

/// Compares the ordinary cached recipes of an overlay's origins with the
/// final merged recipes, evaluated with the system's options.
///
/// # Errors
///
/// Fails if the overlay is not enabled, the filter does not select one of its
/// origins, a needed cached index or snapshot is unavailable, or evaluation fails.
pub(crate) fn diff(env: &Env, name: &Name, pkg: Option<&Name>) -> Result<u8, Failure> {
    let discovery = env.discover()?;
    if !discovery.overlays().get(name).is_some_and(|o| o.enable) {
        return Err(Failure::new(
            exit::USAGE,
            format!("no enabled overlay named {name}"),
        ));
    }
    let Inspection {
        indexes,
        overlays,
        mut selection,
    } = Inspection::cached(env, &discovery)?;
    let selected = |origin: &Name, who: &Contributors| {
        pkg.is_none_or(|pkg| pkg == origin) && who.overlays.contains(name)
    };
    let mut recipes = Vec::new();
    if selection
        .origins
        .iter()
        .any(|(origin, who)| selected(origin, who))
    {
        let options = config_options(env, &discovery, &indexes, &overlays, &mut selection, None)?;
        let prepared = discovery.prepare(&options)?;
        let system = crate::resolve::SYSTEM.parse::<Name>().expect("a view name");
        let system_options = &prepared.view_options()[&system];
        selection
            .origins
            .retain(|origin, who| selected(origin, who));
        let bases = base_snapshots(env, &indexes, selection.origins.values(), false)?;
        let merged = merge_selected(
            &overlays,
            selection.origins,
            &bases,
            &|name| values(system_options, name),
            Arc::new(selection.replacements),
        )?;
        for (origin, overlaid) in merged {
            let base = match &overlaid.contributors.owner {
                Some(owner) => base_recipes(
                    owner,
                    &bases[owner],
                    &origin,
                    values(system_options, &origin),
                )?,
                None => Vec::new(),
            };
            compare_recipes(&mut recipes, &origin, &base, &overlaid.recipes)?;
        }
    } else if let Some(pkg) = pkg {
        return Err(Failure::new(
            exit::USAGE,
            format!("overlay {name} does not contribute to the recipe for {pkg}"),
        ));
    }
    show_diff(env, name, &recipes);
    Ok(0)
}

fn base_recipes(
    owner: &Name,
    path: &Path,
    origin: &Name,
    mut set: BTreeMap<String, OptionValue>,
) -> Result<Vec<Recipe>, Failure> {
    let repos = Repos::open_as(&[(owner.clone(), path.to_path_buf())]).map_err(recipe_failure)?;
    let declared = repos.options(origin).map_err(recipe_failure)?;
    if let Some(declared) = declared {
        retain_declared(&mut set, &declared.declarations);
    } else {
        set.clear();
    }
    Ok(repos
        .evaluate_with(origin, &set)
        .map_err(recipe_failure)?
        .recipes)
}

#[derive(Serialize)]
struct RecipeDiff {
    name: Name,
    variant: &'static str,
    changes: BTreeMap<String, Change>,
}

#[derive(Serialize)]
struct Change {
    #[serde(skip_serializing_if = "Option::is_none")]
    before: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<Value>,
}

fn compare_recipes(
    out: &mut Vec<RecipeDiff>,
    name: &Name,
    base: &[Recipe],
    merged: &[Recipe],
) -> Result<(), Failure> {
    let mut variants = BTreeMap::<_, (Option<_>, Option<_>)>::new();
    for recipe in base {
        variants.entry(recipe.variant).or_default().0 = Some(recipe);
    }
    for recipe in merged {
        variants.entry(recipe.variant).or_default().1 = Some(recipe);
    }
    for (variant, (before, after)) in variants {
        let before = before.map(recipe_fields).transpose()?;
        let after = after.map(recipe_fields).transpose()?;
        let mut changes = BTreeMap::new();
        compare_fields(&mut changes, "", before.as_ref(), after.as_ref());
        if !changes.is_empty() {
            out.push(RecipeDiff {
                name: name.clone(),
                variant: variant.as_str(),
                changes,
            });
        }
    }
    Ok(())
}

fn recipe_fields(recipe: &Recipe) -> Result<Value, Failure> {
    let mut value = serde_json::to_value(recipe)
        .map_err(|e| Failure::general(format!("cannot serialize recipe {}: {e}", recipe.name)))?;
    if let Value::Object(fields) = &mut value {
        fields.remove("repos");
        fields.remove("recipe_inputs");
    }
    Ok(value)
}

fn compare_fields(
    changes: &mut BTreeMap<String, Change>,
    path: &str,
    before: Option<&Value>,
    after: Option<&Value>,
) {
    match (before, after) {
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            compare_objects(changes, path, Some(a), Some(b));
        }
        (Some(Value::Object(a)), None) if !a.is_empty() => {
            compare_objects(changes, path, Some(a), None);
        }
        (None, Some(Value::Object(b))) if !b.is_empty() => {
            compare_objects(changes, path, None, Some(b));
        }
        _ if before != after => {
            changes.insert(
                path.to_owned(),
                Change {
                    before: before.cloned(),
                    after: after.cloned(),
                },
            );
        }
        _ => {}
    }
}

fn compare_objects(
    changes: &mut BTreeMap<String, Change>,
    path: &str,
    before: Option<&Map<String, Value>>,
    after: Option<&Map<String, Value>>,
) {
    let keys: BTreeSet<_> = before
        .into_iter()
        .chain(after)
        .flat_map(Map::keys)
        .collect();
    for key in keys {
        let child = field_path(path, key);
        compare_fields(
            changes,
            &child,
            before.and_then(|map| map.get(key)),
            after.and_then(|map| map.get(key)),
        );
    }
}

// Quote dynamic keys that could be mistaken for path syntax, such as a key
// containing a literal dot. JSON quoting also keeps control characters escaped.
fn field_path(parent: &str, key: &str) -> String {
    if !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        if parent.is_empty() {
            key.to_owned()
        } else {
            format!("{parent}.{key}")
        }
    } else {
        format!("{parent}[{}]", Value::String(key.to_owned()))
    }
}

fn show_diff(env: &Env, overlay: &Name, recipes: &[RecipeDiff]) {
    if env.ui.json {
        env.ui.doc(json!({"overlay": overlay, "recipes": recipes}));
    } else if recipes.is_empty() {
        env.ui.out("no recipe changes");
    } else {
        for recipe in recipes {
            env.ui.out(format!("{}:{}", recipe.name, recipe.variant));
            for (path, change) in &recipe.changes {
                if let Some(before) = &change.before {
                    env.ui.out(format!("- {path}: {before}"));
                }
                if let Some(after) = &change.after {
                    env.ui.out(format!("+ {path}: {after}"));
                }
            }
        }
    }
}
