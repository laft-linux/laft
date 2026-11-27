//! System overlays: recipe repositories that a system builds from directly.

mod support;

use std::path::PathBuf;

use laft_config::OverlaySource;
use stav::AttrPath;
use support::{DISKS, codes, config_dir, load_body, pointed_at};

const KEY: &str = "RWSO9Zvh1ju0E6MO5PDnzQFYnptNxsLpLdwYSfm5Cs4Jc+14umRuka1M";

/// Loads `body` in a system with a root filesystem and an ESP, and returns
/// the codes of the errors and the text the first one points at.
fn rejected(body: &str) -> (Vec<&'static str>, String) {
    let report = load_body(body).expect_err("the configuration is invalid");
    (codes(&report), pointed_at(&report, 0).to_owned())
}

#[test]
fn an_overlay_block_names_a_directory_beside_the_configuration() {
    let body = format!("system {{\n{DISKS}\n  overlay mine {{ path = ./overlays/mine }}\n}}\n");
    let dir = config_dir(&[("system.stav", &body)]);
    let evaluation = laft_config::evaluate_with_options(
        dir.path(),
        &dir.path().join("system.stav"),
        &support::no_options(),
        support::fixture_options(),
    )
    .expect("an overlay block evaluates");
    let at = |field| AttrPath::new(["system", "overlays", "mine", field]);
    let path: PathBuf = evaluation.evaluated.get(&at("path")).expect("a path");
    assert_eq!(path, dir.path().join("overlays/mine"));
    let order: i64 = evaluation.evaluated.get(&at("order")).expect("an order");
    assert_eq!(order, 0);
    let enable: bool = evaluation.evaluated.get(&at("enable")).expect("a flag");
    assert!(enable);
}

#[test]
fn an_overlay_from_a_url_carries_its_key() {
    let body = format!(
        r#"overlay friends {{ url = "https://overlays.example.org/friends", key = "{KEY}", order = 2 }}"#
    );
    let loaded = load_body(&body).expect("a URL overlay with a key is valid");
    let friends = &loaded.config.overlays["friends"];
    assert_eq!(
        friends.source,
        OverlaySource::Url {
            url: "https://overlays.example.org/friends".to_owned(),
            key: KEY.to_owned(),
        }
    );
    assert_eq!(friends.order, 2);
    assert!(friends.enable);
}

#[test]
fn an_overlay_with_both_a_path_and_a_url_is_rejected() {
    let body =
        format!(r#"overlay mine {{ path = ./mine, url = "https://x.example", key = "{KEY}" }}"#);
    let (codes, at) = rejected(&body);
    assert_eq!(codes, ["C1701"]);
    assert!(at.starts_with("overlay mine {"), "{at}");
}

#[test]
fn an_overlay_without_a_path_or_a_url_is_rejected() {
    let (codes, at) = rejected("overlay mine { order = 1 }");
    assert_eq!(codes, ["C1701"]);
    assert_eq!(at, "overlay mine { order = 1 }");
}

#[test]
fn an_overlay_url_without_a_key_is_rejected() {
    let (codes, at) = rejected(r#"overlay mine { url = "https://x.example" }"#);
    assert_eq!(codes, ["C1701"]);
    assert_eq!(at, r#""https://x.example""#);
}

#[test]
fn a_disabled_overlay_still_names_one_source() {
    let (codes, _) = rejected("overlay mine { enable = false }");
    assert_eq!(codes, ["C1701"]);
}
