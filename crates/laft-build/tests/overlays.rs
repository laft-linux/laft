//! Overlays merge into the recipes of the repositories they extend.

mod support;

use laft_build::{Error, Fetch, RecipeRepo, Repos};

fn overlay(dir: &std::path::Path, recipe: &str) -> std::path::PathBuf {
    support::write_repo(
        &dir.join("personal"),
        "personal",
        "  extends = [\"core\"]\n",
        &[
            ("recipes/ripgrep/package.stav", recipe),
            (
                "recipes/ripgrep/patches/0001-my-tweak.patch",
                "--- a\n+++ b\n",
            ),
        ],
    )
}

#[test]
fn an_overlay_changes_the_version_and_every_url_built_from_it() {
    let dir = laft_test::tempdir();
    let personal = overlay(
        dir.path(),
        "package ripgrep {\n  version = force(\"14.2.0\")\n  rev     = force(1)\n  \
         source main { sha256 = force(\"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\") }\n  \
         vendor cargo { sha256 = force(\"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\") }\n  \
         patches = [./patches/0001-my-tweak.patch]\n}\n",
    );
    let repos = Repos::open(&[support::core(), personal]).expect("the repositories open");
    let recipes = support::evaluate(&repos, "ripgrep");
    assert_eq!(recipes.len(), 2);
    for recipe in &recipes {
        assert_eq!(recipe.version.as_str(), "14.2.0");
        let Fetch::Url { urls, sha256, .. } = &recipe.sources[0].fetch;
        assert_eq!(
            urls,
            &["https://github.com/BurntSushi/ripgrep/archive/14.2.0/ripgrep-14.2.0.tar.gz"]
        );
        assert!(sha256.to_string().ends_with("aaaa"));
        assert!(recipe.vendors[0].sha256.to_string().ends_with("bbbb"));
        let repos: Vec<&str> = recipe.repos.iter().map(|r| r.as_str()).collect();
        assert_eq!(repos, ["core", "personal"]);
        let patches: Vec<&str> = recipe.patches.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(
            patches,
            ["/build/recipes/personal/ripgrep/patches/0001-my-tweak.patch"]
        );
        assert_eq!(recipe.env["RECIPE"], "/build/recipes/core/ripgrep");
        assert_eq!(recipe.env["LAFT_VERSION"], "14.2.0");
    }
}

#[test]
fn an_overlay_must_force_the_scalars_it_overrides() {
    let dir = laft_test::tempdir();
    let personal = overlay(dir.path(), "package ripgrep {\n  version = \"14.2.0\"\n}\n");
    let repos = Repos::open(&[support::core(), personal]).expect("the repositories open");
    let Err(Error::Report(report)) = repos.evaluate(&support::name("ripgrep")) else {
        panic!("conflicting versions do not evaluate");
    };
    let error = report.iter().next().expect("one error");
    assert_eq!(error.diagnostic.code, "E0501", "{report}");
    assert!(error.diagnostic.message.contains("version"), "{report}");
}

#[test]
fn overlay_patches_follow_the_patches_of_the_recipe() {
    let dir = laft_test::tempdir();
    let body = |patch: &str| {
        support::recipe(
            "foo",
            &format!(
                "{}  build custom {{}}\n  patches = [./patches/{patch}]\n",
                support::SOURCE
            ),
        )
    };
    let base = support::write_repo(
        &dir.path().join("base"),
        "base",
        "",
        &[
            ("recipes/foo/package.stav", &body("0001-base.patch")),
            ("recipes/foo/patches/0001-base.patch", "base\n"),
        ],
    );
    let top = support::write_repo(
        &dir.path().join("top"),
        "top",
        "  extends = [\"base\"]\n  toolchain_epoch = 2\n",
        &[
            (
                "recipes/foo/package.stav",
                "package foo {\n  patches = [./patches/0002-top.patch]\n}\n",
            ),
            ("recipes/foo/patches/0002-top.patch", "top\n"),
            (
                "recipes/bar/package.stav",
                &support::recipe("bar", "  empty = true\n  build custom {}\n"),
            ),
        ],
    );
    let repos = Repos::open(&[base, top]).expect("the repositories open");
    let names: Vec<String> = repos.packages().map(ToString::to_string).collect();
    assert_eq!(names, ["bar", "foo"], "an overlay may add recipes");
    let foo = &support::evaluate(&repos, "foo")[0];
    let patches: Vec<&str> = foo.patches.iter().map(|p| p.path.as_str()).collect();
    assert_eq!(
        patches,
        [
            "/build/recipes/base/foo/patches/0001-base.patch",
            "/build/recipes/top/foo/patches/0002-top.patch",
        ]
    );
    assert_eq!(foo.patches[1].blake3, laft_core::Blake3Hash::of(b"top\n"));
    assert_eq!(foo.toolchain_epoch, 2);
    let host = repos.host_path(patches[1]).expect("a recipe path");
    assert_eq!(std::fs::read(host).expect("readable"), b"top\n");
    assert_eq!(repos.host_path("/build/recipes/top/foo/../../x"), None);
}

#[test]
fn an_overlay_extends_only_repositories_listed_before_it() {
    let dir = laft_test::tempdir();
    let personal = overlay(dir.path(), "package ripgrep {}\n");
    let Err(Error::Problems(problems)) = Repos::open(&[personal, support::core()]) else {
        panic!("the order is wrong");
    };
    assert_eq!(problems[0].code, "R004");
    assert_eq!(
        problems[0].message,
        "recipe repository personal extends core, which is not listed before it"
    );
}

#[test]
fn an_overlay_opens_alone_and_names_what_it_extends() {
    let dir = laft_test::tempdir();
    let personal = overlay(dir.path(), "package ripgrep {}\n");
    let repo = RecipeRepo::open(&personal).expect("the descriptor is valid");
    assert_eq!(repo.name.as_str(), "personal");
    let extends: Vec<&str> = repo.extends.iter().map(|name| name.as_str()).collect();
    assert_eq!(extends, ["core"]);
}

#[test]
fn a_descriptor_accepts_a_set_of_replacement_recipe_names() {
    let dir = laft_test::tempdir();
    let personal = support::write_repo(
        &dir.path().join("personal"),
        "personal",
        "  extends = [\"core\"]\n  replace = [ripgrep, \"libprobe\"]\n",
        &[],
    );
    let repo =
        RecipeRepo::open(&personal).expect("the descriptor accepts replacement recipe names");
    let names: Vec<_> = repo.replace.iter().map(|name| name.as_str()).collect();
    assert_eq!(names, ["libprobe", "ripgrep"]);
}

#[test]
fn a_descriptor_rejects_a_qualified_replacement_recipe_name() {
    let dir = laft_test::tempdir();
    let personal = support::write_repo(
        &dir.path().join("personal"),
        "personal",
        "  extends = [\"core\"]\n  replace = [\"ripgrep:static\"]\n",
        &[],
    );
    let Err(Error::Problems(problems)) = RecipeRepo::open(&personal) else {
        panic!("a replacement names a recipe, not one variant");
    };
    assert_eq!(problems[0].code, "R004");
    assert!(problems[0].message.contains("ripgrep:static"));
}

const DEMO_RECIPE: &str = "recipes/demo/package.stav";
const REPLACE_DEMO: &str = "  extends = [\"core\"]\n  replace = [demo]\n";

#[test]
fn a_replacement_recipe_is_independent_of_base_changes() {
    let dir = laft_test::tempdir();
    let base_recipe = |value: &str| {
        support::recipe(
            "demo",
            &format!(
                "{}  build custom {{}}\n  patches = [./base.patch]\n  env = {{ BASE_ONLY = \"{value}\" }}\n",
                support::SOURCE,
            ),
        )
    };
    let core = support::write_repo(
        &dir.path().join("core"),
        "core",
        "",
        &[
            (DEMO_RECIPE, &base_recipe("before")),
            ("recipes/demo/base.patch", "base\n"),
            (
                "recipes/demo/options.stav",
                "struct Options {\n  ## Enable the base feature.\n  feature: Bool = true\n}\n",
            ),
            (
                "recipes/other/package.stav",
                &support::recipe("other", "  empty = true\n  build custom {}\n"),
            ),
        ],
    );
    let earlier = support::write_repo(
        &dir.path().join("earlier"),
        "earlier",
        "  extends = [\"core\"]\n",
        &[(
            DEMO_RECIPE,
            "package demo {\n  env = { EARLIER_ONLY = \"earlier\" }\n}\n",
        )],
    );
    let personal = support::write_repo(
        &dir.path().join("personal"),
        "personal",
        REPLACE_DEMO,
        &[
            (
                DEMO_RECIPE,
                &support::recipe(
                    "demo",
                    &format!(
                        "{}  build custom {{}}\n  patches = [./replacement.patch]\n",
                        support::SOURCE,
                    ),
                ),
            ),
            ("recipes/demo/replacement.patch", "replacement\n"),
            (
                "recipes/other/package.stav",
                "package other {\n  env = { OVERLAY_VALUE = \"personal\" }\n}\n",
            ),
        ],
    );
    let open = || Repos::open(&[&core, &earlier, &personal]).expect("the repositories open");
    let repos = open();
    let before = support::evaluate(&repos, "demo");
    assert!(!before.is_empty(), "the replacement builds a recipe");
    for recipe in &before {
        assert_eq!(recipe.repos, [support::name("personal")]);
        assert_eq!(recipe.env["RECIPE"], "/build/recipes/personal/demo");
        let patches: Vec<_> = recipe
            .patches
            .iter()
            .map(|patch| patch.path.as_str())
            .collect();
        assert_eq!(patches, ["/build/recipes/personal/demo/replacement.patch"]);
        assert!(recipe.option_values.is_empty());
        assert!(!recipe.env.contains_key("BASE_ONLY"));
        assert!(!recipe.env.contains_key("EARLIER_ONLY"));
        assert!(recipe.recipe_inputs.is_some());
    }
    let other = support::evaluate(&repos, "other");
    let other = other.first().expect("the ordinary recipe builds");
    assert_eq!(
        other.repos,
        [support::name("core"), support::name("personal")]
    );
    assert_eq!(other.env["RECIPE"], "/build/recipes/core/other");
    assert_eq!(other.env["OVERLAY_VALUE"], "personal");

    std::fs::write(core.join(DEMO_RECIPE), base_recipe("after")).expect("the base is writable");
    let after = support::evaluate(&open(), "demo");
    assert_eq!(
        after, before,
        "changing the base does not change the replacement"
    );
}

#[test]
fn a_later_ordinary_overlay_wins_over_a_replacement() {
    let dir = laft_test::tempdir();
    let write = |repo: &str, descriptor: &str, key: &str| {
        let recipe = support::recipe(
            "demo",
            &format!(
                "{}  build custom {{}}\n  env = {{ {key} = \"{repo}\" }}\n",
                support::SOURCE,
            ),
        );
        support::write_repo(
            &dir.path().join(repo),
            repo,
            descriptor,
            &[(DEMO_RECIPE, &recipe)],
        )
    };
    let core = write("core", "", "BASE_ONLY");
    let personal = write("personal", REPLACE_DEMO, "REPLACEMENT_ONLY");
    let local = write("local", "  extends = [\"core\"]\n", "WINNER_ONLY");
    let repos = Repos::open(&[core, personal, local]).expect("the repositories open");
    let evaluated = repos
        .evaluate(&support::name("demo"))
        .expect("the winning recipe evaluates");
    let warnings = &evaluated.warnings;
    assert!(
        warnings.iter().any(|item| {
            let diagnostic = &item.diagnostic;
            diagnostic.code == "BW116"
                && diagnostic.message.contains("personal")
                && diagnostic.message.contains("local")
        }),
        "expected BW116 to name the ignored overlay and its winner:\n{warnings}"
    );
    assert!(!evaluated.recipes.is_empty(), "the winner builds a recipe");
    for recipe in &evaluated.recipes {
        assert_eq!(recipe.repos, [support::name("local")]);
        assert_eq!(recipe.env["RECIPE"], "/build/recipes/local/demo");
        assert_eq!(recipe.env["WINNER_ONLY"], "local");
        assert!(!recipe.env.contains_key("REPLACEMENT_ONLY"));
        assert!(!recipe.env.contains_key("BASE_ONLY"));
    }
}

fn assert_invalid_demo_replacement(paths: &[std::path::PathBuf]) {
    let error = Repos::open(paths)
        .and_then(|repos| repos.evaluate(&support::name("demo")))
        .expect_err("an invalid replacement must fail to open or evaluate");
    let matches = |code: &str, message: &str| {
        code == "R023" && message.contains("demo") && message.contains("personal")
    };
    let found = match &error {
        Error::Problems(problems) => problems.iter().any(|p| matches(p.code, &p.message)),
        Error::Report(report) => report
            .iter()
            .any(|item| matches(item.diagnostic.code, &item.diagnostic.message)),
    };
    assert!(found, "expected R023 for personal replacing demo:\n{error}");
}

#[test]
fn a_replacement_requires_its_own_recipe_file() {
    let dir = laft_test::tempdir();
    let demo = support::recipe("demo", "  empty = true\n  build custom {}\n");
    let core = support::write_repo(
        &dir.path().join("core"),
        "core",
        "",
        &[(DEMO_RECIPE, &demo)],
    );
    let personal = support::write_repo(
        &dir.path().join("personal"),
        "personal",
        REPLACE_DEMO,
        &[("recipes/demo/notes", "there is no package.stav here\n")],
    );
    assert_invalid_demo_replacement(&[core, personal]);
}

#[test]
fn a_replacement_requires_a_recipe_in_a_repository_it_extends() {
    let dir = laft_test::tempdir();
    let demo = support::recipe("demo", "  empty = true\n  build custom {}\n");
    let core = support::write_repo(
        &dir.path().join("core"),
        "core",
        "",
        &[(
            "recipes/other/package.stav",
            &support::recipe("other", "  empty = true\n  build custom {}\n"),
        )],
    );
    let unrelated = support::write_repo(
        &dir.path().join("unrelated"),
        "unrelated",
        "",
        &[(DEMO_RECIPE, &demo)],
    );
    let personal = support::write_repo(
        &dir.path().join("personal"),
        "personal",
        REPLACE_DEMO,
        &[(DEMO_RECIPE, &demo)],
    );
    assert_invalid_demo_replacement(&[core, unrelated, personal]);
}

#[test]
fn a_named_stack_checks_replacement_membership_for_the_requested_origin() {
    let dir = laft_test::tempdir();
    let recipe = |name| support::recipe(name, "  empty = true\n  build custom {}\n");
    let upstream = support::write_repo(
        &dir.path().join("upstream"),
        "upstream",
        "",
        &[(DEMO_RECIPE, &recipe("demo"))],
    );
    let overlay = support::write_repo(
        &dir.path().join("personal"),
        "personal",
        "  extends = [\"core\", \"aux\"]\n  replace = [demo, extra]\n",
        &[
            (DEMO_RECIPE, &recipe("demo")),
            ("recipes/extra/package.stav", &recipe("extra")),
        ],
    );
    let named = (support::name("mine"), overlay);
    let inventory = Repos::open_as(std::slice::from_ref(&named))
        .expect("discovery does not yet have base snapshots");
    let names: Vec<_> = inventory.packages().map(|name| name.as_str()).collect();
    assert_eq!(names, ["demo", "extra"]);

    let partial = Repos::open_as(&[(support::name("core"), upstream.clone()), named.clone()])
        .expect("only the selected origin's owner and overlays are opened");
    let selected = support::evaluate(&partial, "demo");
    let selected = selected
        .first()
        .expect("the requested replacement evaluates");
    assert_eq!(selected.repos, [support::name("mine")]);
    let error = partial
        .evaluate(&support::name("extra"))
        .expect_err("the base of extra was not supplied");
    assert!(error.to_string().contains("R023"), "{error}");

    let unrelated = Repos::open_as(&[(support::name("unrelated"), upstream), named])
        .expect("the named inventory can be opened before choosing an origin");
    let error = unrelated
        .evaluate(&support::name("demo"))
        .expect_err("only the supplied name can satisfy the overlay's extends");
    assert!(error.to_string().contains("R023"), "{error}");
}

fn assert_standalone_collision(paths: &[&std::path::Path], names: [&str; 2]) {
    let Err(Error::Problems(problems)) = Repos::open(paths) else {
        panic!("the builder must reject a standalone recipe name collision at open");
    };
    let problem = problems
        .iter()
        .find(|problem| problem.code == "R024")
        .expect("a standalone collision reports R024");
    let message = &problem.message;
    assert!(message.contains("demo"), "{message}");
    for name in names {
        assert!(message.contains(name), "{message}");
    }
    for word in ["rename", "extend", "replace"] {
        assert!(message.contains(word), "{message}");
    }
}

#[test]
fn standalone_repositories_cannot_share_a_recipe_name_in_either_order() {
    let dir = laft_test::tempdir();
    let demo = support::recipe("demo", "  empty = true\n  build custom {}\n");
    let write =
        |name: &str| support::write_repo(&dir.path().join(name), name, "", &[(DEMO_RECIPE, &demo)]);
    let core = write("core");
    let personal = write("personal");
    assert_standalone_collision(&[&core, &personal], ["core", "personal"]);
    assert_standalone_collision(&[&personal, &core], ["core", "personal"]);
}

#[test]
fn a_standalone_repository_cannot_reuse_a_recipe_added_by_an_earlier_overlay() {
    let dir = laft_test::tempdir();
    let core = support::write_repo(&dir.path().join("core"), "core", "", &[]);
    let demo = support::recipe("demo", "  empty = true\n  build custom {}\n");
    let earlier = support::write_repo(
        &dir.path().join("earlier"),
        "earlier",
        "  extends = [\"core\"]\n",
        &[(DEMO_RECIPE, &demo)],
    );
    let personal = support::write_repo(
        &dir.path().join("personal"),
        "personal",
        "",
        &[(DEMO_RECIPE, &demo)],
    );
    assert_standalone_collision(&[&core, &earlier, &personal], ["earlier", "personal"]);
}

#[test]
fn an_overlay_cannot_merge_into_an_unrelated_standalone_repository() {
    let dir = laft_test::tempdir();
    let core = support::write_repo(&dir.path().join("core"), "core", "", &[]);
    let demo = support::recipe("demo", "  empty = true\n  build custom {}\n");
    let personal = support::write_repo(
        &dir.path().join("personal"),
        "personal",
        "",
        &[(DEMO_RECIPE, &demo)],
    );
    let overlay = support::write_repo(
        &dir.path().join("overlay"),
        "overlay",
        "  extends = [\"core\"]\n",
        &[(DEMO_RECIPE, &demo)],
    );
    assert_standalone_collision(&[&core, &personal, &overlay], ["personal", "overlay"]);
}

#[test]
fn a_transitive_overlay_can_merge_with_its_standalone_base() {
    let dir = laft_test::tempdir();
    let demo = support::recipe("demo", "  empty = true\n  build custom {}\n");
    let base = support::write_repo(
        &dir.path().join("base"),
        "base",
        "",
        &[(DEMO_RECIPE, &demo)],
    );
    let middle = support::write_repo(
        &dir.path().join("middle"),
        "middle",
        "  extends = [\"base\"]\n",
        &[],
    );
    let top = support::write_repo(
        &dir.path().join("top"),
        "top",
        "  extends = [\"middle\"]\n",
        &[(DEMO_RECIPE, "package demo {}\n")],
    );
    let repos = Repos::open(&[base, middle, top]).expect("transitive overlays can merge recipes");
    let evaluated = support::evaluate(&repos, "demo");
    assert_eq!(
        evaluated[0].repos,
        [support::name("base"), support::name("top")]
    );
}

#[test]
fn an_explicitly_named_root_can_overlay_a_bare_root_without_extends() {
    let dir = laft_test::tempdir();
    let demo = support::recipe("demo", "  empty = true\n  build custom {}\n");
    let base = support::write_repo(
        &dir.path().join("base"),
        "base",
        "",
        &[(DEMO_RECIPE, &demo)],
    );
    let top = support::write_repo(
        &dir.path().join("top"),
        "top",
        "",
        &[(DEMO_RECIPE, "package demo {}\n")],
    );
    let alias = support::name("mine");
    let repos = Repos::open_ordered([(base.as_path(), None), (top.as_path(), Some(&alias))])
        .expect("the caller chooses how the named root overlays the base");
    let evaluated = support::evaluate(&repos, "demo");
    assert_eq!(evaluated[0].repos, [support::name("base"), alias]);
}

#[test]
fn a_directory_without_a_descriptor_is_not_a_recipe_repository() {
    let dir = laft_test::tempdir();
    assert!(RecipeRepo::open(dir.path()).is_err());
    let Err(Error::Problems(problems)) = RecipeRepo::open(&dir.path().join("missing")) else {
        panic!("a missing directory cannot be opened");
    };
    assert_eq!(problems[0].code, "R004");
}

#[test]
fn every_contributing_repository_and_the_recipe_restrict_the_architecture() {
    let dir = laft_test::tempdir();
    let body = |arch: &str| {
        support::recipe(
            "foo",
            &format!("{}  build custom {{}}\n{arch}", support::SOURCE),
        )
    };
    let cases = std::cell::Cell::new(0);
    let count = |core_arch: &str, overlay_arch: &str, recipe_arch: &str| {
        cases.set(cases.get() + 1);
        let core = support::write_repo(
            &dir.path().join(format!("case{}/core", cases.get())),
            "core",
            core_arch,
            &[("recipes/foo/package.stav", &body(recipe_arch))],
        );
        let overlay = support::write_repo(
            &dir.path().join(format!("case{}/personal", cases.get())),
            "personal",
            &format!("  extends = [\"core\"]\n{overlay_arch}"),
            &[("recipes/foo/package.stav", "package foo {}\n")],
        );
        let repos = Repos::open(&[core, overlay]).expect("the repositories open");
        support::evaluate(&repos, "foo").len()
    };
    let foreign = "  arch = [\"aarch64\"]\n";
    assert_eq!(count("", "", ""), 1);
    assert_eq!(count(foreign, "", ""), 0);
    assert_eq!(count("", foreign, ""), 0);
    assert_eq!(count("", "", foreign), 0);
    assert_eq!(count("", "", "  arch = [\"x86_64-v3\"]\n"), 1);
}

#[test]
fn repositories_open_under_the_names_their_caller_gives() {
    let dir = laft_test::tempdir();
    let personal = overlay(dir.path(), "package ripgrep {}\n");
    let main: laft_core::Name = "main".parse().expect("a name");
    let mine: laft_core::Name = "mine".parse().expect("a name");
    let repos = Repos::open_as(&[(main.clone(), support::core()), (mine.clone(), personal)])
        .expect("the caller decides what each repository overlays");
    let names: Vec<&str> = repos.repos().iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["main", "mine"]);
    let recipes = support::evaluate(&repos, "ripgrep");
    let contributing: Vec<&str> = recipes[0].repos.iter().map(|r| r.as_str()).collect();
    assert_eq!(contributing, ["main", "mine"]);
    assert_eq!(recipes[0].env["RECIPE"], "/build/recipes/main/ripgrep");
    let Err(Error::Problems(problems)) =
        Repos::open_as(&[(main.clone(), support::core()), (main, support::core())])
    else {
        panic!("one name twice");
    };
    assert_eq!(problems[0].code, "R004");
}

#[test]
fn the_repositories_that_have_a_recipe_are_named_in_order() {
    let dir = laft_test::tempdir();
    let personal = overlay(dir.path(), "package ripgrep {}\n");
    let repos = Repos::open(&[support::core(), personal]).expect("the repositories open");
    let with: Vec<&str> = repos
        .repos_with(&support::name("ripgrep"))
        .map(|repo| repo.name.as_str())
        .collect();
    assert_eq!(with, ["core", "personal"]);
    assert_eq!(repos.repos_with(&support::name("missing")).count(), 0);
}
