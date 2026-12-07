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
fn check_types_an_option_from_an_added_path_recipe_on_its_first_load() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    overlay(
        &fx.root(),
        "\"core\"",
        &[(
            "tool",
            &format!("package tool {{\n  version = \"1\"\n{RECIPE}}}\n"),
        )],
    );
    fs::write(
        fx.root()
            .join("etc/laft/overlays/mine/recipes/tool/options.stav"),
        "struct Options {\n  ## Enable debug output.\n  debug: Bool = false\n}\n",
    )
    .expect("the recipe directory is writable");
    let config = "overlay mine { path = ./overlays/mine }\n  package.tool.debug = true";
    fx.configure("", config);
    fx.laft(&["check"]).expect(0);
    fx.configure("", &config.replace(".debug", ".debg"));
    let typo = fx.laft(&["check"]).expect(11);
    assert!(
        typo.stderr.contains("did you mean `debug`"),
        "{}",
        typo.stderr
    );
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
    let cold = fx.laft(&["check"]).expect(11);
    assert!(cold.stderr.contains("C1712"), "{}", cold.stderr);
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
fn check_rejects_a_standalone_path_overlay_that_shadows_a_signed_package() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    overlay(
        &fx.root(),
        "",
        &[(
            "hello",
            &format!("package hello {{\n  version = \"2.0\"\n{RECIPE}}}\n"),
        )],
    );
    fx.configure("", "  overlay mine { path = ./overlays/mine }");
    let run = fx.laft(&["check"]).expect(11);
    for text in [
        "R024", "hello", "mine", "core", "rename", "extend", "replace",
    ] {
        assert!(
            run.stderr.contains(text),
            "missing {text:?}: {}",
            run.stderr
        );
    }
    assert!(!run.stderr.contains("C1709"), "{}", run.stderr);
}

#[test]
fn check_rejects_a_standalone_url_overlay_that_shadows_a_signed_package() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    let url = fx.publish_as(
        "friends",
        vec![pkg("gadget", "1.0")],
        Some(&recipes(fx.dir(), "friends", &["hello"])),
    );
    fx.configure(
        "",
        &format!(
            "  overlay friends {{ url = \"{url}\", key = \"{}\" }}",
            fx.public_key()
        ),
    );
    let run = fx.laft(&["check", "--refresh"]).expect(11);
    for text in [
        "R024",
        "standalone overlay friends defines hello",
        "which repo core already lists",
        "hint: rename hello or extend core and list hello in replace",
    ] {
        assert!(
            run.stderr.contains(text),
            "missing {text:?}: {}",
            run.stderr
        );
    }
    assert!(!run.stderr.contains("C1709"), "{}", run.stderr);
}

#[test]
fn first_refresh_types_options_from_the_replacement_recipe() {
    let fx = fixture!();
    let core = recipes(fx.dir(), "core", &["ripgrep"]);
    fs::write(
        core.join("recipes/ripgrep/options.stav"),
        "type Release = stable | next\n\nstruct Options {\n  ## Select a release.\n  preview: Release = stable\n}\n",
    )
    .expect("the base recipe directory is writable");
    fs::write(
        core.join("recipes/ripgrep/package.stav"),
        r#"import "laft/options" as opt

package ripgrep {
  version = "1.0"
  summary = if opt.preview == next { "Ripgrep preview" } else { "Stable ripgrep" }
  license = [MIT]
  empty = true
  build custom {}
}
"#,
    )
    .expect("the base recipe directory is writable");
    fx.publish_with_recipes(
        vec![pkg("ripgrep", "1.0").option("preview", laft_core::OptionValue::tag("stable"))],
        Some(&core),
    );
    overlay(
        &fx.root(),
        "\"core\"",
        &[(
            "ripgrep",
            r#"import "laft/options" as opt

package ripgrep {
  version = if opt.preview { "2.1" } else { "2.0" }
  summary = "A replacement ripgrep"
  license = [MIT]
  empty = true
  build custom {}
}
"#,
        )],
    );
    let mine = fx.root().join("etc/laft/overlays/mine");
    fs::write(
        mine.join("recipes.stav"),
        "recipe_repo mine {\n  extends = [\"core\"]\n  replace = [ripgrep]\n}\n",
    )
    .expect("the overlay is writable");
    fs::write(
        mine.join("recipes/ripgrep/options.stav"),
        "struct Options {\n  ## Select the preview release.\n  preview: Bool = false\n}\n",
    )
    .expect("the replacement recipe directory is writable");
    fx.configure(
        "",
        "  overlay mine { path = ./overlays/mine }\n  package.ripgrep.preview = true",
    );
    let run = fx.laft(&["check", "--refresh"]).expect(0);
    assert!(
        run.stderr.contains("ripgrep 2.1  mine over core"),
        "{}",
        run.stderr
    );
}

#[test]
fn an_overlay_dependency_uses_the_replacement_options_of_another_owner() {
    let fx = fixture!();
    let core = recipes(fx.dir(), "core", &["app"]);
    fx.publish_with_recipes(vec![pkg("app", "1.0")], Some(&core));
    let extra = fx.publish_as(
        "extra",
        vec![pkg("tool", "1.0")],
        Some(&recipes(fx.dir(), "extra", &["tool"])),
    );
    overlay(
        &fx.root(),
        "\"core\", \"extra\"",
        &[
            ("app", "package app {\n  build_deps = [tool{fresh}]\n}\n"),
            (
                "tool",
                &format!("package tool {{\n  version = \"2.0\"\n{RECIPE}}}\n"),
            ),
        ],
    );
    let mine = fx.root().join("etc/laft/overlays/mine");
    fs::write(
        mine.join("recipes.stav"),
        "recipe_repo mine {\n  extends = [\"core\", \"extra\"]\n  replace = [tool]\n}\n",
    )
    .expect("the overlay is writable");
    fs::write(
        mine.join("recipes/tool/options.stav"),
        "struct Options {\n  ## Select the new tool.\n  fresh: Bool = true\n}\n",
    )
    .expect("the replacement recipe directory is writable");
    fx.configure(
        "",
        &format!(
            "  repo extra {{ url = \"{extra}\", key = \"{}\" }}\n  overlay mine {{ path = ./overlays/mine }}",
            fx.public_key()
        ),
    );
    fx.laft(&["check", "--refresh"]).expect(0);

    fs::write(
        mine.join("recipes/app/package.stav"),
        "package app {\n  build_deps = [tool{missing}]\n}\n",
    )
    .expect("the overlay recipe is writable");
    let rejected = fx.laft(&["check"]).expect(11);
    assert!(rejected.stderr.contains("R073"), "{}", rejected.stderr);
    assert!(!rejected.stderr.contains("R023"), "{}", rejected.stderr);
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

#[test]
fn an_explicit_replacement_without_an_owner_or_outside_its_extends_is_rejected() {
    let fx = fixture!();
    fx.publish_with_recipes(
        vec![pkg("hello", "1.0")],
        Some(&recipes(fx.dir(), "core", &["hello"])),
    );
    let extra = fx.publish_as(
        "extra",
        vec![pkg("hello", "1.0")],
        Some(&recipes(fx.dir(), "extra", &["hello"])),
    );
    // The priority makes `extra` the only owner of `hello`, which the
    // replacement must extend instead of the lower base.
    let repos = format!(
        "  repo extra {{ url = \"{extra}\", key = \"{}\", priority = 10 }}",
        fx.public_key()
    );
    fx.configure("", &repos);
    fx.laft(&["repo", "sync"]).expect(0);
    overlay(
        &fx.root(),
        "\"core\"",
        &[
            ("hello", "package hello {\n  version = force(\"2.0\")\n}\n"),
            (
                "solo",
                &format!("package solo {{\n  version = \"1.0\"\n{RECIPE}}}\n"),
            ),
        ],
    );
    let descriptor = fx.root().join("etc/laft/overlays/mine/recipes.stav");
    fx.configure(
        "",
        &format!("{repos}\n  overlay mine {{ path = ./overlays/mine }}"),
    );

    fs::write(
        &descriptor,
        "recipe_repo mine {\n  extends = [\"core\"]\n  replace = [hello]\n}\n",
    )
    .expect("the overlay is writable");
    let outside = fx.laft(&["check", "--refresh"]).expect(11);
    assert!(
        outside
            .stderr
            .contains("overlay mine replaces hello, but does not extend its owner, repo extra"),
        "{}",
        outside.stderr
    );
    assert!(outside.stderr.contains("R023"), "{}", outside.stderr);
    assert!(!outside.stderr.contains("C1709"), "{}", outside.stderr);

    fs::write(
        &descriptor,
        "recipe_repo mine {\n  extends = [\"core\"]\n  replace = [solo]\n}\n",
    )
    .expect("the overlay is writable");
    let unowned = fx.laft(&["check", "--refresh"]).expect(11);
    assert!(
        unowned
            .stderr
            .contains("overlay mine replaces solo, but no repo owns it"),
        "{}",
        unowned.stderr
    );
    assert!(unowned.stderr.contains("R023"), "{}", unowned.stderr);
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
fn refresh_types_an_option_from_an_added_url_recipe_using_its_snapshot() {
    let fx = fixture!(pkg("hello", "1.0"));
    let recipes = recipes(fx.dir(), "friends", &["tool"]);
    fs::write(
        recipes.join("recipes/tool/options.stav"),
        "struct Options {\n  ## Enable debug output.\n  debug: Bool = false\n}\n",
    )
    .expect("the recipe directory is writable");
    let url = fx.publish_as("friends", vec![pkg("gadget", "1.0")], Some(&recipes));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    fx.configure(
        "",
        &format!(
            "overlay friends {{ url = \"{url}\", key = \"{}\" }}\n  package.tool.debug = true",
            fx.public_key()
        ),
    );
    let cold = fx.laft(&["check"]).expect(11);
    assert!(cold.stderr.contains("C1710"), "{}", cold.stderr);
    assert!(cold.stderr.contains("overlay friends"), "{}", cold.stderr);
    fx.laft(&["repo", "sync", "friends"]).expect(0);
    let needs_snapshot = fx.laft(&["eval", "package.tool.debug"]).expect(11);
    assert!(
        needs_snapshot.stderr.contains("C1712"),
        "{}",
        needs_snapshot.stderr
    );
    assert!(
        needs_snapshot.stderr.contains("laft check --refresh"),
        "{}",
        needs_snapshot.stderr
    );
    fx.laft(&["check", "--refresh"]).expect(0);
    let eval = fx.laft(&["eval", "package.tool.debug"]).expect(0);
    assert_eq!(eval.stdout.trim(), "true");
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
    let cache = fx.root().join("laft/cache");
    assert!(cache.join("overlay/index/friends").is_dir());
    assert!(!cache.join("index/friends").exists());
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
    let url = fx.publish_overlay("friends", vec![pkg("gadget", "1.0")], &friends, "core");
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
    let url = fx.publish_overlay("friends", vec![pkg("gadget", "1.0")], &friends, "core");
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

#[test]
fn repo_sync_and_repo_reset_cover_url_overlays() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    url_overlay(&fx);
    let state = fx.root().join("laft/state/index/overlay.friends.json");
    let sync = fx.laft(&["repo", "sync"]).expect(0);
    assert!(
        sync.stdout.contains("overlay friends  generation"),
        "{}",
        sync.stdout
    );
    assert!(state.is_file());
    fx.laft(&["repo", "sync", "friends"]).expect(0);
    let config = fx.root().join("etc/laft/system.stav");
    let text = fs::read_to_string(&config).expect("written");
    fs::write(
        &config,
        text.replace("hostname = \"forge\"", "hostname = 5"),
    )
    .expect("writable");
    let reset = fx.laft(&["repo", "reset", "friends", "-y"]).expect(0);
    assert!(!state.exists(), "{}", reset.stderr);
    assert!(reset.stderr.contains("overlay friends"), "{}", reset.stderr);
    assert!(fx.root().join("laft/state/index/core.json").is_file());
    let nothing = fx.laft(&["repo", "reset", "friends", "-y"]).expect(2);
    assert!(
        nothing.stderr.contains("nothing to reset"),
        "{}",
        nothing.stderr
    );
    fs::write(&config, text).expect("writable");
    fx.laft(&["repo", "sync", "nothing"]).expect(2);
}

/// A path overlay that bumps `hello` over a published `core` with a
/// recipe snapshot.
fn bumped(fx: &support::Fixture) {
    fx.publish_with_recipes(
        vec![pkg("hello", "1.0")],
        Some(&recipes(fx.dir(), "core", &["hello"])),
    );
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    overlay(
        &fx.root(),
        "\"core\"",
        &[("hello", "package hello {\n  version = force(\"2.0\")\n}\n")],
    );
    fx.configure("", "  overlay mine { path = ./overlays/mine }");
}

#[test]
fn overlay_list_reports_enabled_contributors_in_order_without_base_snapshots() {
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
            (
                "zebra",
                &format!("package zebra {{\n  version = \"1.0\"\n{RECIPE}}}\n"),
            ),
            ("hello", "package hello {\n  version = force(\"2.0\")\n}\n"),
        ],
    );
    let dir = fx.root().join("etc/laft/overlays");
    recipes(&dir, "zed", &["gadget"]);
    recipes(&dir, "alpha", &["tool"]);
    recipes(&dir, "dormant", &["hidden"]);
    fx.configure(
        "",
        "overlay mine { path = ./overlays/mine, order = 2 }
         overlay dormant { path = ./overlays/recipes-dormant, enable = false }
         overlay zed { path = ./overlays/recipes-zed, order = 1 }
         overlay alpha { path = ./overlays/recipes-alpha, order = 2 }",
    );

    let json = fx.laft(&["overlay", "list", "--json"]).expect(0).json();
    assert_eq!(
        json,
        serde_json::json!({
            "laft_json": 1,
            "overlays": [
                {"name": "zed", "extends": [], "packages": ["gadget"], "added": ["gadget"]},
                {"name": "alpha", "extends": [], "packages": ["tool"], "added": ["tool"]},
                {"name": "mine", "extends": ["core"], "packages": ["hello", "zebra"], "added": ["zebra"]},
            ],
        }),
    );

    let table = fx.laft(&["overlay", "list"]).expect(0);
    let mut rows = table.stdout.lines().filter(|line| !line.trim().is_empty());
    let header = rows.next().expect("a header");
    assert_eq!(
        header.split_whitespace().collect::<Vec<_>>(),
        ["NAME", "EXTENDS", "RECIPES"],
    );
    let mine = rows
        .find(|row| row.split_whitespace().next() == Some("mine"))
        .expect("a row for mine");
    let cells: Vec<_> = mine
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|token| !token.is_empty())
        .collect();
    assert_eq!(
        cells,
        ["mine", "core", "hello", "zebra", "(added", "by", "mine)"]
    );
}

#[test]
fn overlay_diff_compares_upstream_with_the_final_path_and_url_merge() {
    let fx = fixture!(pkg("hello", "1.0"));
    let core = recipes(fx.dir(), "core", &["hello", "tool"]);
    fs::write(
        core.join("recipes/hello/package.stav"),
        format!("package hello {{\n  version = \"1.0\"\n  variants = [dynamic]\n{RECIPE}}}\n"),
    )
    .expect("the core recipe is writable");
    fx.publish_with_recipes(vec![pkg("hello", "1.0"), pkg("tool", "1.0")], Some(&core));
    overlay(
        &fx.root(),
        "\"core\"",
        &[
            ("hello", "package hello {\n  version = force(\"2.0\")\n}\n"),
            ("tool", "package tool {\n  version = force(\"3.0\")\n}\n"),
        ],
    );
    let friends = recipes(fx.dir(), "friends", &["hello"]);
    fs::write(
        friends.join("recipes.stav"),
        "recipe_repo friends {\n  extends = [\"core\"]\n}\n",
    )
    .expect("the overlay descriptor is writable");
    fs::write(
        friends.join("recipes/hello/package.stav"),
        "package hello {\n  summary = force(\"A friendly package\")\n}\n",
    )
    .expect("the overlay recipe is writable");
    let url = fx.publish_overlay("friends", vec![pkg("gadget", "1.0")], &friends, "core");
    let config = format!(
        "overlay mine {{ path = ./overlays/mine, order = 1 }}\n  \
         overlay friends {{ url = \"{url}\", key = \"{}\", order = 2 }}",
        fx.public_key(),
    );
    fx.configure("", &config);
    fx.laft(&["repo", "sync"]).expect(0);
    fx.laft(&["check", "--refresh"]).expect(0);
    for name in ["www", "www-friends"] {
        fs::rename(
            fx.dir().join(name),
            fx.dir().join(format!("{name}-offline")),
        )
        .expect("the published repository can be moved");
    }

    let all = fx.laft(&["overlay", "diff", "mine"]).expect(0);
    let labels: Vec<_> = all
        .stdout
        .split(|c: char| !c.is_ascii_alphanumeric())
        .collect();
    for label in ["hello", "tool", "dynamic"] {
        assert!(labels.contains(&label), "{}", all.stdout);
    }
    for line in [
        r#"- version: "1.0""#,
        r#"+ version: "2.0""#,
        r#"+ version: "3.0""#,
        r#"- meta.summary: "A package""#,
        r#"+ meta.summary: "A friendly package""#,
    ] {
        assert!(
            all.stdout.contains(line),
            "missing {line:?}:\n{}",
            all.stdout
        );
    }

    let filtered = fx
        .laft(&["overlay", "diff", "mine", "hello", "--json"])
        .expect(0)
        .json();
    assert_eq!(filtered["laft_json"], 1);
    assert_eq!(filtered["overlay"], "mine");
    let selected = filtered["recipes"].as_array().expect("a recipe list");
    assert_eq!(selected.len(), 1, "{filtered}");
    let recipe = &selected[0];
    assert_eq!(recipe["name"], "hello");
    assert!(!recipe["variant"].is_null(), "{recipe}");
    assert_eq!(
        recipe["changes"]["version"],
        serde_json::json!({"before": "1.0", "after": "2.0"}),
    );
    assert_eq!(
        recipe["changes"]["meta.summary"],
        serde_json::json!({"before": "A package", "after": "A friendly package"}),
    );

    fx.laft(&["overlay", "diff", "friends", "tool"]).expect(2);
    fx.laft(&["overlay", "diff", "unknown"]).expect(2);
    fx.configure(
        "",
        &config.replace("overlay mine {", "overlay mine { enable = false,"),
    );
    fx.laft(&["overlay", "diff", "mine"]).expect(2);
}

#[test]
fn overlay_diff_reports_a_missing_base_snapshot_without_fetching_it() {
    let fx = fixture!(pkg("hello", "1.0"));
    bumped(&fx);
    let cache = fx.root().join("laft/cache/recipes");
    let assert_cold = || match fs::read_dir(&cache) {
        Ok(mut entries) => assert!(entries.next().is_none(), "the recipe cache is not empty"),
        Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}"),
    };
    assert_cold();
    let cold = fx.laft(&["overlay", "diff", "mine", "hello"]).expect(11);
    assert_cold();
    assert!(cold.stderr.contains("C1712"), "{}", cold.stderr);
    assert!(
        cold.stderr.contains("laft check --refresh"),
        "{}",
        cold.stderr,
    );
}

#[test]
fn plan_and_apply_merge_the_overlays_too() {
    let fx = fixture!(pkg("hello", "1.0"));
    bumped(&fx);
    fx.laft(&["check", "--refresh"]).expect(0);
    let plan = fx.laft(&["plan"]).expect(0);
    assert!(
        plan.stderr.contains("hello 2.0  mine over core"),
        "{}",
        plan.stderr
    );
    let apply = fx.laft(&["apply", "-y"]).expect(0);
    assert!(
        apply.stderr.contains("hello 2.0  mine over core"),
        "{}",
        apply.stderr
    );
}

#[test]
fn an_older_url_overlay_index_is_refused_and_the_newer_record_stays() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    url_overlay(&fx);
    fx.laft(&["check", "--refresh"]).expect(0);
    let www = fx.dir().join("www-friends");
    let older = fx.dir().join("www-friends-older");
    copy_tree(&www, &older);
    url_overlay(&fx);
    fx.laft(&["check", "--refresh"]).expect(0);
    let record = fx.root().join("laft/state/index/overlay.friends.json");
    let newer = fs::read(&record).expect("the record");
    fs::remove_dir_all(&www).expect("removable");
    copy_tree(&older, &www);
    let run = fx.laft(&["check", "--refresh"]);
    assert_eq!(
        fs::read(&record).expect("the record"),
        newer,
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("generation"), "{}", run.stderr);
}

#[test]
fn a_url_overlay_signed_by_another_key_is_refused() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    let url = fx.publish_as(
        "friends",
        vec![pkg("gadget", "1.0")],
        Some(&recipes(fx.dir(), "friends", &["tool"])),
    );
    fx.configure(
        "",
        &format!(
            "  overlay friends {{ url = \"{url}\", key = \"RWSO9Zvh1ju0E6MO5PDnzQFYnptNxsLpLdwYSfm5Cs4Jc+14umRuka1M\" }}"
        ),
    );
    let run = fx.laft(&["check", "--refresh"]);
    assert_ne!(run.code, 0, "{}", run.stderr);
    assert!(!run.stderr.contains("overlaying"), "{}", run.stderr);
    assert!(
        !fx.root()
            .join("laft/state/index/overlay.friends.json")
            .exists()
    );
}

#[test]
fn a_url_overlay_that_extends_an_unconfigured_repository_is_refused() {
    let fx = fixture!(pkg("hello", "1.0"));
    fx.publish_as(
        "extra",
        vec![pkg("tool", "1.0")],
        Some(&recipes(fx.dir(), "extra", &["tool"])),
    );
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    let friends = recipes(fx.dir(), "friends", &[]);
    fs::write(
        friends.join("recipes.stav"),
        "recipe_repo friends {\n  extends = [\"extra\"]\n}\n",
    )
    .expect("writable");
    let url = fx.publish_overlay("friends", vec![pkg("gadget", "1.0")], &friends, "extra");
    fx.configure(
        "",
        &format!(
            "  overlay friends {{ url = \"{url}\", key = \"{}\" }}",
            fx.public_key()
        ),
    );
    let run = fx.laft(&["check", "--refresh"]).expect(11);
    assert!(run.stderr.contains("C1702"), "{}", run.stderr);
    assert!(
        run.stderr.contains("friends extends extra"),
        "{}",
        run.stderr
    );
}

/// Copies the tree `from` to `to`.
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("writable");
    for entry in fs::read_dir(from).expect("readable") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copyable");
        }
    }
}

fn settlement_fixture() -> Option<(support::Fixture, String)> {
    if let Some(reason) = support::unavailable() {
        eprintln!("skipping: {reason}");
        return None;
    }
    let probe = laft_test::tempdir();
    let build = probe.path().join("build");
    let out = probe.path().join("out");
    fs::create_dir(&build).expect("the probe build directory is writable");
    fs::create_dir(&out).expect("the probe output directory is writable");
    match laft_sandbox::Sandbox::new("/usr", build, out)
        .command("/usr/bin/true")
        .status()
    {
        Ok(status) => assert!(status.success(), "the sandbox probe exited with {status}"),
        Err(error) if error.refuses_namespaces() => {
            eprintln!("skipping: the build sandbox cannot create its namespaces: {error}");
            return None;
        }
        Err(error) => panic!("the build sandbox probe failed: {error}"),
    }

    for binary in ["laft-repo", "laft-build"] {
        let path = Path::new(env!("CARGO_BIN_EXE_laft")).with_file_name(binary);
        assert!(
            path.is_file(),
            "build {binary} next to laft: {}",
            path.display()
        );
    }
    let dash = fs::read("/usr/bin/dash").expect("the fixture needs the host's dash");
    let loader = fs::read("/lib64/ld-linux-x86-64.so.2").expect("the fixture needs the ELF loader");
    let libc = fs::read("/usr/lib/libc.so.6").expect("the fixture needs the host's libc");
    let mkdir = fs::read("/usr/bin/mkdir").expect("the fixture needs the host's mkdir");
    let cp = fs::read("/usr/bin/cp").expect("the fixture needs the host's cp");
    let chmod = fs::read("/usr/bin/chmod").expect("the fixture needs the host's chmod");
    let fx = support::Fixture::new(vec![]).expect("the temporary fixture can assemble generations");
    if rustix::process::getuid().is_root() {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(fx.dir(), fs::Permissions::from_mode(0o711))
            .expect("the build account can traverse the fixture directory");
    }

    let mut tools = Vec::new();
    for &name in laft_build::view::BUILD_BASE {
        tools.push(match name {
            "dash" => pkg(name, "1")
                .file("usr/bin/sh", &dash)
                .file("usr/lib/ld-linux-x86-64.so.2", &loader)
                .file("usr/lib/libc.so.6", &libc),
            "coreutils" => pkg(name, "1")
                .file("usr/bin/mkdir", &mkdir)
                .file("usr/bin/cp", &cp)
                .file("usr/bin/chmod", &chmod),
            _ => pkg(name, "1"),
        });
    }
    let builder = fx.publish_as("builder", tools, None);
    let policy = format!(
        "  build {{ missing = fail }}\n  repo builder {{ url = \"{builder}\", key = \"{}\" }}",
        fx.public_key()
    );
    Some((fx, policy))
}

#[test]
fn apply_settles_a_path_overlay_and_restores_the_signed_package_when_disabled() {
    const MARKER: &str = "usr/share/hello/settlement.txt";
    const DECLARATION: &str = "  overlay mine { path = ./overlays/mine }";
    const DISABLED: &str = "  overlay mine { path = ./overlays/mine, enable = false }";

    let Some((fx, policy)) = settlement_fixture() else {
        return;
    };
    let core = recipes(fx.dir(), "core", &["hello"]);
    fs::write(
        core.join("recipes/hello/package.stav"),
        r#"package hello {
  version = "1.0"
  summary = "A settlement probe"
  license = [MIT]
  empty = true
  variants = [dynamic]
  build custom {}
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = """
      mkdir -p "$DESTDIR/usr/share/hello"
      printf 'recipe %s\n' "$LAFT_VERSION" > "$DESTDIR/usr/share/hello/settlement.txt"
      """
  }
}
"#,
    )
    .expect("the core recipe is writable");
    fx.publish_with_recipes(
        vec![pkg("hello", "1.0").file(MARKER, b"signed ordinary package\n")],
        Some(&core),
    );
    fx.configure(", hello", &policy);
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    let root = laft_store::Root::new(fx.root());
    let ordinary = settlement_hello(&root, MARKER, b"signed ordinary package\n");
    assert_eq!(ordinary.version.to_string(), "1.0");

    overlay(
        &fx.root(),
        "\"core\"",
        &[("hello", "package hello {\n  version = force(\"2.0\")\n}\n")],
    );
    fx.configure(", hello", &format!("{policy}\n{DECLARATION}"));
    let checked = fx.laft(&["check", "--refresh"]).expect(0);
    assert!(
        checked.stderr.contains("hello 2.0  mine over core"),
        "{}",
        checked.stderr
    );
    let plan = fx.laft(&["plan", "--json"]).expect(0);
    let document = plan.json();
    let builds = document["builds"].as_array().expect("a build list");
    assert!(
        builds
            .iter()
            .any(|build| build["item"] == "hello" && build["version"] == "2.0"),
        "plan must select the merged hello despite build.missing = fail:\n{}\n{}",
        plan.stdout,
        plan.stderr
    );

    fx.configure(", hello@2.0", &format!("{policy}\n{DECLARATION}"));
    fx.laft(&["check"]).expect(0);
    fx.configure(", hello", &format!("{policy}\n{DECLARATION}"));

    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    let merged = settlement_hello(&root, MARKER, b"recipe 2.0\n");
    assert_eq!(merged.version.to_string(), "2.0");
    assert_ne!(merged.id, ordinary.id);
    let local = root.path().join("laft/local");
    let pool = local.join(format!("pool/{}.lpkg", merged.id));
    assert!(pool.is_file(), "the merged artifact is in the local pool");
    let sidecar = local.join(format!("buildinfo/{}.json", merged.id));
    let info = laft_build::Buildinfo::from_json(&fs::read(sidecar).expect("retained buildinfo"))
        .expect("the retained buildinfo parses");
    assert!(!info.bootstrap);
    assert!(
        info.recipe_repos
            .iter()
            .any(|repo| repo.name.as_str() == "core")
    );
    assert!(
        info.recipe_repos
            .iter()
            .any(|repo| repo.name.as_str() == "mine")
    );
    assert!(info.outputs.iter().any(|output| {
        output.name == merged.name && output.variant == merged.variant && output.id == merged.id
    }));

    settlement_apply_without_build(&fx);
    assert_eq!(
        settlement_hello(&root, MARKER, b"recipe 2.0\n").id,
        merged.id
    );

    fx.configure(", hello", &format!("{policy}\n{DISABLED}"));
    settlement_apply_without_build(&fx);
    let restored = settlement_hello(&root, MARKER, b"signed ordinary package\n");
    assert_eq!(restored.id, ordinary.id);
    assert!(
        pool.is_file(),
        "disabling the overlay did not delete its pool file"
    );
    assert_eq!(
        root.store()
            .manifest(&merged.dir)
            .expect("the merged store entry remains resident")
            .store_id(),
        merged.id
    );
}

fn settlement_hello(
    root: &laft_store::Root,
    marker: &str,
    bytes: &[u8],
) -> laft_store::PackageRecord {
    let number = root
        .default_generation()
        .expect("the default is readable")
        .expect("a default generation");
    let generation = root
        .generation(number)
        .expect("the default generation is readable");
    let hello = generation
        .packages
        .into_iter()
        .find(|p| p.name.as_str() == "hello")
        .expect("hello belongs to the default generation");
    let installed = root.path().join(format!("laft/gens/{number}")).join(marker);
    assert_eq!(
        fs::read(installed).expect("hello's installed marker"),
        bytes
    );
    let store = root.store();
    assert_eq!(
        store
            .manifest(&hello.dir)
            .expect("hello's store manifest")
            .store_id(),
        hello.id
    );
    assert_eq!(
        fs::read(store.path(&hello.dir).join(marker)).expect("hello's store marker"),
        bytes
    );
    hello
}

fn settlement_apply_without_build(fx: &support::Fixture) {
    let run = fx.laft(&["apply", "--json", "-y", "--no-gc"]).expect(0);
    let events = run.events();
    let planned = events
        .iter()
        .find(|event| event["event"] == "plan")
        .expect("a plan event");
    assert_eq!(
        planned["plan"]["builds"],
        serde_json::json!([]),
        "{}",
        run.stdout
    );
    assert!(
        events.iter().all(|event| event["event"] != "built"),
        "{}",
        run.stdout
    );
    assert_eq!(events.last().expect("a result event")["event"], "result");
}

#[test]
fn apply_installs_a_standalone_overlay_tool_and_replaces_ripgrep_without_core_inputs() {
    const TOOL: &str = "usr/bin/overlay-tool";
    const SCRIPT: &[u8] = b"#!/usr/bin/sh\nprintf 'standalone overlay\\n'\n";
    const MARKER: &str = "usr/share/ripgrep/version.txt";

    let Some((fx, policy)) = settlement_fixture() else {
        return;
    };
    let core = recipes(fx.dir(), "core", &["ripgrep"]);
    fs::write(
        core.join("recipes/ripgrep/package.stav"),
        format!(
            "package ripgrep {{\n  version = \"1.0\"\n{RECIPE}  patches = [./core-only.patch]\n}}\n"
        ),
    )
    .expect("the core recipe is writable");
    fs::write(
        core.join("recipes/ripgrep/core-only.patch"),
        "--- /dev/null\n+++ b/core-only.txt\n@@ -0,0 +1 @@\n+core patch\n",
    )
    .expect("the core patch is writable");
    fx.publish_with_recipes(
        vec![pkg("ripgrep", "1.0").file(MARKER, b"signed ripgrep\n")],
        Some(&core),
    );

    let overlays = fx.root().join("etc/laft/overlays");
    let standalone = recipes(&overlays, "standalone", &["overlay-tool"]);
    fs::write(
        standalone.join("recipes/overlay-tool/package.stav"),
        r#"package overlay-tool {
  version = "0.1"
  summary = "A standalone overlay tool"
  license = [MIT]
  empty = true
  variants = [dynamic]
  build custom {}
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = """
      mkdir -p "$DESTDIR/usr/bin"
      printf '%s\n' '#!/usr/bin/sh' "printf 'standalone overlay\n'" > "$DESTDIR/usr/bin/overlay-tool"
      chmod 755 "$DESTDIR/usr/bin/overlay-tool"
      """
  }
}
"#,
    )
    .expect("the standalone recipe is writable");

    overlay(
        &fx.root(),
        "\"core\"",
        &[(
            "ripgrep",
            r#"package ripgrep {
  version = "2.0"
  summary = "A replacement ripgrep"
  license = [MIT]
  empty = true
  variants = [dynamic]
  build custom {}
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = """
      mkdir -p "$DESTDIR/usr/share/ripgrep"
      printf 'replacement %s\n' "$LAFT_VERSION" > "$DESTDIR/usr/share/ripgrep/version.txt"
      """
  }
}
"#,
        )],
    );
    let earlier = recipes(&overlays, "earlier", &["ripgrep"]);
    fs::write(
        earlier.join("recipes.stav"),
        "recipe_repo earlier {\n  extends = [\"core\"]\n  replace = [ripgrep]\n}\n",
    )
    .expect("the replacement descriptor is writable");
    fx.configure(
        ", overlay-tool, ripgrep",
        &format!(
            "{policy}\n  overlay standalone {{ path = ./overlays/recipes-standalone }}\n  overlay earlier {{ path = ./overlays/recipes-earlier }}\n  overlay mine {{ path = ./overlays/mine, order = 1 }}"
        ),
    );
    fx.laft(&["check", "--refresh"]).expect(0);
    let listed = fx.laft(&["overlay", "list"]).expect(0);
    let planned = fx.laft(&["plan"]).expect(0);
    for (text, output) in [("plan", &planned.stdout), ("overlay list", &listed.stdout)] {
        assert!(
            output.contains("added by standalone") && output.contains("replaced by mine"),
            "{text} lacks recipe labels: {output}"
        );
    }
    let list = fx.laft(&["overlay", "list", "--json"]).expect(0).json();
    let rows = list["overlays"].as_array().expect("overlay rows");
    let row = |name: &str| {
        rows.iter()
            .find(|row| row["name"] == name)
            .expect("overlay listed")
    };
    assert_eq!(row("mine")["replaced"], serde_json::json!(["ripgrep"]));
    assert_eq!(
        row("standalone")["added"],
        serde_json::json!(["overlay-tool"])
    );
    assert_eq!(row("earlier")["packages"], serde_json::json!([]));
    let plan = fx.laft(&["plan", "--json"]).expect(0).json();
    let builds = plan["builds"].as_array().expect("planned builds");
    for (name, kind, root) in [
        ("ripgrep", "replaced", "mine"),
        ("overlay-tool", "added", "standalone"),
    ] {
        let build = builds
            .iter()
            .find(|build| build["item"] == name)
            .expect("build scheduled");
        assert_eq!(build["overlay_kind"], kind);
        assert_eq!(build["overlays"], serde_json::json!([root]));
    }
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);

    let root = laft_store::Root::new(fx.root());
    let number = root
        .default_generation()
        .unwrap()
        .expect("an active generation");
    let generation = root.generation(number).expect("the generation is readable");
    let active = root.path().join(format!("laft/gens/{number}"));
    let store = root.store();
    for (name, version, path, bytes, repo) in [
        ("overlay-tool", "0.1", TOOL, SCRIPT, "standalone"),
        ("ripgrep", "2.0", MARKER, b"replacement 2.0\n", "mine"),
    ] {
        let record = generation
            .packages
            .iter()
            .find(|p| p.name.as_str() == name)
            .unwrap_or_else(|| panic!("{name} belongs to the active generation"));
        assert_eq!(record.version.as_str(), version);
        assert_eq!(
            fs::read(active.join(path)).expect("installed payload"),
            bytes
        );
        assert_eq!(
            fs::read(store.path(&record.dir).join(path)).expect("store payload"),
            bytes
        );
        assert_eq!(
            store
                .manifest(&record.dir)
                .expect("store manifest")
                .store_id(),
            record.id
        );

        let sidecar = root
            .path()
            .join(format!("laft/local/buildinfo/{}.json", record.id));
        let info =
            laft_build::Buildinfo::from_json(&fs::read(sidecar).expect("retained buildinfo"))
                .expect("the retained buildinfo parses");
        assert!(!info.bootstrap);
        assert!(
            info.patches.is_empty(),
            "unexpected patches for {name}: {:?}",
            info.patches
        );
        assert_eq!(
            info.recipe_repos
                .iter()
                .map(|state| state.name.as_str())
                .collect::<Vec<_>>(),
            [repo]
        );
        assert!(info.outputs.iter().any(|output| {
            output.name == record.name && output.variant == record.variant && output.id == record.id
        }));
    }

    let output = std::process::Command::new(active.join(TOOL))
        .current_dir(root.path())
        .env_clear()
        .output()
        .expect("the installed fixture script runs");
    assert!(
        output.status.success(),
        "the fixture script exited with {}",
        output.status
    );
    assert_eq!(output.stdout, b"standalone overlay\n");
}

const PROVENANCE_MARKER: &str = "usr/share/hello/settlement.txt";

fn provenance_fixture() -> Option<(support::Fixture, laft_core::StoreId)> {
    let (fx, policy) = settlement_fixture()?;
    let core = recipes(fx.dir(), "core", &["hello"]);
    fs::write(
        core.join("recipes/hello/package.stav"),
        r#"package hello {
  version = "1.0"
  summary = "A settlement probe"
  license = [MIT]
  empty = true
  variants = [dynamic]
  build custom {}
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = """
      mkdir -p "$DESTDIR/usr/share/hello"
      printf 'recipe %s\n' "$LAFT_VERSION" > "$DESTDIR/usr/share/hello/settlement.txt"
      """
  }
}
"#,
    )
    .expect("the core recipe is writable");
    fx.publish_with_recipes(
        vec![pkg("hello", "1.0").file(PROVENANCE_MARKER, b"signed ordinary package\n")],
        Some(&core),
    );
    fx.configure(", hello", &policy);
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    let root = laft_store::Root::new(fx.root());
    let ordinary = settlement_hello(&root, PROVENANCE_MARKER, b"signed ordinary package\n");

    overlay(
        &fx.root(),
        "\"core\"",
        &[(
            "hello",
            "package hello {\n  summary = force(\"A path overlay probe\")\n}\n",
        )],
    );
    let friends_recipes = recipes(fx.dir(), "friends", &["hello"]);
    fs::write(
        friends_recipes.join("recipes.stav"),
        "recipe_repo friends {\n  extends = [\"core\"]\n}\n",
    )
    .expect("writable");
    fs::write(
        friends_recipes.join("recipes/hello/package.stav"),
        "package hello {\n  version = force(\"3.0\")\n}\n",
    )
    .expect("writable");
    let url = fx.publish_overlay(
        "friends",
        vec![pkg("gadget", "1.0")],
        &friends_recipes,
        "core",
    );
    let bystander = fx.root().join("etc/laft/overlays/bystander");
    fs::create_dir_all(bystander.join("recipes/hello")).expect("writable");
    fs::write(
        bystander.join("recipes.stav"),
        "recipe_repo bystander {\n  extends = [\"builder\"]\n}\n",
    )
    .expect("writable");
    fs::write(
        bystander.join("recipes/hello/package.stav"),
        "package hello {\n  version = force(\"9.9\")\n}\n",
    )
    .expect("writable");
    fx.configure(
        ", hello",
        &format!(
            "{policy}\n  overlay mine {{ path = ./overlays/mine, order = 1 }}\n  \
             overlay friends {{ url = \"{url}\", key = \"{}\", order = 2 }}\n  \
             overlay bystander {{ path = ./overlays/bystander, order = 3 }}",
            fx.public_key()
        ),
    );
    let checked = fx.laft(&["check", "--refresh"]).expect(0);
    assert!(
        checked
            .stderr
            .contains("hello 3.0  mine, friends over core"),
        "{}",
        checked.stderr
    );
    assert!(
        checked.stderr.contains("warning[C1709]") && checked.stderr.contains("overlay bystander"),
        "{}",
        checked.stderr
    );

    Some((fx, ordinary.id))
}

#[test]
fn apply_retains_clean_overlay_provenance_for_a_path_and_a_url_overlay() {
    let Some((fx, ordinary)) = provenance_fixture() else {
        return;
    };
    let root = laft_store::Root::new(fx.root());
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    let merged = settlement_hello(&root, PROVENANCE_MARKER, b"recipe 3.0\n");
    assert_ne!(merged.id, ordinary);

    let sidecar = root
        .path()
        .join("laft/local/buildinfo")
        .join(format!("{}.json", merged.id));
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(&sidecar).expect("retained buildinfo"))
            .expect("the retained buildinfo parses");
    let repos = record["recipe_repos"]
        .as_array()
        .expect("the recipe repositories");
    let names: Vec<&str> = repos
        .iter()
        .map(|repo| repo["name"].as_str().expect("a repository name"))
        .collect();
    assert_eq!(names, ["core", "mine", "friends"], "{}", record);
    let mine = repos
        .iter()
        .find(|repo| repo["name"] == "mine")
        .expect("the path overlay contributed");
    let friends = repos
        .iter()
        .find(|repo| repo["name"] == "friends")
        .expect("the URL overlay contributed");
    assert_eq!(mine["dirty"], serde_json::json!(false), "{}", record);
    assert_eq!(friends["dirty"], serde_json::json!(false), "{}", record);
    assert_eq!(mine["commit"], serde_json::Value::Null, "{}", record);
    assert_eq!(friends["commit"], serde_json::Value::Null, "{}", record);
    assert_eq!(
        mine["overlay"]["kind"],
        serde_json::json!("tree"),
        "{}",
        record
    );
    let tree = fx.root().join("etc/laft/overlays/mine");
    let normalized = fx.dir().join("expected-overlay.tar");
    laft_build::normalized_tarball(&tree, &normalized).expect("the path tree can be normalized");
    let digest = laft_core::Blake3Hash::read(fs::File::open(normalized).unwrap()).unwrap();
    assert_eq!(mine["overlay"]["blake3"], digest.to_string());
    assert_eq!(
        friends["overlay"]["kind"],
        serde_json::json!("snapshot"),
        "{}",
        record
    );
    let snapshot = friends_snapshot(&fx);
    let archive =
        fs::read(fx.dir().join("www-friends").join(&snapshot.file)).expect("the recipe archive");
    assert_eq!(
        laft_core::Blake3Hash::of(&archive),
        snapshot.blake3,
        "the archive matches the digest its signed index records"
    );
    assert_eq!(
        friends["overlay"]["blake3"],
        serde_json::json!(snapshot.blake3.to_string()),
        "the URL identity is the digest of the fetched archive, not of the extracted tree\n{}",
        record
    );
}

const OVERLAY_LABEL: &str = "(overlay mine, friends)";
const OVERLAY_NAMES: [&str; 2] = ["mine", "friends"];

#[test]
fn plan_labels_a_scheduled_overlay_build() {
    let Some((fx, _)) = provenance_fixture() else {
        return;
    };
    let plan = fx.laft(&["plan"]).expect(0);
    let build_row = plan
        .stdout
        .split_once("  build from recipe snapshots\n")
        .and_then(|(_, section)| {
            section.lines().find(|line| {
                let mut fields = line.split_whitespace().skip(1);
                fields.next() == Some("hello") && fields.next() == Some("3.0")
            })
        })
        .unwrap_or_else(|| panic!("no scheduled hello 3.0 build:\n{}", plan.stdout));
    assert!(
        build_row.contains(&format!("hello 3.0 {OVERLAY_LABEL}")),
        "{}",
        plan.stdout
    );
    assert_eq!(build_row.matches("(overlay ").count(), 1, "{build_row}");
}

#[test]
fn plan_json_lists_a_scheduled_builds_overlay_contributors() {
    let Some((fx, _)) = provenance_fixture() else {
        return;
    };
    let plan = fx.laft(&["plan", "--json"]).expect(0);
    let doc = plan.json();
    let build = doc["builds"]
        .as_array()
        .expect("a build list")
        .iter()
        .find(|build| build["item"] == "hello" && build["version"] == "3.0")
        .unwrap_or_else(|| panic!("no scheduled hello 3.0 build:\n{}", plan.stdout));
    assert_eq!(
        build["overlays"],
        serde_json::json!(OVERLAY_NAMES),
        "{}",
        plan.stdout
    );
}

fn publish_overlay_hello(fx: &support::Fixture) -> laft_store::PackageRecord {
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    let root = laft_store::Root::new(fx.root());
    let hello = settlement_hello(&root, PROVENANCE_MARKER, b"recipe 3.0\n");
    assert_eq!(hello.version.as_str(), "3.0");
    hello
}

#[test]
fn info_labels_the_published_local_overlay_artifact() {
    let Some((fx, _)) = provenance_fixture() else {
        return;
    };
    publish_overlay_hello(&fx);
    let info = fx.laft(&["info", "hello@3.0"]).expect(0);
    let repo = info
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("repo "))
        .expect("a repository row");
    assert_eq!(
        repo.trim(),
        format!("local {OVERLAY_LABEL}"),
        "{}",
        info.stdout
    );
}

#[test]
fn info_json_lists_the_published_local_artifacts_overlay_contributors() {
    let Some((fx, _)) = provenance_fixture() else {
        return;
    };
    let merged = publish_overlay_hello(&fx);
    let info = fx.laft(&["info", "--json", "hello@3.0"]).expect(0);
    let doc = info.json();
    assert_eq!(doc["repo"], "local", "{}", info.stdout);
    assert_eq!(doc["id"], merged.id.to_string(), "{}", info.stdout);
    assert_eq!(
        doc["overlays"],
        serde_json::json!(OVERLAY_NAMES),
        "{}",
        info.stdout
    );
}

fn hello_system_transition<'a>(plan: &'a serde_json::Value, kind: &str) -> &'a serde_json::Value {
    assert_eq!(plan["builds"], serde_json::json!([]), "{plan}");
    plan["views"]["system"][kind]
        .as_array()
        .expect("a list of system changes")
        .iter()
        .find(|change| change["name"] == "hello")
        .unwrap_or_else(|| panic!("no hello entry under views.system.{kind}:\n{plan}"))
}

fn without_overlay_annotation(package: &serde_json::Value) -> bool {
    package
        .get("overlays")
        .is_none_or(|list| list.as_array().is_some_and(Vec::is_empty))
}

fn retained_overlay_plan_fixture() -> Option<(
    support::Fixture,
    laft_store::PackageRecord,
    laft_store::PackageRecord,
)> {
    let (fx, ordinary_id) = provenance_fixture()?;
    let merged = publish_overlay_hello(&fx);
    assert_ne!(merged.id, ordinary_id);

    let config = fx.root().join("etc/laft/system.stav");
    let enabled = fs::read_to_string(&config).expect("the fixture config is readable");
    let disabled = enabled
        .replace("overlay mine {", "overlay mine { enable = false,")
        .replace("overlay friends {", "overlay friends { enable = false,")
        .replace("overlay bystander {", "overlay bystander { enable = false,");
    fs::write(&config, disabled).expect("the fixture config is writable");

    let disabled = fx.laft(&["plan", "--ascii"]).expect(0);
    assert!(
        !disabled.stdout.contains("(overlay "),
        "{}",
        disabled.stdout
    );
    let disabled = fx.laft(&["plan", "--json"]).expect(0).json();
    let change = hello_system_transition(&disabled, "downgraded");
    assert_eq!(change["from"]["id"], merged.id.to_string(), "{disabled}");
    assert_eq!(change["to"]["id"], ordinary_id.to_string(), "{disabled}");
    assert!(without_overlay_annotation(&change["to"]), "{disabled}");

    settlement_apply_without_build(&fx);
    let root = laft_store::Root::new(fx.root());
    let ordinary = settlement_hello(&root, PROVENANCE_MARKER, b"signed ordinary package\n");
    assert_eq!(ordinary.id, ordinary_id);
    fs::write(config, enabled).expect("the fixture config is writable");
    Some((fx, ordinary, merged))
}

#[test]
fn plan_labels_only_the_selected_retained_overlay_artifact() {
    let Some((fx, ordinary, merged)) = retained_overlay_plan_fixture() else {
        return;
    };
    let plan = fx.laft(&["plan", "--ascii"]).expect(0);
    let row = plan
        .stdout
        .split_once("  system\n")
        .and_then(|(_, section)| {
            section
                .lines()
                .take_while(|line| line.starts_with("    "))
                .find(|line| line.split_whitespace().nth(1) == Some("hello"))
        })
        .unwrap_or_else(|| panic!("no hello change under system:\n{}", plan.stdout));
    assert!(
        !plan.stdout.contains("build from recipe snapshots"),
        "{}",
        plan.stdout
    );
    let transition = row.split_whitespace().skip(1).collect::<Vec<_>>().join(" ");
    assert_eq!(
        transition,
        format!(
            "hello {}-r{} -> {}-r{} {OVERLAY_LABEL}",
            ordinary.version, ordinary.rev, merged.version, merged.rev
        ),
        "{}",
        plan.stdout
    );
    assert_eq!(
        plan.stdout.matches("(overlay ").count(),
        1,
        "{}",
        plan.stdout
    );
}

#[test]
fn plan_json_lists_overlay_contributors_on_the_retained_target() {
    let Some((fx, ordinary, merged)) = retained_overlay_plan_fixture() else {
        return;
    };
    let plan = fx.laft(&["plan", "--json"]).expect(0).json();
    let change = hello_system_transition(&plan, "upgraded");
    assert_eq!(change["from"]["id"], ordinary.id.to_string(), "{plan}");
    assert_eq!(change["to"]["id"], merged.id.to_string(), "{plan}");
    assert!(without_overlay_annotation(&change["from"]), "{plan}");
    assert_eq!(
        change["to"]["overlays"],
        serde_json::json!(OVERLAY_NAMES),
        "{plan}"
    );
}

fn friends_snapshot(fx: &support::Fixture) -> laft_index::RecipeSnapshot {
    let published = laft_index::Index::decode(
        &fs::read(
            fx.dir()
                .join("www-friends/channels/current/x86_64-v3/index.json.zst"),
        )
        .expect("the published overlay index"),
    )
    .expect("the published overlay index decodes");
    published
        .recipes
        .expect("the URL overlay publishes a recipe snapshot")
}

#[test]
fn apply_uses_signed_url_overlay_bytes_even_if_the_extracted_cache_changed() {
    let Some((fx, _)) = provenance_fixture() else {
        return;
    };
    let snapshot = friends_snapshot(&fx);
    let dirty = fx
        .root()
        .join("laft/cache/recipes")
        .join(snapshot.blake3.to_string())
        .join("recipes/hello/package.stav");
    let signed = fs::read_to_string(&dirty).expect("check populated the extracted cache");
    assert!(signed.contains("3.0"));
    fs::write(&dirty, "package hello {\n  version = force(\"9.9\")\n}\n")
        .expect("the extracted cache is mutable");

    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    let root = laft_store::Root::new(fx.root());
    let merged = settlement_hello(&root, PROVENANCE_MARKER, b"recipe 3.0\n");
    assert_eq!(merged.version.to_string(), "3.0");
    let path = fx
        .root()
        .join("laft/local/buildinfo")
        .join(format!("{}.json", merged.id));
    let info = laft_build::Buildinfo::from_json(&fs::read(path).unwrap()).unwrap();
    let friends = info
        .recipe_repos
        .iter()
        .find(|repo| repo.name.as_str() == "friends")
        .unwrap();
    assert!(!friends.dirty);
    assert_eq!(friends.commit, None);
    assert_eq!(
        friends.overlay,
        Some(laft_build::OverlayIdentity::Snapshot {
            blake3: snapshot.blake3
        })
    );
    assert!(
        !fs::read_dir(fx.root().join("laft")).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".overlay-recipes-")
        }),
        "apply removes its protected staging directory"
    );
}

#[test]
fn apply_keeps_using_a_valid_path_overlay_the_archive_cannot_represent() {
    let Some((fx, _)) = provenance_fixture() else {
        return;
    };
    let mine = fx.root().join("etc/laft/overlays/mine");
    let recipe = mine.join("recipes/hello/package.stav");
    fs::rename(&recipe, mine.join("hello.stav")).unwrap();
    std::os::unix::fs::symlink("../../hello.stav", &recipe).unwrap();

    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    let root = laft_store::Root::new(fx.root());
    let merged = settlement_hello(&root, PROVENANCE_MARKER, b"recipe 3.0\n");
    let path = fx
        .root()
        .join("laft/local/buildinfo")
        .join(format!("{}.json", merged.id));
    let info = laft_build::Buildinfo::from_json(&fs::read(path).unwrap()).unwrap();
    let mine = info
        .recipe_repos
        .iter()
        .find(|repo| repo.name.as_str() == "mine")
        .unwrap();
    assert!(mine.dirty);
    assert_eq!(mine.commit, None);
    assert_eq!(mine.overlay, None);
}

#[test]
fn apply_reports_soname_removed_by_overlay_without_rebuilding_the_dependent() {
    const LIBRARY: &[u8] = include_bytes!("../../laft-elf/tests/fixtures/libversioned.so");
    const PROGRAM: &[u8] = include_bytes!("../../laft-elf/tests/fixtures/program");
    const LIBRARY_PATH: &str = "usr/lib/libversioned.so.1";
    const PROGRAM_PATH: &str = "usr/bin/link-client";

    let Some((fx, policy)) = settlement_fixture() else {
        return;
    };
    let soname = laft_elf::inspect(LIBRARY)
        .expect("a readable ELF library")
        .expect("an ELF library")
        .soname
        .expect("a SONAME");
    assert_eq!(soname.as_str(), "libversioned.so.1");
    let program = laft_elf::inspect(PROGRAM)
        .expect("a readable ELF program")
        .expect("an ELF program");
    let required = format!("so:{soname}");
    assert_eq!(program.needed, [laft_elf::Library::Soname(soname)]);

    let core = recipes(fx.dir(), "core", &["libprobe", "link-client"]);
    let lib_recipe = core.join("recipes/libprobe");
    fs::create_dir(lib_recipe.join("files")).expect("the recipe directory is writable");
    fs::write(lib_recipe.join("files/libversioned.so.1"), LIBRARY).expect("writable");
    fs::write(
        lib_recipe.join("package.stav"),
        r#"package libprobe {
  version = "1.0"
  summary = "A shared library"
  license = [MIT]
  empty = true
  recipe_files = [./files/libversioned.so.1]
  strip = false
  build custom {}
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = """
      mkdir -p "$DESTDIR/usr/lib"
      cp "$RECIPE/files/libversioned.so.1" "$DESTDIR/usr/lib/libversioned.so.1"
      """
  }
}
"#,
    )
    .expect("the core recipe is writable");
    fx.publish_with_recipes(
        vec![
            pkg("libprobe", "1.0")
                .file(LIBRARY_PATH, LIBRARY)
                .provides(&required),
            pkg("link-client", "1.0")
                .file(PROGRAM_PATH, PROGRAM)
                .depends(&required),
        ],
        Some(&core),
    );
    fx.configure(", link-client", &policy);
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    let root = laft_store::Root::new(fx.root());
    let number = root
        .default_generation()
        .expect("readable")
        .expect("a default");
    let generation = root.generation(number).expect("a readable generation");
    let client = generation
        .packages
        .iter()
        .find(|package| package.name.as_str() == "link-client")
        .expect("the published client was installed");
    let store = root.store();
    assert_eq!(
        fs::read(store.path(&client.dir).join(PROGRAM_PATH)).expect("the published ELF program"),
        PROGRAM
    );

    overlay(
        &fx.root(),
        "\"core\"",
        &[(
            "libprobe",
            r#"package libprobe {
  version = force("2.0")
  phases {
    install = force("""
      mkdir -p "$DESTDIR/usr/share/libprobe"
      printf 'no shared library\n' > "$DESTDIR/usr/share/libprobe/marker"
      """)
  }
}
"#,
        )],
    );
    fx.configure(
        ", link-client",
        &format!("{policy}\n  overlay mine {{ path = ./overlays/mine }}"),
    );
    let run = fx.laft(&["apply", "--json", "-y", "--no-gc"]).expect(4);
    let events: Vec<serde_json::Value> = run
        .stdout
        .lines()
        .filter(|line| line.starts_with('{'))
        .map(|line| serde_json::from_str(line).expect("a JSON event"))
        .collect();
    let plan = events
        .iter()
        .find(|event| event["event"] == "plan")
        .expect("a plan");
    let builds = plan["plan"]["builds"].as_array().expect("planned builds");
    assert_eq!(builds.len(), 1, "{}", run.stdout);
    assert_eq!(builds[0]["item"], "libprobe", "{}", run.stdout);
    assert_eq!(builds[0]["version"], "2.0", "{}", run.stdout);
    let built = events
        .iter()
        .find(|event| event["event"] == "built")
        .expect("a completed build round");
    assert_eq!(
        built["packages"],
        serde_json::json!(["libprobe"]),
        "{}",
        run.stdout
    );
    assert!(
        events.iter().all(|event| event["event"] != "result"),
        "{}",
        run.stdout
    );
    assert_eq!(root.default_generation().expect("readable"), Some(number));
    assert_eq!(
        store
            .manifest(&client.dir)
            .expect("the published client remains")
            .store_id(),
        client.id
    );

    let error = events.last().expect("a resolution error");
    assert_eq!(error["event"], "error", "{}", run.stdout);
    assert_eq!(error["code"], "S007", "{}", run.stdout);
    let message = error["message"].as_str().expect("an error message");
    assert!(
        message.contains(&required) && message.contains("link-client"),
        "{}",
        run.stdout
    );
    let detail = &error["detail"];
    let hints = detail["hints"].as_array().expect("the hint list");
    let context = detail["context"].as_array().expect("the context list");
    let names_overlay =
        |line: &str| line.contains("overlay") && line.contains("mine") && line.contains("libprobe");
    assert!(
        hints
            .iter()
            .filter_map(|line| line.as_str())
            .any(names_overlay)
            || context
                .iter()
                .filter_map(|line| line.as_str())
                .any(|line| line.trim_start().starts_with("hint:") && names_overlay(line)),
        "{}",
        run.stdout
    );
}
