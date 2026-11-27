//! System overlays: recipe repositories that a system builds from directly.

mod support;

use std::path::PathBuf;

use stav::AttrPath;
use support::{DISKS, config_dir};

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
