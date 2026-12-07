//! Repository state is recorded at recipe copying, independently of build identity.

mod support;

use std::fs;
use std::path::Path;
use std::process::Command;

use laft_build::{BuildRoot, Builder, Buildinfo, Mode, Repos, SourceCache};
use laft_core::Timestamp;
use laft_fetch::{Config, Fetcher};
use sha2::{Digest, Sha256};

fn jj(path: &Path, args: &[&str]) -> String {
    let output = Command::new("jj")
        .current_dir(path)
        .args(["--no-pager", "--color=never"])
        .args(args)
        .output()
        .expect("jj is installed for repository tests");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("jj output is UTF-8")
}

fn commit_repository(path: &Path) -> String {
    jj(path, &["git", "init", "--colocate"]);
    fs::write(
        path.join(".jj/repo/config.toml"),
        "[user]\nname = \"Build Test\"\nemail = \"build@example.test\"\n[snapshot]\nauto-track = \"all()\"\n",
    )
    .expect("the test repository config is writable");
    jj(path, &["commit", "-m", "recipes"]);
    jj(path, &["log", "--no-graph", "-r", "@-", "-T", "commit_id"])
}

fn repo(path: &Path) {
    let license = b"Permission is granted to do anything.\n";
    let mut archive = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(license.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_cksum();
    archive
        .append_data(&mut header, "hello-1.0/LICENSE", &license[..])
        .expect("the test archive is writable");
    let bytes = archive.into_inner().expect("the test archive finishes");
    let hash: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let mirror = path.join("mirror");
    fs::create_dir_all(mirror.join("sha256")).expect("the test mirror is writable");
    fs::write(mirror.join("sha256").join(&hash), bytes).expect("the test mirror is writable");
    support::write_repo(
        path,
        "core",
        &format!("  source_mirrors = [\"file://{}\"]\n", mirror.display()),
        &[(
            "recipes/hello/package.stav",
            &support::recipe(
                "hello",
                &format!(
                    "  source main {{\n    url = [\"https://example.org/hello-1.0.tar\"]\n    \
                     sha256 = \"sha256:{hash}\"\n  }}\n  check = false\n  build custom {{}}\n"
                ),
            ),
        )],
    );
}

fn sources(root: &BuildRoot) -> SourceCache {
    SourceCache::new(
        root.sources(),
        Fetcher::new(Config {
            offline: true,
            ..Config::new(root.cache())
        }),
    )
}

#[test]
fn real_builds_keep_their_plan_key_and_store_id_when_only_provenance_changes() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("core");
    repo(&path);
    let parent = commit_repository(&path);
    let repos = Repos::open(&[&path]).unwrap();
    let first_recipe = support::evaluate(&repos, "hello").remove(0);
    let root = BuildRoot::new(dir.path().join("build"));
    let sources = sources(&root);
    let builder = Builder::new(&repos, &sources, &root, Mode::View(dir.path().join("usr")));
    let first_inputs = builder.key_inputs(&first_recipe).unwrap();
    let first = builder.build(&first_recipe, &first_inputs, None).unwrap();
    assert_eq!(
        first.buildinfo.recipe_repos[0].commit.as_ref(),
        Some(&parent)
    );
    assert!(!first.buildinfo.recipe_repos[0].dirty);
    let package = fs::read(&first.packages[0]).unwrap();
    let reader = laft_pkg::Reader::new(package.as_slice()).unwrap();
    assert!(reader.manifest().entries().iter().any(|entry| {
        matches!(entry, laft_pkg::Entry::File { path, .. } if path == "usr/share/licenses/hello/LICENSE")
    }));

    fs::write(path.join("unrelated"), "not a recipe input\n").unwrap();
    let second_recipe = support::evaluate(&repos, "hello").remove(0);
    let second_inputs = builder.key_inputs(&second_recipe).unwrap();
    let second = builder.build(&second_recipe, &second_inputs, None).unwrap();
    assert!(second.buildinfo.recipe_repos[0].dirty);
    assert_eq!(
        second.buildinfo.recipe_repos[0].commit.as_ref(),
        Some(&parent)
    );
    assert_eq!(first_recipe, second_recipe);
    assert_eq!(first_recipe.plan_hash(), second_recipe.plan_hash());
    assert_eq!(first_inputs, second_inputs);
    assert_eq!(first.stored.record.key, second.stored.record.key);
    assert_eq!(first.buildinfo.outputs, second.buildinfo.outputs);
    assert_eq!(package, fs::read(&second.packages[0]).unwrap());
    assert!(first.buildinfo.same_build(&second.buildinfo));

    jj(&path, &["commit", "-m", "unrelated file"]);
    let third_recipe = support::evaluate(&repos, "hello").remove(0);
    let third_inputs = builder.key_inputs(&third_recipe).unwrap();
    let third = builder.build(&third_recipe, &third_inputs, None).unwrap();
    assert!(!third.buildinfo.recipe_repos[0].dirty);
    assert_ne!(
        first.buildinfo.recipe_repos[0].commit,
        third.buildinfo.recipe_repos[0].commit
    );
    assert_eq!(first_recipe, third_recipe);
    assert_eq!(first_inputs, third_inputs);
    assert_eq!(first.buildinfo.outputs, third.buildinfo.outputs);
    assert_eq!(package, fs::read(&third.packages[0]).unwrap());
    let written =
        Buildinfo::from_json(&fs::read(root.out().join(third.buildinfo.file_name())).unwrap())
            .unwrap();
    assert_eq!(written, third.buildinfo);
}

#[test]
fn only_contributing_repositories_are_captured_in_overlay_order_at_session_start() {
    let dir = laft_test::tempdir();
    let base = dir.path().join("base");
    repo(&base);
    let parent = commit_repository(&base);
    let unrelated = support::write_repo(&dir.path().join("other"), "other", "", &[]);
    let top = support::write_repo(
        &dir.path().join("top"),
        "top",
        "  extends = [\"core\"]\n",
        &[("recipes/hello/package.stav", "package hello {}\n")],
    );
    let repos = Repos::open_as(&[
        (support::name("main"), base.clone()),
        (support::name("unrelated"), unrelated),
        (support::name("mine"), top),
    ])
    .unwrap();
    let recipe = support::evaluate(&repos, "hello").remove(0);
    let root = BuildRoot::new(dir.path().join("build"));
    let sources = sources(&root);
    let builder = Builder::new(&repos, &sources, &root, Mode::View(dir.path().join("usr")));
    let inputs = builder.key_inputs(&recipe).unwrap();
    let started = Timestamp::now();
    let session = builder.session(&recipe, &inputs.build_key(), None).unwrap();
    fs::write(base.join("late"), "after recipe copying\n").unwrap();
    jj(&base, &["commit", "-m", "late change"]);
    builder.phases(&session, &recipe, None).unwrap();
    let outcome = builder.finish(&session, &recipe, &inputs, started).unwrap();
    let states = &outcome.buildinfo.recipe_repos;
    assert_eq!(
        states
            .iter()
            .map(|state| state.name.as_str())
            .collect::<Vec<_>>(),
        ["main", "mine"]
    );
    assert_eq!(states[0].commit.as_ref(), Some(&parent));
    assert!(
        !states[0].dirty,
        "finishing must not resample repository state"
    );
    assert_eq!(states[1].commit, None);
    assert!(states[1].dirty);
}

#[test]
fn options_only_overlays_are_captured_without_changing_recipe_contributors() {
    let dir = laft_test::tempdir();
    let base = dir.path().join("base");
    repo(&base);
    let parent = commit_repository(&base);
    let top = support::write_repo(
        &dir.path().join("top"),
        "top",
        "  extends = [\"core\"]\n",
        &[(
            "recipes/hello/options.stav",
            "struct Options {\n  ## Enable the extra feature.\n  feature: Bool = true\n}\n",
        )],
    );
    let top_parent = commit_repository(&top);
    let repos = Repos::open(&[&base, &top]).unwrap();
    let recipe = support::evaluate(&repos, "hello").remove(0);
    assert_eq!(recipe.repos, [support::name("core")]);
    let root = BuildRoot::new(dir.path().join("build"));
    let sources = sources(&root);
    let builder = Builder::new(&repos, &sources, &root, Mode::View(dir.path().join("usr")));
    let inputs = builder.key_inputs(&recipe).unwrap();
    let clean = builder.build(&recipe, &inputs, None).unwrap();
    assert_eq!(
        clean
            .buildinfo
            .recipe_repos
            .iter()
            .map(|state| (state.name.as_str(), state.commit.as_ref(), state.dirty))
            .collect::<Vec<_>>(),
        [
            ("core", Some(&parent), false),
            ("top", Some(&top_parent), false)
        ]
    );
    fs::write(
        top.join("recipes/hello/options.stav"),
        "struct Options {\n  ## Enable this feature.\n  feature: Bool = true\n}\n",
    )
    .unwrap();
    let dirty = builder.build(&recipe, &inputs, None).unwrap();
    assert!(!dirty.buildinfo.recipe_repos[0].dirty);
    assert!(dirty.buildinfo.recipe_repos[1].dirty);
    assert_eq!(clean.buildinfo.outputs, dirty.buildinfo.outputs);
    assert_eq!(recipe, support::evaluate(&repos, "hello").remove(0));
}

#[test]
fn replacement_buildinfo_records_only_the_winning_repository() {
    let dir = laft_test::tempdir();
    let base = dir.path().join("base");
    repo(&base);
    let winner = support::write_repo(
        &dir.path().join("winner"),
        "winner",
        "  extends = [\"core\"]\n  replace = [hello]\n",
        &[(
            "recipes/hello/package.stav",
            &support::recipe("hello", "  empty = true\n  build custom {}\n"),
        )],
    );
    let options_only = support::write_repo(
        &dir.path().join("options-only"),
        "options-only",
        "  extends = [\"core\"]\n",
        &[(
            "recipes/hello/options.stav",
            "struct Options {\n  ## Enable the extra feature.\n  feature: Bool = true\n}\n",
        )],
    );
    let repos = Repos::open(&[base, winner, options_only]).expect("the recipe stack opens");
    let recipe = support::evaluate(&repos, "hello").remove(0);
    assert!(recipe.option_values.is_empty());
    let root = BuildRoot::new(dir.path().join("build"));
    let sources = sources(&root);
    let builder = Builder::new(&repos, &sources, &root, Mode::View(dir.path().join("usr")));
    let inputs = builder
        .key_inputs(&recipe)
        .expect("the recipe has valid inputs");
    let outcome = builder
        .build(&recipe, &inputs, None)
        .expect("the replacement builds");
    let names: Vec<_> = outcome
        .buildinfo
        .recipe_repos
        .iter()
        .map(|state| state.name.as_str())
        .collect();
    assert_eq!(names, ["winner"]);
}

#[test]
fn retained_recipes_from_restored_inputs_never_record_clean_provenance() {
    for influence in ["script", "import", "descriptor", "options"] {
        let dir = laft_test::tempdir();
        let path = dir.path().join("core");
        repo(&path);
        let package = path.join("recipes/hello/package.stav");
        let text = fs::read_to_string(&package).unwrap();
        let (input, clean, dirty) = match influence {
            "script" => (
                package.clone(),
                text.clone(),
                text.replace(
                    "build custom {}",
                    "build custom {}\n  phases { check = \"echo stale script\" }",
                ),
            ),
            "import" => {
                fs::create_dir_all(path.join("common")).unwrap();
                fs::write(
                    &package,
                    format!(
                        "import \"../../common/meta.stav\" as meta\n{text}"
                    )
                    .replace("summary = \"The hello package\"", "summary = meta.summary()"),
                )
                .unwrap();
                (
                    path.join("common/meta.stav"),
                    "fn summary() -> Str = \"clean\"\n".to_owned(),
                    "fn summary() -> Str = \"stale\"\n".to_owned(),
                )
            }
            "descriptor" => {
                let descriptor = path.join("recipes.stav");
                let clean = fs::read_to_string(&descriptor).unwrap();
                let dirty = clean.replace("recipe_repo core {", "recipe_repo core {\n  toolchain_epoch = 1");
                (descriptor, clean, dirty)
            }
            _ => (
                path.join("recipes/hello/options.stav"),
                "## The available modes.\ntype Mode = fast | slow\n\nstruct Options {\n  ## Choose the mode.\n  mode: Mode = fast\n}\n".to_owned(),
                "## The available modes.\ntype Mode = fast | slow | stale\n\nstruct Options {\n  ## Choose the mode.\n  mode: Mode = stale\n}\n".to_owned(),
            ),
        };
        fs::write(&input, &clean).unwrap();
        let parent = commit_repository(&path);
        let top = support::write_repo(
            &dir.path().join("top"),
            "top",
            "  extends = [\"core\"]\n",
            &[("recipes/hello/package.stav", "package hello {}\n")],
        );
        let top_parent = commit_repository(&top);
        let repos = Repos::open(&[&path, &top]).unwrap();
        let clean_recipe = support::evaluate(&repos, "hello").remove(0);
        fs::write(&input, dirty).unwrap();
        let dirty_repos = Repos::open(&[&path, &top]).unwrap();
        let retained = support::evaluate(&dirty_repos, "hello").remove(0);
        assert_ne!(clean_recipe, retained, "{influence}");
        fs::write(&input, clean).unwrap();
        let root = BuildRoot::new(dir.path().join("build"));
        let sources = sources(&root);
        let builder = Builder::new(
            &dirty_repos,
            &sources,
            &root,
            Mode::View(dir.path().join("usr")),
        );
        let inputs = builder.key_inputs(&retained).unwrap();
        let outcome = builder.build(&retained, &inputs, None).unwrap();
        assert_eq!(
            outcome.buildinfo.recipe_repos[0].commit.as_ref(),
            Some(&parent)
        );
        assert_eq!(outcome.buildinfo.recipe_repos.len(), 2);
        assert_eq!(
            outcome.buildinfo.recipe_repos[1].commit.as_ref(),
            Some(&top_parent)
        );
        assert!(
            outcome
                .buildinfo
                .recipe_repos
                .iter()
                .all(|state| state.dirty),
            "{influence}"
        );
    }
}

#[test]
fn explicit_options_and_the_selected_variant_are_revalidated_without_defaults() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("core");
    repo(&path);
    let package = path.join("recipes/hello/package.stav");
    let text = fs::read_to_string(&package).unwrap();
    fs::write(
        package,
        format!("import \"laft/options\" as opt\n{text}")
            .replace(
                "summary = \"The hello package\"",
                "summary = if opt.feature { \"on\" } else { \"off\" }",
            )
            .replace(
                "build custom {}",
                "variants = [dynamic, static]\n  build custom {}",
            ),
    )
    .unwrap();
    fs::write(
        path.join("recipes/hello/options.stav"),
        "struct Options {\n  ## Enable the feature.\n  feature: Bool = true\n}\n",
    )
    .unwrap();
    let parent = commit_repository(&path);
    let repos = Repos::open(&[&path]).unwrap();
    let recipe = repos
        .evaluate_with(
            &support::name("hello"),
            &[("feature".to_owned(), laft_core::OptionValue::FALSE)].into(),
        )
        .unwrap()
        .recipes
        .into_iter()
        .find(|recipe| recipe.variant == laft_core::Variant::Static)
        .unwrap();
    assert_eq!(recipe.meta.summary, "off");
    let root = BuildRoot::new(dir.path().join("build"));
    let sources = sources(&root);
    let builder = Builder::new(&repos, &sources, &root, Mode::View(dir.path().join("usr")));
    let inputs = builder.key_inputs(&recipe).unwrap();
    let outcome = builder.build(&recipe, &inputs, None).unwrap();
    assert_eq!(
        outcome.buildinfo.recipe_repos[0].commit.as_ref(),
        Some(&parent)
    );
    assert!(!outcome.buildinfo.recipe_repos[0].dirty);
}

#[test]
fn parallel_builds_from_one_jj_repository_keep_clean_provenance() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("core");
    repo(&path);
    let parent = commit_repository(&path);
    let repos = Repos::open(&[&path]).unwrap();
    let recipe = support::evaluate(&repos, "hello").remove(0);
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for worker in 0..4 {
            let (repos, recipe, parent, barrier) = (&repos, &recipe, &parent, &barrier);
            let root = BuildRoot::new(dir.path().join(format!("build-{worker}")));
            let usr = dir.path().join("usr");
            scope.spawn(move || {
                let sources = sources(&root);
                let builder = Builder::new(repos, &sources, &root, Mode::View(usr));
                let inputs = builder.key_inputs(recipe).unwrap();
                barrier.wait();
                for _ in 0..3 {
                    let outcome = builder.build(recipe, &inputs, None).unwrap();
                    let state = &outcome.buildinfo.recipe_repos[0];
                    assert_eq!(state.commit.as_ref(), Some(parent));
                    assert!(!state.dirty, "parallel build must not spuriously be dirty");
                }
            });
        }
    });
}
