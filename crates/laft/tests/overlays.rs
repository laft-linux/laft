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

/// Publishes the repository `friends`, with the package `gadget` and a
/// recipe snapshot that adds the recipe `tool`, and configures it as a URL
/// overlay.
fn url_overlay(fx: &support::Fixture) {
    let url = fx.publish_as(
        "friends",
        vec![pkg("gadget", "1.0")],
        Some(&recipes(fx.dir(), "friends", &["tool"])),
    );
    fx.configure(
        "",
        &format!(
            "  overlay friends {{ url = \"{url}\", key = \"{}\" }}",
            fx.public_key()
        ),
    );
}

#[test]
fn a_url_overlay_contributes_its_recipes_but_never_its_packages() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    url_overlay(&fx);
    let run = fx.laft(&["check", "--refresh"]).expect(0);
    assert!(
        run.stderr.contains("tool 1.0  friends added"),
        "{}",
        run.stderr
    );
    let state = fx.root().join("laft/state/index");
    assert!(state.join("overlay.friends.json").is_file());
    assert!(!state.join("friends.json").exists());
    let list = fx.laft(&["repo", "list"]).expect(0);
    assert!(!list.stdout.contains("friends"), "{}", list.stdout);
    let config = fx.root().join("etc/laft/system.stav");
    let text = fs::read_to_string(&config).expect("written");
    fs::write(&config, text.replace("busybox]", "busybox, gadget]")).expect("writable");
    let gadget = fx.laft(&["check"]).expect(11);
    assert!(gadget.stderr.contains("gadget"), "{}", gadget.stderr);
}

#[test]
fn a_url_overlay_with_a_tampered_recipe_snapshot_is_refused() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    url_overlay(&fx);
    let snapshots = fx.dir().join("www-friends/recipes");
    for entry in fs::read_dir(&snapshots).expect("published snapshots") {
        let path = entry.expect("an entry").path();
        let mut bytes = fs::read(&path).expect("readable");
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        fs::write(&path, bytes).expect("writable");
    }
    let run = fx.laft(&["check", "--refresh"]);
    assert_ne!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stderr.contains("does not match the hash"),
        "{}",
        run.stderr
    );
}

#[test]
fn a_url_overlay_that_extends_a_base_merges_into_its_recipe() {
    let fx = fixture!(pkg("hello", "1.0"));
    let core = fx.dir().join("recipes-core");
    fs::create_dir_all(core.join("recipes/hello")).expect("writable");
    fs::write(core.join("recipes.stav"), "recipe_repo core {}\n").expect("writable");
    fs::write(
        core.join("recipes/hello/package.stav"),
        "package hello {\n  version = \"1.0\"\n  summary = \"Say hello\"\n  license = [MIT]\n  \
         source main {\n    url    = [\"https://example.org/hello-#{self.version}.tar.gz\"]\n    \
         sha256 = \"sha256:1111111111111111111111111111111111111111111111111111111111111111\"\n  }\n  \
         build custom {}\n}\n",
    )
    .expect("writable");
    fx.publish_with_recipes(vec![pkg("hello", "1.0")], Some(&core));
    let friends = fx.dir().join("recipes-friends");
    fs::create_dir_all(friends.join("recipes/hello")).expect("writable");
    fs::write(
        friends.join("recipes.stav"),
        "recipe_repo friends {\n  extends = [\"core\"]\n}\n",
    )
    .expect("writable");
    fs::write(
        friends.join("recipes/hello/package.stav"),
        "package hello {\n  version = force(\"2.0\")\n}\n",
    )
    .expect("writable");
    let url = fx.publish_overlay("friends", vec![pkg("gadget", "1.0")], &friends);
    let overlay = format!(
        "  overlay friends {{ url = \"{url}\", key = \"{}\" }}",
        fx.public_key()
    );
    fx.configure("", &overlay);
    fx.laft(&["repo", "sync"]).expect(0);
    let run = fx.laft(&["check", "--refresh"]).expect(0);
    assert!(
        run.stderr.contains("hello 2.0  friends over core"),
        "{}",
        run.stderr
    );
    let cache = fx.root().join("laft/cache/recipes");
    let snapshot = |label: &str| -> PathBuf {
        fs::read_dir(&cache)
            .expect("the recipe cache")
            .map(|entry| entry.expect("an entry").path())
            .find(|dir| {
                fs::read_to_string(dir.join("recipes.stav"))
                    .is_ok_and(|text| text.starts_with(&format!("recipe_repo {label} ")))
            })
            .expect("the unpacked snapshot")
    };
    let repos = laft_build::Repos::open_as(&[
        ("core".parse().expect("a name"), snapshot("core")),
        ("friends".parse().expect("a name"), snapshot("friends")),
    ])
    .expect("the snapshots open");
    let evaluation = repos
        .evaluate(&"hello".parse().expect("a name"))
        .expect("the published overlay merges");
    let laft_build::Fetch::Url { urls, .. } = &evaluation.recipes[0].sources[0].fetch;
    assert_eq!(urls, &["https://example.org/hello-2.0.tar.gz"]);
}

#[test]
fn a_url_overlay_without_recipes_is_cached_like_any_other() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    let url = fx.publish_as(
        "friends",
        vec![pkg("gadget", "1.0")],
        Some(&recipes(fx.dir(), "friends", &[])),
    );
    fx.configure(
        "",
        &format!(
            "  overlay friends {{ url = \"{url}\", key = \"{}\" }}",
            fx.public_key()
        ),
    );
    fx.laft(&["check", "--refresh"]).expect(0);
    fx.laft(&["check", "--refresh"]).expect(0);
    fx.laft(&["check"]).expect(0);
}

#[test]
fn a_repository_without_a_recipe_snapshot_cannot_take_an_overlay() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    overlay(
        &fx.root(),
        "\"core\"",
        &[("hello", "package hello {\n  version = force(\"2.0\")\n}\n")],
    );
    fx.configure("", "  overlay mine { path = ./overlays/mine }");
    let run = fx.laft(&["check", "--refresh"]).expect(1);
    assert!(run.stderr.contains("S016"), "{}", run.stderr);
    assert!(run.stderr.contains("repo core"), "{}", run.stderr);
}

#[test]
fn a_url_overlay_without_a_recipe_snapshot_is_named_as_the_overlay() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    let url = fx.publish_as("friends", vec![pkg("gadget", "1.0")], None);
    fx.configure(
        "",
        &format!(
            "  overlay friends {{ url = \"{url}\", key = \"{}\" }}",
            fx.public_key()
        ),
    );
    let run = fx.laft(&["check", "--refresh"]).expect(1);
    assert!(run.stderr.contains("S016"), "{}", run.stderr);
    assert!(run.stderr.contains("overlay friends"), "{}", run.stderr);
    assert!(!run.stderr.contains("repo friends"), "{}", run.stderr);
}

#[test]
fn an_overlaid_name_that_two_repositories_tie_for_is_ambiguous() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.publish_with_recipes(
        vec![pkg("hello", "1.0")],
        Some(&recipes(fx.dir(), "core", &["hello"])),
    );
    let extra = fx.publish_as(
        "extra",
        vec![pkg("hello", "1.0")],
        Some(&recipes(fx.dir(), "extra", &["hello"])),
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
        &[("hello", "package hello {\n  version = force(\"2.0\")\n}\n")],
    );
    fx.configure(
        "",
        &format!("{repo}\n  overlay mine {{ path = ./overlays/mine }}"),
    );
    let run = fx.laft(&["check", "--refresh"]).expect(4);
    assert!(run.stderr.contains("S008"), "{}", run.stderr);
    assert!(run.stderr.contains("core and extra"), "{}", run.stderr);
    assert!(!run.stderr.contains("C1709"), "{}", run.stderr);
}

#[test]
fn an_overlay_cannot_merge_into_a_repository_whose_snapshot_is_an_overlay() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.publish_with_recipes(
        vec![pkg("hello", "1.0")],
        Some(&recipes(fx.dir(), "core", &["hello"])),
    );
    let friends = recipes(fx.dir(), "friends", &["gadget"]);
    fs::write(
        friends.join("recipes.stav"),
        "recipe_repo friends {\n  extends = [\"core\"]\n}\n",
    )
    .expect("writable");
    let url = fx.publish_overlay("friends", vec![pkg("gadget", "1.0")], &friends);
    let repo = format!(
        "  repo friends {{ url = \"{url}\", key = \"{}\" }}",
        fx.public_key()
    );
    fx.configure("", &repo);
    fx.laft(&["repo", "sync"]).expect(0);
    overlay(
        &fx.root(),
        "\"friends\"",
        &[(
            "gadget",
            "package gadget {\n  version = force(\"2.0\")\n}\n",
        )],
    );
    fx.configure(
        "",
        &format!("{repo}\n  overlay mine {{ path = ./overlays/mine }}"),
    );
    let run = fx.laft(&["check", "--refresh"]).expect(11);
    assert!(run.stderr.contains("C1711"), "{}", run.stderr);
    assert!(run.stderr.contains("repo friends"), "{}", run.stderr);
    assert!(run.stderr.contains("extends core"), "{}", run.stderr);
}
