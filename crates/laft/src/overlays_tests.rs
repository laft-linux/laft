use super::*;
use std::fs;

fn name(text: &str) -> Name {
    text.parse().expect("a name")
}

fn overlay(overlay: &str, extends: &[&str], names: &[&str]) -> Overlay {
    Overlay {
        name: name(overlay),
        path: PathBuf::from(format!("/etc/laft/overlays/{overlay}")),
        extends: extends.iter().map(|n| name(n)).collect(),
        replace: BTreeSet::new(),
        names: names.iter().map(|n| name(n)).collect(),
    }
}

fn owners(pairs: &[(&str, &str)]) -> BTreeMap<Name, Name> {
    pairs.iter().map(|(n, r)| (name(n), name(r))).collect()
}

#[test]
fn only_the_configured_repo_named_local_owns_names_for_overlays() {
    let make_index = |package: &str, implicit_local| {
        let mut index = crate::apply_tests::index("local", 1);
        index.implicit_local = implicit_local;
        index.accepted.index.yanked.push(laft_index::Yank {
            id: laft_core::StoreId::from_manifest_hash(&laft_core::Blake3Hash::of(
                package.as_bytes(),
            )),
            name: name(package),
            version: "1".parse().expect("a version"),
            rev: 1,
            variant: Variant::default(),
            options: BTreeMap::new(),
            reason: "withdrawn".to_owned(),
            time: laft_core::Timestamp::now(),
        });
        index
    };
    let indexes = [make_index("built", true), make_index("published", false)];
    let overlays = [overlay("friends", &["local"], &["built", "published"])];
    let actual = owners_of(&overlays, &indexes).expect("unambiguous ownership");
    assert_eq!(actual, owners(&[("published", "local")]));
}

#[test]
fn an_overlay_contributes_to_the_names_of_the_repositories_it_extends() {
    let overlays = [overlay("mine", &["core"], &["hello", "tool"])];
    let (names, ignored) = contributors(&overlays, &owners(&[("hello", "core")]));
    assert!(ignored.is_empty());
    assert_eq!(
        names[&name("hello")],
        Contributors {
            owner: Some(name("core")),
            replaced: false,
            overlays: vec![name("mine")],
        }
    );
    assert_eq!(
        names[&name("tool")],
        Contributors {
            owner: None,
            replaced: false,
            overlays: vec![name("mine")],
        }
    );
}

#[test]
fn a_file_for_a_name_of_a_repository_the_overlay_does_not_extend_takes_no_part() {
    let overlays = [
        overlay("first", &["core"], &["hello"]),
        overlay("second", &["extra"], &["hello"]),
    ];
    let (names, ignored) = contributors(&overlays, &owners(&[("hello", "extra")]));
    assert_eq!(names[&name("hello")].overlays, vec![name("second")]);
    assert_eq!(
        ignored,
        vec![Ignored {
            overlay: name("first"),
            name: name("hello"),
            owner: name("extra"),
        }]
    );
}

#[test]
fn a_name_only_ignored_files_touch_is_not_overlaid() {
    let overlays = [overlay("mine", &["core"], &["hello"])];
    let (names, ignored) = contributors(&overlays, &owners(&[("hello", "extra")]));
    assert!(names.is_empty());
    assert_eq!(ignored.len(), 1);
}

#[test]
fn overlays_contribute_in_the_order_they_are_given() {
    let overlays = [
        overlay("zeta", &["core"], &["hello"]),
        overlay("alpha", &["core"], &["hello"]),
    ];
    let (names, _) = contributors(&overlays, &owners(&[("hello", "core")]));
    assert_eq!(
        names[&name("hello")].overlays,
        vec![name("zeta"), name("alpha")]
    );
}

#[test]
fn enabled_path_overlays_apply_in_order_then_by_name() {
    let dir = laft_test::tempdir();
    let mut config = BTreeMap::new();
    for (overlay, order) in [("b", 1), ("a", 1), ("c", 0)] {
        let path = write_repo(dir.path(), overlay, "\"core\"", &[]);
        config.insert(
            name(overlay),
            laft_config::Overlay {
                source: OverlaySource::Path(path),
                order,
                enable: true,
            },
        );
    }
    let off = write_repo(dir.path(), "off", "\"core\"", &[]);
    config.insert(
        name("off"),
        laft_config::Overlay {
            source: OverlaySource::Path(off),
            order: 0,
            enable: false,
        },
    );
    let names: Vec<String> = ordered(path_overlays(&config).expect("the overlays open"))
        .iter()
        .map(|o| o.name.to_string())
        .collect();
    assert_eq!(names, ["c", "a", "b"]);
}

/// Writes the recipe repository `repo` below `dir`, extending `extends`,
/// with the recipes `files` of `(name, body)`.
fn write_repo(dir: &Path, repo: &str, extends: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = dir.join(repo);
    fs::create_dir_all(&root).expect("writable");
    fs::write(
        root.join("recipes.stav"),
        format!("recipe_repo {repo} {{\n  extends = [{extends}]\n}}\n"),
    )
    .expect("writable");
    for (recipe, body) in files {
        let path = root.join("recipes").join(recipe).join("package.stav");
        fs::create_dir_all(path.parent().expect("a parent")).expect("writable");
        fs::write(path, body).expect("writable");
    }
    root
}

const HELLO: &str = r#"package hello {
  version = "1.0"
  summary = "Say hello"
  license = [MIT]
  source main {
    url    = ["https://example.org/hello-#{self.version}.tar.gz"]
    sha256 = "sha256:1111111111111111111111111111111111111111111111111111111111111111"
  }
  patches = [./base.patch]
  build custom {}
}
"#;

/// A base repository whose descriptor says `core`, with `hello`.
fn base(dir: &Path) -> PathBuf {
    let root = write_repo(dir, "core", "", &[("hello", HELLO)]);
    fs::write(root.join("recipes/hello/base.patch"), "--- a\n+++ b\n").expect("writable");
    root
}

#[test]
fn a_version_bump_reaches_every_url_built_from_it() {
    let dir = laft_test::tempdir();
    let mine = write_repo(
        dir.path(),
        "mine",
        "\"main\"",
        &[(
            "hello",
            "package hello {\n  version = force(\"2.0\")\n  source main { sha256 = force(\"sha256:2222222222222222222222222222222222222222222222222222222222222222\") }\n}\n",
        )],
    );
    let repos = [(name("main"), base(dir.path())), (name("mine"), mine)];
    let evaluation = merged(&repos, &name("hello"), &BTreeMap::new()).expect("the overlay merges");
    let recipe = &evaluation.recipes[0];
    assert_eq!(recipe.version.as_str(), "2.0");
    let laft_build::Fetch::Url { urls, .. } = &recipe.sources[0].fetch;
    assert_eq!(urls, &["https://example.org/hello-2.0.tar.gz"]);
    let contributing: Vec<&str> = recipe.repos.iter().map(|r| r.as_str()).collect();
    assert_eq!(contributing, ["main", "mine"]);
}

#[test]
fn an_overlay_that_adds_a_patch_keeps_the_base_patches() {
    let dir = laft_test::tempdir();
    let mine = write_repo(
        dir.path(),
        "mine",
        "\"core\"",
        &[("hello", "package hello {\n  patches = [./mine.patch]\n}\n")],
    );
    fs::write(mine.join("recipes/hello/mine.patch"), "--- a\n+++ b\n").expect("writable");
    let repos = [(name("core"), base(dir.path())), (name("mine"), mine)];
    let evaluation = merged(&repos, &name("hello"), &BTreeMap::new()).expect("the overlay merges");
    let patches: Vec<&str> = evaluation.recipes[0]
        .patches
        .iter()
        .map(|p| p.path.as_str())
        .collect();
    assert_eq!(
        patches,
        [
            "/build/recipes/core/hello/base.patch",
            "/build/recipes/mine/hello/mine.patch"
        ]
    );
}

#[test]
fn an_override_without_force_is_reported_at_the_overlay_file() {
    let dir = laft_test::tempdir();
    let mine = write_repo(
        dir.path(),
        "mine",
        "\"core\"",
        &[("hello", "package hello {\n  version = \"2.0\"\n}\n")],
    );
    let repos = [
        (name("core"), base(dir.path())),
        (name("mine"), mine.clone()),
    ];
    let failure = merged(&repos, &name("hello"), &BTreeMap::new()).expect_err("a conflict");
    let report = failure.report.expect("a report with locations");
    let text = report.to_string();
    assert!(
        text.contains(
            &mine
                .join("recipes/hello/package.stav")
                .display()
                .to_string()
        ),
        "{text}"
    );
}

#[test]
fn an_overlay_extends_only_enabled_repositories() {
    let repo = |enable| laft_config::Repo {
        url: "https://x.example".to_owned(),
        mirrors: Vec::new(),
        key: "RWSO9Zvh1ju0E6MO5PDnzQFYnptNxsLpLdwYSfm5Cs4Jc+14umRuka1M"
            .parse()
            .expect("a key"),
        keys: Vec::new(),
        channel: name("current"),
        profile: None,
        priority: 0,
        enable,
        allow_http: false,
    };
    let repos = BTreeMap::from([(name("core"), repo(true)), (name("extra"), repo(false))]);
    assert!(check_extends(&overlay("friends", &["core"], &[]), &repos).is_ok());
    for base in ["extra", "missing"] {
        let failure = check_extends(&overlay("friends", &["core", base], &[]), &repos)
            .expect_err("not an enabled repository");
        assert_eq!(failure.code.as_deref(), Some("C1702"));
        assert!(failure.message.contains(base), "{}", failure.message);
    }
}

#[test]
fn the_base_merges_first_then_the_overlays_in_the_order_they_apply() {
    let dir = laft_test::tempdir();
    let core = base(dir.path());
    let late = write_repo(
        dir.path(),
        "late",
        "\"core\"",
        &[(
            "hello",
            "package hello {\n  version = force(\"2.0\")\n  patches = [./late.patch]\n}\n",
        )],
    );
    fs::write(late.join("recipes/hello/late.patch"), "--- a\n+++ b\n").expect("writable");
    let early = write_repo(
        dir.path(),
        "early",
        "\"core\"",
        &[("hello", "package hello {\n  patches = [./early.patch]\n}\n")],
    );
    fs::write(early.join("recipes/hello/early.patch"), "--- a\n+++ b\n").expect("writable");
    let config = BTreeMap::from([
        (
            name("late"),
            laft_config::Overlay {
                source: OverlaySource::Path(late),
                order: 1,
                enable: true,
            },
        ),
        (
            name("early"),
            laft_config::Overlay {
                source: OverlaySource::Path(early),
                order: 0,
                enable: true,
            },
        ),
    ]);
    let overlays = ordered(path_overlays(&config).expect("the overlays open"));
    let (names, _) = contributors(&overlays, &owners(&[("hello", "core")]));
    let bases = BTreeMap::from([(name("core"), core)]);
    let merged =
        merge_all(&overlays, names, &bases, &|_| BTreeMap::new()).expect("the overlays merge");
    let hello = &merged[&name("hello")];
    assert_eq!(
        hello.contributors.overlays,
        vec![name("early"), name("late")]
    );
    let recipe = &hello.recipes[0];
    let laft_build::Fetch::Url { urls, .. } = &recipe.sources[0].fetch;
    assert_eq!(urls, &["https://example.org/hello-2.0.tar.gz"]);
    let patches: Vec<&str> = recipe.patches.iter().map(|p| p.path.as_str()).collect();
    assert_eq!(
        patches,
        [
            "/build/recipes/core/hello/base.patch",
            "/build/recipes/early/hello/early.patch",
            "/build/recipes/late/hello/late.patch",
        ]
    );
}

#[test]
fn a_merged_split_routes_to_its_origin_with_the_declared_defaults() {
    let dir = laft_test::tempdir();
    let core = base(dir.path());
    let mine = write_repo(
        dir.path(),
        "mine",
        "\"main\"",
        &[(
            "hello",
            "package hello {\n  split = [doc]\n  subpackage extra { files = [\"usr/share/**\"] }\n}\n",
        )],
    );
    fs::write(
        core.join("recipes/hello/options.stav"),
        "struct Options {\n  ## Enable another build mode.\n  llvm: Bool = false\n}\n",
    )
    .unwrap();
    let overlays = [open(&name("custom"), &mine).unwrap()];
    let (contributors, _) = contributors(&overlays, &owners(&[("hello", "main")]));
    let merged = merge_all(
        &overlays,
        contributors,
        &BTreeMap::from([(name("main"), core.clone())]),
        &|_| BTreeMap::from([("llvm".to_owned(), OptionValue::Bool(true))]),
    )
    .unwrap();
    let routes = Routes::of(&merged, &[]).unwrap();
    let split = name("hello-extra");
    let route = routes.get(&split, laft_core::Variant::Dynamic).unwrap();
    assert_eq!(route.recipe.name, name("hello"));
    assert_eq!(
        route.source.roots,
        [(name("main"), core), (name("custom"), mine)]
    );
    assert_eq!(route.source.defaults["llvm"], OptionValue::Bool(false));
    assert_eq!(route.recipe.option_values["llvm"], OptionValue::Bool(true));
    assert!(routes.owns(&split));
    let doc = name("hello-doc");
    assert!(routes.owns(&doc));
    assert!(routes.get(&doc, Variant::Dynamic).is_some());
    assert!(routes.get(&split, laft_core::Variant::Static).is_none());
}
