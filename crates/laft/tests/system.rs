//! Boot entries, services, activation at boot, the installer and the
//! other commands that manage a system, below `--root`.

mod support;

use std::fs;
use std::os::unix::fs::symlink;

use support::{pkg, run};

fn hello() -> support::Pkg {
    pkg("hello", "1.0").file("usr/bin/hello", b"#!/bin/sh\necho hello\n")
}

/// The recipe sources of a `mesa` package that declares one option.
fn mesa_recipes(dir: &std::path::Path) -> std::path::PathBuf {
    let recipes = dir.join("recipes-src");
    fs::create_dir_all(recipes.join("recipes/mesa")).expect("writable");
    fs::write(recipes.join("recipes.stav"), "recipe_repo core {}\n").expect("writable");
    fs::write(
        recipes.join("recipes/mesa/package.stav"),
        "package mesa {\n  version = \"1.0\"\n  summary = \"Mesa\"\n  license = [MIT]\n  empty = true\n  build custom {}\n}\n",
    )
    .expect("writable");
    fs::write(
        recipes.join("recipes/mesa/options.stav"),
        "## The drivers.\ntype Drivers = all | amd\n\nstruct Options {\n  ## The drivers to build.\n  vulkan: Drivers = all\n}\n",
    )
    .expect("writable");
    recipes
}

#[test]
fn a_stale_option_cache_recovers_at_the_next_refresh() {
    let fx = fixture!(hello());
    fx.configure("", "");
    fx.laft(&["repo", "sync"]).expect(0);
    fx.publish_with_recipes(vec![hello()], Some(&mesa_recipes(fx.dir())));

    fx.configure("", "package.mesa.vulkan = amd\n");
    let stale = fx.laft(&["check"]).expect(11);
    assert!(
        stale.stderr.contains("repo sync"),
        "the stale failure names the recovery: {}",
        stale.stderr
    );
    let available = std::process::Command::new("unshare")
        .args(["--user", "--map-root-user", "true"])
        .output()
        .is_ok_and(|output| output.status.success());
    if !available {
        eprintln!("skipping warning-count check: a root user namespace is unavailable");
        fx.laft(&["check", "--refresh"]).expect(0);
        return;
    }
    for _ in 0..2 {
        let refreshed = std::process::Command::new("unshare")
            .args(["--user", "--map-root-user", "--"])
            .arg(env!("CARGO_BIN_EXE_laft"))
            .arg("--root")
            .arg(fx.root())
            .args([
                "--message-format",
                "json",
                "check",
                "--refresh",
                "--allow-unsafe-permissions",
            ])
            .output()
            .expect("refresh runs with root permission checks");
        let stderr = String::from_utf8(refreshed.stderr).expect("UTF-8 diagnostics");
        assert!(refreshed.status.success(), "{stderr}");
        let mut warnings = std::collections::BTreeMap::new();
        for item in stderr
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        {
            if item["code"] == "C1304" {
                assert_eq!(item["severity"], "warning");
                *warnings
                    .entry(item["message"].as_str().expect("a message").to_owned())
                    .or_insert(0) += 1;
            }
        }
        assert!(!warnings.is_empty(), "{stderr}");
        assert!(
            warnings.values().all(|&count| count == 1),
            "{warnings:?}\n{stderr}"
        );
    }
}

#[test]
fn boot_entries_trials_and_activation_at_boot() {
    let fx = fixture!(hello());
    fx.configure(", hello", "");
    fx.laft(&["apply", "-y"]).expect(0);
    fx.configure("", "");
    fx.laft(&["apply", "-y"]).expect(0);

    let list = fx.laft(&["boot", "list"]).expect(0);
    let rows: Vec<&str> = list.stdout.lines().collect();
    assert!(
        rows[1].starts_with("1  2    6.1.0-laft1  yes"),
        "{}",
        list.stdout
    );
    assert!(
        rows[2].starts_with("2  1    6.1.0-laft1"),
        "{}",
        list.stdout
    );
    let show = fx.laft(&["boot", "show", "2"]).expect(0);
    assert!(show.stdout.contains("status      trial"), "{}", show.stdout);
    assert!(
        show.stdout
            .contains("cmdline     laft.gen=2 quiet loglevel=3"),
        "{}",
        show.stdout
    );
    let log = fx.laft(&["boot", "log"]).expect(0);
    assert!(
        log.stdout
            .contains("trial       generation 2, 3 tries left"),
        "{}",
        log.stdout
    );

    fx.laft(&["boot", "set-default", "1", "-y"]).expect(0);
    assert_eq!(
        fs::read_link(fx.root().join("laft/gens/default"))
            .expect("a link")
            .to_str(),
        Some("1")
    );
    let json = fx.laft(&["boot", "list", "--json"]).expect(0).json();
    assert_eq!(json["entries"][1]["default"], true);

    fs::create_dir_all(fx.root().join("run/laft/mounts")).expect("writable");
    symlink("mounts/1", fx.root().join("run/laft/booted")).expect("can link");
    fx.laft(&["boot", "mark-good"]).expect(0);
    let show = fx.laft(&["boot", "show", "1"]).expect(0);
    assert!(show.stdout.contains("status      good"), "{}", show.stdout);

    fs::remove_file(fx.root().join("etc/hostname")).expect("managed");
    fx.laft(&["activate", "--boot"]).expect(0);
    assert_eq!(
        fs::read_link(fx.root().join("etc/hostname"))
            .expect("relinked")
            .to_str(),
        Some("/etc/static/hostname")
    );
    fx.laft(&["boot", "install"]).expect(0);
}

#[test]
fn services_are_described_from_the_active_generation() {
    let fx = fixture!(hello());
    fx.configure(", hello", "");
    fx.laft(&["apply", "-y"]).expect(0);

    let status = fx.laft(&["svc", "status"]).expect(0);
    assert!(status.stdout.starts_with("SERVICE"), "{}", status.stdout);
    assert!(status.stdout.contains("turnstiled"), "{}", status.stdout);
    let json = fx
        .laft(&["svc", "status", "--json", "turnstiled"])
        .expect(0)
        .json();
    assert_eq!(json["services"][0]["state"], "down");
    let show = fx.laft(&["svc", "show", "turnstiled"]).expect(0);
    assert!(
        show.stdout.contains("exec        /usr/bin/turnstiled"),
        "{}",
        show.stdout
    );
    assert!(
        show.stdout.contains("restart     always\n"),
        "{}",
        show.stdout
    );
    fx.laft(&["svc", "show", "nothing"]).expect(2);
    fx.laft(&["svc", "start", "turnstiled"]).expect(1);

    let log = fx.root().join("var/log/turnstiled/current");
    fs::create_dir_all(log.parent().expect("a parent")).expect("writable");
    let label = format!(
        "@{:016x}00000000",
        4_611_686_018_427_387_914u64 + 1_761_652_800
    );
    fs::write(&log, format!("{label} first\n{label} second\n")).expect("writable");
    let printed = fx.laft(&["svc", "log", "turnstiled", "-n", "1"]).expect(0);
    assert!(printed.stdout.ends_with(" second\n"), "{}", printed.stdout);
    assert!(
        printed.stdout.starts_with("2025-10-2"),
        "{}",
        printed.stdout
    );
    let console = fx.laft(&["svc", "log", "hostname"]).expect(1);
    assert!(
        console
            .stderr
            .contains("service hostname logs to the console, so it has no log file"),
        "{}",
        console.stderr
    );

    let launcher = fx.laft(&["svc", "exec", "--backend", "runit", "nothing"]);
    assert_eq!(launcher.code, 111, "{}", launcher.stderr);
}

#[test]
fn the_installer_generates_a_configuration_and_checks_its_target() {
    require_fixture_runner!();
    let dir = laft_test::tempdir();
    let target = dir.path().join("target");
    fs::create_dir_all(target.join("boot")).expect("writable");
    let root = target.to_str().expect("UTF-8");
    run(&["--root", root, "install", "--generate-config"]).expect(0);
    let config = fs::read_to_string(target.join("etc/laft/system.stav")).expect("written");
    assert!(config.contains("include \"./hardware.stav\""));
    assert!(target.join("etc/laft/hardware.stav").exists());
    let host = fs::read_to_string(target.join("etc/laft/stav.host")).expect("written");
    assert_eq!(host, "host = \"laft/system\"\n");
    run(&["--root", root, "install", "--generate-config"]).expect(1);
    run(&["--root", root, "hardware", "--write"]).expect(1);
    fs::remove_file(target.join("etc/laft/hardware.stav")).expect("removable");
    let written = run(&["--root", root, "--json", "hardware", "--write"]).expect(0);
    assert!(
        written.stdout.contains("hardware.stav"),
        "{}",
        written.stdout
    );
    assert!(target.join("etc/laft/hardware.stav").exists());

    let refused = run(&["--root", root, "install", "-y"]).expect(1);
    assert!(refused.stderr.contains("FAT"), "{}", refused.stderr);
    fs::create_dir_all(target.join("home")).expect("writable");
    let busy = run(&["--root", root, "install", "-y"]).expect(1);
    assert!(busy.stderr.contains("is not empty"), "{}", busy.stderr);
    run(&["install"]).expect(2);
    run(&["--root", root, "enter", "dev", "--", "true"]).expect(2);
}

#[test]
fn hardware_completions_and_rescue_need_nothing_but_the_command_line() {
    require_fixture_runner!();
    let hardware = run(&["hardware"]).expect(0);
    assert!(hardware.stdout.contains("boot {"), "{}", hardware.stdout);
    let probe = run(&["hardware", "--json"]).expect(0).json();
    assert_eq!(probe["laft_json"], 1);
    let completions = run(&["completions", "bash"]).expect(0);
    assert!(
        completions.stdout.contains("laft"),
        "completions are printed"
    );
    if !rustix::process::geteuid().is_root() {
        let dir = laft_test::tempdir();
        run(&["--root", dir.path().to_str().expect("UTF-8"), "rescue"]).expect(1);
    }
    run(&["internal", "worker"]).expect(2);
}

#[test]
fn every_command_uses_the_configured_efi_system_partition() {
    let fx = fixture!(hello());
    fs::create_dir_all(fx.root().join("efi")).expect("writable");
    let body =
        "  boot { esp = \"/efi\" }\n  fs \"/efi\" { device = \"UUID=AB-CD\", fstype = vfat }";
    fx.configure(", hello", body);
    fx.laft(&["apply", "-y"]).expect(0);
    assert!(fx.read("efi/limine.conf").contains("Laft 1"));
    fx.configure("", body);
    fx.laft(&["apply", "-y"]).expect(0);

    fs::remove_file(fx.root().join("efi/limine.conf")).expect("removable");
    fx.laft(&["boot", "install"]).expect(0);
    assert!(fx.read("efi/limine.conf").contains("Laft 2"));
    let list = fx.laft(&["boot", "list"]).expect(0);
    assert!(list.stdout.lines().count() > 2, "{}", list.stdout);
    fx.laft(&["rollback", "-y"]).expect(0);
    fx.laft(&["gens", "rm", "2", "-y"]).expect(0);
    assert!(!fx.read("efi/limine.conf").contains("Laft 2"));
    assert!(
        !fx.root().join("boot/limine.conf").exists(),
        "nothing is written to /boot"
    );
}

#[test]
fn gc_refuses_to_run_with_a_broken_configuration() {
    let fx = fixture!(hello());
    fx.configure(", hello", "");
    fx.laft(&["apply", "-y"]).expect(0);
    fx.configure("", "");
    fx.laft(&["apply", "-y"]).expect(0);
    fs::write(
        fx.root().join("etc/laft/system.stav"),
        "system { nonsense }\n",
    )
    .expect("writable");
    let gc = fx.laft(&["gc", "--dry-run"]);
    assert_ne!(gc.code, 0, "{}", gc.stdout);
    let rm = fx.laft(&["gens", "rm", "1", "-y"]);
    assert_ne!(rm.code, 0, "{}", rm.stdout);
    assert!(
        fx.root().join("laft/gens/1").exists(),
        "nothing was deleted"
    );
}

#[test]
fn the_interface_is_printed_and_installed_into_the_data_directory() {
    let dir = laft_test::tempdir();
    let laft = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_laft"))
            .args(args)
            .env("XDG_DATA_HOME", dir.path())
            .env_remove("LAFT_CONFIG")
            .output()
            .expect("laft runs")
    };
    let printed = laft(&["interface"]);
    assert!(printed.status.success(), "{printed:?}");
    let text = String::from_utf8(printed.stdout).expect("UTF-8");
    assert!(text.starts_with("#! interface 1 stav "), "{text}");
    let installed = laft(&["interface", "--install"]);
    assert!(installed.status.success(), "{installed:?}");
    let path = dir.path().join("stav/hosts/laft/system.stav");
    assert_eq!(fs::read_to_string(&path).expect("installed"), text);
    assert!(laft(&["interface", "--install"]).status.success());
}
