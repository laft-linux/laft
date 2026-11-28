//! System overlays merge into the recipe snapshots of the repositories
//! that own their names.

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use support::pkg;

const RECIPE: &str =
    "  summary = \"A package\"\n  license = [MIT]\n  empty = true\n  build custom {}\n";

/// Writes the recipe repository `label` with one recipe per name of
/// `names` to `dir`.
fn recipes(dir: &Path, label: &str, names: &[&str]) -> PathBuf {
    let root = dir.join(format!("recipes-{label}"));
    fs::create_dir_all(&root).expect("writable");
    fs::write(
        root.join("recipes.stav"),
        format!("recipe_repo {label} {{}}\n"),
    )
    .expect("writable");
    for name in names {
        let file = root.join("recipes").join(name).join("package.stav");
        fs::create_dir_all(file.parent().expect("a parent")).expect("writable");
        fs::write(
            file,
            format!("package {name} {{\n  version = \"1.0\"\n{RECIPE}}}\n"),
        )
        .expect("writable");
    }
    root
}

/// Writes the overlay `mine` below the configuration directory of `root`,
/// extending `extends`, with the recipe files `files` of `(name, text)`.
fn overlay(root: &Path, extends: &str, files: &[(&str, &str)]) {
    let dir = root.join("etc/laft/overlays/mine");
    fs::create_dir_all(&dir).expect("writable");
    fs::write(
        dir.join("recipes.stav"),
        format!("recipe_repo mine {{\n  extends = [{extends}]\n}}\n"),
    )
    .expect("writable");
    for (name, text) in files {
        let file = dir.join("recipes").join(name).join("package.stav");
        fs::create_dir_all(file.parent().expect("a parent")).expect("writable");
        fs::write(file, text).expect("writable");
    }
}

#[test]
fn check_merges_an_overlay_into_the_recipe_snapshot_it_extends() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.publish_with_recipes(
        vec![pkg("hello", "1.0")],
        Some(&recipes(fx.dir(), "core", &["hello"])),
    );
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    overlay(
        &fx.root(),
        "\"core\"",
        &[
            ("hello", "package hello {\n  version = force(\"2.0\")\n}\n"),
            (
                "tool",
                &format!("package tool {{\n  version = \"0.1\"\n{RECIPE}}}\n"),
            ),
        ],
    );
    fx.configure("", "  overlay mine { path = ./overlays/mine }");
    let cold = fx.laft(&["check"]).expect(1);
    assert!(cold.stderr.contains("not in the cache"), "{}", cold.stderr);
    let warm = fx.laft(&["check", "--refresh"]).expect(0);
    assert!(
        warm.stderr.contains("hello 2.0  mine over core"),
        "{}",
        warm.stderr
    );
    assert!(
        warm.stderr.contains("tool 0.1  mine added"),
        "{}",
        warm.stderr
    );
    fx.laft(&["check"]).expect(0);
    overlay(
        &fx.root(),
        "\"core\"",
        &[("hello", "package hello {\n  version = \"3.0\"\n}\n")],
    );
    let conflict = fx.laft(&["check"]).expect(11);
    assert!(
        conflict
            .stderr
            .contains("overlays/mine/recipes/hello/package.stav"),
        "{}",
        conflict.stderr
    );
}

#[test]
fn a_recipe_for_a_name_of_a_repository_the_overlay_does_not_extend_is_a_warning() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.publish_with_recipes(
        vec![pkg("hello", "1.0")],
        Some(&recipes(fx.dir(), "core", &["hello"])),
    );
    let extra = fx.publish_as(
        "extra",
        vec![pkg("tool", "1.0")],
        Some(&recipes(fx.dir(), "extra", &["tool"])),
    );
    let repo = format!(
        "  repo extra {{ url = \"{extra}\", key = \"{}\" }}",
        fx.public_key()
    );
    fx.configure("", &repo);
    fx.laft(&["repo", "sync"]).expect(0);
    overlay(
        &fx.root(),
        "\"core\"",
        &[("tool", "package tool {\n  version = force(\"2.0\")\n}\n")],
    );
    fx.configure(
        "",
        &format!("{repo}\n  overlay mine {{ path = ./overlays/mine }}"),
    );
    let run = fx.laft(&["check", "--refresh"]).expect(0);
    assert!(run.stderr.contains("warning[C1709]"), "{}", run.stderr);
    assert!(run.stderr.contains("repo extra"), "{}", run.stderr);
    assert!(!run.stderr.contains("overlaying"), "{}", run.stderr);
}
