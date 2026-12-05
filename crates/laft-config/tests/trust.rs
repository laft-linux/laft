//! Configuration trust checks run before source and path literal evaluation.

mod support;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, lchown, symlink};
use std::path::Path;
use std::process::Command;

use laft_config::{IndexOptions, LoadOptions, Report};
use stav::Severity;
use support::{DISKS, any_package, config_dir};

const CHILD_ROOT: &str = "LAFT_CONFIG_TRUST_CHILD_ROOT";
const CHOWN_HELP: &str = "configuration files must be owned by root (chown root:root)";
const CHMOD_HELP: &str = "configuration files must be writable only by root (chmod g-w, o-w)";

fn privileged(name: &str, test: impl FnOnce()) {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        if let Err(error) = rustix::process::chroot(Path::new(&root)) {
            eprintln!("skipping {name}: private chroot unavailable: {error}");
            return;
        }
        std::env::set_current_dir("/").expect("the child root exists");
        assert!(rustix::process::geteuid().is_root());
        test();
        return;
    }
    let available = Command::new("unshare")
        .args(["--user", "--map-root-user", "true"])
        .output();
    match available {
        Ok(output) if output.status.success() => {}
        Ok(output) => {
            eprintln!(
                "skipping {name}: user namespaces unavailable: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
            return;
        }
        Err(error) => {
            eprintln!("skipping {name}: cannot start unshare: {error}");
            return;
        }
    }
    let map_multiple_ids = Command::new("unshare")
        .args(["--user", "--map-auto", "--map-root-user", "true"])
        .output()
        .is_ok_and(|output| output.status.success());
    let dir = laft_test::tempdir();
    fs::create_dir(dir.path().join("tmp")).expect("mkdir");
    fs::create_dir(dir.path().join("etc")).expect("mkdir");
    fs::write(
        dir.path().join("etc/passwd"),
        "root:x:0:0:root:/:/bin/sh\nother:x:1:1:other:/:/bin/sh\n",
    )
    .expect("write passwd");
    fs::write(dir.path().join("etc/group"), "root:x:0:\nother:x:1:\n").expect("write group");
    let mut command = Command::new("unshare");
    command.args(["--user", "--map-root-user"]);
    if map_multiple_ids {
        command.arg("--map-auto");
    }
    let output = command
        .arg(std::env::current_exe().expect("the test executable has a path"))
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(CHILD_ROOT, dir.path())
        .env("TMPDIR", "/tmp")
        .output()
        .expect("the namespace test starts");
    assert!(
        output.status.success(),
        "namespace test {name} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
}

fn mode(path: &Path, value: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(value)).expect("chmod");
}

fn system(body: &str) -> String {
    format!("system {{\n{DISKS}\n{body}\n}}\n")
}

fn strict_load(root: &Path) -> Result<laft_config::Loaded, Report> {
    laft_config::load(
        root,
        &any_package,
        &|_| Ok(Vec::new()),
        &IndexOptions::default(),
    )
}

fn permissions(report: &Report, severity: Severity) -> Vec<String> {
    let messages: Vec<_> = report
        .iter()
        .filter(|item| item.diagnostic.code == "C1304")
        .map(|item| {
            assert_eq!(item.diagnostic.severity, severity);
            assert_eq!(
                item.diagnostic.help.as_deref(),
                Some(if item.diagnostic.message.contains(" is owned by ") {
                    CHOWN_HELP
                } else {
                    CHMOD_HELP
                })
            );
            item.diagnostic.message.clone()
        })
        .collect();
    assert!(!messages.is_empty(), "{report}");
    messages
}

#[test]
fn unprivileged_evaluation_ignores_unsafe_permissions_without_warnings() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skipping: this test requires a non-root effective user");
        return;
    }
    let dir = config_dir(&[
        (
            "system.stav",
            &format!("let unused = ./asset\n{}", system("")),
        ),
        ("asset", "content"),
    ]);
    mode(&dir.path().join("system.stav"), 0o666);
    mode(&dir.path().join("asset"), 0o666);
    mode(dir.path(), 0o777);
    let loaded = strict_load(dir.path()).expect("non-root loading does not enforce trust");
    assert!(loaded.warnings.is_empty(), "{}", loaded.warnings);
    let evaluated = laft_config::evaluate(
        dir.path(),
        &dir.path().join("system.stav"),
        &IndexOptions::default(),
    )
    .expect("non-root evaluation does not enforce trust");
    assert!(evaluated.warnings.is_empty(), "{}", evaluated.warnings);
    let repos = laft_config::repos_with_options(dir.path(), LoadOptions::default())
        .expect("non-root repository discovery does not enforce trust");
    assert!(repos.warnings.is_empty(), "{}", repos.warnings);
    let loaded = laft_config::load_with_options(
        dir.path(),
        &any_package,
        &|_| Ok(Vec::new()),
        &IndexOptions::default(),
        support::fixture_options(),
    )
    .expect("non-root override is silent too");
    assert!(loaded.warnings.is_empty(), "{}", loaded.warnings);
}

#[test]
fn root_accepts_root_group_writes_and_symlink_mode_bits() {
    privileged(
        "root_accepts_root_group_writes_and_symlink_mode_bits",
        || {
            let dir = config_dir(&[
                ("system.stav", &system("include \"./part.stav\"")),
                ("real.stav", "hostname = \"forge\"\n"),
            ]);
            mode(dir.path(), 0o775);
            mode(&dir.path().join("system.stav"), 0o664);
            mode(&dir.path().join("real.stav"), 0o664);
            symlink("real.stav", dir.path().join("part.stav")).expect("symlink");
            let loaded = strict_load(dir.path()).expect("only root can change these files");
            assert!(loaded.warnings.is_empty(), "{}", loaded.warnings);
            let real = dir.path().join("real.stav");
            if let Err(error) = chown(&real, None, Some(1)) {
                eprintln!("skipping read-only group case: namespace id is not mapped: {error}");
                return;
            }
            mode(&real, 0o644);
            lchown(dir.path().join("part.stav"), None, Some(1)).expect("change symlink group");
            let loaded =
                strict_load(dir.path()).expect("non-root groups without write access are safe");
            assert!(loaded.warnings.is_empty(), "{}", loaded.warnings);
        },
    );
}

fn named_write_acl(path: &Path, tag: u16, id: u32, mask: u16) -> bool {
    let named = (tag, 7, id);
    let group = (4, 7, u32::MAX);
    let mut entries = vec![(1_u16, 7_u16, u32::MAX)];
    if tag == 2 {
        entries.extend([named, group]);
    } else {
        entries.extend([group, named]);
    }
    entries.extend([(16, mask, u32::MAX), (32, 5, u32::MAX)]);
    let mut bytes = 2_u32.to_le_bytes().to_vec();
    for (tag, permissions, id) in entries {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(permissions.to_le_bytes());
        bytes.extend(id.to_le_bytes());
    }
    match rustix::fs::setxattr(
        path,
        "system.posix_acl_access",
        &bytes,
        rustix::fs::XattrFlags::empty(),
    ) {
        Ok(()) => true,
        Err(rustix::io::Errno::OPNOTSUPP) => {
            eprintln!("skipping ACL case: fixture filesystem does not support POSIX ACLs");
            false
        }
        Err(rustix::io::Errno::INVAL) => {
            eprintln!("skipping ACL case: namespace identity {id} for tag {tag} is not mapped");
            false
        }
        Err(error) => panic!("set fixture ACL on {}: {error}", path.display()),
    }
}

#[test]
fn effective_named_acl_writers_are_rejected_and_override_warns() {
    privileged(
        "effective_named_acl_writers_are_rejected_and_override_warns",
        || {
            for directory in [false, true] {
                for (tag, kind) in [(2, "user"), (8, "group")] {
                    for (id, name) in [(1, "other"), (2, "2")] {
                        let dir = config_dir(&[("system.stav", &system(""))]);
                        let path = if directory {
                            dir.path().to_path_buf()
                        } else {
                            dir.path().join("system.stav")
                        };
                        let metadata = fs::metadata(&path).expect("fixture metadata");
                        assert_eq!(metadata.uid(), 0);
                        assert_eq!(metadata.gid(), 0);
                        if !named_write_acl(&path, tag, id, 7) {
                            continue;
                        }
                        let expected =
                            format!("{} is writable by {kind} \"{name}\"", path.display());
                        let report = strict_load(dir.path())
                            .expect_err("a named non-root ACL writer is untrusted even with gid 0");
                        assert!(
                            permissions(&report, Severity::Error).contains(&expected),
                            "{report}"
                        );
                        let evaluated = laft_config::evaluate_with_options(
                            dir.path(),
                            &dir.path().join("system.stav"),
                            &IndexOptions::default(),
                            LoadOptions {
                                allow_unsafe_permissions: true,
                                ..LoadOptions::default()
                            },
                        )
                        .expect("the override permits evaluation with a named ACL writer");
                        assert!(!evaluated.warnings.has_errors(), "{}", evaluated.warnings);
                        assert!(
                            permissions(&evaluated.warnings, Severity::Warning).contains(&expected),
                            "{}",
                            evaluated.warnings
                        );
                    }
                }
            }
        },
    );
}

#[test]
fn acl_mask_without_write_accepts_named_users_and_groups() {
    privileged(
        "acl_mask_without_write_accepts_named_users_and_groups",
        || {
            for directory in [false, true] {
                for tag in [2, 8] {
                    let dir = config_dir(&[("system.stav", &system(""))]);
                    let path = if directory {
                        dir.path().to_path_buf()
                    } else {
                        dir.path().join("system.stav")
                    };
                    let metadata = fs::metadata(&path).expect("fixture metadata");
                    assert_eq!(metadata.uid(), 0);
                    assert_eq!(metadata.gid(), 0);
                    if !named_write_acl(&path, tag, 1, 5) {
                        continue;
                    }
                    let loaded = strict_load(dir.path())
                        .expect("the ACL mask removes named identities' write access");
                    assert!(loaded.warnings.is_empty(), "{}", loaded.warnings);
                }
            }
        },
    );
}

#[test]
fn unsafe_source_is_rejected_before_it_is_parsed() {
    privileged("unsafe_source_is_rejected_before_it_is_parsed", || {
        let dir = config_dir(&[("system.stav", "this is not valid Stav @@@")]);
        let entry = dir.path().join("system.stav");
        mode(&entry, 0o666);
        let report = strict_load(dir.path()).expect_err("world-writable source is untrusted");
        let messages = permissions(&report, Severity::Error);
        assert!(
            messages
                .iter()
                .any(|message| message.starts_with(&entry.display().to_string()))
        );
        assert!(
            report.iter().all(|item| item.diagnostic.code == "C1304"),
            "{report}"
        );
    });
}

#[test]
fn every_configuration_entry_point_defaults_to_strict_permissions() {
    privileged(
        "every_configuration_entry_point_defaults_to_strict_permissions",
        || {
            let dir = config_dir(&[("system.stav", &system(""))]);
            mode(&dir.path().join("system.stav"), 0o666);
            let reports = [
                strict_load(dir.path()).expect_err("strict load"),
                laft_config::evaluate(
                    dir.path(),
                    &dir.path().join("system.stav"),
                    &IndexOptions::default(),
                )
                .expect_err("strict evaluation"),
                laft_config::repos(dir.path()).expect_err("strict repository discovery"),
            ];
            for report in reports {
                permissions(&report, Severity::Error);
            }
        },
    );
}

#[test]
fn permission_override_preserves_warnings_in_all_entry_points() {
    privileged(
        "permission_override_preserves_warnings_in_all_entry_points",
        || {
            let dir = config_dir(&[("system.stav", &system(""))]);
            mode(&dir.path().join("system.stav"), 0o666);
            let options = LoadOptions {
                allow_unsafe_permissions: true,
                ..LoadOptions::default()
            };
            let loaded = laft_config::load_with_options(
                dir.path(),
                &any_package,
                &|_| Ok(Vec::new()),
                &IndexOptions::default(),
                options,
            )
            .expect("override permits loading");
            let evaluated = laft_config::evaluate_with_options(
                dir.path(),
                &dir.path().join("system.stav"),
                &IndexOptions::default(),
                options,
            )
            .expect("override permits evaluation");
            let repos = laft_config::repos_with_options(dir.path(), options)
                .expect("override permits repository discovery");
            for report in [&loaded.warnings, &evaluated.warnings, &repos.warnings] {
                assert!(!report.has_errors(), "{report}");
                permissions(report, Severity::Warning);
            }
        },
    );
}

#[test]
fn imported_and_included_sources_are_checked_before_reading() {
    privileged(
        "imported_and_included_sources_are_checked_before_reading",
        || {
            for body in [
                "include \"./part.stav\"".to_owned(),
                "hostname = net.hostname".to_owned(),
            ] {
                let import = if body.starts_with("hostname") {
                    "import \"./part.stav\" as net\n"
                } else {
                    ""
                };
                let dir = config_dir(&[
                    ("system.stav", &format!("{import}{}", system(&body))),
                    ("part.stav", "hostname = \"forge\"\n"),
                ]);
                let path = dir.path().join("part.stav");
                mode(&path, 0o666);
                let report = strict_load(dir.path()).expect_err("the dependency is unsafe");
                let messages = permissions(&report, Severity::Error);
                assert!(
                    messages
                        .iter()
                        .any(|message| message.starts_with(&path.display().to_string())),
                    "{report}"
                );
            }
        },
    );
}

#[test]
fn path_literals_are_checked_even_when_they_are_not_evaluated() {
    privileged(
        "path_literals_are_checked_even_when_they_are_not_evaluated",
        || {
            for prefix in [
                "let unused = ./asset\n",
                "let unused = if false { ./asset } else { ./safe }\n",
                "fn unused() -> Path = ./asset\n",
                "struct Asset { source: Path }\nlet unused = Asset { source = ./asset }\n",
                "struct Asset { source: Path = ./asset }\n",
                "fn unused(value: Path = ./asset) -> Path = value\n",
            ] {
                let dir = config_dir(&[
                    ("system.stav", &format!("{prefix}{}", system(""))),
                    ("asset", "unsafe"),
                    ("safe", "safe"),
                ]);
                let asset = dir.path().join("asset");
                mode(&asset, 0o666);
                let report = strict_load(dir.path()).expect_err("all path literals are checked");
                let messages = permissions(&report, Severity::Error);
                assert!(
                    messages
                        .iter()
                        .any(|message| message.starts_with(&asset.display().to_string())),
                    "{report}"
                );
                let item = report
                    .iter()
                    .find(|item| item.diagnostic.code == "C1304")
                    .expect("trust error");
                let source = report
                    .source(item.file.expect("literal source"))
                    .expect("known source");
                assert_eq!(&source[item.diagnostic.span.range()], "./asset");
                let loaded = laft_config::load_with_options(
                    dir.path(),
                    &any_package,
                    &|_| Ok(Vec::new()),
                    &IndexOptions::default(),
                    support::fixture_options(),
                )
                .expect("the override permits unsafe literals without evaluating them");
                assert!(
                    permissions(&loaded.warnings, Severity::Warning)
                        .iter()
                        .any(|message| message.starts_with(&asset.display().to_string())),
                    "{}",
                    loaded.warnings
                );
            }
        },
    );
}

#[test]
fn path_literals_are_checked_without_a_system_schema_field() {
    privileged(
        "path_literals_are_checked_without_a_system_schema_field",
        || {
            let dir = config_dir(&[
                ("part.stav", "let unused = ./asset\nsystem {}\n"),
                ("asset", "unsafe"),
            ]);
            mode(&dir.path().join("asset"), 0o666);
            let report = laft_config::evaluate(
                dir.path(),
                &dir.path().join("part.stav"),
                &IndexOptions::default(),
            )
            .expect_err("path trust is independent of schema conversion");
            permissions(&report, Severity::Error);
        },
    );
}

#[test]
fn lexical_and_resolved_ancestors_are_both_checked() {
    privileged("lexical_and_resolved_ancestors_are_both_checked", || {
        for unsafe_ancestor in ["links", "target"] {
            let dir = config_dir(&[
                ("system.stav", &system("include \"./links/part.stav\"")),
                ("target/part.stav", "hostname = \"forge\"\n"),
            ]);
            fs::create_dir(dir.path().join("links")).expect("mkdir");
            symlink("../target/part.stav", dir.path().join("links/part.stav")).expect("symlink");
            let ancestor = dir.path().join(unsafe_ancestor);
            mode(&ancestor, 0o777);
            let report = strict_load(dir.path()).expect_err("unsafe ancestor");
            let messages = permissions(&report, Severity::Error);
            assert!(
                messages
                    .iter()
                    .any(|message| message.starts_with(&ancestor.display().to_string())),
                "{report}"
            );
        }
    });
}

#[test]
fn ancestors_above_the_configuration_directory_are_checked() {
    privileged(
        "ancestors_above_the_configuration_directory_are_checked",
        || {
            let parent = laft_test::tempdir();
            let root = parent.path().join("config");
            fs::create_dir(&root).expect("mkdir");
            fs::write(root.join("system.stav"), system("")).expect("write");
            mode(parent.path(), 0o777);
            let report = strict_load(&root).expect_err("the parent can replace the configuration");
            let messages = permissions(&report, Severity::Error);
            assert!(
                messages
                    .iter()
                    .any(|message| message.starts_with(&parent.path().display().to_string())),
                "{report}"
            );
        },
    );
}

#[test]
fn non_root_owners_and_non_root_writable_groups_are_rejected() {
    privileged(
        "non_root_owners_and_non_root_writable_groups_are_rejected",
        || {
            let dir = config_dir(&[("system.stav", &system(""))]);
            let entry = dir.path().join("system.stav");
            for (uid, gid, expected) in [
                (
                    None,
                    Some(1),
                    format!("{} is writable by group \"other\"", entry.display()),
                ),
                (
                    Some(1),
                    None,
                    format!("{} is owned by user \"other\"", entry.display()),
                ),
            ] {
                if let Err(error) = chown(&entry, uid, gid) {
                    eprintln!("skipping ownership case: namespace id is not mapped: {error}");
                    continue;
                }
                mode(&entry, if uid.is_some() { 0o444 } else { 0o664 });
                let report =
                    strict_load(dir.path()).expect_err("only root may own or write source");
                assert!(
                    permissions(&report, Severity::Error).contains(&expected),
                    "{report}"
                );
                chown(&entry, Some(0), Some(0)).expect("restore ownership");
            }
            symlink("system.stav", dir.path().join("alias.stav")).expect("symlink");
            let alias = dir.path().join("alias.stav");
            if let Err(error) = lchown(&alias, Some(1), None) {
                eprintln!("skipping symlink owner case: namespace id is not mapped: {error}");
                return;
            }
            let report = laft_config::evaluate(dir.path(), &alias, &IndexOptions::default())
                .expect_err("symlink ownership is checked");
            assert!(
                permissions(&report, Severity::Error).contains(&format!(
                    "{} is writable by user \"other\"",
                    alias.display()
                )),
                "{report}"
            );
        },
    );
}

#[test]
fn permission_override_does_not_allow_secret_imports_or_root_escape() {
    for secret in [true, false] {
        let dir = config_dir(&[
            ("system.stav", &system("include \"./alias.stav\"")),
            ("secrets/part.stav", "hostname = \"secret\"\n"),
        ]);
        let outside = laft_test::tempdir();
        fs::write(outside.path().join("part.stav"), "hostname = \"outside\"\n").expect("write");
        let target = if secret {
            dir.path().join("secrets/part.stav")
        } else {
            outside.path().join("part.stav")
        };
        symlink(target, dir.path().join("alias.stav")).expect("symlink");
        let report = laft_config::load_with_options(
            dir.path(),
            &any_package,
            &|_| Ok(Vec::new()),
            &IndexOptions::default(),
            support::fixture_options(),
        )
        .expect_err("permission override does not change confinement");
        assert!(report.has_errors(), "{report}");
        assert!(
            report.iter().any(|item| item.diagnostic.code != "C1304"),
            "{report}"
        );
    }
}

#[test]
fn discovery_replay_reports_a_permission_warning_once_at_its_original_span() {
    privileged(
        "discovery_replay_reports_a_permission_warning_once_at_its_original_span",
        || {
            let settings = format!("{DISKS}\nlet source = ./asset\n");
            let dir = config_dir(&[
                ("system.stav", "system { include \"./settings.stav\" }\n"),
                ("settings.stav", &settings),
                ("asset", "unsafe"),
            ]);
            let included = dir.path().join("settings.stav");
            let asset = dir.path().join("asset");
            mode(&asset, 0o666);
            let discovery = laft_config::discover(
                dir.path(),
                &dir.path().join("system.stav"),
                &support::recipe_repo,
                support::fixture_options(),
            )
            .unwrap_or_else(|report| panic!("discovery failed:\n{report}"));

            mode(&asset, 0o644);
            mode(&included, 0o666);
            let evaluation = discovery
                .evaluate(&IndexOptions::default())
                .unwrap_or_else(|error| panic!("typed evaluation failed:\n{error}"));
            for report in [discovery.warnings(), &evaluation.warnings] {
                let warnings: Vec<_> = report
                    .iter()
                    .filter(|item| item.diagnostic.code == "C1304")
                    .filter(|item| {
                        item.diagnostic
                            .message
                            .starts_with(&asset.display().to_string())
                            || item
                                .diagnostic
                                .message
                                .starts_with(&included.display().to_string())
                    })
                    .collect();
                let [item] = warnings.as_slice() else {
                    panic!("expected exactly one warning for the fixture files:\n{report}");
                };
                assert_eq!(item.diagnostic.severity, Severity::Warning);
                assert!(
                    item.diagnostic
                        .message
                        .starts_with(&asset.display().to_string())
                );
                let file = item.file.expect("the warning points to a source file");
                assert_eq!(report.file_name(file), included.to_str());
                let source = report.source(file).expect("the source is captured");
                assert_eq!(source, settings);
                assert_eq!(&source[item.diagnostic.span.range()], "./asset");
            }
        },
    );
}

#[test]
fn permission_warnings_survive_failed_evaluation() {
    privileged("permission_warnings_survive_failed_evaluation", || {
        let dir = config_dir(&[("system.stav", &system("gc.keep_days = 1 / 0"))]);
        mode(&dir.path().join("system.stav"), 0o666);
        let report = laft_config::load_with_options(
            dir.path(),
            &any_package,
            &|_| Ok(Vec::new()),
            &IndexOptions::default(),
            support::fixture_options(),
        )
        .expect_err("division by zero fails independently of permissions");
        assert!(report.has_errors(), "{report}");
        permissions(&report, Severity::Warning);
        assert!(
            report.iter().any(|item| item.diagnostic.code == "E0603"),
            "{report}"
        );
    });
}

#[test]
fn imported_path_literals_resolve_relative_to_their_source() {
    privileged(
        "imported_path_literals_resolve_relative_to_their_source",
        || {
            let dir = config_dir(&[
                ("system.stav", &system("include \"./parts/part.stav\"")),
                (
                    "parts/part.stav",
                    "let unused = ./asset\nhostname = \"forge\"\n",
                ),
                ("parts/asset", "unsafe"),
                ("asset", "safe"),
            ]);
            let asset = dir.path().join("parts/asset");
            mode(&asset, 0o666);
            let report = strict_load(dir.path()).expect_err("the imported literal is unsafe");
            let messages = permissions(&report, Severity::Error);
            assert!(
                messages
                    .iter()
                    .any(|message| message.starts_with(&asset.display().to_string())),
                "{report}"
            );
        },
    );
}

fn assert_path_literal_confinement() {
    for literal in [
        "./secrets/private",
        "./secret-alias",
        "./secrets/public-alias",
        "./outside-alias",
        "../outside",
    ] {
        let dir = config_dir(&[
            (
                "system.stav",
                &format!("let unused = {literal}\n{}", system("")),
            ),
            ("secrets/private", "private content"),
            ("public", "public content"),
        ]);
        let outside = laft_test::tempdir();
        let outside_file = outside.path().join("outside");
        fs::write(&outside_file, "outside content").expect("write");
        symlink("secrets/private", dir.path().join("secret-alias")).expect("symlink");
        symlink("../public", dir.path().join("secrets/public-alias")).expect("symlink");
        symlink(&outside_file, dir.path().join("outside-alias")).expect("symlink");
        for options in [LoadOptions::default(), support::fixture_options()] {
            let report = laft_config::load_with_options(
                dir.path(),
                &any_package,
                &|_| Ok(Vec::new()),
                &IndexOptions::default(),
                options,
            )
            .expect_err("unused path literals remain confined");
            assert!(
                report.iter().any(|item| {
                    item.diagnostic.severity == Severity::Error && item.diagnostic.code != "C1304"
                }),
                "{literal}: {report}"
            );
            if matches!(literal, "./outside-alias" | "../outside") {
                let errors: Vec<_> = report
                    .iter()
                    .filter(|item| item.diagnostic.severity == Severity::Error)
                    .collect();
                assert_eq!(errors.len(), 1, "{report}");
                assert_eq!(errors[0].diagnostic.code, "E0702");
                assert_eq!(
                    errors[0].diagnostic.message,
                    format!("the path `{literal}` leaves its import root")
                );
                let text = report
                    .source(errors[0].file.expect("literal source"))
                    .expect("source text");
                assert_eq!(&text[errors[0].diagnostic.span.range()], literal);
            }
            assert!(!report.to_string().contains("private content"), "{report}");
        }
    }
}

#[test]
fn unused_path_literals_cannot_reference_secrets_or_leave_the_root() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skipping: the non-root confinement case needs a non-root effective user");
        return;
    }
    assert_path_literal_confinement();
}

#[test]
fn root_permission_override_does_not_allow_confined_path_literals() {
    privileged(
        "root_permission_override_does_not_allow_confined_path_literals",
        assert_path_literal_confinement,
    );
}

#[test]
fn generated_option_warnings_do_not_replace_permission_warnings() {
    privileged(
        "generated_option_warnings_do_not_replace_permission_warnings",
        || {
            let dir = config_dir(&[("system.stav", &system(""))]);
            mode(&dir.path().join("system.stav"), 0o666);
            let options = IndexOptions {
                options: [(
                    "mesa".parse().expect("a package name"),
                    vec![laft_index::OptionDecl {
                        name: "type".to_owned(),
                        kind: laft_index::OptionType::Bool("bool".to_owned()),
                        default: laft_core::OptionValue::Bool(true),
                        doc: String::new(),
                    }],
                )]
                .into_iter()
                .collect(),
                ..IndexOptions::default()
            };
            let evaluated = laft_config::evaluate_with_options(
                dir.path(),
                &dir.path().join("system.stav"),
                &options,
                support::fixture_options(),
            )
            .expect("invalid declarations are omitted with a warning");
            let loaded = laft_config::load_with_options(
                dir.path(),
                &any_package,
                &|_| Ok(Vec::new()),
                &options,
                support::fixture_options(),
            )
            .expect("the omitted declaration does not prevent loading");
            for warnings in [&evaluated.warnings, &loaded.warnings] {
                permissions(warnings, Severity::Warning);
                assert!(
                    warnings.iter().any(|item| {
                        item.diagnostic.code == "C0905"
                            && item.diagnostic.severity == Severity::Warning
                    }),
                    "{warnings}"
                );
                assert!(!warnings.has_errors(), "{warnings}");
            }
        },
    );
}

#[test]
fn canonical_symlinked_secrets_are_denied_in_imports_and_unused_literals() {
    for prefix in [
        "include \"./alias.stav\"",
        "let unused = ./alias.stav",
        "let unused = ./private-data/part.stav",
    ] {
        let dir = config_dir(&[
            ("system.stav", &format!("{prefix}\n{}", system(""))),
            (
                "private-data/part.stav",
                "hostname = \"synthetic-secret\"\n",
            ),
        ]);
        symlink("private-data", dir.path().join("secrets")).expect("symlink secrets");
        symlink("private-data/part.stav", dir.path().join("alias.stav")).expect("symlink alias");
        let report = laft_config::load_with_options(
            dir.path(),
            &any_package,
            &|_| Ok(Vec::new()),
            &IndexOptions::default(),
            support::fixture_options(),
        )
        .expect_err("canonical secret aliases must be denied even with permission override");
        assert!(
            report.iter().any(|item| item.diagnostic.code != "C1304"
                && item.diagnostic.severity == Severity::Error),
            "{report}"
        );
        assert!(report.to_string().contains("never read"), "{report}");
        assert!(!report.to_string().contains("synthetic-secret"), "{report}");
    }
}

fn assert_missing_literals_load() {
    for literal in ["./later-file", "./dangling"] {
        let dir = config_dir(&[(
            "system.stav",
            &format!("let unused = {literal}\n{}", system("")),
        )]);
        symlink("later-file", dir.path().join("dangling")).expect("dangling fixture symlink");
        let loaded =
            strict_load(dir.path()).expect("unused missing path literals do not need to exist");
        assert!(loaded.warnings.is_empty(), "{}", loaded.warnings);
    }
}

#[test]
fn non_root_unused_missing_and_dangling_literals_are_allowed() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skipping: this test needs a non-root effective user");
        return;
    }
    assert_missing_literals_load();
}

#[test]
fn root_unused_missing_and_dangling_literals_are_allowed() {
    privileged(
        "root_unused_missing_and_dangling_literals_are_allowed",
        assert_missing_literals_load,
    );
}

#[test]
fn literal_io_errors_use_human_readable_messages() {
    let dir = config_dir(&[
        (
            "system.stav",
            &format!("let unused = ./asset/child\n{}", system("")),
        ),
        ("asset", "not a directory"),
    ]);
    let target = dir.path().join("asset/child");
    let reason = fs::canonicalize(&target).expect_err("cannot descend into a regular file");
    let report = laft_config::load_with_options(
        dir.path(),
        &any_package,
        &|_| Ok(Vec::new()),
        &IndexOptions::default(),
        support::fixture_options(),
    )
    .expect_err("an unresolvable non-missing path remains an error");
    let errors: Vec<_> = report
        .iter()
        .filter(|item| item.diagnostic.severity == Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{report}");
    assert_eq!(errors[0].diagnostic.code, "E0701");
    assert_eq!(
        errors[0].diagnostic.message,
        format!("cannot check {}: {reason}", target.display())
    );
}

#[test]
fn numeric_permission_ids_do_not_use_host_account_names() {
    privileged(
        "numeric_permission_ids_do_not_use_host_account_names",
        || {
            for (uid, gid, mode_bits, kind) in [
                (1, 0, 0o444, "owned by user"),
                (0, 1, 0o664, "writable by group"),
            ] {
                let dir = config_dir(&[("system.stav", &system(""))]);
                let entry = dir.path().join("system.stav");
                if let Err(error) = chown(&entry, Some(uid), Some(gid)) {
                    eprintln!("skipping ownership case: namespace id is not mapped: {error}");
                    continue;
                }
                mode(&entry, mode_bits);
                let report = laft_config::load_with_options(
                    dir.path(),
                    &any_package,
                    &|_| Ok(Vec::new()),
                    &IndexOptions::default(),
                    LoadOptions {
                        numeric_ids: true,
                        ..LoadOptions::default()
                    },
                )
                .expect_err("the target root's numeric identity is untrusted");
                assert!(
                    permissions(&report, Severity::Error)
                        .contains(&format!("{} is {kind} \"1\"", entry.display())),
                    "{report}"
                );
            }
        },
    );
}

/// A configuration directory with the path overlay `mine` and one recipe.
fn overlay_dir() -> laft_test::TempDir {
    config_dir(&[
        (
            "system.stav",
            &system("overlay mine { path = ./overlays/mine }"),
        ),
        (
            "overlays/mine/recipes.stav",
            "recipe_repo mine {\n  extends = [\"core\"]\n}\n",
        ),
        (
            "overlays/mine/recipes/hello/package.stav",
            "package hello {}\n",
        ),
    ])
}

#[test]
fn a_group_writable_overlay_file_is_refused_and_the_override_warns() {
    privileged(
        "a_group_writable_overlay_file_is_refused_and_the_override_warns",
        || {
            let dir = overlay_dir();
            let file = dir.path().join("overlays/mine/recipes/hello/package.stav");
            if let Err(error) = chown(&file, None, Some(1)) {
                eprintln!(
                    "skipping group-writable overlay case: namespace id is not mapped: {error}"
                );
                return;
            }
            mode(&file, 0o664);
            let expected = format!("{} is writable by group \"other\"", file.display());
            let read = std::cell::Cell::new(false);
            let reader = |_: &Path| {
                read.set(true);
                Ok(Vec::new())
            };
            let report =
                laft_config::load(dir.path(), &any_package, &reader, &IndexOptions::default())
                    .expect_err("a group-writable overlay file");
            assert!(
                permissions(&report, Severity::Error).contains(&expected),
                "{report}"
            );
            assert!(!read.get(), "an untrusted overlay is never read");
            let loaded = laft_config::load_with_options(
                dir.path(),
                &any_package,
                &reader,
                &IndexOptions::default(),
                support::fixture_options(),
            )
            .expect("the override permits a group-writable overlay file");
            assert!(
                permissions(&loaded.warnings, Severity::Warning).contains(&expected),
                "{}",
                loaded.warnings
            );
            assert!(read.get(), "the override reads the overlay");
        },
    );
}

#[test]
fn every_directory_inside_an_overlay_is_checked() {
    privileged("every_directory_inside_an_overlay_is_checked", || {
        let dir = overlay_dir();
        let recipes = dir.path().join("overlays/mine/recipes");
        mode(&recipes, 0o777);
        let report = strict_load(dir.path()).expect_err("a world-writable overlay directory");
        let expected = format!("{} is writable by other users", recipes.display());
        assert!(
            permissions(&report, Severity::Error).contains(&expected),
            "{report}"
        );
    });
}

#[test]
fn a_safe_overlay_is_trusted() {
    privileged("a_safe_overlay_is_trusted", || {
        let dir = overlay_dir();
        let loaded = strict_load(dir.path()).expect("every overlay file belongs to root");
        assert!(loaded.warnings.is_empty(), "{}", loaded.warnings);
    });
}

#[test]
fn a_dangling_symlink_inside_an_overlay_is_rejected_for_root_by_name() {
    privileged(
        "a_dangling_symlink_inside_an_overlay_is_rejected_for_root_by_name",
        || {
            let dir = overlay_dir();
            let link = dir.path().join("overlays/mine/recipes/hello/dangling");
            symlink("missing", &link).expect("symlink");
            let report = strict_load(dir.path()).expect_err("the link has no target");
            let codes: Vec<&str> = report.iter().map(|item| item.diagnostic.code).collect();
            assert_eq!(codes, ["C1703"], "{report}");
            let message = &report.iter().next().expect("one error").diagnostic.message;
            assert!(message.contains(&link.display().to_string()), "{message}");
        },
    );
}
