use serde_json::json;

use super::*;

fn prelude() -> SchemaIndex {
    crate::schema(&crate::IndexOptions::default()).expect("the prelude checks")
}

#[test]
fn secrecy_follows_annotations_instead_of_field_names() {
    let mut schema = prelude();
    let user = schema
        .structs
        .iter_mut()
        .find(|s| s.name == "User")
        .expect("User");
    for field in &mut user.fields {
        field.doc = if field.name == "description" {
            Some("A credential.\n  @secret  \nNever publish it.".to_owned())
        } else {
            None
        };
    }
    let mut value = json!({"users": {"accounts": {"alice": {
        "description": "$6$synthetic$description",
        "password_hash": "$6$synthetic$unannotated"
    }}}});
    redact_secrets(&mut value, &schema);
    assert_eq!(
        value["users"]["accounts"]["alice"]["description"],
        SECRET_MARKER
    );
    assert_eq!(
        value["users"]["accounts"]["alice"]["password_hash"],
        "$6$synthetic$unannotated"
    );
}

#[test]
fn annotation_is_a_standalone_doc_line() {
    let mut schema = prelude();
    let user = schema
        .structs
        .iter_mut()
        .find(|s| s.name == "User")
        .expect("User");
    let field = user
        .fields
        .iter_mut()
        .find(|f| f.name == "password_hash")
        .expect("hash");
    field.doc = Some("Not an @secret annotation.\n@secretly\n@secret extra".to_owned());
    let value =
        json!({"users": {"accounts": {"alice": {"password_hash": "$6$synthetic$visible"}}}});
    assert!(secret_paths(&value, &schema).is_empty());
}

#[test]
fn concrete_paths_follow_nested_options_maps_lists_and_sets() {
    let mut schema = prelude();
    let system = schema
        .structs
        .iter_mut()
        .find(|s| s.name == "System")
        .expect("System");
    let mut nested = system.fields[0].clone();
    nested.name = "nested".to_owned();
    nested.ty = "Option<Map<Str where nonEmpty, List<Set<User>>>>".to_owned();
    system.fields = vec![nested];
    let mut value = json!({"nested": {"a.b/c~d": [[
        {"password_hash": "$6$synthetic$first"},
        {"password_hash": null},
        {"description": "no secret field"}
    ]]}});
    let expected = [
        vec!["nested", "a.b/c~d", "0", "0", "password_hash"],
        vec!["nested", "a.b/c~d", "0", "1", "password_hash"],
    ]
    .into_iter()
    .map(|path| path.into_iter().map(str::to_owned).collect())
    .collect();
    assert_eq!(secret_paths(&value, &schema), expected);
    redact_secrets(&mut value, &schema);
    assert_eq!(
        value["nested"]["a.b/c~d"][0][0]["password_hash"],
        SECRET_MARKER
    );
    assert!(value["nested"]["a.b/c~d"][0][1]["password_hash"].is_null());
    let once = value.clone();
    redact_secrets(&mut value, &schema);
    assert_eq!(value, once);
}

#[test]
fn annotations_cover_containers_without_descendant_paths() {
    let mut schema = prelude();
    let system = schema
        .structs
        .iter_mut()
        .find(|s| s.name == "System")
        .expect("System");
    system
        .fields
        .iter_mut()
        .find(|f| f.name == "users")
        .expect("users")
        .doc = Some("@secret".to_owned());
    let mut value =
        json!({"users": {"accounts": {"root": {"password_hash": "$6$synthetic$container"}}}});
    assert_eq!(
        secret_paths(&value, &schema),
        BTreeSet::from([vec!["users".to_owned()]])
    );
    redact_secrets(&mut value, &schema);
    assert_eq!(value, json!({"users": SECRET_MARKER}));
}

#[test]
fn unknown_fields_and_untyped_data_are_outside_secret_paths() {
    let schema = prelude();
    let hash = "$6$synthetic$not-value-tracked";
    let mut value = json!({
        "users": {"accounts": {"root": {
            "password_hash": hash,
            "description": hash,
            "unknown": {"password_hash": hash}
        }}},
        "files": {"/etc/example.json": {"json": {"password_hash": hash}}},
        "other": {"users": {"accounts": {"root": {"password_hash": hash}}}}
    });
    let mut expected = value.clone();
    expected["users"]["accounts"]["root"]["password_hash"] = json!(SECRET_MARKER);
    redact_secrets(&mut value, &schema);
    assert_eq!(value, expected);
}

#[test]
fn incomplete_and_wrongly_typed_historical_values_are_safe() {
    let schema = prelude();
    for mut value in [
        Value::Null,
        json!([]),
        json!({}),
        json!({"users": []}),
        json!({"users": {"accounts": null}}),
    ] {
        let original = value.clone();
        redact_secrets(&mut value, &schema);
        assert_eq!(value, original);
    }
    let mut value =
        json!({"users": {"accounts": {"root": {"password_hash": {"unexpected": true}}}}});
    redact_secrets(&mut value, &schema);
    assert_eq!(
        value["users"]["accounts"]["root"]["password_hash"],
        SECRET_MARKER
    );
}

#[test]
fn checked_redaction_rejects_malformed_secret_ancestors_without_mutation() {
    let schema = prelude();
    for mut value in [
        json!([{"password_hash": "$6$synthetic$root-array"}]),
        json!({"users": [{"password_hash": "$6$synthetic$users-array"}]}),
        json!({"users": {"accounts": [{"password_hash": "$6$synthetic$accounts-array"}]}}),
        json!({"users": {"accounts": {"root": null}}}),
        json!({"users": {"accounts": {"root": "$6$synthetic$account-string"}}}),
        json!({"users": {"accounts": {
            "a": {"password_hash": "$6$synthetic$before-failure"},
            "$6$synthetic$private-key": []
        }}}),
    ] {
        let original = value.clone();
        let error = redact_secrets_checked(&mut value, &schema).expect_err("invalid container");
        assert_eq!(error, "invalid configuration container on a secret path");
        assert_eq!(value, original);
    }
}

#[test]
fn checked_redaction_treats_annotated_values_as_opaque_secrets() {
    let schema = prelude();
    for secret in [
        json!({"unexpected": "$6$synthetic$object"}),
        json!(["$6$synthetic$array"]),
        json!(false),
        json!(42),
        Value::Null,
    ] {
        let mut value = json!({"users": {"accounts": {"root": {"password_hash": secret}}}});
        redact_secrets_checked(&mut value, &schema)
            .expect("the whole annotated field is safe to redact");
        assert_eq!(
            value["users"]["accounts"]["root"]["password_hash"],
            if secret.is_null() {
                Value::Null
            } else {
                json!(SECRET_MARKER)
            }
        );
    }
}

#[test]
fn checked_redaction_validates_nested_struct_option_map_list_and_set_shapes() {
    let mut schema = prelude();
    let system = schema
        .structs
        .iter_mut()
        .find(|s| s.name == "System")
        .expect("System");
    let mut nested = system.fields[0].clone();
    nested.name = "nested".to_owned();
    nested.ty = "Option<Map<Str, List<Set<Option<User>>>>>".to_owned();
    system.fields = vec![nested];
    for mut value in [
        json!({}),
        json!({"nested": null}),
        json!({"nested": {}}),
        json!({"nested": {"key": []}}),
        json!({"nested": {"key": [[null, {}, {"password_hash": null}]]}}),
    ] {
        let original = value.clone();
        redact_secrets_checked(&mut value, &schema).expect("partial containers and absent options");
        assert_eq!(value, original);
    }
    for mut value in [
        json!({"nested": []}),
        json!({"nested": {"key": {}}}),
        json!({"nested": {"key": [null]}}),
        json!({"nested": {"key": [["$6$synthetic$wrong-user-shape"]]}}),
    ] {
        let original = value.clone();
        assert!(redact_secrets_checked(&mut value, &schema).is_err());
        assert_eq!(value, original);
    }
    let mut value = json!({"nested": {"key": [[{"password_hash": "$6$synthetic$nested"}]]}});
    redact_secrets_checked(&mut value, &schema).expect("valid nesting");
    assert_eq!(value["nested"]["key"][0][0]["password_hash"], SECRET_MARKER);
}

#[test]
fn checked_redaction_leaves_unrelated_opaque_and_unfamiliar_fields_outside_the_boundary() {
    let schema = prelude();
    let mut value = json!({
        "hostname": {"unexpected": true},
        "files": ["$6$synthetic$opaque"],
        "unfamiliar": {"password_hash": "$6$synthetic$unknown"},
        "users": {"groups": false, "accounts": {"root": {"description": []}}}
    });
    let original = value.clone();
    redact_secrets_checked(&mut value, &schema).expect("only secret ancestors are checked");
    assert_eq!(value, original);
    let mut schema = schema;
    for structure in &mut schema.structs {
        for field in &mut structure.fields {
            field.doc = None;
        }
    }
    let mut value = json!(["an opaque record with no schema secrets"]);
    let original = value.clone();
    redact_secrets_checked(&mut value, &schema).expect("no possible secret path");
    assert_eq!(value, original);
}

#[test]
fn checked_redaction_handles_recursive_schema_reachability() {
    let mut schema = prelude();
    let system = schema
        .structs
        .iter_mut()
        .find(|s| s.name == "System")
        .expect("System");
    let mut recursive = system.fields[0].clone();
    recursive.name = "child".to_owned();
    recursive.ty = "Option<System>".to_owned();
    system.fields.push(recursive);
    let mut value = json!({"child": {"child": null, "users": {"accounts": {
        "root": {"password_hash": "$6$synthetic$recursive"}
    }}}});
    redact_secrets_checked(&mut value, &schema).expect("finite recursive value");
    assert_eq!(
        value["child"]["users"]["accounts"]["root"]["password_hash"],
        SECRET_MARKER
    );
    let mut value = json!({"child": {"child": []}});
    let original = value.clone();
    assert!(redact_secrets_checked(&mut value, &schema).is_err());
    assert_eq!(value, original);
}
