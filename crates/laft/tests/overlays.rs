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
