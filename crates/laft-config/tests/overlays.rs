//! System overlays: recipe repositories that a system builds from directly.

mod support;

use std::path::PathBuf;

use laft_config::OverlaySource;
use laft_core::Name;
use laft_index::PublicKey;
use stav::AttrPath;
use support::{DISKS, codes, config_dir, load, load_body, pointed_at};

const KEY: &str = "RWSO9Zvh1ju0E6MO5PDnzQFYnptNxsLpLdwYSfm5Cs4Jc+14umRuka1M";

/// Loads `body` in a system with a root filesystem and an ESP, and returns
/// the codes of the errors and the text the first one points at.
fn rejected(body: &str) -> (Vec<&'static str>, String) {
    let report = load_body(body).expect_err("the configuration is invalid");
    (codes(&report), pointed_at(&report, 0).to_owned())
}

fn name(text: &str) -> Name {
    text.parse().expect("a valid name")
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
    let friends = &loaded.config.overlays[&name("friends")];
    assert_eq!(
        friends.source,
        OverlaySource::Url {
            url: "https://overlays.example.org/friends".to_owned(),
            key: KEY.parse::<PublicKey>().expect("a public key"),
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

/// Writes a configuration with the overlay `mine` at `./overlays/mine` and
/// `files` below the configuration directory, then loads it.
fn load_overlay(files: &[(&str, &str)]) -> Result<laft_config::Loaded, laft_config::Report> {
    let body = format!("system {{\n{DISKS}\n  overlay mine {{ path = ./overlays/mine }}\n}}\n");
    let mut all = vec![("system.stav", body.as_str())];
    all.extend_from_slice(files);
    let dir = config_dir(&all);
    load(dir.path())
}

#[test]
fn a_path_overlay_that_extends_a_declared_repository_loads() {
    let loaded = load_overlay(&[(
        "overlays/mine/recipes.stav",
        "recipe_repo mine {\n  extends = [\"core\"]\n}\n",
    )])
    .expect("core is declared by the base part");
    let mine = &loaded.config.overlays[&name("mine")];
    let OverlaySource::Path(dir) = &mine.source else {
        panic!("a path overlay");
    };
    assert!(dir.ends_with("overlays/mine"), "{}", dir.display());
}

#[test]
fn an_overlay_that_extends_an_undeclared_repository_is_rejected() {
    let report = load_overlay(&[(
        "overlays/mine/recipes.stav",
        "recipe_repo mine {\n  extends = [\"core\", \"extra\"]\n}\n",
    )])
    .expect_err("extra is not declared");
    assert_eq!(codes(&report), ["C1702"]);
    assert_eq!(pointed_at(&report, 0), "./overlays/mine");
    let message = &report.iter().next().expect("one error").diagnostic.message;
    assert!(message.contains("extra"), "{message}");
}

#[test]
fn a_missing_overlay_directory_is_rejected() {
    let report = load_overlay(&[]).expect_err("the overlay does not exist");
    assert_eq!(codes(&report), ["C1703"]);
    assert_eq!(pointed_at(&report, 0), "./overlays/mine");
}

#[test]
fn an_overlay_path_that_is_a_file_is_rejected() {
    let report =
        load_overlay(&[("overlays/mine", "not a directory\n")]).expect_err("the overlay is a file");
    assert_eq!(codes(&report), ["C1703"]);
}

#[test]
fn a_directory_without_a_recipe_repository_is_rejected_with_the_reason() {
    let report = load_overlay(&[("overlays/mine/README", "notes\n")])
        .expect_err("the overlay has no recipes.stav");
    assert_eq!(codes(&report), ["C1703"]);
    let diagnostic = &report.iter().next().expect("one error").diagnostic;
    assert!(
        diagnostic
            .notes
            .iter()
            .any(|note| note.contains("recipes.stav")),
        "{report}"
    );
}

#[test]
fn a_disabled_overlay_is_not_read() {
    let body = format!(
        "system {{\n{DISKS}\n  overlay mine {{ path = ./overlays/mine, enable = false }}\n}}\n"
    );
    let dir = config_dir(&[("system.stav", &body)]);
    let loaded = load(dir.path()).expect("a disabled overlay may be missing");
    assert!(!loaded.config.overlays[&name("mine")].enable);
}

#[test]
fn a_key_on_a_path_overlay_is_rejected() {
    let body = format!(r#"overlay mine {{ path = ./mine, key = "{KEY}" }}"#);
    let (codes, at) = rejected(&body);
    assert_eq!(codes, ["C1701"]);
    assert_eq!(at, format!("\"{KEY}\""));
}

#[test]
fn overlay_names_must_be_package_names() {
    let body = format!(r#"overlay "My_Overlay" {{ url = "https://x.example", key = "{KEY}" }}"#);
    assert_eq!(rejected(&body).0, ["C1706"]);
}

#[test]
fn an_overlay_url_must_use_https_or_file() {
    for url in ["http://x.example", "ftp://x.example"] {
        let body = format!(r#"overlay mine {{ url = "{url}", key = "{KEY}" }}"#);
        assert_eq!(rejected(&body), (vec!["C1704"], format!("\"{url}\"")));
    }
    let body = format!(r#"overlay mine {{ url = "file:///srv/friends", key = "{KEY}" }}"#);
    assert!(load_body(&body).is_ok());
}

#[test]
fn an_overlay_key_must_be_a_minisign_public_key() {
    let (codes, at) = rejected(r#"overlay mine { url = "https://x.example", key = "nope" }"#);
    assert_eq!(codes, ["C1705"]);
    assert_eq!(at, r#""nope""#);
}

#[test]
fn an_overlay_that_extends_a_disabled_repository_is_rejected() {
    let body = format!(
        "system {{\n{DISKS}\n  repo extra {{ url = \"https://x.example\", key = \"{KEY}\", enable = false }}\n  \
         overlay mine {{ path = ./overlays/mine }}\n}}\n"
    );
    let dir = config_dir(&[
        ("system.stav", &body),
        (
            "overlays/mine/recipes.stav",
            "recipe_repo mine {\n  extends = [\"core\", \"extra\"]\n}\n",
        ),
    ]);
    let report = load(dir.path()).expect_err("extra is disabled");
    assert_eq!(codes(&report), ["C1702"]);
    let message = &report.iter().next().expect("one error").diagnostic.message;
    assert!(
        message.contains("extra") && message.contains("disabled"),
        "{message}"
    );
}

/// The first error of `report`.
fn first(report: &laft_config::Report) -> &stav::Diagnostic {
    &report.iter().next().expect("one error").diagnostic
}

#[test]
fn a_dangling_symlink_inside_an_overlay_is_rejected_by_name() {
    let body = format!("system {{\n{DISKS}\n  overlay mine {{ path = ./overlays/mine }}\n}}\n");
    let dir = config_dir(&[
        ("system.stav", &body),
        (
            "overlays/mine/recipes.stav",
            "recipe_repo mine {\n  extends = [\"core\"]\n}\n",
        ),
    ]);
    let link = dir.path().join("overlays/mine/dangling");
    std::os::unix::fs::symlink("missing", &link).expect("symlink");
    let report = load(dir.path()).expect_err("the link has no target");
    assert_eq!(codes(&report), ["C1703"]);
    let message = &first(&report).message;
    assert!(message.contains(&link.display().to_string()), "{message}");
}

#[test]
fn an_unreadable_directory_inside_an_overlay_is_rejected_by_name() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skipping: root can read a directory with mode 0");
        return;
    }
    let body = format!("system {{\n{DISKS}\n  overlay mine {{ path = ./overlays/mine }}\n}}\n");
    let dir = config_dir(&[
        ("system.stav", &body),
        (
            "overlays/mine/recipes.stav",
            "recipe_repo mine {\n  extends = [\"core\"]\n}\n",
        ),
        (
            "overlays/mine/recipes/hello/package.stav",
            "package hello {}\n",
        ),
    ]);
    let locked = dir.path().join("overlays/mine/recipes");
    let mode = |bits| {
        std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(bits))
            .expect("chmod")
    };
    mode(0o000);
    let report = load(dir.path());
    mode(0o755);
    let report = report.expect_err("the directory cannot be listed");
    assert_eq!(codes(&report), ["C1703"]);
    let message = &first(&report).message;
    assert!(message.contains(&locked.display().to_string()), "{message}");
}

#[test]
fn a_bad_overlay_name_does_not_hide_the_other_errors_of_its_block() {
    let (codes, _) = rejected(r#"overlay "My_Overlay" { order = 1 }"#);
    assert_eq!(codes, ["C1706", "C1701"]);
}

#[test]
fn an_overlay_may_not_share_its_name_with_a_repository() {
    let body = format!(r#"overlay core {{ url = "https://x.example", key = "{KEY}" }}"#);
    let report = load_body(&body).expect_err("core names the base repository");
    assert_eq!(codes(&report), ["C1706"]);
    assert!(first(&report).message.contains("core"), "{report}");
}

#[test]
fn a_disabled_overlay_still_has_a_valid_url() {
    let body =
        format!(r#"overlay mine {{ url = "http://x.example", key = "{KEY}", enable = false }}"#);
    assert_eq!(rejected(&body).0, ["C1704"]);
}
