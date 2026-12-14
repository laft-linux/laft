use super::*;

fn parse(args: &[&str]) -> Result<(bool, System, Scenario, u32)> {
    options(args.iter().map(|a| (*a).to_owned()).collect())
}

#[test]
fn default_and_base_modes_do_not_require_usable_packages() {
    assert_eq!(
        parse(&[]).unwrap(),
        (false, System::Minimal, Scenario::Baseline, 1)
    );
    assert_eq!(
        parse(&["--keep", "--self-built", "packages"]).unwrap(),
        (
            true,
            System::SelfBuilt("packages".into()),
            Scenario::Baseline,
            1
        )
    );
}

#[test]
fn the_options_mode_runs_alone() {
    assert_eq!(
        parse(&["--options"]).unwrap(),
        (false, System::Minimal, Scenario::Options, 1)
    );
    assert!(parse(&["--options", "--usable"]).is_err());
    assert!(parse(&["--options", "--self-built", "packages"]).is_err());
}

#[test]
fn the_overlays_mode_runs_on_the_minimal_system() {
    assert_eq!(
        parse(&["--keep", "--overlays"]).unwrap(),
        (true, System::Minimal, Scenario::Overlays, 1)
    );
    assert!(parse(&["--options", "--overlays"]).is_err());
    assert!(parse(&["--overlays", "--usable"]).is_err());
}

#[test]
fn usable_requires_an_explicit_package_directory_in_either_order() {
    for args in [
        vec!["--usable", "--self-built", "packages"],
        vec!["--self-built", "packages", "--usable"],
    ] {
        assert_eq!(
            parse(&args).unwrap(),
            (
                false,
                System::Usable("packages".into()),
                Scenario::Baseline,
                1
            )
        );
    }
    for args in [
        vec!["--usable"],
        vec!["--self-built"],
        vec!["--self-built", "--usable"],
        vec!["--self-built", "one", "--self-built", "two"],
        vec!["--unknown"],
    ] {
        assert!(parse(&args).is_err());
    }
}

#[test]
fn usable_system_requests_and_publishes_its_test_tools() {
    let config = include_str!("../system-usable.stav");
    let packages = config
        .split("packages = [")
        .nth(1)
        .expect("package list")
        .split(']')
        .next()
        .expect("package entries");
    for tool in ["findutils", "diffutils"] {
        assert!(
            system::USABLE_PACKAGES.contains(&tool),
            "missing published package: {tool}"
        );
        assert!(
            packages.split(',').any(|p| p.trim() == tool),
            "missing requested package: {tool}"
        );
    }
}

#[test]
fn installer_errors_include_failure_after_package_installation() {
    let transcript = format!("{}1\n", installer::DONE);
    let error = check_install_result(&transcript, Path::new("install.log")).unwrap_err();
    assert!(
        error.starts_with("installer exited with status 1"),
        "{error}"
    );
    assert!(!error.contains("laft install exited"));
    assert!(
        check_install_result(&format!("{}0\n", installer::DONE), Path::new("install.log")).is_ok()
    );
}

#[test]
fn command_labels_exclude_arguments_and_environment() {
    let mut command = Command::new("/private/directory/program");
    command
        .arg("private-argument")
        .env("PRIVATE", "private-value");
    assert_eq!(command_name(&command), "program");
}

/// The stubs must be indexable: their buildinfo files satisfy CI003, and
/// their alternative groups pass the KR004 checks without a configured
/// default.
#[test]
fn the_stubs_pass_the_repository_checks() -> Result<()> {
    let temp = laft_test::tempdir();
    let dir = temp.path();
    let stubs = dir.join("stubs");
    fs::create_dir_all(&stubs).map_err(|e| fail(format!("{}: {e}", stubs.display())))?;
    packages::build_view_stubs(&stubs)?;
    let key = dir.join("online");
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).map_err(|e| fail(format!("{}: {e}", repo.display())))?;
    let tool = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the manifest directory has a parent")
        .join("../target/debug/laft-repo");
    let mut command = Command::new(&tool);
    command.args(["keygen", "--unencrypted", "--out"]).arg(&key);
    run(&mut command)?;
    let recipes = Path::new(env!("CARGO_MANIFEST_DIR")).join("recipes");
    let index = || {
        let mut command = Command::new(&tool);
        command
            .args(["index", "--repo"])
            .arg(&repo)
            .args(["--name", "core", "--channel", "current", "--key"])
            .arg(key.with_extension("key"))
            .arg("--recipes")
            .arg(&recipes)
            .arg(&stubs);
        command
    };
    let rejected = index()
        .arg("--allow-bootstrap")
        .output()
        .map_err(|e| fail(format!("laft-repo: {e}")))?;
    assert!(
        !rejected.status.success(),
        "bootstrap permission does not allow dirty stubs"
    );
    assert!(
        String::from_utf8_lossy(&rejected.stdout).contains("CI001"),
        "{}{}",
        String::from_utf8_lossy(&rejected.stdout),
        String::from_utf8_lossy(&rejected.stderr)
    );
    run(index().arg("--allow-dirty"))
}

#[test]
fn the_reset_scenario_runs_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--keep", "--scenario", "reset"]).unwrap(),
        (true, System::Minimal, Scenario::Reset, 1)
    );
    for args in [
        &["--scenario"][..],
        &["--scenario", "unknown"],
        &["--scenario", "reset", "--scenario", "reset"],
        &["--scenario", "reset", "--options"],
        &["--overlays", "--scenario", "reset"],
        &["--self-built", "packages", "--scenario", "reset"],
    ] {
        assert!(parse(args).is_err(), "{args:?}");
    }
}

#[test]
fn named_scenarios_select_the_existing_modes() {
    for (name, scenario) in [
        ("baseline", Scenario::Baseline),
        ("options", Scenario::Options),
        ("overlays", Scenario::Overlays),
        ("reset", Scenario::Reset),
    ] {
        let parsed = parse(&["--scenario", name]).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(parsed.2, scenario);
    }
    assert!(parse(&["--scenario", "baseline", "--options"]).is_err());
    assert!(parse(&["--overlays", "--scenario", "overlays"]).is_err());
    assert!(parse(&["--scenario", "options", "--self-built", "packages"]).is_err());
    assert!(
        parse(&[
            "--scenario",
            "baseline",
            "--self-built",
            "packages",
            "--usable"
        ])
        .is_ok()
    );
}

#[test]
fn repeat_accepts_one_positive_decimal_count() {
    assert_eq!(
        parse(&["--repeat", "2", "--scenario", "reset"]).unwrap(),
        (false, System::Minimal, Scenario::Reset, 2)
    );
    assert_eq!(parse(&["--repeat", "100"]).unwrap().3, 100);
    for args in [
        &["--repeat"][..],
        &["--repeat", "0"],
        &["--repeat", "-1"],
        &["--repeat", "+1"],
        &["--repeat", "1.5"],
        &["--repeat", "4294967296"],
        &["--repeat", "1", "--repeat", "2"],
    ] {
        assert!(parse(args).is_err(), "{args:?}");
    }
}

#[test]
fn fallback_runs_only_on_the_minimal_system() {
    let parsed = parse(&["--scenario", "fallback"]).unwrap();
    assert_eq!(parsed, (false, System::Minimal, Scenario::Fallback, 1));
    assert!(parse(&["--scenario", "fallback", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "fallback", "--overlays"]).is_err());
}

#[test]
fn rebooting_fallback_is_a_distinct_minimal_scenario() {
    let rebooting = parse(&["--scenario", "fallback-reboot"]).unwrap();
    let in_place = parse(&["--scenario", "fallback"]).unwrap();
    assert_eq!(rebooting.1, System::Minimal);
    assert_ne!(rebooting.2, in_place.2);
    assert!(parse(&["--scenario", "fallback-reboot", "--self-built", "packages"]).is_err());
}

#[test]
fn healthy_boot_trial_runs_only_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "boot-good", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::BootGood, 2)
    );
    assert!(parse(&["--scenario", "boot-good", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "boot-good", "--usable"]).is_err());
}

#[test]
fn power_cut_suite_defaults_to_ten_fresh_runs_and_accepts_one_hundred() {
    let default = parse(&["--scenario", "power-cut"]).unwrap();
    let long = parse(&["--scenario", "power-cut", "--repeat", "100"]).unwrap();
    assert_eq!(default.1, System::Minimal);
    assert_eq!(default.3, 10);
    assert_eq!(long.2, default.2);
    assert_eq!(long.3, 100);
    assert!(parse(&["--scenario", "power-cut", "--self-built", "packages"]).is_err());
}

#[test]
fn esp_interruption_runs_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "esp-interrupt", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::EspInterrupt, 2)
    );
    assert!(parse(&["--scenario", "esp-interrupt", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "esp-interrupt", "--usable"]).is_err());
}

#[test]
fn live_kernel_upgrade_runs_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "kernel-live", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::KernelLive, 2)
    );
    assert!(parse(&["--scenario", "kernel-live", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "kernel-live", "--usable"]).is_err());
}

#[test]
fn live_kernel_reboot_runs_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "kernel-live-reboot", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::KernelLiveReboot, 2)
    );
    assert!(
        parse(&[
            "--scenario",
            "kernel-live-reboot",
            "--self-built",
            "packages"
        ])
        .is_err()
    );
    assert!(parse(&["--scenario", "kernel-live-reboot", "--usable"]).is_err());
}

#[test]
fn an_unknown_scenario_is_refused_with_every_name() {
    let error = parse(&["--scenario", "no-such-scenario"]).unwrap_err();
    let names = error
        .strip_prefix("--scenario requires ")
        .unwrap_or_default()
        .replace(" or ", ", ");
    assert_eq!(
        names.split(", ").collect::<Vec<_>>(),
        [
            "baseline",
            "options",
            "overlays",
            "reset",
            "fallback",
            "fallback-reboot",
            "boot-good",
            "power-cut",
            "post-switch-reset",
            "esp-interrupt",
            "kernel-live",
            "kernel-live-reboot",
            "root-wait",
            "break-points",
            "fsck",
            "panic",
            "privileges",
            "views",
            "records",
            "keeps",
            "reconcile",
            "early-failure",
            "svc",
        ]
    );
}

#[test]
fn root_wait_runs_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "root-wait", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::RootWait, 2)
    );
    assert!(parse(&["--scenario", "root-wait", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "root-wait", "--usable"]).is_err());
}

#[test]
fn break_points_run_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "break-points", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::BreakPoints, 2)
    );
    assert!(parse(&["--scenario", "break-points", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "break-points", "--usable"]).is_err());
}

#[test]
fn fsck_run_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "fsck", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::Fsck, 2)
    );
    assert!(parse(&["--scenario", "fsck", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "fsck", "--usable"]).is_err());
}

#[test]
fn panic_run_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "panic", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::Panic, 2)
    );
    assert!(parse(&["--scenario", "panic", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "panic", "--usable"]).is_err());
}

#[test]
fn privileges_run_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "privileges", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::Privileges, 2)
    );
    assert!(parse(&["--scenario", "privileges", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "privileges", "--usable"]).is_err());
}

#[test]
fn views_run_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "views", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::Views, 2)
    );
    assert!(parse(&["--scenario", "views", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "views", "--usable"]).is_err());
}

#[test]
fn records_run_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "records", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::Records, 2)
    );
    assert!(parse(&["--scenario", "records", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "records", "--usable"]).is_err());
}

#[test]
fn keeps_run_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "keeps", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::Keeps, 2)
    );
    assert!(parse(&["--scenario", "keeps", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "keeps", "--usable"]).is_err());
}

#[test]
fn reconcile_runs_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "reconcile", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::Reconcile, 2)
    );
    assert!(parse(&["--scenario", "reconcile", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "reconcile", "--usable"]).is_err());
}

#[test]
fn early_failure_runs_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "early-failure", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::EarlyFailure, 2)
    );
    assert!(parse(&["--scenario", "early-failure", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "early-failure", "--usable"]).is_err());
}

#[test]
fn svc_runs_alone_on_the_minimal_system() {
    assert_eq!(
        parse(&["--scenario", "svc", "--repeat", "2"]).unwrap(),
        (false, System::Minimal, Scenario::Svc, 2)
    );
    assert!(parse(&["--scenario", "svc", "--self-built", "packages"]).is_err());
    assert!(parse(&["--scenario", "svc", "--usable"]).is_err());
}
