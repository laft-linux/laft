//! Schema annotations that keep secrets out of public configuration records.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use stav::{SchemaField, SchemaIndex, ast};

/// The public representation of a present secret. An absent secret remains null.
pub const SECRET_MARKER: &str = "<secret>";

/// Replaces present secrets in a system configuration with [`SECRET_MARKER`].
///
/// Secrecy comes from a standalone `@secret` line in a schema field's doc
/// comment. Traversal starts at `System`, relative to the root of `config.json`,
/// and follows declared structs, options, maps, lists and sets. Unknown fields,
/// untyped data and references are not traversed. Null remains null. The input
/// need not be a complete or valid configuration, so historical records can be
/// redacted without evaluating their sources.
///
/// This is path-based redaction, not value tracking. Copying a secret into an
/// unannotated field does not make that field secret. Malformed containers are
/// skipped. Use [`redact_secrets_checked`] before publishing historical records.
///
/// # Examples
///
/// ```
/// let schema = laft_config::schema(&laft_config::IndexOptions::default())
///     .expect("the prelude checks");
/// let mut value = serde_json::json!({
///     "users": { "accounts": { "root": { "password_hash": "$6$synthetic" } } }
/// });
/// laft_config::redact_secrets(&mut value, &schema);
/// assert_eq!(value["users"]["accounts"]["root"]["password_hash"], "<secret>");
/// ```
pub fn redact_secrets(value: &mut Value, schema: &SchemaIndex) {
    for path in secret_paths(value, schema) {
        let field = path.iter().try_fold(&mut *value, |value, key| match value {
            Value::Object(fields) => fields.get_mut(key),
            Value::Array(items) => key.parse::<usize>().ok().and_then(|i| items.get_mut(i)),
            _ => None,
        });
        if let Some(field) = field
            && !field.is_null()
        {
            *field = Value::String(SECRET_MARKER.to_owned());
        }
    }
}

/// Redacts historical configuration records after checking secret containers.
///
/// Unlike [`redact_secrets`], this rejects malformed container ancestors of
/// schema-annotated secrets rather than silently skipping them. Missing fields
/// and null options are allowed. Directly annotated fields are redacted in their
/// entirety regardless of their value's shape, with null remaining null.
/// Containers that cannot lead to a declared secret, unknown fields and untyped
/// data remain outside this check. This does not validate the configuration as a
/// whole or track secret values copied into unannotated fields.
///
/// # Errors
///
/// Returns a generic error without paths or values if a container on a possible
/// secret path has the wrong JSON shape. The input is unchanged on failure.
///
/// # Examples
///
/// ```
/// let schema = laft_config::schema(&laft_config::IndexOptions::default())
///     .expect("the prelude checks");
/// let mut value = serde_json::json!({"users": {"accounts": []}});
/// assert!(laft_config::redact_secrets_checked(&mut value, &schema).is_err());
/// ```
pub fn redact_secrets_checked(value: &mut Value, schema: &SchemaIndex) -> Result<(), String> {
    let structs = schema_fields(schema);
    let mut secrets = BTreeSet::new();
    loop {
        let mut changed = false;
        for (&name, fields) in &structs {
            if fields
                .iter()
                .any(|field| field.secret || can_reach_secret(&field.shape, &secrets))
            {
                changed |= secrets.insert(name);
            }
        }
        if !changed {
            break;
        }
    }
    check_containers(
        value,
        &Shape::Named("System".to_owned()),
        &structs,
        &secrets,
    )
    .map_err(|()| "invalid configuration container on a secret path".to_owned())?;
    redact_secrets(value, schema);
    Ok(())
}

/// Returns concrete secret paths present in a system configuration.
///
/// Paths are component vectors relative to `config.json`, without a `system`
/// prefix. Map keys remain single components even when they contain dots or
/// slashes. Array positions are decimal components. Present null fields are
/// included, while missing fields are not. An annotated container contributes
/// its own path, not paths into its contents.
///
/// The same schema traversal as [`redact_secrets`] is used. Call this on both
/// sides of a historical diff before redaction to recognize changed secrets
/// without displaying their values. An annotation applies to the entire subtree
/// at its path, so callers must also treat descendants as secret.
pub fn secret_paths(value: &Value, schema: &SchemaIndex) -> BTreeSet<Vec<String>> {
    let structs = schema_fields(schema);
    let mut paths = BTreeSet::new();
    walk(
        value,
        &Shape::Named("System".to_owned()),
        &structs,
        &mut Vec::new(),
        &mut paths,
    );
    paths
}

fn schema_fields(schema: &SchemaIndex) -> BTreeMap<&str, Vec<Field>> {
    schema
        .structs
        .iter()
        .map(|s| {
            let fields = s
                .fields
                .iter()
                .map(|f| Field {
                    name: f.name.clone(),
                    secret: is_secret(f),
                    shape: shape(&f.ty),
                })
                .collect();
            (s.name.as_str(), fields)
        })
        .collect()
}

fn can_reach_secret(shape: &Shape, secrets: &BTreeSet<&str>) -> bool {
    match shape {
        Shape::Named(name) => secrets.contains(name.as_str()),
        Shape::Option(inner) | Shape::Map(inner) | Shape::Sequence(inner) => {
            can_reach_secret(inner, secrets)
        }
        Shape::Leaf => false,
    }
}

fn check_containers(
    value: &Value,
    shape: &Shape,
    structs: &BTreeMap<&str, Vec<Field>>,
    secrets: &BTreeSet<&str>,
) -> Result<(), ()> {
    if !can_reach_secret(shape, secrets) {
        return Ok(());
    }
    match shape {
        Shape::Named(name) => {
            let object = value.as_object().ok_or(())?;
            if let Some(fields) = structs.get(name.as_str()) {
                for field in fields {
                    if !field.secret
                        && let Some(value) = object.get(&field.name)
                    {
                        check_containers(value, &field.shape, structs, secrets)?;
                    }
                }
            }
        }
        Shape::Option(inner) => {
            if !value.is_null() {
                check_containers(value, inner, structs, secrets)?;
            }
        }
        Shape::Map(inner) => {
            for value in value.as_object().ok_or(())?.values() {
                check_containers(value, inner, structs, secrets)?;
            }
        }
        Shape::Sequence(inner) => {
            for value in value.as_array().ok_or(())? {
                check_containers(value, inner, structs, secrets)?;
            }
        }
        Shape::Leaf => {}
    }
    Ok(())
}

fn is_secret(field: &SchemaField) -> bool {
    field
        .doc
        .as_deref()
        .is_some_and(|doc| doc.lines().any(|line| line.trim() == "@secret"))
}

struct Field {
    name: String,
    secret: bool,
    shape: Shape,
}

enum Shape {
    Named(String),
    Option(Box<Shape>),
    Map(Box<Shape>),
    Sequence(Box<Shape>),
    Leaf,
}

fn shape(ty: &str) -> Shape {
    let parsed = stav::parse(&format!("struct Redaction {{ value: {ty} }}\n"));
    let Some(ast::Item::Struct(decl)) = parsed.file().items().next() else {
        return Shape::Leaf;
    };
    decl.fields()
        .next()
        .and_then(|field| field.ty())
        .map_or(Shape::Leaf, type_shape)
}

fn type_shape(ty: ast::Type<'_>) -> Shape {
    let named = match ty {
        ast::Type::Named(named) => named,
        ast::Type::Refined(refined) => return refined.base().map_or(Shape::Leaf, type_shape),
        ast::Type::Fn(_) => return Shape::Leaf,
    };
    let Some(path) = named.path() else {
        return Shape::Leaf;
    };
    let name = path
        .segments()
        .map(|s| s.text())
        .collect::<Vec<_>>()
        .join(".");
    let mut args = named.args();
    match name.as_str() {
        "Option" => Shape::Option(Box::new(args.next().map_or(Shape::Leaf, type_shape))),
        "Map" => Shape::Map(Box::new(args.nth(1).map_or(Shape::Leaf, type_shape))),
        "List" | "Set" => Shape::Sequence(Box::new(args.next().map_or(Shape::Leaf, type_shape))),
        "Ref" => Shape::Leaf,
        _ => Shape::Named(name),
    }
}

fn walk(
    value: &Value,
    shape: &Shape,
    structs: &BTreeMap<&str, Vec<Field>>,
    path: &mut Vec<String>,
    paths: &mut BTreeSet<Vec<String>>,
) {
    match (shape, value) {
        (Shape::Named(name), Value::Object(object)) => {
            let Some(fields) = structs.get(name.as_str()) else {
                return;
            };
            for field in fields {
                let Some(value) = object.get(&field.name) else {
                    continue;
                };
                path.push(field.name.clone());
                if field.secret {
                    paths.insert(path.clone());
                } else {
                    walk(value, &field.shape, structs, path, paths);
                }
                path.pop();
            }
        }
        (Shape::Option(inner), _) if !value.is_null() => walk(value, inner, structs, path, paths),
        (Shape::Map(inner), Value::Object(object)) => {
            for (key, value) in object {
                path.push(key.clone());
                walk(value, inner, structs, path, paths);
                path.pop();
            }
        }
        (Shape::Sequence(inner), Value::Array(items)) => {
            for (index, value) in items.iter().enumerate() {
                path.push(index.to_string());
                walk(value, inner, structs, path, paths);
                path.pop();
            }
        }
        _ => {}
    }
}

/// Redacts a cloned system value before Stav's lossless canonical rendering.
pub(crate) fn redact_evaluated(value: &mut stav::Value, schema: &SchemaIndex) {
    for path in secret_paths(&structure(value), schema) {
        let field = path.iter().try_fold(&mut *value, |value, key| match value {
            stav::Value::Struct { fields, .. } | stav::Value::Map(fields) => fields
                .iter_mut()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            stav::Value::List(items) | stav::Value::Set(items) => {
                key.parse::<usize>().ok().and_then(|i| items.get_mut(i))
            }
            _ => None,
        });
        if let Some(field) = field
            && *field != stav::Value::None
        {
            *field = stav::Value::Str(SECRET_MARKER.to_owned());
        }
    }
}

/// Only container structure is needed for paths. Keeping scalar values in Stav
/// preserves integers that cannot round trip through floating-point JSON.
fn structure(value: &stav::Value) -> Value {
    match value {
        stav::Value::Struct { fields, .. } | stav::Value::Map(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, value)| (name.clone(), structure(value)))
                .collect(),
        ),
        stav::Value::List(items) | stav::Value::Set(items) => {
            Value::Array(items.iter().map(structure).collect())
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
