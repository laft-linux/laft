//! Publication policy applies independently to dirty and bootstrap builds,
//! including all evidence for a content-addressed output.

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use laft_core::Blake3Hash;
use serde_json::{Value, json};
use support::{at, entry, fails, fixture, ok, pkg, read_index, run, s};

fn buildinfo(out: &Path) -> PathBuf {
    fs::read_dir(out)
        .expect("the temporary fixture is valid and accessible")
        .map(|entry| {
            entry
                .expect("the temporary fixture is valid and accessible")
                .path()
        })
        .find(|path| path.to_string_lossy().ends_with(".buildinfo.json"))
        .expect("the package fixture writes buildinfo")
}

fn evidence(path: &Path, format: u32, repos: Value, bootstrap: bool) {
    let mut info: Value = serde_json::from_slice(
        &fs::read(path).expect("the temporary fixture is valid and accessible"),
    )
    .expect("the temporary fixture is valid and accessible");
    info["format"] = json!(format);
    if format >= 3 {
        info["recipe_inputs"] = json!(Blake3Hash::of(b"recipe"));
    } else {
        info.as_object_mut()
            .expect("buildinfo fixture is an object")
            .remove("recipe_inputs");
    }
    info["recipe_repos"] = repos;
    info["bootstrap"] = json!(bootstrap);
    fs::write(path, info.to_string()).expect("the temporary fixture is valid and accessible");
}

fn repos(dirty: bool) -> Value {
    json!([{"name": "core", "commit": "a".repeat(40), "dirty": dirty}])
}

fn overlay_repo(commit: Value, dirty: bool) -> Value {
    json!([{
        "name": "overlay",
        "commit": commit,
        "dirty": dirty,
        "overlay": {"kind": "tree", "blake3": Blake3Hash::of(b"tree")},
    }])
}

#[test]
fn index_and_check_require_each_policy_switch_independently() {
    for format in [1, 2] {
        for dirty in [false, true] {
            for bootstrap in [false, true] {
                let dir = laft_test::tempdir();
                let out = dir.path().join("out");
                let file = pkg("hello", "1.0").write(&out);
                evidence(&buildinfo(&out), format, repos(dirty), bootstrap);
                let checked = dir.path().join("checked");
                fixture(&checked, "current", 0, &[file], |_| {});
                for allow_dirty in [false, true] {
                    for allow_bootstrap in [false, true] {
                        let expected = (!dirty || allow_dirty) && (!bootstrap || allow_bootstrap);
                        let repo = dir
                            .path()
                            .join(format!("index-{allow_dirty}-{allow_bootstrap}"));
                        for command in ["index", "check"] {
                            let target = if command == "index" { &repo } else { &checked };
                            let mut args =
                                vec![command, "--repo", s(target), "--channel", "current"];
                            if command == "index" {
                                args.extend(["--name", "core", s(&out)]);
                            }
                            if allow_dirty {
                                args.push("--allow-dirty");
                            }
                            if allow_bootstrap {
                                args.push("--allow-bootstrap");
                            }
                            let output = run(&args);
                            assert_eq!(
                                output.status.code(),
                                Some(if expected { 0 } else { 1 }),
                                "{args:?}, format={format}, dirty={dirty}, bootstrap={bootstrap}: {}{}",
                                String::from_utf8_lossy(&output.stdout),
                                String::from_utf8_lossy(&output.stderr)
                            );
                            if !expected {
                                let text = String::from_utf8_lossy(&output.stdout);
                                assert!(text.contains("CI001"), "{text}");
                                if dirty && !allow_dirty {
                                    assert!(text.contains("--allow-dirty"), "{text}");
                                }
                                if bootstrap && !allow_bootstrap {
                                    assert!(text.contains("--allow-bootstrap"), "{text}");
                                }
                            }
                        }
                        assert_eq!(
                            repo.join("channels/current/x86_64-v3/index.json.zst")
                                .exists(),
                            expected
                        );
                        assert_eq!(repo.join("pool").exists(), expected);
                        assert_eq!(repo.join("buildinfo").exists(), expected);
                    }
                }
            }
        }
    }
}

#[test]
fn unknown_provenance_requires_allow_dirty_even_with_allow_bootstrap() {
    let dir = laft_test::tempdir();
    let out = dir.path().join("out");
    let file = pkg("hello", "1.0").write(&out);
    let info = buildinfo(&out);
    for (case, (format, states)) in [
        (1, json!([])),
        (1, json!([{"dirty": false, "commit": "short"}])),
        (2, json!([{"dirty": false, "commit": null}])),
        (4, overlay_repo(Value::Null, false)),
        (4, overlay_repo(json!("a".repeat(40)), true)),
        (
            2,
            json!([repos(false)[0], {"dirty": false, "commit": "g".repeat(40)}]),
        ),
        (
            2,
            json!([repos(false)[0], {"dirty": true, "commit": "a".repeat(40)}]),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        evidence(&info, format, states, false);
        let repo = dir.path().join(format!("repo-{case}"));
        fixture(&repo, "current", 0, std::slice::from_ref(&file), |_| {});
        for command in ["index", "check"] {
            let mut args = vec![
                command,
                "--repo",
                s(&repo),
                "--channel",
                "current",
                "--allow-bootstrap",
            ];
            if command == "index" {
                args.push(s(&out));
            }
            let (stdout, _) = fails(&args);
            assert!(stdout.contains("CI001"), "{stdout}");
            args.push("--allow-dirty");
            ok(&args);
        }
    }
}

#[test]
fn clean_incoming_replaces_dirty_or_legacy_retained_evidence() {
    for legacy in [false, true] {
        for listed in [false, true] {
            let dir = laft_test::tempdir();
            let out = dir.path().join("out");
            let file = pkg("hello", "1.0").write(&out);
            let info = buildinfo(&out);
            evidence(
                &info,
                1,
                if legacy { json!([]) } else { repos(true) },
                false,
            );
            let repo = dir.path().join("repo");
            fixture(&repo, "testing", 0, &[file], |_| {});
            let id = read_index(&repo, "testing").packages[0].id;
            let retained = repo.join(format!("buildinfo/{id}.json"));
            let pool = repo.join(format!("pool/{id}.lpkg"));
            let package_bytes = fs::read(&pool).expect("the fixture is readable");
            evidence(&info, 2, repos(false), false);
            let expected = fs::read(&info).expect("the fixture is readable");
            let channel = if listed { "testing" } else { "current" };
            ok(&[
                "index",
                "--repo",
                s(&repo),
                "--name",
                "core",
                "--channel",
                channel,
                "--now",
                &at(1),
                s(&out),
            ]);
            assert_eq!(
                fs::read(&retained).expect("the fixture is readable"),
                expected
            );
            ok(&["check", "--repo", s(&repo), "--channel", channel]);
            assert_eq!(read_index(&repo, channel).packages[0].id, id);
            assert_eq!(
                fs::read(&pool).expect("the fixture is readable"),
                package_bytes
            );
            if listed {
                let report = dir.path().join("report.json");
                let output = ok(&["check", "--repo", s(&repo), "--channel", channel, "--json"]);
                fs::write(&report, output).expect("the fixture is writable");
                ok(&["promote", "--repo", s(&repo), "--check-report", s(&report)]);
            }
            assert_eq!(
                fs::read_dir(repo.join("buildinfo"))
                    .expect("the fixture is readable")
                    .count(),
                1
            );
        }
    }
}

#[test]
fn clean_retained_evidence_cannot_launder_dirty_incoming_evidence() {
    for listed in [false, true] {
        let dir = laft_test::tempdir();
        let out = dir.path().join("out");
        let file = pkg("hello", "1.0").write(&out);
        let info = buildinfo(&out);
        evidence(&info, 2, repos(false), false);
        let repo = dir.path().join("repo");
        fixture(&repo, "testing", 0, &[file], |_| {});
        let id = read_index(&repo, "testing").packages[0].id;
        let retained = repo.join(format!("buildinfo/{id}.json"));
        let before = fs::read(&retained).expect("the fixture is readable");
        evidence(&info, 2, repos(true), false);
        let channel = if listed { "testing" } else { "current" };
        let args = [
            "index",
            "--repo",
            s(&repo),
            "--name",
            "core",
            "--channel",
            channel,
            "--now",
            &at(1),
            s(&out),
        ];
        let index_path = repo.join(format!("channels/{channel}/x86_64-v3/index.json.zst"));
        let previous = fs::read(&index_path).ok();
        let (stdout, _) = fails(&args);
        assert!(stdout.contains("CI001"), "{stdout}");
        assert_eq!(
            fs::read(&retained).expect("the fixture is readable"),
            before
        );
        assert_eq!(fs::read(&index_path).ok(), previous);
        let mut permissive = args.to_vec();
        permissive.push("--allow-bootstrap");
        fails(&permissive);
        permissive.push("--allow-dirty");
        ok(&permissive);
        assert_eq!(
            fs::read(&retained).expect("the fixture is readable"),
            before
        );
    }
}

#[test]
fn buildinfo_findings_use_portable_paths_in_text_and_json() {
    for retained in [false, true] {
        for invalid in [false, true] {
            let dir = laft_test::tempdir();
            let out = dir.path().join("out");
            let file = pkg("hello", "1.0").write(&out);
            let incoming = buildinfo(&out);
            evidence(&incoming, 2, repos(true), false);
            let repo = dir.path().join("repo");
            let index = fixture(&repo, "current", 0, &[file], |_| {});
            let relative = format!("buildinfo/{}.json", index.packages[0].id);
            if invalid {
                fs::write(repo.join(&relative), "not buildinfo").expect("the fixture is writable");
            }
            let expected = if retained || invalid {
                relative
            } else {
                incoming
                    .file_name()
                    .expect("the fixture has a basename")
                    .to_string_lossy()
                    .into_owned()
            };
            for json in [false, true] {
                if json && !retained && !invalid {
                    continue;
                }
                let mut args = if retained || invalid {
                    vec!["check", "--repo", s(&repo), "--channel", "current"]
                } else {
                    fs::remove_file(repo.join(format!("buildinfo/{}.json", index.packages[0].id)))
                        .ok();
                    vec![
                        "index",
                        "--repo",
                        s(&repo),
                        "--channel",
                        "current",
                        "--now",
                        "2025-10-29T00:00:01Z",
                        s(&out),
                    ]
                };
                if json {
                    args.push("--json");
                }
                let (stdout, stderr) = fails(&args);
                assert!(!stderr.contains(s(dir.path())), "{stderr}");
                assert!(!stdout.contains(s(dir.path())), "{stdout}");
                assert!(stdout.contains(&expected), "{stdout}");
                assert!(
                    stdout.contains(if invalid { "CI003" } else { "CI001" }),
                    "{stdout}"
                );
                if json {
                    let report: Value = serde_json::from_str(&stdout).expect("the report is JSON");
                    let paths = report["findings"][0]["paths"]
                        .as_array()
                        .expect("a finding lists paths");
                    assert_eq!(paths, &vec![json!(expected)]);
                }
            }
        }
    }
}

#[test]
fn duplicate_staged_evidence_cannot_hide_a_dirty_build() {
    for dirty_first in [false, true] {
        let dir = laft_test::tempdir();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        let file = pkg("hello", "1.0").write(&first);
        pkg("hello", "1.0").write(&second);
        evidence(&buildinfo(&first), 2, repos(dirty_first), false);
        evidence(&buildinfo(&second), 2, repos(!dirty_first), false);
        let repo = dir.path().join("repo");
        let args = [
            "index",
            "--repo",
            s(&repo),
            "--name",
            "core",
            "--channel",
            "current",
            s(&first),
            s(&second),
        ];
        let (stdout, _) = fails(&args);
        assert!(stdout.contains("CI001"), "{stdout}");
        assert!(!repo.join("pool").exists());
        let mut args = args.to_vec();
        args.push("--allow-dirty");
        ok(&args);
        let id = entry(&file).id;
        assert_eq!(
            fs::read(repo.join(format!("buildinfo/{id}.json")))
                .expect("the temporary fixture is valid and accessible"),
            fs::read(buildinfo(&first)).expect("the temporary fixture is valid and accessible")
        );
    }
}

#[test]
fn promotion_refuses_dirty_unknown_and_bootstrap_even_with_a_permissive_report() {
    for (format, states, bootstrap, clean) in [
        (2, repos(false), false, true),
        (2, repos(true), false, false),
        (2, json!([]), false, false),
        (2, json!([{"dirty": false, "commit": null}]), false, false),
        (2, repos(false), true, false),
        (4, overlay_repo(Value::Null, false), false, false),
        (4, overlay_repo(json!("a".repeat(40)), false), false, true),
        (4, overlay_repo(json!("a".repeat(40)), false), true, false),
    ] {
        let dir = laft_test::tempdir();
        let out = dir.path().join("out");
        pkg("hello", "1.0").write(&out);
        evidence(&buildinfo(&out), format, states, bootstrap);
        let repo = dir.path().join("repo");
        ok(&[
            "index",
            "--repo",
            s(&repo),
            "--name",
            "core",
            "--channel",
            "testing",
            "--allow-dirty",
            "--allow-bootstrap",
            s(&out),
        ]);
        let report = dir.path().join("report.json");
        let output = ok(&[
            "check",
            "--repo",
            s(&repo),
            "--channel",
            "testing",
            "--allow-dirty",
            "--allow-bootstrap",
            "--json",
        ]);
        fs::write(&report, output).expect("the temporary fixture is valid and accessible");
        let args = ["promote", "--repo", s(&repo), "--check-report", s(&report)];
        if clean {
            ok(&args);
        } else {
            let (stdout, _) = fails(&args);
            assert!(stdout.contains("CI001"), "{stdout}");
        }
        assert_eq!(
            repo.join("channels/current/x86_64-v3/index.json.zst")
                .exists(),
            clean
        );
    }
}

#[test]
fn policy_switches_never_bypass_invalid_retained_or_incoming_evidence() {
    for malformed_existing in [false, true] {
        for wrong_output in [false, true] {
            if wrong_output && !malformed_existing {
                continue;
            }
            let dir = laft_test::tempdir();
            let out = dir.path().join("out");
            let file = pkg("hello", "1.0").write(&out);
            let repo = dir.path().join("repo");
            let index = fixture(&repo, "testing", 0, &[file], |_| {});
            let retained = repo.join(format!("buildinfo/{}.json", index.packages[0].id));
            let incoming = buildinfo(&out);
            let invalid = if malformed_existing {
                &retained
            } else {
                &incoming
            };
            if wrong_output {
                let mut info: Value = serde_json::from_slice(
                    &fs::read(invalid).expect("the fixture buildinfo is readable"),
                )
                .expect("the fixture buildinfo is valid JSON");
                info["outputs"] = json!([]);
                fs::write(invalid, info.to_string()).expect("the fixture buildinfo is writable");
            } else {
                fs::write(invalid, "not buildinfo").expect("the fixture buildinfo is writable");
            }
            let output = run(&[
                "index",
                "--repo",
                s(&repo),
                "--name",
                "core",
                "--channel",
                "current",
                "--allow-dirty",
                "--allow-bootstrap",
                s(&out),
            ]);
            assert_eq!(output.status.code(), Some(1));
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                text.contains("CI003") || text.contains("not a buildinfo"),
                "{text}"
            );
            assert!(
                !repo
                    .join("channels/current/x86_64-v3/index.json.zst")
                    .exists()
            );
        }
    }
}

#[test]
fn replacement_does_not_bypass_retained_bootstrap_or_filesystem_errors() {
    for filesystem_error in [false, true] {
        let dir = laft_test::tempdir();
        let out = dir.path().join("out");
        let file = pkg("hello", "1.0").write(&out);
        let incoming = buildinfo(&out);
        evidence(&incoming, 1, json!([]), true);
        let repo = dir.path().join("repo");
        let index = fixture(&repo, "current", 0, &[file], |_| {});
        let retained = repo.join(format!("buildinfo/{}.json", index.packages[0].id));
        if filesystem_error {
            fs::remove_file(&retained).expect("the fixture is writable");
            fs::create_dir(&retained).expect("the fixture is writable");
        }
        evidence(&incoming, 2, repos(false), false);
        let index_path = repo.join("channels/current/x86_64-v3/index.json.zst");
        let previous = fs::read(&index_path).expect("the fixture is readable");
        let (stdout, _) = fails(&[
            "index",
            "--repo",
            s(&repo),
            "--channel",
            "current",
            "--now",
            &at(1),
            s(&out),
        ]);
        assert!(
            stdout.contains(if filesystem_error { "CI003" } else { "CI001" }),
            "{stdout}"
        );
        assert!(!stdout.contains(s(dir.path())), "{stdout}");
        assert_eq!(
            fs::read(&index_path).expect("the fixture is readable"),
            previous
        );
        if filesystem_error {
            assert!(retained.is_dir());
        } else {
            let info: Value =
                serde_json::from_slice(&fs::read(retained).expect("the fixture is readable"))
                    .expect("the fixture is JSON");
            assert_eq!(info["recipe_repos"], json!([]));
            assert_eq!(info["bootstrap"], true);
        }
    }
}
