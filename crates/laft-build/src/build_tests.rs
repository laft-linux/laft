use super::*;
use crate::test_support::{mode, recipe, write_tree};

#[test]
fn top_level_license_files_are_installed_by_default() {
    let dir = laft_test::tempdir();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    write_tree(
        &src,
        &[
            ("COPYING", b"gpl"),
            ("LICENSE.md", b"mit"),
            ("README", b"r"),
            ("doc/LICENSE", b"x"),
        ],
    );
    install_licenses(&recipe("zlib"), &src, &out).unwrap();
    let dir = out.join("usr/share/licenses/zlib");
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["COPYING", "LICENSE.md"]);
    assert_eq!(mode(&dir.join("COPYING")), 0o644);
}

#[test]
fn listed_license_files_must_exist() {
    let dir = laft_test::tempdir();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    write_tree(&src, &[("doc/LICENSE", b"x")]);
    let mut recipe = recipe("zlib");
    recipe.meta.license_files = Some(vec!["doc/LICENSE".into()]);
    install_licenses(&recipe, &src, &out).unwrap();
    assert!(out.join("usr/share/licenses/zlib/LICENSE").is_file());
    recipe.meta.license_files = Some(vec!["missing".into()]);
    assert_eq!(
        install_licenses(&recipe, &src, &out).unwrap_err().code(),
        Some("B044")
    );
}

#[test]
fn cross_files_point_at_the_musl_toolchain() {
    let dir = laft_test::tempdir();
    write_cross_files(dir.path()).unwrap();
    let meson = fs::read_to_string(dir.path().join("meson.ini")).unwrap();
    assert!(meson.contains("c = 'x86_64-laft-linux-musl-gcc'"));
    assert!(meson.contains("sys_root = '/usr/x86_64-laft-linux-musl'"));
    let cmake = fs::read_to_string(dir.path().join("toolchain.cmake")).unwrap();
    assert!(cmake.contains("set(CMAKE_SYSROOT /usr/x86_64-laft-linux-musl)"));
}

#[test]
fn recipe_trees_become_read_only() {
    let dir = laft_test::tempdir();
    write_tree(dir.path(), &[("core/zlib/fix.patch", b"p")]);
    read_only(dir.path()).unwrap();
    assert_eq!(mode(&dir.path().join("core/zlib/fix.patch")), 0o444);
    assert_eq!(mode(&dir.path().join("core/zlib")), 0o555);
}

#[test]
fn license_files_outside_the_source_tree_are_refused() {
    let dir = laft_test::tempdir();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    write_tree(&src, &[("LICENSE", b"x")]);
    write_tree(dir.path(), &[("secret", b"host")]);
    std::os::unix::fs::symlink(dir.path().join("secret"), src.join("COPYING")).unwrap();
    let mut recipe = recipe("zlib");
    for file in [
        dir.path().join("secret").to_string_lossy().into_owned(),
        "../secret".to_owned(),
        "COPYING".to_owned(),
    ] {
        recipe.meta.license_files = Some(vec![file.clone()]);
        assert_eq!(
            install_licenses(&recipe, &src, &out).unwrap_err().code(),
            Some("B044"),
            "{file}"
        );
    }
    assert!(!out.join("usr/share/licenses/zlib/secret").exists());
    assert!(!out.join("usr/share/licenses/zlib/COPYING").exists());
}

#[test]
fn license_files_replace_links_the_install_phase_left() {
    let dir = laft_test::tempdir();
    let (src, out) = (dir.path().join("src"), dir.path().join("out"));
    write_tree(&src, &[("LICENSE", b"mit")]);
    write_tree(dir.path(), &[("host", b"keep")]);
    let licenses = out.join("usr/share/licenses/zlib");
    fs::create_dir_all(&licenses).unwrap();
    std::os::unix::fs::symlink(dir.path().join("host"), licenses.join("LICENSE")).unwrap();
    install_licenses(&recipe("zlib"), &src, &out).unwrap();
    assert_eq!(fs::read(dir.path().join("host")).unwrap(), b"keep");
    assert_eq!(fs::read(licenses.join("LICENSE")).unwrap(), b"mit");

    let out = dir.path().join("linked");
    fs::create_dir_all(out.join("usr/share")).unwrap();
    std::os::unix::fs::symlink(dir.path(), out.join("usr/share/licenses")).unwrap();
    assert_eq!(
        install_licenses(&recipe("zlib"), &src, &out)
            .unwrap_err()
            .code(),
        Some("B044")
    );
    assert!(!dir.path().join("zlib").exists());
}

#[test]
fn an_install_record_holds_a_versioned_build_key() {
    let dir = laft_test::tempdir();
    let item = Item::new("zlib".parse().unwrap(), Variant::Dynamic);
    let key = Blake3Hash::of(b"inputs");
    let record = dir.path().join(INSTALLED).join("zlib+dynamic");
    write_key(&record, &key).unwrap();
    let text = fs::read_to_string(&record).unwrap();
    assert_eq!(text, format!("{{\"format\":1,\"key\":\"{key}\"}}\n"));
    assert_eq!(installed(dir.path(), &item).unwrap(), Some(key));
}

#[test]
fn workers_of_zero_pick_an_eighth_of_the_cpus() {
    assert_eq!(resolved_workers(0, 16), 2);
    assert_eq!(resolved_workers(0, 8), 1);
    assert_eq!(resolved_workers(0, 4), 1);
    assert_eq!(resolved_workers(5, 16), 5);
    assert_eq!(resolved_workers(5, 2), 2);
}

#[test]
fn an_install_record_of_the_first_format_is_a_bare_key_line() {
    let dir = laft_test::tempdir();
    let item = Item::new("zlib".parse().unwrap(), Variant::Dynamic);
    let record = dir.path().join(INSTALLED).join("zlib+dynamic");
    let key = Blake3Hash::of(b"inputs");
    fsx::write_atomic(&record, format!("{key}\n").as_bytes(), 0o644).unwrap();
    assert_eq!(installed(dir.path(), &item).unwrap(), Some(key));
}

#[test]
fn an_install_record_of_another_format_is_refused() {
    let dir = laft_test::tempdir();
    let item = Item::new("zlib".parse().unwrap(), Variant::Dynamic);
    let record = dir.path().join(INSTALLED).join("zlib+dynamic");
    let key = Blake3Hash::of(b"inputs");
    for (text, says) in [
        (format!("{{\"format\":2,\"key\":\"{key}\"}}\n"), "format 2"),
        ("b3:nonsense\n".to_owned(), "not a build key record"),
        ("{\"format\":1,\"key\":\"none\"}\n".to_owned(), "none"),
    ] {
        fsx::write_atomic(&record, text.as_bytes(), 0o644).unwrap();
        let error = installed(dir.path(), &item).unwrap_err();
        assert_eq!(error.code(), Some("B044"), "{text}");
        assert!(error.to_string().contains(says), "{text}: {error}");
    }
}

#[test]
fn a_build_that_joins_no_jobserver_sees_the_whole_budget() {
    let dir = laft_test::tempdir();
    let repos = Repos::open(&[] as &[&std::path::Path]).expect("no repositories open");
    let config = laft_fetch::Config {
        offline: true,
        ..laft_fetch::Config::new(dir.path().join("cache"))
    };
    let root = BuildRoot::new(dir.path().join("root"));
    let cache = SourceCache::new(root.sources(), laft_fetch::Fetcher::new(config));
    let mut builder = Builder::new(&repos, &cache, &root, Mode::Store);
    builder.jobs = 6;
    builder.workers = 3;
    builder.share_jobs().expect("the jobserver opens");
    let sandboxed = |jobserver: bool| {
        let exec = Executor::sandboxed(
            dir.path().join("view"),
            dir.path().join("build"),
            dir.path().join("out"),
            dir.path().join("logs"),
        );
        if jobserver {
            exec.jobserver(dir.path().join("pipe"))
        } else {
            exec
        }
    };
    let budget = builder.budget(&sandboxed(false));
    assert!(!budget.jobserver, "the executor joins no jobserver");
    assert_eq!(
        budget.share, 6,
        "nothing enforces a share, so the build is alone"
    );
    let budget = builder.budget(&sandboxed(true));
    assert!(budget.jobserver, "the executor joins the jobserver");
    assert_eq!(budget.share, 2, "the share of three builds at once");
}

/// A declared recipe file that changed since evaluation is refused like a
/// changed patch.
#[test]
fn a_recipe_file_that_changed_since_evaluation_is_refused() {
    let dir = laft_test::tempdir();
    let repos = Repos::open(&[] as &[&std::path::Path]).expect("no repositories open");
    let config = laft_fetch::Config {
        offline: true,
        ..laft_fetch::Config::new(dir.path().join("cache"))
    };
    let root = BuildRoot::new(dir.path().join("root"));
    let cache = SourceCache::new(root.sources(), laft_fetch::Fetcher::new(config));
    let builder = Builder::new(&repos, &cache, &root, Mode::Store);
    let build = dir.path().join("build");
    for sub in ["recipes", "common"] {
        fs::create_dir_all(build.join(sub)).unwrap();
    }
    write_tree(&build.join("recipes/core/zlib"), &[("config", b"config")]);
    let mut recipe = recipe("zlib");
    recipe.recipe_files = vec![crate::recipe::FileRef {
        path: "/build/recipes/core/zlib/config".into(),
        blake3: Blake3Hash::of(b"config"),
    }];
    builder.copy_recipe_files(&recipe, &build).unwrap();
    let changed = dir.path().join("changed");
    for sub in ["recipes", "common"] {
        fs::create_dir_all(changed.join(sub)).unwrap();
    }
    write_tree(
        &changed.join("recipes/core/zlib"),
        &[("config", b"changed")],
    );
    let error = builder.copy_recipe_files(&recipe, &changed).unwrap_err();
    assert_eq!(error.code(), Some("B044"), "{error}");
    assert!(error.to_string().contains("changed since"), "{error}");
}

#[test]
fn an_edit_between_reevaluation_and_recipe_copy_is_included_but_dirty() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("repo");
    write_tree(
        &path,
        &[
            ("recipes.stav", b"recipe_repo core {}\n"),
            (
                "recipes/hello/package.stav",
                b"package hello {\n version = \"1.0\"\n summary = \"Hello\"\n license = [MIT]\n empty = true\n build custom {}\n}\n",
            ),
            ("recipes/hello/helper.sh", b"echo original\n"),
        ],
    );
    for args in [
        vec!["git", "init", "--colocate"],
        vec!["config", "set", "--repo", "user.name", "Build Test"],
        vec![
            "config",
            "set",
            "--repo",
            "user.email",
            "build@example.test",
        ],
        vec!["config", "set", "--repo", "snapshot.auto-track", "all()"],
        vec!["commit", "-m", "recipes"],
    ] {
        let output = std::process::Command::new("jj")
            .current_dir(&path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let repos = Repos::open(&[&path]).unwrap();
    let recipe = repos
        .evaluate(&"hello".parse().unwrap())
        .unwrap()
        .recipes
        .remove(0);
    let root = BuildRoot::new(dir.path().join("root"));
    let config = laft_fetch::Config {
        offline: true,
        ..laft_fetch::Config::new(root.cache())
    };
    let cache = SourceCache::new(root.sources(), laft_fetch::Fetcher::new(config));
    let builder = Builder::new(&repos, &cache, &root, Mode::Store);
    let build = dir.path().join("build");
    for sub in ["recipes", "common"] {
        fs::create_dir_all(build.join(sub)).unwrap();
    }
    assert!(
        !crate::provenance::capture_recipe(&repos, &recipe).finish()[0].dirty,
        "unchanged inputs must start clean"
    );
    let capture = crate::provenance::capture_recipe(&repos, &recipe);
    fs::write(path.join("recipes/hello/helper.sh"), "echo edited\n").unwrap();
    builder.copy_recipe_files(&recipe, &build).unwrap();
    let states = capture.finish();
    assert_eq!(
        fs::read(build.join("recipes/core/hello/helper.sh")).unwrap(),
        b"echo edited\n"
    );
    assert!(states[0].dirty);
    assert!(states[0].commit.is_some());
}

#[test]
fn admission_filters_before_a_built_package_can_hide_an_eligible_seed() {
    use crate::test_support::{TestPkg, refs};
    use laft_core::Variant;

    let dir = laft_test::tempdir();
    let repos = Repos::open(&[] as &[&Path]).unwrap();
    let root = BuildRoot::new(dir.path().join("root"));
    let fetch = laft_fetch::Config::new(dir.path().join("cache"));
    let cache = SourceCache::new(root.sources(), laft_fetch::Fetcher::new(fetch));
    let mut builder = Builder::new(&repos, &cache, &root, Mode::Store);
    let store = root.store();
    for name in view::BUILD_BASE {
        TestPkg::new(name).add(&store, dir.path());
    }
    let seed = TestPkg {
        variant: Variant::Static,
        ..TestPkg::new("zlib")
    };
    let (file, allowed) = seed.write(dir.path());
    crate::seed(&root, &file).unwrap();
    let stale = TestPkg {
        version: "2.0",
        ..seed
    }
    .add(&store, &dir.path().join("stale"));
    let mut app = recipe("app:static");
    app.link_deps = refs(&["zlib:static"]);

    let default = builder.key_inputs(&app).unwrap();
    assert_eq!(default.statics[0].id, stale);
    builder.admission.owned.insert("zlib".parse().unwrap());
    builder.admission.allowed.insert(allowed);
    let inputs = builder.key_inputs(&app).unwrap();
    assert_eq!(inputs.statics.len(), 1);
    assert_eq!(inputs.statics[0].id, allowed);
    assert_ne!(inputs.build_key(), default.build_key());

    let session = builder.session(&app, &inputs.build_key(), None).unwrap();
    let view = session.view.unwrap();
    assert!(view.packages.iter().any(|p| p.id == allowed));
    assert!(!view.packages.iter().any(|p| p.id == stale));

    let entries = view::store_entries(&store).unwrap();
    let session = builder
        .session(&app, &inputs.build_key(), Some(&entries))
        .unwrap();
    assert!(
        session
            .view
            .unwrap()
            .packages
            .iter()
            .any(|p| p.id == allowed)
    );
    builder.pinned_view = Some(BTreeSet::from([stale]));
    let Err(error) = builder.session(&app, &inputs.build_key(), Some(&entries)) else {
        panic!("a pin cannot reopen a rejected package");
    };
    assert_eq!(error.code(), Some("B050"));
    assert!(
        error.to_string().contains(&format!(
            "package {stale} of the earlier build view is not available to this build"
        )),
        "{error}"
    );
}

#[test]
fn admission_reports_masked_residents_as_missing_during_planning() {
    use crate::test_support::{TestPkg, refs};

    let dir = laft_test::tempdir();
    let repos = Repos::open(&[] as &[&Path]).unwrap();
    let root = BuildRoot::new(dir.path().join("root"));
    let fetch = laft_fetch::Config::new(dir.path().join("cache"));
    let cache = SourceCache::new(root.sources(), laft_fetch::Fetcher::new(fetch));
    let mut builder = Builder::new(&repos, &cache, &root, Mode::Store);
    let store = root.store();
    let disabled = TestPkg::new("old-overlay").add(&store, dir.path());
    TestPkg::new("zlib-dev").add(&store, dir.path());
    TestPkg::new("ordinary").add(&store, dir.path());
    builder.admission.owned.insert("zlib-dev".parse().unwrap());
    builder.admission.hidden.insert(disabled);
    let mut app = recipe("app");
    app.build_deps = refs(&["ordinary", "zlib-dev", "old-overlay"]);
    let (_, _, missing) = builder
        .plan_open(vec![app], &root.db(), &BTreeSet::new(), &BTreeSet::new())
        .unwrap();
    assert_eq!(
        missing
            .into_iter()
            .map(|r| r.to_string())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["zlib-dev".to_owned(), "old-overlay".to_owned()])
    );
}
