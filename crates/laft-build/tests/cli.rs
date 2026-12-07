//! Drives the `laft-build` binary with the example recipes and an empty
//! build root.

mod support;

use std::path::Path;
use std::process::{Command, Output};

fn laft_build(root: &Path, args: &[&str]) -> Output {
    let recipes = support::core();
    let mut all = vec!["--recipes", recipes.to_str().expect("a UTF-8 path")];
    all.extend(args);
    without_recipes(root, &all)
}

/// Runs `laft-build` with the build root `root` and `args` only.
fn without_recipes(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_laft-build"))
        .env_remove("LAFT_RECIPES")
        .env_remove("LAFT_BUILD_ROOT")
        .arg("--root")
        .arg(root)
        .args(args)
        .output()
        .expect("the binary runs")
}

/// Writes a stage file below `dir` that builds `packages` from the example
/// recipes and runs a script inside the root, and returns it.
fn stage_file(dir: &Path, packages: &str) -> String {
    let file = dir.join("stage.stav");
    std::fs::write(
        &file,
        format!(
            "stage s {{\n  recipes = \"{}\"\n  steps = [\n    {{ name = \"tools\", packages = [{packages}] }},\n    \
             {{ name = \"check\", place = root, script = \"true\" }},\n  ]\n}}\n",
            support::core().display()
        ),
    )
    .expect("the test directory is writable");
    file.to_str().expect("a UTF-8 path").to_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn help_describes_the_command_line() {
    let dir = laft_test::tempdir();
    let output = without_recipes(dir.path(), &["--help"]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        stdout(&output).starts_with("Builds Laft packages from recipes\n"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn eval_prints_the_static_plan_as_json() {
    let dir = laft_test::tempdir();
    let output = laft_build(dir.path(), &["--json", "eval", "zlib:static"]);
    assert!(output.status.success(), "{output:?}");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let recipe = &value[0];
    assert_eq!(recipe["variant"], "static");
    assert_eq!(recipe["env"]["DESTDIR"], "/out/usr/x86_64-laft-linux-musl");
    assert_eq!(recipe["link_deps"], serde_json::json!([]));
}

#[test]
fn eval_shows_the_rendered_phases() {
    let dir = laft_test::tempdir();
    let output = laft_build(dir.path(), &["eval", "zlib:static"]);
    assert!(output.status.success(), "{output:?}");
    let text = stdout(&output);
    assert!(
        text.starts_with("zlib:static 1.3.1-r1\nplan hash: b3:"),
        "{text}"
    );
    assert!(text.contains("SOURCE_DATE_EPOCH=315532800"));
    assert!(text.contains("## configure\n#!/bin/sh\nset -eu\n"));
}

#[test]
fn a_new_package_is_planned_with_its_trigger() {
    let dir = laft_test::tempdir();
    let output = laft_build(dir.path(), &["plan", "zlib"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), "zlib  T7 new\nzlib:static  T7 new\n");
    let output = laft_build(dir.path(), &["--json", "plan", "zlib:static", "--rebuild"]);
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        value,
        serde_json::json!({"build": [{"item": "zlib:static", "triggers": ["T7 new", "T8 forced"]}]})
    );
}

#[test]
fn a_dependency_missing_from_the_store_fails_planning() {
    let dir = laft_test::tempdir();
    let output = laft_build(dir.path(), &["plan", "pixman"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("R021"));
}

#[test]
fn bootstrap_dry_run_lists_what_it_would_build() {
    let dir = laft_test::tempdir();
    let output = laft_build(
        dir.path(),
        &[
            "bootstrap",
            "--target",
            "/",
            "--dry-run",
            "zlib:static",
            "base",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        "zlib:static: would build\nbase: would build\n"
    );
}

#[test]
fn an_installing_dry_run_lists_what_it_would_install() {
    let dir = laft_test::tempdir();
    let dest = dir.path().join("system");
    let dest = dest.to_str().expect("a UTF-8 path");
    let output = laft_build(
        dir.path(),
        &[
            "bootstrap",
            "--target",
            "/",
            "--install",
            dest,
            "--dry-run",
            "zlib:static",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), "zlib:static: would install\n");
    let output = laft_build(
        dir.path(),
        &[
            "bootstrap",
            "--target",
            "/",
            "--path",
            "/a:b",
            "--dry-run",
            "zlib",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

#[test]
fn an_unpacking_dry_run_lists_what_it_would_build_and_unpack() {
    let dir = laft_test::tempdir();
    let dest = dir.path().join("system");
    let dest = dest.to_str().expect("a UTF-8 path");
    let output = laft_build(
        dir.path(),
        &[
            "bootstrap",
            "--target",
            "/",
            "--unpack",
            dest,
            "--dry-run",
            "zlib:dynamic",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), "zlib: would build and unpack\n");
    let output = laft_build(
        dir.path(),
        &[
            "bootstrap",
            "--target",
            "/",
            "--unpack",
            dest,
            "--install",
            dest,
            "--dry-run",
            "zlib",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

#[test]
fn relative_bootstrap_directories_mean_the_working_directory() {
    if !Path::new("/usr/bin/sh").exists() {
        println!("skipping: the host has no /usr/bin/sh");
        return;
    }
    let dir = laft_test::tempdir();
    let install = "  empty = true\n  build custom {}\n  phases {\n    \
                   install = \"echo hi > \\\"$DESTDIR/greeting\\\"; echo \\\"$PATH\\\" > \\\"$DESTDIR/path\\\"\"\n  }";
    support::write_repo(
        &dir.path().join("repo"),
        "t",
        "",
        &[(
            "recipes/greet/package.stav",
            &support::recipe("greet", install),
        )],
    );
    std::fs::create_dir(dir.path().join("host")).unwrap();
    std::os::unix::fs::symlink("/usr", dir.path().join("host/usr")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_laft-build"))
        .env_remove("LAFT_RECIPES")
        .env_remove("LAFT_BUILD_ROOT")
        .current_dir(dir.path())
        .args(["--root", "build", "--recipes", "repo", "bootstrap"])
        .args([
            "--target",
            "host",
            "--install",
            "sys",
            "--path",
            "tools/bin",
        ])
        .arg("greet")
        .output()
        .expect("the binary runs");
    assert!(output.status.success(), "{output:?}");
    let sys = dir.path().join("sys");
    assert_eq!(
        std::fs::read_to_string(sys.join("greeting")).unwrap(),
        "hi\n"
    );
    assert_eq!(
        std::fs::read_to_string(sys.join("path")).unwrap(),
        format!(
            "{}:{}\n",
            dir.path().join("tools/bin").display(),
            dir.path().join("host/usr/bin").display()
        )
    );
}

#[test]
fn a_relative_build_root_from_the_environment_means_the_working_directory() {
    if !Path::new("/usr/bin/sh").exists() {
        println!("skipping: the host has no /usr/bin/sh");
        return;
    }
    let dir = laft_test::tempdir();
    let install = "  empty = true\n  build custom {}\n  phases {\n    \
                   install = \"echo \\\"$HOME\\\" > \\\"$DESTDIR/home\\\"\"\n  }";
    support::write_repo(
        &dir.path().join("repo"),
        "t",
        "",
        &[(
            "recipes/greet/package.stav",
            &support::recipe("greet", install),
        )],
    );
    std::fs::create_dir(dir.path().join("host")).unwrap();
    std::os::unix::fs::symlink("/usr", dir.path().join("host/usr")).unwrap();
    for (var, value, root) in [
        ("LAFT_BUILD_ROOT", "env-root", "env-root"),
        ("XDG_DATA_HOME", "data", "data/laft-build"),
        ("HOME", "home", "home/.local/share/laft-build"),
    ] {
        let sys = format!("sys-{var}");
        let output = Command::new(env!("CARGO_BIN_EXE_laft-build"))
            .env_remove("LAFT_RECIPES")
            .env_remove("LAFT_BUILD_ROOT")
            .env_remove("XDG_DATA_HOME")
            .env(var, value)
            .current_dir(dir.path())
            .args(["--recipes", "repo", "bootstrap", "--target", "host"])
            .args(["--install", &sys, "greet"])
            .output()
            .expect("the binary runs");
        assert!(output.status.success(), "{var}: {output:?}");
        let home = std::fs::read_to_string(dir.path().join(&sys).join("home")).unwrap();
        assert!(
            home.starts_with(&format!("{}/work/", dir.path().join(root).display())),
            "{var}: {home}"
        );
    }
}

#[test]
fn a_stage_dry_run_lists_its_steps_without_touching_the_root() {
    let dir = laft_test::tempdir();
    let file = stage_file(dir.path(), "zlib");
    let root = dir.path().join("system");
    let root = root.to_str().unwrap();
    let output = without_recipes(dir.path(), &["stage", &file, "--target", root, "--dry-run"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        "tools: zlib: pending (0s)\ncheck: script: pending (0s)\n"
    );
    assert!(!Path::new(root).exists());
}

#[test]
fn usage_errors_exit_with_2() {
    let dir = laft_test::tempdir();
    let output = Command::new(env!("CARGO_BIN_EXE_laft-build"))
        .env_remove("LAFT_RECIPES")
        .arg("--root")
        .arg(dir.path())
        .args(["plan"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no recipe repository"));
    let output = laft_build(dir.path(), &["eval", "nonexistent"]);
    assert_eq!(output.status.code(), Some(2));
    let output = laft_build(dir.path(), &["eval", "base:static"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn stage_usage_errors_exit_with_2() {
    let dir = laft_test::tempdir();
    let root = dir.path().join("system");
    let root = root.to_str().unwrap();
    let file = stage_file(dir.path(), "zlib");
    let output = laft_build(dir.path(), &["stage", &file, "--target", root, "--dry-run"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("--recipes"));
    let output = without_recipes(
        dir.path(),
        &[
            "stage",
            &file,
            "--target",
            root,
            "--min-free-gib",
            "17179869184",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let file = stage_file(dir.path(), "nonexistent");
    let output = without_recipes(dir.path(), &["stage", &file, "--target", root, "--dry-run"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let file = stage_file(dir.path(), "zlib");
    let output = without_recipes(dir.path(), &["stage", &file, "--dry-run"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("needs a target root"));
}

#[test]
fn a_store_stage_dry_run_needs_no_root_and_refuses_one() {
    let dir = laft_test::tempdir();
    let file = dir.path().join("store.stav");
    std::fs::write(
        &file,
        format!(
            "stage s {{\n  recipes = \"{}\"\n  install = store\n  steps = [\n    \
             {{ name = \"check\", place = view, view = [zlib], script = \"true\" }},\n  ]\n}}\n",
            support::core().display()
        ),
    )
    .unwrap();
    let file = file.to_str().unwrap();
    let output = without_recipes(dir.path(), &["stage", file, "--dry-run"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), "check: script: pending (0s)\n");
    let root = dir.path().join("system");
    let output = without_recipes(
        dir.path(),
        &[
            "stage",
            file,
            "--target",
            root.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!root.exists());
}

#[test]
fn lint_checks_every_recipe() {
    let dir = laft_test::tempdir();
    let output = laft_build(dir.path(), &["--json", "lint"]);
    assert!(output.status.success(), "{output:?}");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let results = value["lint"].as_array().unwrap();
    assert!(results.iter().all(|r| r["ok"] == true));
    assert!(results.iter().any(|r| r["package"] == "zlib"));
}

#[test]
fn seeding_a_file_that_is_not_a_package_fails_and_leaves_the_store_alone() {
    let dir = laft_test::tempdir();
    let file = dir.path().join("junk.lpkg");
    std::fs::write(&file, b"junk").unwrap();
    let output = without_recipes(
        &dir.path().join("root"),
        &["seed", file.to_str().expect("a UTF-8 path")],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!dir.path().join("root/store").exists());
    let output = without_recipes(&dir.path().join("root"), &["seed"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

#[test]
fn gc_removes_working_trees() {
    let dir = laft_test::tempdir();
    std::fs::create_dir_all(dir.path().join("work/abc/build")).unwrap();
    let output = laft_build(dir.path(), &["gc"]);
    assert!(output.status.success(), "{output:?}");
    assert!(!dir.path().join("work").exists());
}

#[test]
fn job_counts_and_timeouts_must_be_usable() {
    let dir = laft_test::tempdir();
    for flags in [
        ["--jobs", "0"],
        ["--timeout-hours", "0"],
        ["--timeout-hours", "18446744073709551615"],
    ] {
        let mut args = vec!["shell", "zlib:static"];
        args.extend(flags);
        let output = laft_build(dir.path(), &args);
        assert_eq!(output.status.code(), Some(2), "{flags:?}: {output:?}");
    }
    let output = laft_build(
        dir.path(),
        &["gc", "--sources-older-than", "18446744073709551615"],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

#[test]
fn a_package_without_a_build_for_this_architecture_says_so() {
    let dir = laft_test::tempdir();
    let body = format!(
        "{}  arch = [\"aarch64\"]\n  build custom {{}}",
        support::SOURCE
    );
    let repo = support::write_repo(
        &dir.path().join("repo"),
        "core",
        "",
        &[("recipes/foo/package.stav", &support::recipe("foo", &body))],
    );
    let output = Command::new(env!("CARGO_BIN_EXE_laft-build"))
        .env_remove("LAFT_RECIPES")
        .arg("--root")
        .arg(dir.path().join("root"))
        .arg("--recipes")
        .arg(&repo)
        .args(["shell", "foo"])
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("foo builds nothing on this architecture"),
        "{stderr}"
    );
}

#[test]
fn gc_removes_the_outputs_of_reproducibility_checks() {
    let dir = laft_test::tempdir();
    for sub in ["repro/work/k", "repro/out", "repro/logs/zlib"] {
        std::fs::create_dir_all(dir.path().join(sub)).unwrap();
    }
    let output = laft_build(dir.path(), &["gc"]);
    assert!(output.status.success(), "{output:?}");
    assert!(!dir.path().join("repro/out").exists());
    assert!(!dir.path().join("repro/logs").exists());
}

#[test]
fn a_second_writer_of_a_locked_build_root_fails_at_once_with_4() {
    let dir = laft_test::tempdir();
    let root = dir.path().join("root");
    let build_root = laft_build::BuildRoot::new(&root);
    let held = build_root.lock("stage", None).unwrap();
    let file = dir.path().join("junk.lpkg");
    std::fs::write(&file, b"junk").unwrap();
    let file = file.to_str().expect("a UTF-8 path");

    let output = without_recipes(&root, &["seed", file]);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("error[B032]"), "{stderr}");
    assert!(
        stderr.contains(&build_root.lock_path().display().to_string()),
        "{stderr}"
    );
    for args in [&["plan", "zlib"][..], &["eval", "zlib"], &["lint"]] {
        let output = laft_build(&root, args);
        assert!(output.status.success(), "{args:?} reads only: {output:?}");
    }

    let shared = Command::new(env!("CARGO_BIN_EXE_laft-build"))
        .env(laft_build::LOCK_ENV, held.token())
        .args(["--root", root.to_str().expect("a UTF-8 path"), "seed", file])
        .output()
        .expect("the binary runs");
    assert_eq!(
        shared.status.code(),
        Some(1),
        "a run started by the holder shares its lock: {shared:?}"
    );
    drop(held);
    let output = without_recipes(&root, &["seed", file]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
}

#[test]
fn check_repro_checks_every_built_package_and_names_the_unchecked() {
    let dir = laft_test::tempdir();
    let output = laft_build(dir.path(), &["check-repro"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), "0 of 0 reproducible\n");

    let output = laft_build(dir.path(), &["check-repro", "zlib:dynamic"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let out = stdout(&output);
    assert!(
        out.contains("error[B060]: zlib has no successful build to check\n"),
        "{out}"
    );
    assert!(!out.contains("zlib: error"), "{out}");
    assert!(out.ends_with("0 of 1 reproducible\n"), "{out}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("error[B061]: not checked: zlib"),
        "{stderr}"
    );
}

/// A repository whose one package branches on a Bool option.
fn options_repo(dir: &Path) -> String {
    support::write_repo(
        &dir.join("core"),
        "core",
        "",
        &[
            (
                "recipes/optpkg/options.stav",
                "## How the drivers are chosen.\ntype Drivers = all | amd\n\nstruct Options {\n  ## Build for every driver the hardware supports.\n  drivers: Drivers = all\n  ## Ship the extra command line tool.\n  tool: Bool = true\n}\n",
            ),
            (
                "recipes/optpkg/package.stav",
                "import \"laft/options\" as opt\n\npackage optpkg {\n  version = \"1.0\"\n  summary = if opt.tool { \"tools in\" } else { \"tools out\" }\n  license = [MIT]\n  empty = true\n  build custom {}\n}\n",
            ),
        ],
    )
    .to_str()
    .expect("a UTF-8 path")
    .to_owned()
}

#[test]
fn a_set_option_changes_what_a_command_evaluates() {
    let dir = laft_test::tempdir();
    let recipes = options_repo(dir.path());
    let run = |extra: &[&str]| {
        let mut all = vec!["--recipes", &recipes];
        all.extend_from_slice(extra);
        without_recipes(dir.path(), &all)
    };

    let output = run(&["--json", "eval", "optpkg"]);
    assert!(output.status.success(), "{output:?}");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value[0]["meta"]["summary"], "tools in");

    let output = run(&["--set", "optpkg.tool=false", "--json", "eval", "optpkg"]);
    assert!(output.status.success(), "{output:?}");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value[0]["meta"]["summary"], "tools out");
    assert_eq!(value[0]["option_values"]["tool"], serde_json::json!(false));

    let output = run(&["--set", "optpkg.tool=amd", "--json", "eval", "optpkg"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("R073"), "{stderr}");
}

#[test]
fn a_set_option_that_names_an_unknown_option_is_refused() {
    let dir = laft_test::tempdir();
    let recipes = options_repo(dir.path());
    let output = without_recipes(
        dir.path(),
        &[
            "--recipes",
            &recipes,
            "--set",
            "optpkg.speed=false",
            "--json",
            "eval",
            "optpkg",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("R073"), "{stderr}");

    let output = without_recipes(
        dir.path(),
        &[
            "--recipes",
            &recipes,
            "--set",
            "optpkgtool=false",
            "--json",
            "eval",
            "optpkg",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("PKG.OPTION=VALUE"), "{stderr}");
}

/// `--set` splits at the last dot, so a package whose name has a dot gets
/// its values, and a package no repository defines is refused instead of
/// silently ignored.
#[test]
fn a_set_reaches_a_package_whose_name_has_a_dot() {
    let dir = laft_test::tempdir();
    let recipes = support::write_repo(
        &dir.path().join("core"),
        "core",
        "",
        &[
            (
                "recipes/lua5.4/options.stav",
                "## How the library is built.\n\nstruct Options {\n  ## Build the just in time compiler.\n  jit: Bool = true\n}\n",
            ),
            (
                "recipes/lua5.4/package.stav",
                "import \"laft/options\" as opt\n\npackage lua5.4 {\n  version = \"1.0\"\n  summary = if opt.jit { \"jit on\" } else { \"jit off\" }\n  license = [MIT]\n  empty = true\n  build custom {}\n}\n",
            ),
        ],
    )
    .to_str()
    .expect("a UTF-8 path")
    .to_owned();
    let run = |extra: &[&str]| {
        let mut all = vec!["--recipes", &recipes];
        all.extend_from_slice(extra);
        without_recipes(dir.path(), &all)
    };

    let output = run(&["--set", "lua5.4.jit=false", "--json", "eval", "lua5.4"]);
    assert!(output.status.success(), "{output:?}");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value[0]["meta"]["summary"], "jit off");
    assert_eq!(value[0]["option_values"]["jit"], serde_json::json!(false));

    let output = run(&["--set", "nosuch.tool=false", "--json", "eval", "lua5.4"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("nosuch"), "{stderr}");
}

#[test]
fn the_interfaces_are_printed_by_name_and_installed_together() {
    let dir = laft_test::tempdir();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_laft-build"))
            .arg("--root")
            .arg(dir.path().join("root"))
            .args(args)
            .env("XDG_DATA_HOME", dir.path().join("data"))
            .output()
            .expect("the binary runs")
    };
    let printed = run(&["interface", "laft/stage"]);
    assert!(printed.status.success(), "{printed:?}");
    let stage = String::from_utf8(printed.stdout).expect("UTF-8");
    assert!(stage.contains("#! root StageFile\n"), "{stage}");
    assert_eq!(run(&["interface", "laft/nothing"]).status.code(), Some(2));
    assert!(run(&["interface", "--install"]).status.success());
    for name in ["recipe", "recipe-repo", "stage"] {
        let path = dir.path().join(format!("data/stav/hosts/laft/{name}.stav"));
        assert!(path.is_file(), "{}", path.display());
    }
    let installed = dir.path().join("data/stav/hosts/laft/stage.stav");
    assert_eq!(std::fs::read_to_string(installed).expect("readable"), stage);
}

#[test]
fn named_recipe_roots_merge_under_the_names_supplied_on_the_command_line() {
    let dir = laft_test::tempdir();
    let base = support::core();
    let overlay = support::write_repo(
        &dir.path().join("overlay"),
        "descriptor-overlay",
        "  extends = [\"unrelated-base\"]\n",
        &[(
            "recipes/ripgrep/package.stav",
            "package ripgrep { summary = force(\"merged\") }\n",
        )],
    );
    let output = without_recipes(
        dir.path(),
        &[
            "--recipes",
            &format!("main={}", base.display()),
            "--recipes",
            &format!("mine={}", overlay.display()),
            "--json",
            "eval",
            "ripgrep:dynamic",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let recipes: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(recipes[0]["repos"], serde_json::json!(["main", "mine"]));
    assert_eq!(recipes[0]["meta"]["summary"], "merged");
    assert_eq!(recipes[0]["env"]["RECIPE"], "/build/recipes/main/ripgrep");

    let bare_overlay = without_recipes(
        dir.path(),
        &[
            "--recipes",
            &format!("main={}", base.display()),
            "--recipes",
            overlay.to_str().expect("a UTF-8 test path"),
            "eval",
            "ripgrep:dynamic",
        ],
    );
    assert!(!bare_overlay.status.success(), "{bare_overlay:?}");
    assert!(String::from_utf8_lossy(&bare_overlay.stderr).contains("extends unrelated-base"));
}

#[test]
fn eval_labels_added_recipes_and_the_actual_replacement_winner() {
    let dir = laft_test::tempdir();
    let demo = support::recipe("demo", "  empty = true\n  build custom {}\n");
    let tool = support::recipe("tool", "  empty = true\n  build custom {}\n");
    let core = support::write_repo(
        &dir.path().join("core"),
        "core",
        "",
        &[("recipes/demo/package.stav", &demo)],
    );
    let mine = support::write_repo(
        &dir.path().join("personal"),
        "personal",
        "  extends = [\"core\"]\n  replace = [demo]\n",
        &[
            ("recipes/demo/package.stav", &demo),
            ("recipes/tool/package.stav", &tool),
        ],
    );
    let local = support::write_repo(
        &dir.path().join("local"),
        "local",
        "  extends = [\"core\"]\n",
        &[("recipes/demo/package.stav", &demo)],
    );
    let base = ["--recipes", core.to_str().unwrap()];
    let baseline = without_recipes(dir.path(), &[base[0], base[1], "eval", "demo"]);
    assert!(baseline.status.success(), "{baseline:?}");
    assert!(!stdout(&baseline).contains("added by"));
    let args = [
        base[0],
        base[1],
        "--recipes",
        mine.to_str().unwrap(),
        "--recipes",
        local.to_str().unwrap(),
    ];
    let eval = |requested: &str, label: &str| {
        let output = without_recipes(
            dir.path(),
            &[args.as_slice(), &["eval", requested]].concat(),
        );
        assert!(output.status.success(), "{output:?}");
        let text = stdout(&output);
        assert!(text.lines().next().unwrap().ends_with(label), "{text}");
    };
    eval("demo", "(replaced by local)");
    eval("tool", "(added by personal)");
    let json = without_recipes(
        dir.path(),
        &[args.as_slice(), &["--json", "eval", "demo"]].concat(),
    );
    assert!(json.status.success(), "{json:?}");
    let recipes: serde_json::Value = serde_json::from_slice(&json.stdout).expect("a recipe array");
    assert_eq!(recipes[0]["repos"], serde_json::json!(["local"]));
    assert!(recipes[0].get("overlay_kind").is_none());
}

#[test]
fn a_bad_admission_file_fails_closed() {
    let dir = laft_test::tempdir();
    let missing = dir.path().join("absent.json");
    let malformed = dir.path().join("malformed.json");
    std::fs::write(
        &malformed,
        br#"{"format":1,"admission":{"owned":["CORE"],"allowed":[],"hidden":[]}}"#,
    )
    .unwrap();
    let future = dir.path().join("future.json");
    std::fs::write(
        &future,
        br#"{"format":2,"admission":{"owned":[],"allowed":[],"hidden":[]}}"#,
    )
    .unwrap();
    let target = dir.path().join("policy.json");
    std::fs::write(
        &target,
        br#"{"format":1,"admission":{"owned":[],"allowed":[],"hidden":[]}}"#,
    )
    .unwrap();
    let link = dir.path().join("symlink.json");
    std::os::unix::fs::symlink(target, &link).unwrap();
    let large = dir.path().join("large.json");
    std::fs::File::create(&large)
        .unwrap()
        .set_len((4 << 20) + 1)
        .unwrap();
    for command in ["plan", "build"] {
        for file in [&missing, &malformed, &future, &link, &large] {
            let file = file.to_str().unwrap();
            let output = laft_build(
                dir.path(),
                &[command, "zlib:static", "--store-admission", file],
            );
            assert_eq!(output.status.code(), Some(2), "{output:?}");
            let text = String::from_utf8_lossy(&output.stderr);
            assert!(
                text.contains("--store-admission") && text.contains(file),
                "{text}"
            );
        }
    }
}
