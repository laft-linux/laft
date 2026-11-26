//! Public generation records and CLI diffs keep account secrets private.

mod support;

use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use laft_config::SECRET_MARKER;
use laft_core::Blake3Hash;
use serde_json::{Value, json};

const FIRST: &str = "$6$synthetic$first-cli-hash";
const SECOND: &str = "$6$synthetic$second-cli-hash";
const THIRD: &str = "$y$synthetic$third-cli-hash";
const SECRET_PATH: &str = "users.accounts.root.password_hash";

fn configure(fx: &support::Fixture, hash: &str) {
    fx.configure(
        "",
        &format!("  users {{ user root {{ password_hash = \"{hash}\" }} }}"),
    );
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).expect("readable JSON")).expect("valid JSON")
}

fn assert_mode(path: &Path, mode: u32) {
    assert_eq!(
        fs::metadata(path).expect("metadata").permissions().mode() & 0o7777,
        mode,
        "{}",
        path.display()
    );
}

fn assert_public_config(dir: &Path) -> Vec<u8> {
    let bytes = fs::read(dir.join("config.json")).expect("public configuration");
    let value: Value = serde_json::from_slice(&bytes).expect("valid JSON");
    assert_eq!(
        value["users"]["accounts"]["root"]["password_hash"],
        SECRET_MARKER
    );
    assert_eq!(
        bytes,
        laft_core::to_config_json(&value).expect("configuration JSON")
    );
    let text = std::str::from_utf8(&bytes).expect("UTF-8");
    for hash in [FIRST, SECOND, THIRD] {
        assert!(
            !text.contains(hash),
            "public configuration contains a synthetic secret"
        );
    }
    assert_eq!(
        read_json(&dir.join("gen.json"))["config"]["hash"],
        Blake3Hash::of(&bytes).to_string()
    );
    assert_mode(&dir.join("config.json"), 0o444);
    assert_mode(&dir.join("gen.json"), 0o444);
    assert_mode(&dir.join("accounts.json"), 0o600);
    bytes
}

fn assert_no_secret_output(run: &support::Run) {
    for hash in [FIRST, SECOND, THIRD] {
        assert!(
            !run.stdout.contains(hash),
            "stdout contains a synthetic secret"
        );
        assert!(
            !run.stderr.contains(hash),
            "stderr contains a synthetic secret"
        );
    }
}

fn replace_record(path: &Path, bytes: &[u8]) {
    let temporary = path.with_extension("fixture-tmp");
    fs::write(&temporary, bytes).expect("writable fixture record");
    fs::set_permissions(&temporary, fs::Permissions::from_mode(0o444)).expect("chmod");
    fs::rename(temporary, path).expect("replace fixture record");
}

fn make_legacy(dir: &Path, hash: &str, format: u32) -> Value {
    let mut config = read_json(&dir.join("config.json"));
    config["users"]["accounts"]["root"]["password_hash"] = json!(hash);
    let bytes = serde_json::to_vec_pretty(&config).expect("historical JSON");
    let mut generation = read_json(&dir.join("gen.json"));
    generation["format"] = json!(format);
    generation["config"]["hash"] = json!(Blake3Hash::of(&bytes).to_string());
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).expect("unseal fixture");
    replace_record(&dir.join("config.json"), &bytes);
    replace_record(
        &dir.join("gen.json"),
        &laft_core::to_canonical_json(&generation).expect("canonical generation"),
    );
    fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).expect("seal fixture");
    generation
}

#[test]
fn password_only_apply_builds_a_private_generation_then_becomes_a_no_op() {
    let fx = fixture!();
    configure(&fx, FIRST);
    let first = fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    assert_no_secret_output(&first);
    let one = fx.root().join("laft/gens/1");
    let first_public = assert_public_config(&one);
    assert!(
        fs::read_to_string(one.join("accounts.json"))
            .expect("private accounts")
            .contains(FIRST)
    );
    assert!(fx.read("etc/shadow").contains(&format!("root:{FIRST}:")));

    configure(&fx, SECOND);
    fx.laft(&["plan", "--exit-code"]).expect(12);
    let changed = fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    assert_no_secret_output(&changed);
    let two = fx.root().join("laft/gens/2");
    assert_eq!(first_public, assert_public_config(&two));
    let accounts = fs::read_to_string(two.join("accounts.json")).expect("private accounts");
    assert!(accounts.contains(SECOND));
    assert!(!accounts.contains(FIRST));
    assert!(fx.read("etc/shadow").contains(&format!("root:{SECOND}:")));
    assert_eq!(
        fs::read_link(fx.root().join("laft/gens/default")).expect("default link"),
        Path::new("2")
    );

    let unchanged = fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    assert_no_secret_output(&unchanged);
    assert!(
        unchanged.stdout.contains("system is up to date"),
        "{}",
        unchanged.stdout
    );
    assert!(!fx.root().join("laft/gens/3").exists());
    fx.laft(&["plan", "--exit-code"]).expect(0);

    fx.laft(&["rollback", "-y"]).expect(0);
    assert!(fx.read("etc/shadow").contains(&format!("root:{FIRST}:")));
    assert_public_config(&one);
}

#[test]
fn large_integer_configurations_migrate_losslessly_and_remain_no_ops() {
    let fx = fixture!();
    fx.configure(
        "",
        &format!(
            "  users {{ user root {{ password_hash = \"{FIRST}\" }} }}\n  file \"/etc/large.json\" {{ json = {{ number = 9007199254740993, floats = [1e-7, 1e-6, 1e20, 1e21, 1424953923781206.3], \"\u{e000}\" = \"later\", \"\u{10000}\" = \"first\" }} }}"
        ),
    );
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    let dir = fx.root().join("laft/gens/1");
    let original = assert_public_config(&dir);
    assert!(String::from_utf8_lossy(&original).contains("9007199254740993"));
    for legacy in [false, true] {
        if legacy {
            make_legacy(&dir, FIRST, 1);
        }
        for _ in 0..2 {
            let run = fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
            assert_no_secret_output(&run);
            assert!(
                run.stdout.contains("system is up to date"),
                "{}",
                run.stdout
            );
            assert_eq!(assert_public_config(&dir), original);
            assert!(!fx.root().join("laft/gens/2").exists());
        }
    }
}

fn unprivileged_plan(fx: &support::Fixture, json: bool) -> support::Run {
    let mut command = std::process::Command::new("unshare");
    command.args(["--user", "--map-user=1000", "--map-group=1000", "--"]);
    command.arg(env!("CARGO_BIN_EXE_laft"));
    command.args(["--root", support::s(&fx.root()), "plan", "--exit-code"]);
    command.arg("--allow-unsafe-permissions");
    if json {
        command.arg("--json");
    }
    let output = command
        .env("NO_COLOR", "1")
        .env_remove("LAFT_CONFIG")
        .output()
        .expect("unprivileged plan runs");
    support::Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("UTF-8"),
        stderr: String::from_utf8(output.stderr).expect("UTF-8"),
    }
}

#[test]
fn unprivileged_plan_keeps_public_changes_when_private_accounts_are_unreadable() {
    let fx = fixture!();
    configure(&fx, FIRST);
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    let accounts = fx.root().join("laft/gens/1/accounts.json");
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o000)).expect("restrict fixture");
    for hash in [FIRST, SECOND] {
        configure(&fx, hash);
        for json in [false, true] {
            let run = unprivileged_plan(&fx, json).expect(0);
            assert_no_secret_output(&run);
            assert!(
                run.stderr
                    .contains("password-only changes cannot be detected without root"),
                "{}",
                run.stderr
            );
            if json {
                assert_eq!(run.json()["nothing_to_do"], true);
                assert_eq!(run.json()["config_changed"], false);
            }
        }
    }
    fx.configure(
        "",
        &format!(
            "  users {{ user root {{ password_hash = \"{SECOND}\" }} }}\n  file \"/etc/public-change\" {{ text = \"changed\" }}"
        ),
    );
    for json in [false, true] {
        let changed = unprivileged_plan(&fx, json).expect(12);
        assert_no_secret_output(&changed);
        assert!(
            changed
                .stderr
                .contains("password-only changes cannot be detected without root")
        );
        if json {
            assert_eq!(changed.json()["config_changed"], true);
        }
    }
    fs::set_permissions(accounts, fs::Permissions::from_mode(0o600)).expect("restore fixture");
}

#[test]
fn generation_diff_warns_when_private_accounts_cannot_be_read() {
    let fx = fixture!();
    configure(&fx, FIRST);
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    let accounts = fx.root().join("laft/gens/1/accounts.json");
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o000)).expect("restrict fixture");
    for args in [
        &["gens", "diff", "1", "1"][..],
        &["gens", "diff", "1", "1", "--json"],
    ] {
        let run = fx.laft(args).expect(0);
        assert_no_secret_output(&run);
        if args.contains(&"--json") {
            assert!(
                run.json()["warnings"][0]
                    .as_str()
                    .expect("warning text")
                    .contains("secret-only password changes cannot be compared")
            );
        } else {
            assert!(run.stderr.contains("warning:"), "{}", run.stderr);
            assert!(
                run.stderr
                    .contains("secret-only password changes cannot be compared")
            );
        }
    }
    fs::set_permissions(accounts, fs::Permissions::from_mode(0o600)).expect("restore fixture");
}

#[test]
fn generation_diffs_compare_private_accounts_and_report_secret_paths_without_values() {
    let fx = fixture!();
    configure(&fx, FIRST);
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    configure(&fx, SECOND);
    fx.laft(&["apply", "-y", "--build-only", "--force", "--no-gc"])
        .expect(0);
    let one = fx.root().join("laft/gens/1");
    let two = fx.root().join("laft/gens/2");
    assert_eq!(assert_public_config(&one), assert_public_config(&two));
    for legacy in [false, true] {
        if legacy {
            make_legacy(&one, FIRST, 1);
            make_legacy(&two, SECOND, 2);
        }
        let before = [
            fs::read(one.join("config.json")).expect("public config"),
            fs::read(two.join("config.json")).expect("public config"),
        ];
        for args in [
            &["gens", "diff", "1", "2"][..],
            &["gens", "diff", "1", "2", "--etc"],
            &["gens", "diff", "1", "2", "--json"],
            &["gens", "diff", "1", "2", "--etc", "--json"],
        ] {
            let run = fx.laft(args).expect(0);
            assert_no_secret_output(&run);
            assert!(run.stdout.contains(SECRET_PATH), "{}", run.stdout);
            if args.contains(&"--json") {
                let document = run.json();
                assert_eq!(document["laft_json"], 1);
                let changes = document["config"]
                    .as_array()
                    .expect("configuration changes");
                let secret = changes
                    .iter()
                    .find(|change| change["path"] == SECRET_PATH)
                    .expect("changed secret path");
                assert_eq!(secret, &json!({"path": SECRET_PATH}));
            }
        }
        for (dir, bytes) in [(&one, &before[0]), (&two, &before[1])] {
            assert_eq!(
                fs::read(dir.join("config.json")).expect("public config"),
                *bytes,
                "read-only diff does not migrate"
            );
        }
    }

    fs::write(
        two.join("accounts.json"),
        fs::read(one.join("accounts.json")).expect("original private accounts"),
    )
    .expect("replace fixture account declarations");
    for args in [
        &["gens", "diff", "1", "2"][..],
        &["gens", "diff", "1", "2", "--json"],
    ] {
        let run = fx.laft(args).expect(0);
        assert_no_secret_output(&run);
        assert!(
            !run.stdout.contains(SECRET_PATH),
            "legacy public values do not override identical private declarations: {}",
            run.stdout
        );
    }
}

#[test]
fn malformed_secret_containers_fail_without_republishing_private_values() {
    for malformed in [
        json!({"users": [{"password_hash": FIRST}]}),
        json!({"users": {"accounts": [{"password_hash": FIRST}]}}),
        json!({"users": {"accounts": {"root": [FIRST]}}}),
    ] {
        let fx = fixture!();
        configure(&fx, FIRST);
        fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
        let dir = fx.root().join("laft/gens/1");
        let trusted_config = fs::read(dir.join("config.json")).expect("configuration");
        let trusted_generation = fs::read(dir.join("gen.json")).expect("generation");
        let bytes = laft_core::to_canonical_json(&malformed).expect("canonical JSON");
        let mut generation = read_json(&dir.join("gen.json"));
        generation["config"]["hash"] = json!(Blake3Hash::of(&bytes).to_string());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("unseal");
        replace_record(&dir.join("config.json"), &bytes);
        replace_record(
            &dir.join("gen.json"),
            &laft_core::to_canonical_json(&generation).expect("canonical generation"),
        );
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).expect("seal");

        for args in [
            &["gens", "diff", "1", "1"][..],
            &["gens", "diff", "1", "1", "--json"],
            &["apply", "-y", "--no-gc"],
        ] {
            let run = fx.laft(args);
            assert_ne!(run.code, 0, "malformed record was accepted");
            assert_no_secret_output(&run);
        }
        assert_eq!(fs::metadata(&dir).expect("directory").mode() & 0o055, 0o055);
        assert_mode(&dir.join("config.json"), 0o600);
        assert_mode(&dir.join("accounts.json"), 0o600);
        assert!(!fx.root().join("laft/gens/2").exists());
        replace_record(&dir.join("config.json"), &trusted_config);
        replace_record(&dir.join("gen.json"), &trusted_generation);
        fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
        assert_public_config(&dir);
    }
}

#[test]
fn first_apply_migrates_every_legacy_generation_even_when_it_is_a_no_op() {
    let fx = fixture!();
    configure(&fx, FIRST);
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    for hash in [SECOND, THIRD] {
        configure(&fx, hash);
        fx.laft(&["apply", "-y", "--build-only", "--force", "--no-gc"])
            .expect(0);
    }
    configure(&fx, FIRST);
    assert_eq!(
        fs::read_link(fx.root().join("laft/gens/default")).expect("default link"),
        Path::new("1")
    );
    let fixtures: Vec<_> = [(1, FIRST, 1), (2, SECOND, 2), (3, THIRD, 2)]
        .into_iter()
        .map(|(number, hash, format)| {
            let dir = fx.root().join(format!("laft/gens/{number}"));
            let generation = make_legacy(&dir, hash, format);
            let accounts = fs::read(dir.join("accounts.json")).expect("private accounts");
            let account_inode = fs::metadata(dir.join("accounts.json"))
                .expect("metadata")
                .ino();
            fs::set_permissions(dir.join("accounts.json"), fs::Permissions::from_mode(0o644))
                .expect("legacy account mode");
            let handle = File::open(&dir).expect("open generation directory");
            (dir, generation, accounts, account_inode, handle)
        })
        .collect();

    let migrated = fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    assert_no_secret_output(&migrated);
    assert!(
        migrated.stdout.contains("system is up to date"),
        "{}",
        migrated.stdout
    );
    assert!(!fx.root().join("laft/gens/4").exists());
    for (dir, mut generation, accounts, account_inode, handle) in fixtures {
        let public = assert_public_config(&dir);
        generation["config"]["hash"] = json!(Blake3Hash::of(&public).to_string());
        assert_eq!(
            read_json(&dir.join("gen.json")),
            generation,
            "only the saved configuration hash changes"
        );
        assert_eq!(
            fs::read(dir.join("accounts.json")).expect("private accounts"),
            accounts
        );
        let metadata = fs::metadata(dir.join("accounts.json")).expect("account metadata");
        assert_eq!(metadata.ino(), account_inode);
        assert_mode(&dir, 0o555);
        assert_eq!(
            fs::metadata(&dir).expect("generation metadata").ino(),
            handle.metadata().expect("open directory metadata").ino()
        );
        let alias = format!("/proc/self/fd/{}/config.json", handle.as_raw_fd());
        assert_eq!(
            fs::read(alias).expect("configuration through open directory"),
            public
        );
    }
    let again = fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    assert!(
        again.stdout.contains("system is up to date"),
        "{}",
        again.stdout
    );
    assert!(fx.read("etc/shadow").contains(&format!("root:{FIRST}:")));
}

#[test]
fn failed_legacy_migration_stays_private_until_a_repaired_apply() {
    let fx = fixture!();
    configure(&fx, FIRST);
    fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    configure(&fx, SECOND);
    fx.laft(&["apply", "-y", "--build-only", "--force", "--no-gc"])
        .expect(0);
    configure(&fx, FIRST);
    let later = fx.root().join("laft/gens/2");
    make_legacy(&later, SECOND, 2);
    fs::set_permissions(
        later.join("accounts.json"),
        fs::Permissions::from_mode(0o644),
    )
    .expect("legacy account mode");
    let account_alias = fx.dir().join("legacy-account-alias");
    fs::hard_link(later.join("accounts.json"), &account_alias).expect("fixture hardlink");
    let dir = fx.root().join("laft/gens/1");
    make_legacy(&dir, FIRST, 2);
    let original = fs::read(dir.join("config.json")).expect("trusted fixture backup");
    let accounts = fs::read(dir.join("accounts.json")).expect("private accounts");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("unseal fixture");
    replace_record(&dir.join("config.json"), b"{invalid JSON");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).expect("seal fixture");

    let failed = fx.laft(&["apply", "-y", "--no-gc"]);
    assert_ne!(failed.code, 0, "damaged generation must stop apply");
    assert_no_secret_output(&failed);
    assert_eq!(fs::metadata(&dir).expect("directory").mode() & 0o055, 0o055);
    assert_mode(&dir.join("config.json"), 0o600);
    assert_mode(&dir.join("accounts.json"), 0o600);
    assert_mode(&later.join("config.json"), 0o600);
    assert_mode(&later.join("accounts.json"), 0o600);
    assert_mode(&account_alias, 0o600);
    assert!(
        fs::read_to_string(&account_alias)
            .expect("account alias")
            .contains(SECOND)
    );
    assert_eq!(
        fs::metadata(&later).expect("directory").mode() & 0o055,
        0o055
    );
    assert!(!fx.root().join("laft/gens/3").exists());

    replace_record(&dir.join("config.json"), &original);
    let repaired = fx.laft(&["apply", "-y", "--no-gc"]).expect(0);
    assert_no_secret_output(&repaired);
    assert!(
        repaired.stdout.contains("system is up to date"),
        "{}",
        repaired.stdout
    );
    assert_public_config(&dir);
    assert_public_config(&later);
    assert_mode(&dir, 0o555);
    assert_eq!(
        fs::read(dir.join("accounts.json")).expect("private accounts"),
        accounts
    );
    assert!(!fx.root().join("laft/gens/3").exists());
}
