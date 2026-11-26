use std::fs;
use std::os::unix::fs::{PermissionsExt, chown};
use std::path::Path;
use std::process::Command;

use clap::Parser;

use super::*;

const HELP: &str = "configuration files must be writable only by root (chmod g-w, o-w)";
const MESSAGE: &str = "/etc/laft/hosts/forge.stav is writable by group \"wheel\"";

#[test]
fn permission_errors_and_warnings_have_exact_human_text() {
    for (diagnostic, expected) in [
        (
            Diagnostic::error("C1304", Span { start: 0, end: 0 }, MESSAGE).with_help(HELP),
            format!("error: {MESSAGE}\n       {HELP}\n"),
        ),
        (
            Diagnostic::warning("C1304", Span { start: 0, end: 0 }, MESSAGE).with_help(HELP),
            format!("warning: {MESSAGE}\n         {HELP}\n"),
        ),
    ] {
        let mut output = Vec::new();
        write_permission(&mut output, &diagnostic).expect("write human diagnostic");
        assert_eq!(String::from_utf8(output).expect("UTF-8"), expected);
    }
}

#[test]
fn permission_json_diagnostics_keep_the_code_and_help() {
    let diagnostic = Diagnostic::error("C1304", Span { start: 0, end: 0 }, MESSAGE).with_help(HELP);
    let output: serde_json::Value =
        serde_json::from_str(&json_line(&Sources::default(), None, &diagnostic)).expect("JSON");
    assert_eq!(output["code"], "C1304");
    assert_eq!(output["severity"], "error");
    assert_eq!(output["message"], MESSAGE);
    assert_eq!(output["help"], HELP);
}

#[test]
fn unsafe_group_diagnostics_have_no_human_code_or_redundant_summary() {
    const ROOT: &str = "LAFT_HUMAN_PERMISSION_TEST_ROOT";
    const NAME: &str =
        "report::tests::unsafe_group_diagnostics_have_no_human_code_or_redundant_summary";
    if let Some(root) = std::env::var_os(ROOT) {
        if let Err(error) = rustix::process::chroot(Path::new(&root)) {
            eprintln!("skipping namespace trust rendering: chroot unavailable: {error}");
            return;
        }
        std::env::set_current_dir("/").expect("private root exists");
        let entry = Path::new("/etc/laft/hosts/forge.stav");
        if let Err(error) = chown(entry, Some(0), Some(1)) {
            eprintln!("skipping namespace trust rendering: group mapping unavailable: {error}");
            return;
        }
        fs::set_permissions(entry, fs::Permissions::from_mode(0o664)).expect("chmod");
        let cli = crate::cli::Cli::parse_from(["laft", "--color", "never", "check"]);
        let ui = Ui::new(&cli.global);
        let root = Path::new("/etc/laft");
        let options = laft_config::IndexOptions::default();
        let report = laft_config::evaluate(root, entry, &options).expect_err("unsafe group");
        ui.failure(&crate::failure::Failure::config(report));
        let evaluation = laft_config::evaluate_with_options(
            root,
            entry,
            &options,
            laft_config::LoadOptions {
                allow_unsafe_permissions: true,
                ..Default::default()
            },
        )
        .expect("override evaluates with a warning");
        emit(&ui, &evaluation.warnings);
        return;
    }
    let available = Command::new("unshare")
        .args(["--user", "--map-auto", "--map-root-user", "true"])
        .output();
    match available {
        Ok(output) if output.status.success() => {}
        Ok(output) => {
            eprintln!(
                "skipping namespace trust rendering: mapped user namespace unavailable: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
            return;
        }
        Err(error) => {
            eprintln!("skipping namespace trust rendering: cannot start unshare: {error}");
            return;
        }
    }
    let dir = laft_test::tempdir();
    fs::create_dir_all(dir.path().join("etc/laft/hosts")).expect("mkdir");
    fs::write(dir.path().join("etc/group"), "root:x:0:\nwheel:x:1:\n").expect("write groups");
    fs::write(
        dir.path().join("etc/laft/hosts/forge.stav"),
        "system { hostname = \"forge\" }\n",
    )
    .expect("write configuration");
    let output = Command::new("unshare")
        .args(["--user", "--map-auto", "--map-root-user"])
        .arg(std::env::current_exe().expect("test executable"))
        .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
        .env(ROOT, dir.path())
        .output()
        .expect("namespace child runs");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 diagnostics");
    assert!(output.status.success(), "{stderr}");
    if stderr.starts_with("skipping namespace trust rendering:") {
        eprint!("{stderr}");
        return;
    }
    assert_eq!(
        stderr,
        format!("error: {MESSAGE}\n       {HELP}\nwarning: {MESSAGE}\n         {HELP}\n")
    );
}
