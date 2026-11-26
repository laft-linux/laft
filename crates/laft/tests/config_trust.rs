//! Per-invocation configuration trust overrides through the command line.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

fn check(root: &std::path::Path, file: &std::path::Path, allow: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_laft"));
    command
        .arg("--root")
        .arg(root)
        .args(["--json", "--message-format", "json", "check"])
        .arg(file);
    if allow {
        command.arg("--allow-unsafe-permissions");
    }
    command.output().expect("the CLI runs")
}

#[test]
fn an_override_warns_for_one_check_without_changing_the_next_check() {
    if !rustix::process::geteuid().is_root() {
        eprintln!("skipping root-only configuration trust check");
        return;
    }
    let root = laft_test::tempdir();
    let config = root.path().join("configuration");
    fs::create_dir(&config).expect("writable");
    fs::set_permissions(&config, fs::Permissions::from_mode(0o777)).expect("chmod");
    let entry = config.join("module.stav");
    fs::write(&entry, "system { hostname = \"trust-test\" }\n").expect("writable");

    for allow in [false, true, false] {
        let output = check(root.path(), &entry, allow);
        let stderr = String::from_utf8(output.stderr).expect("UTF-8 diagnostics");
        assert_eq!(
            output.status.code(),
            Some(if allow { 0 } else { 11 }),
            "{stderr}"
        );
        let diagnostics: Vec<serde_json::Value> = stderr
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic["code"] == "C1304"
                    && diagnostic["severity"] == if allow { "warning" } else { "error" }
            }),
            "{stderr}"
        );
        if allow {
            let result: serde_json::Value =
                serde_json::from_slice(&output.stdout).expect("the successful check prints JSON");
            assert_eq!(result["valid"], true);
        }
    }
}
