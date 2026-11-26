//! Public configuration records redact schema secrets but keep private accounts.

mod support;

use laft_config::{SECRET_MARKER, redact_secrets, secret_paths};
use serde_json::{Value, json};

#[test]
fn loaded_public_json_redacts_hashes_and_retains_private_account_values() {
    let first = "$6$synthetic$first-hash";
    let second = "$y$synthetic$second-hash";
    let loaded = support::load_body(&format!(
        r#"
        users {{
          user root {{ password_hash = "{first}" }}
          user alice {{ password_hash = "{second}" }}
          user bob {{ password_file = "/etc/laft/secrets/bob" }}
        }}
        "#
    ))
    .expect("valid accounts");
    let public: Value = serde_json::from_slice(&loaded.value).expect("public JSON");
    let accounts = &public["users"]["accounts"];
    assert_eq!(accounts["root"]["password_hash"], SECRET_MARKER);
    assert_eq!(accounts["alice"]["password_hash"], SECRET_MARKER);
    assert!(accounts["bob"]["password_hash"].is_null());
    assert_eq!(accounts["bob"]["password_file"], "/etc/laft/secrets/bob");
    let text = std::str::from_utf8(&loaded.value).expect("UTF-8");
    assert!(!text.contains(first));
    assert!(!text.contains(second));
    assert_eq!(
        loaded.config.etc.users.accounts["root"]
            .password_hash
            .as_deref(),
        Some(first)
    );
    assert_eq!(
        loaded.config.etc.users.accounts["alice"]
            .password_hash
            .as_deref(),
        Some(second)
    );
    assert_eq!(
        loaded.value,
        laft_core::to_canonical_json(&public).expect("canonical JSON")
    );
}

#[test]
fn changing_only_a_hash_does_not_change_the_public_record() {
    let first =
        support::load_body(r#"users { user root { password_hash = "$6$synthetic$before" } }"#)
            .expect("valid first hash");
    let second =
        support::load_body(r#"users { user root { password_hash = "$6$synthetic$after" } }"#)
            .expect("valid second hash");
    assert_eq!(first.value, second.value);
    assert_ne!(
        first.config.etc.users.accounts["root"].password_hash,
        second.config.etc.users.accounts["root"].password_hash
    );
}

#[test]
fn legacy_redaction_is_schema_derived_and_preserves_null() {
    let schema = laft_config::schema(&support::no_options()).expect("schema");
    let mut legacy = json!({"users": {"accounts": {
        "root": {"password_hash": "$6$synthetic$legacy"},
        "locked": {"password_hash": "!"},
        "none": {"password_hash": null},
        "absent": {"password_file": "/etc/laft/secrets/hash"}
    }}});
    let paths = secret_paths(&legacy, &schema);
    assert_eq!(paths.len(), 3);
    for user in ["root", "locked", "none"] {
        assert!(
            paths.contains(
                ["users", "accounts", user, "password_hash"]
                    .map(str::to_owned)
                    .as_slice()
            )
        );
    }
    redact_secrets(&mut legacy, &schema);
    assert_eq!(
        legacy["users"]["accounts"]["root"]["password_hash"],
        SECRET_MARKER
    );
    assert_eq!(
        legacy["users"]["accounts"]["locked"]["password_hash"],
        SECRET_MARKER
    );
    assert!(legacy["users"]["accounts"]["none"]["password_hash"].is_null());
    assert!(
        legacy["users"]["accounts"]["absent"]
            .get("password_hash")
            .is_none()
    );
}

#[test]
fn sibling_public_fields_are_not_implicitly_tainted_by_secret_values() {
    let hash = "$6$synthetic$explicit-public-copy";
    let loaded = support::load_body(&format!(
        r#"
        users {{ user root {{
          password_hash = "{hash}"
          description = self.password_hash ?? ""
        }} }}
    "#
    ))
    .expect("a public sibling can explicitly copy a string");
    let public: Value = serde_json::from_slice(&loaded.value).expect("public JSON");
    assert_eq!(
        public["users"]["accounts"]["root"]["password_hash"],
        SECRET_MARKER
    );
    assert_eq!(public["users"]["accounts"]["root"]["description"], hash);
    let schema = laft_config::schema(&support::no_options()).expect("schema");
    let mut redacted_again = public.clone();
    redact_secrets(&mut redacted_again, &schema);
    assert_eq!(redacted_again, public);
}

#[test]
fn checked_legacy_redaction_fails_closed_before_publication() {
    let schema = laft_config::schema(&support::no_options()).expect("schema");
    let mut malformed = json!({"users": {"accounts": [
        {"password_hash": "$6$synthetic$malformed-legacy"}
    ]}});
    let original = malformed.clone();
    let error = laft_config::redact_secrets_checked(&mut malformed, &schema)
        .expect_err("a malformed ancestor must not bypass redaction");
    assert_eq!(error, "invalid configuration container on a secret path");
    assert_eq!(malformed, original);
    let mut legacy = json!({"users": {"accounts": {
        "root": {"password_hash": {"unexpected": "$6$synthetic$legacy-object"}},
        "absent": {"password_hash": null}
    }}});
    laft_config::redact_secrets_checked(&mut legacy, &schema).expect("annotated values are opaque");
    assert_eq!(
        legacy["users"]["accounts"]["root"]["password_hash"],
        SECRET_MARKER
    );
    assert!(legacy["users"]["accounts"]["absent"]["password_hash"].is_null());
}
