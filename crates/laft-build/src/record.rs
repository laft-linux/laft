//! The recipe record of a build: what the recipe itself contributes, as
//! its evaluated `package` value, and nothing that `laft-build` adds while
//! it turns that value into a plan.
//!
//! The record is a JSON object with `format`, the package `name` and one
//! member per field of `Package`. The operational fields and source URLs
//! are left out, a path literal is its sandbox path with the BLAKE3 of its
//! content, sets are sorted bytewise, and a field of any prelude struct or
//! build style whose value equals its default in the prelude is left out,
//! so a default belongs to `laft-build` and not to the recipe. The BLAKE3
//! of its canonical JSON is the recipe inputs, which buildinfo records.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

use laft_core::{Blake3Hash, Name};
use serde_json::{Map, Value as Json};
use stav::{AttrPath, ImportRoot, Limits, MemoryLoader, RootSpec, Value};

use crate::host;
use crate::recipe::FileRef;

/// The format of the recipe record.
const FORMAT: u32 = 1;

/// The `Package` fields that never influence a build.
const OPERATIONS: [&str; 4] = ["maintainers", "update", "cpe", "ci"];

/// The sum type whose variant is the build style.
const BUILD: &str = "Build";

/// The prelude defaults the record leaves out.
#[derive(Debug, Default)]
pub(crate) struct Defaults {
    /// The default of every field that has one, by struct name.
    structs: BTreeMap<String, BTreeMap<String, Value>>,
    /// The default of every payload field that has one, by build style.
    styles: BTreeMap<String, BTreeMap<String, Value>>,
}

impl Defaults {
    /// The defaults of the prelude, evaluated once.
    ///
    /// # Panics
    ///
    /// Panics when the prelude of this program cannot be probed.
    pub(crate) fn prelude() -> &'static Self {
        static DEFAULTS: OnceLock<Defaults> = OnceLock::new();
        DEFAULTS.get_or_init(probe)
    }
}

/// The defaults of the prelude, read from probe recipes: one per build
/// style, which sets only the fields of `Package` and of the style that
/// have no default, and one with a block of each kind that a recipe can
/// hold.
///
/// The probes assume the shape of the prelude: the fields of a build style
/// without a default are paths, the only fields of `Package` without one
/// are `version`, `summary`, `license` and `build`, and the blocks below
/// set the fields of their structs that have no default.
///
/// # Panics
///
/// Panics when the probe recipes do not evaluate against the prelude,
/// which is part of this program.
fn probe() -> Defaults {
    const HEAD: &str = "  version = \"0\"\n  summary = \"Probe\"\n  license = [MIT]\n";
    const BLOCKS: &str = "  build custom {}\n  source probe {}\n  vendor cargo { sha256 = \
        \"sha256:0000000000000000000000000000000000000000000000000000000000000000\" }\n  \
        subpackage probe { files = [\"probe\"] }\n  alternative probe { paths = [\"probe\"] }\n";
    let schema = checked(String::new()).schema();
    let build = schema
        .sums
        .iter()
        .find(|s| s.name == BUILD)
        .expect("the prelude declares Build");
    let mut text = format!("package blocks {{\n{HEAD}{BLOCKS}}}\n");
    for (i, variant) in build.variants.iter().enumerate() {
        let mut fields = String::new();
        for field in variant.fields.iter().flatten().filter(|f| f.required) {
            fields.push_str(&format!(" {} = ./probe", field.name));
        }
        text.push_str(&format!(
            "package probe{i} {{\n{HEAD}  build {} {{{fields} }}\n}}\n",
            variant.name
        ));
    }
    let evaluated = checked(text)
        .eval(&Limits::default())
        .expect("the probe recipes evaluate");
    let at = |label: &str| {
        evaluated
            .value_at(&AttrPath::new(["packages", label]))
            .expect("every probe recipe is declared")
    };
    let required = |name: &str| -> Vec<&str> {
        let fields = schema
            .structs
            .iter()
            .filter(|s| s.name == name)
            .flat_map(|s| &s.fields);
        fields
            .filter(|f| f.required)
            .map(|f| f.name.as_str())
            .collect()
    };
    let mut out = Defaults::default();
    // The package of the block probe sets fields that have defaults, so
    // the package defaults come from the first probe, which is read first.
    for root in [at("probe0"), at("blocks")] {
        let mut walk = vec![root];
        while let Some(value) = walk.pop() {
            match value {
                Value::Struct { name, fields } => {
                    if !out.structs.contains_key(name) {
                        let skip = required(name);
                        let defaults = fields
                            .iter()
                            .filter(|(field, _)| !skip.contains(&field.as_str()))
                            .cloned()
                            .collect();
                        out.structs.insert(name.clone(), defaults);
                    }
                    walk.extend(fields.iter().map(|(_, value)| value));
                }
                Value::Map(entries) => walk.extend(entries.iter().map(|(_, value)| value)),
                _ => {}
            }
        }
    }
    for (i, variant) in build.variants.iter().enumerate() {
        let mut defaults = BTreeMap::new();
        if let Some(Value::Variant {
            fields: Some(payload),
            ..
        }) = at(&format!("probe{i}")).get("build")
        {
            for field in variant.fields.iter().flatten().filter(|f| !f.required) {
                if let Some((_, value)) = payload.iter().find(|(name, _)| *name == field.name) {
                    defaults.insert(field.name.clone(), value.clone());
                }
            }
        }
        out.styles.insert(variant.name.clone(), defaults);
    }
    out
}

/// The probe recipes `source`, checked against the prelude.
fn checked(source: String) -> stav::Checked {
    let host = host::with_loader(MemoryLoader::new().with_file("probe/package.stav", source));
    let spec = RootSpec {
        root_struct: "Recipes".to_owned(),
        entries: vec!["probe/package.stav".into()],
        import_roots: vec![ImportRoot::new("probe")],
    };
    stav::check(&host, &spec).expect("the probe recipes check against the prelude")
}

/// The `recipe_inputs` of the package `name` whose evaluated value is
/// `package`: the BLAKE3 of the canonical JSON of its record, leaving out
/// what `defaults` holds. `file` maps a path literal at the attribute
/// keys below the package to its sandbox path and the hash of its
/// content, and returns `None` after it reported why it cannot.
///
/// # Panics
///
/// Panics when `package` is not a struct, which an evaluated package
/// always is, or when the record holds a number that canonical JSON
/// refuses, which no field of the recipe schema can hold.
pub(crate) fn recipe_inputs(
    name: &Name,
    package: &Value,
    defaults: &Defaults,
    file: &mut dyn FnMut(&[&str], &Path) -> Option<FileRef>,
) -> Option<Blake3Hash> {
    let record = record(name, package, defaults, file)?;
    let json = laft_core::to_canonical_json(&record)
        .expect("a recipe record holds no number that canonical JSON refuses");
    Some(Blake3Hash::of(&json))
}

/// The recipe record of `package`, as [`recipe_inputs`] hashes it.
///
/// # Panics
///
/// Panics when `package` is not a struct, which an evaluated package
/// always is.
pub(crate) fn record(
    name: &Name,
    package: &Value,
    defaults: &Defaults,
    file: &mut dyn FnMut(&[&str], &Path) -> Option<FileRef>,
) -> Option<Json> {
    let mut encoder = Encoder { defaults, file };
    let Json::Object(mut out) = encoder.encode(package, &[])? else {
        panic!("an evaluated package is a struct");
    };
    out.insert("format".to_owned(), Json::from(FORMAT));
    out.insert("name".to_owned(), Json::from(name.as_str()));
    Some(Json::Object(out))
}

/// Turns values into their record form.
struct Encoder<'a, 'f> {
    defaults: &'a Defaults,
    file: &'f mut dyn FnMut(&[&str], &Path) -> Option<FileRef>,
}

impl Encoder<'_, '_> {
    /// The JSON form of `value`, found at the attribute `keys` below the
    /// package, or `None` for a path that `file` could not resolve.
    fn encode(&mut self, value: &Value, keys: &[&str]) -> Option<Json> {
        let defaults = self.defaults;
        Some(match value {
            Value::None => Json::Null,
            Value::Bool(b) => Json::from(*b),
            Value::Int(i) => Json::from(*i),
            Value::Float(f) => Json::from(*f),
            Value::Str(s) => Json::from(s.as_str()),
            Value::Symbol { text, .. } => Json::from(text.as_str()),
            Value::Ref(label) => Json::from(label.as_str()),
            Value::Path { root, rel } => {
                let found = (self.file)(keys, &root.join(rel))?;
                let mut out = Map::new();
                out.insert("path".to_owned(), Json::from(found.path));
                out.insert("blake3".to_owned(), Json::from(found.blake3.to_string()));
                Json::Object(out)
            }
            Value::List(items) => Json::Array(self.items(items, keys)?),
            Value::Set(items) => {
                let mut items = self.items(items, keys)?;
                items.sort_by_cached_key(|item| item.to_string());
                Json::Array(items)
            }
            Value::Map(entries) => Json::Object(self.fields(entries, keys, None, &[])?),
            Value::Struct { name, fields } => {
                let left_out: &[&str] = match name.as_str() {
                    "Package" => &OPERATIONS,
                    "Source" => &["url"],
                    _ => &[],
                };
                let defaults = defaults.structs.get(name);
                Json::Object(self.fields(fields, keys, defaults, left_out)?)
            }
            Value::Variant {
                name, fields: None, ..
            } => Json::from(name.as_str()),
            Value::Variant {
                ty,
                name,
                fields: Some(fields),
            } => {
                let mut path = keys.to_vec();
                path.push(name.as_str());
                if ty == BUILD {
                    let defaults = defaults.styles.get(name);
                    let mut out = self.fields(fields, &path, defaults, &[])?;
                    out.insert("style".to_owned(), Json::from(name.as_str()));
                    Json::Object(out)
                } else {
                    let mut out = Map::new();
                    let payload = self.fields(fields, &path, None, &[])?;
                    out.insert(name.clone(), Json::Object(payload));
                    Json::Object(out)
                }
            }
        })
    }

    /// The elements of a list or set, each at its position below `keys`.
    fn items(&mut self, items: &[Value], keys: &[&str]) -> Option<Vec<Json>> {
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let at = i.to_string();
            let mut path = keys.to_vec();
            path.push(at.as_str());
            out.push(self.encode(item, &path)?);
        }
        Some(out)
    }

    /// The entries of a map or the fields of a struct or payload, each
    /// below `keys`, without those that equal their entry in `defaults`
    /// and those that `left_out` names.
    fn fields(
        &mut self,
        entries: &[(String, Value)],
        keys: &[&str],
        defaults: Option<&BTreeMap<String, Value>>,
        left_out: &[&str],
    ) -> Option<Map<String, Json>> {
        let mut out = Map::new();
        for (key, value) in entries {
            if left_out.contains(&key.as_str()) || defaults.and_then(|d| d.get(key)) == Some(value)
            {
                continue;
            }
            let mut path = keys.to_vec();
            path.push(key.as_str());
            out.insert(key.clone(), self.encode(value, &path)?);
        }
        Some(out)
    }
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
