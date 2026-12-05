//! The package options of the enabled repositories.
//!
//! The indexes of the enabled repositories record the options every
//! recipe declares. This module renders their declarations as the Stav
//! source of the `PackageOptions` prelude module, so that
//! `package.<name>.<option>` is an ordinary, type checked attribute with
//! the usual suggestions for typos.

use std::collections::{BTreeMap, BTreeSet};

use laft_core::{Name, OptionValue, is_valid_name};
use laft_index::OptionType;
use stav::{AttrPath, Evaluated, Priority, Value};

use crate::{FixedSetting, IndexOptions, OptionValues, View};

/// The name of the generated module in diagnostics.
pub(crate) const MODULE_NAME: &str = "<prelude>/package-options.stav";

/// The head of the generated module.
const HEADER: &str = "\
# The package options of the enabled repositories, rendered from the
# `options` members of their indexes. This module is generated on every
# run and is not part of the configuration.
";

/// One rendered option of one package.
struct Rendered {
    field: String,
    ty: String,
    default: String,
    doc: String,
    sum: Option<String>,
}

/// Renders the Stav source of the `PackageOptions` module.
///
/// As [`render`], but without the notes about what is left out, for
/// readers that describe the module instead of loading a configuration
/// against it.
pub(crate) fn module(options: &IndexOptions) -> String {
    render(options).0
}

/// Renders the Stav source of the `PackageOptions` module, with one note
/// per package or option the module leaves out, and why.
///
/// Every package whose declarations the indexes publish gets one struct
/// of options, one sum type per tag option, and a field in
/// `PackageOptions` that defaults to the declared defaults. Packages and
/// options whose name cannot be a field of a struct, because it is a
/// keyword or does not lex as one name, are left out, and so are options
/// with a tag that cannot be a variant. The indexes record no declared
/// sum-type names, so every generated type is named after the package and
/// the option, `<Pascal_pkg>_<Pascal_opt>`, instead of the name the
/// recipe gave it.
pub(crate) fn render(options: &IndexOptions) -> (String, Vec<String>) {
    let mut out = String::from(HEADER);
    let mut notes = Vec::new();
    let mut used = BTreeSet::new();
    used.insert("PackageOptions".to_owned());
    let mut fields = Vec::new();
    for (name, decls) in &options.options {
        let Some(field) = field_name(name.as_str()) else {
            notes.push(format!(
                "the options of package {name} are left out: {}",
                omitted(name.as_str())
            ));
            continue;
        };
        let prefix = fresh(&pascal(name.as_str()), &mut used);
        let struct_name = fresh(&format!("{prefix}_Options"), &mut used);
        let mut own = Vec::new();
        for decl in decls {
            let Some(option) = field_name(&decl.name) else {
                notes.push(format!(
                    "the option {} of package {name} is left out: {}",
                    decl.name,
                    omitted(&decl.name)
                ));
                continue;
            };
            let (ty, sum) = match &decl.kind {
                OptionType::Bool(_) => ("Bool".to_owned(), None),
                OptionType::Tags(tags) => {
                    if let Some(tag) = tags.iter().find(|t| !valid_tag(t)) {
                        notes.push(format!(
                            "the option {} of package {name} is left out: the tag {tag} cannot \
                             be a variant of the generated sum type",
                            decl.name
                        ));
                        continue;
                    }
                    let ty = fresh(&format!("{prefix}_{}", pascal(&decl.name)), &mut used);
                    let sum = format!(
                        "\n## The values of the option {option}.\ntype {ty} = {}\n",
                        tags.join(" | ")
                    );
                    (ty, Some(sum))
                }
            };
            own.push(Rendered {
                field: option.to_owned(),
                ty,
                default: value(&decl.default),
                doc: doc(&decl.doc, &decl.name),
                sum,
            });
        }
        if own.is_empty() {
            continue;
        }
        let width = own.iter().map(|o| o.field.len()).max().unwrap_or_default();
        let mut body = String::new();
        for option in &own {
            if let Some(sum) = &option.sum {
                out.push_str(sum);
            }
            let pad = " ".repeat(width - option.field.len());
            body.push_str(&format!(
                "  ## {}\n  {}: {}{} = {}\n",
                option.doc, option.field, pad, option.ty, option.default
            ));
        }
        out.push_str(&format!(
            "\n## The options of {name}.\nstruct {struct_name} {{\n{body}}}\n"
        ));
        fields.push(format!(
            "  ## The options of {name}.\n  {field}: {struct_name} = {struct_name} {{}}\n"
        ));
    }
    if fields.is_empty() {
        out.push_str("\n## No package declares options.\nstruct PackageOptions {}\n");
        return (out, notes);
    }
    out.push_str("\n## The package options, by package name.\nstruct PackageOptions {\n");
    for field in &fields {
        out.push_str(field);
    }
    out.push_str("}\n");
    (out, notes)
}

/// Why a name cannot be a field of a generated struct.
fn omitted(name: &str) -> String {
    if is_keyword(name) {
        format!("{name} is a Stav keyword")
    } else {
        format!("{name} does not lex as one field name")
    }
}

/// Whether the Stav grammar reserves `name` as a keyword.
fn is_keyword(name: &str) -> bool {
    const KEYWORDS: [&str; 19] = [
        "let", "fn", "struct", "type", "match", "if", "else", "for", "in", "import", "include",
        "as", "part", "self", "true", "false", "none", "where", "block",
    ];
    KEYWORDS.contains(&name)
}

/// Whether `tag` can be a variant of a generated sum type.
fn valid_tag(tag: &str) -> bool {
    is_valid_name(tag) && field_name(tag).is_some()
}

/// The doc comment of a declaration: its first line, without trailing
/// whitespace, or the option name when the declaration has none.
fn doc(doc: &str, option: &str) -> String {
    let line = doc.lines().next().unwrap_or_default().trim_end();
    if line.is_empty() {
        option.to_owned()
    } else {
        line.to_owned()
    }
}

/// The Stav text of a declared default.
fn value(default: &OptionValue) -> String {
    match default {
        OptionValue::Bool(true) => "true".to_owned(),
        OptionValue::Bool(false) => "false".to_owned(),
        OptionValue::Tag(tag) => tag.clone(),
    }
}

/// The name as a field of a struct, when it lexes as one plain lowercase
/// stav identifier that is no keyword.
fn field_name(name: &str) -> Option<&str> {
    let bytes = name.as_bytes();
    let ident = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    if bytes.is_empty() || !bytes[0].is_ascii_lowercase() || is_keyword(name) {
        return None;
    }
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'-' if bytes.get(i + 1).is_some_and(|n| ident(*n)) => {}
            b'-' => return None,
            b'.' if bytes.get(i + 1).is_some_and(u8::is_ascii_digit) => {}
            b'.' => return None,
            _ if ident(b) => {}
            _ => return None,
        }
    }
    Some(name)
}

/// The name as part of a generated type name: every boundary starts a
/// new word, and a `.` and the digit after it are dropped.
fn pascal(name: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            if upper {
                out.extend(c.to_uppercase());
                upper = false;
            } else {
                out.push(c);
            }
        } else {
            upper = true;
        }
    }
    out
}

/// Returns `base`, or `base_2`, `base_3` and so on, so that no two
/// generated types share a name.
fn fresh(base: &str, used: &mut BTreeSet<String>) -> String {
    let mut n = 1;
    loop {
        let candidate = if n == 1 {
            base.to_owned()
        } else {
            format!("{base}_{n}")
        };
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
#[path = "options_tests.rs"]
mod tests;

const SYSTEM_PACKAGE: [&str; 2] = ["system", "package"];

/// The effective package option values for the system view.
pub(crate) fn system_values(
    checked: &stav::Checked,
    evaluated: &Evaluated,
    options: &IndexOptions,
) -> OptionValues {
    complete(contributions(checked, evaluated, &SYSTEM_PACKAGE), options)
}

/// The option values each view resolves with, by view name, the system
/// view included.
///
/// A value written plainly or with `force(...)`, in the system or in a
/// view, is fixed. A value written with `default(...)` is preferred, over
/// the values of the profiles and the declared defaults. A view that
/// inherits from the system starts from its contributions, and its own
/// values merge over them: a plain value of the view overrides a fixed
/// value of the system, and a `default(...)` of the view overrides a
/// preferred value of the system unless the system fixed the option.
pub(crate) fn values(
    checked: &stav::Checked,
    evaluated: &Evaluated,
    options: &IndexOptions,
    views: &BTreeMap<Name, View>,
) -> BTreeMap<Name, OptionValues> {
    let system = contributions(checked, evaluated, &SYSTEM_PACKAGE);
    let system_name = "system".parse::<Name>().expect("a valid name");
    let mut out = BTreeMap::new();
    out.insert(system_name, complete(system.clone(), options));
    for name in views.keys() {
        let mut merged = system.clone();
        let own = contributions(
            checked,
            evaluated,
            &["system", "views", name.as_str(), "package"],
        );
        merged.merge_over(own);
        out.insert(name.clone(), complete(merged, options));
    }
    out
}

/// The contributions of one `package` block, before the profiles and the
/// declared defaults.
#[derive(Debug, Default, Clone)]
struct Contributions {
    fixed: BTreeMap<Name, BTreeMap<String, FixedSetting>>,
    preferred: BTreeMap<Name, BTreeMap<String, OptionValue>>,
}

impl Contributions {
    /// Merges the contributions of a view over these.
    fn merge_over(&mut self, over: Contributions) {
        for (pkg, values) in over.fixed {
            let entry = self.fixed.entry(pkg.clone()).or_default();
            for (opt, value) in values {
                if let Some(preferred) = self.preferred.get_mut(&pkg) {
                    preferred.remove(&opt);
                }
                entry.insert(opt, value);
            }
        }
        for (pkg, values) in over.preferred {
            let entry = self.preferred.entry(pkg.clone()).or_default();
            let fixed = self.fixed.get(&pkg);
            for (opt, value) in values {
                if !fixed.is_some_and(|f| f.contains_key(&opt)) {
                    entry.insert(opt, value);
                }
            }
        }
    }
}

/// Reads the contributions of the `package` block at `path`.
fn contributions(checked: &stav::Checked, evaluated: &Evaluated, path: &[&str]) -> Contributions {
    let mut out = Contributions::default();
    let Ok(Value::Struct { fields, .. }) = evaluated.value_at(&AttrPath::new(path.iter().copied()))
    else {
        return out;
    };
    for (pkg, value) in fields {
        let Ok(pkg) = pkg.parse::<Name>() else {
            continue;
        };
        for (opt, option) in option_values(value) {
            let mut keys: Vec<&str> = path.to_vec();
            keys.push(pkg.as_str());
            keys.push(opt.as_str());
            let at = AttrPath::new(keys);
            match evaluated.priority(&at) {
                Some(Priority::Plain | Priority::Force) => {
                    let origin = origin_of(checked, evaluated, &at).unwrap_or_default();
                    out.fixed.entry(pkg.clone()).or_default().insert(
                        opt,
                        FixedSetting {
                            value: option,
                            origin,
                        },
                    );
                }
                Some(Priority::Default) => {
                    out.preferred
                        .entry(pkg.clone())
                        .or_default()
                        .insert(opt, option);
                }
                _ => {}
            }
        }
    }
    out
}

/// The option values of one package, as the evaluated struct holds them.
fn option_values(value: &Value) -> BTreeMap<String, OptionValue> {
    let Value::Struct { fields, .. } = value else {
        return BTreeMap::new();
    };
    fields
        .iter()
        .filter_map(|(name, value)| {
            let found = match value {
                Value::Bool(b) => OptionValue::Bool(*b),
                Value::Variant {
                    name, fields: None, ..
                } => OptionValue::Tag(name.clone()),
                _ => return None,
            };
            Some((name.clone(), found))
        })
        .collect()
}

/// Where the attribute at `path` was set, as `file:line:column`.
fn origin_of(checked: &stav::Checked, evaluated: &Evaluated, path: &AttrPath) -> Option<String> {
    let span = *evaluated.spans(path).first()?;
    let name = checked
        .files()
        .find(|(id, _)| *id == span.file)?
        .1
        .to_owned();
    let source = checked.source(span.file)?;
    let before = &source.as_bytes()[..span.span.start];
    let line = 1 + before.iter().filter(|&&b| b == b'\n').count();
    let line_start = before
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |i| i + 1);
    let col = source[line_start..span.span.start].chars().count() + 1;
    Some(format!("{name}:{line}:{col}"))
}

/// Adds the values of the profiles and the declared defaults to the
/// preferences, and yields the values the resolver works with.
fn complete(contributions: Contributions, options: &IndexOptions) -> OptionValues {
    let mut contributions = contributions;
    for (pkg, values) in &options.profile {
        let entry = contributions.preferred.entry(pkg.clone()).or_default();
        for (opt, value) in values {
            entry.entry(opt.clone()).or_insert_with(|| value.clone());
        }
    }
    for (pkg, decls) in &options.options {
        let entry = contributions.preferred.entry(pkg.clone()).or_default();
        for decl in decls {
            entry
                .entry(decl.name.clone())
                .or_insert_with(|| decl.default.clone());
        }
    }
    OptionValues {
        fixed: contributions.fixed,
        preferred: contributions.preferred,
    }
}
