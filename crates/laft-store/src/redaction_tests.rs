use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use laft_core::Blake3Hash;
use serde_json::{Value, json};

use crate::root::to_json;
use crate::test_support::{Env, apply, assert_mode};
use crate::{Error, Generation, Lock, fault, fsx};

const SECRET: &str = "$6$legacy-password-hash";
const ACCOUNTS: &[u8] = b"{\"private\":\"account material\"}";

fn redact(config: &mut Value) -> crate::Result<()> {
    let users = config["users"]
        .as_object_mut()
        .ok_or_else(|| Error::Invalid("invalid users".into()))?;
    for user in users.values_mut() {
        user.as_object_mut()
            .ok_or_else(|| Error::Invalid("invalid user".into()))?
            .remove("passwordHash");
    }
    Ok(())
}

fn legacy(lock: &Lock, format: u32) -> (u64, Generation) {
    let number = apply(lock, &[], None).expect("empty generation publishes");
    let dir = lock.root().gen_dir(number);
    fsx::set_mode(&dir, 0o700).unwrap();
    let config = serde_json::to_vec_pretty(&json!({
        "users": {"alice": {"uid": 1000, "passwordHash": SECRET}},
        "packages": [],
        "large": 9_007_199_254_740_993_i64,
    }))
    .unwrap();
    let mut generation = lock.root().generation(number).unwrap();
    generation.format = format;
    generation.config.hash = Blake3Hash::of(&config);
    fsx::write_atomic(&dir.join("config.json"), &config, 0o444).unwrap();
    fsx::write_atomic(
        &dir.join("gen.json"),
        &to_json(&dir, &generation).unwrap(),
        0o444,
    )
    .unwrap();
    fsx::write_new(&dir.join("accounts.json"), ACCOUNTS, 0o600).unwrap();
    let usr = dir.join("usr");
    fsx::set_mode(&usr, 0o755).unwrap();
    fsx::write_new(&usr.join("redaction-access"), b"available", 0o444).unwrap();
    fsx::set_mode(&usr, 0o555).unwrap();
    fsx::set_mode(&dir, 0o555).unwrap();
    (number, generation)
}

fn assert_redacted(env: &Env, number: u64, mut original: Generation) {
    let dir = env.root.gen_dir(number);
    let bytes = fs::read(dir.join("config.json")).unwrap();
    let expected = json!({
        "users": {"alice": {"uid": 1000}},
        "packages": [],
        "large": 9_007_199_254_740_993_i64,
    });
    assert_eq!(bytes, laft_core::to_config_json(&expected).unwrap());
    original.config.hash = Blake3Hash::of(&bytes);
    assert_eq!(env.root.generation(number).unwrap(), original);
    assert_mode(&dir, 0o555);
    assert_mode(&dir.join("config.json"), 0o444);
    assert_mode(&dir.join("gen.json"), 0o444);
    assert_mode(&dir.join("accounts.json"), 0o600);
    assert_eq!(fs::read(dir.join("accounts.json")).unwrap(), ACCOUNTS);
    for entry in fs::read_dir(dir).unwrap() {
        assert!(
            !entry
                .unwrap()
                .file_name()
                .as_encoded_bytes()
                .starts_with(b".")
        );
    }
}

#[test]
fn redaction_updates_all_formats_preserving_directory_aliases_and_private_accounts() {
    let env = Env::new();
    let lock = env.lock();
    let fixtures: Vec<_> = [1, 2]
        .into_iter()
        .map(|format| legacy(&lock, format))
        .collect();
    let dirs: Vec<_> = fixtures
        .iter()
        .map(|(n, _)| File::open(env.root.gen_dir(*n)).unwrap())
        .collect();
    let account_inodes: Vec<_> = fixtures
        .iter()
        .map(|(n, _)| {
            fs::metadata(env.root.gen_dir(*n).join("accounts.json"))
                .unwrap()
                .ino()
        })
        .collect();
    let mut calls = 0;
    lock.redact_generation_configs(|config| {
        let dir = env.root.gen_dir(fixtures[calls].0);
        assert_mode(&dir, 0o755);
        assert_mode(&dir.join("config.json"), 0o600);
        calls += 1;
        redact(config)
    })
    .unwrap();
    assert_eq!(calls, 2);
    for (index, (number, generation)) in fixtures.iter().enumerate() {
        assert_redacted(&env, *number, generation.clone());
        let dir = env.root.gen_dir(*number);
        assert_eq!(
            dirs[index].metadata().unwrap().ino(),
            fs::metadata(&dir).unwrap().ino()
        );
        let alias = format!("/proc/self/fd/{}/config.json", dirs[index].as_raw_fd());
        assert_eq!(
            fs::read(alias).unwrap(),
            fs::read(dir.join("config.json")).unwrap()
        );
        assert_eq!(
            account_inodes[index],
            fs::metadata(dir.join("accounts.json")).unwrap().ino()
        );
    }
    let before = metadata_snapshot(env.root.path());
    for point in fault::REDACTION_POINTS {
        fault::fail_at(Some(point));
        let result = lock.redact_generation_configs(|config| {
            for (number, _) in &fixtures {
                assert_mode(&env.root.gen_dir(*number), 0o555);
            }
            redact(config)
        });
        fault::fail_at(None);
        result.unwrap();
        assert_eq!(metadata_snapshot(env.root.path()), before, "{point}");
    }
    for (number, generation) in fixtures {
        assert_redacted(&env, number, generation);
    }
    let state = env.root.state_dir().join("config-redaction");
    assert_mode(&state, 0o700);
    assert_eq!(fs::read_dir(state).unwrap().count(), 0);
}

#[test]
fn interrupted_redaction_restarts_at_every_durable_step() {
    for point in fault::REDACTION_POINTS {
        let env = Env::new();
        let lock = env.lock();
        let fixtures = [legacy(&lock, 1), legacy(&lock, 2)];
        let dir = env.root.gen_dir(fixtures[0].0);
        let inode = fs::metadata(&dir).unwrap().ino();
        let original_config = env.root.path().join("original-config.json");
        fs::hard_link(dir.join("config.json"), &original_config).unwrap();
        fault::fail_at(Some(point));
        let result = lock.redact_generation_configs(redact);
        fault::fail_at(None);
        assert!(
            matches!(result, Err(Error::Injected(found)) if found == *point),
            "{point}: {result:?}"
        );
        if !matches!(
            *point,
            "redact.restored" | "redact.sealed" | "redact.complete"
        ) {
            let dir = env.root.gen_dir(fixtures[0].0);
            assert_mode(&dir, 0o755);
            assert_mode(&dir.join("config.json"), 0o600);
        }
        assert_mode(&original_config, 0o600);
        let remaining = env.root.gen_dir(fixtures[1].0);
        assert_mode(&remaining, 0o555);
        assert_mode(&remaining.join("config.json"), 0o600);
        assert_eq!(
            fs::read(remaining.join("usr/redaction-access")).unwrap(),
            b"available"
        );
        assert_eq!(
            fs::read(dir.join("usr/redaction-access")).unwrap(),
            b"available"
        );
        assert_mode(&dir.join("usr"), 0o555);
        assert_ne!(fs::metadata(&dir).unwrap().mode() & 0o005, 0);
        let state = env.root.state_dir().join("config-redaction");
        for entry in fs::read_dir(&state).unwrap() {
            let path = entry.unwrap().path();
            assert_mode(&path, 0o600);
            let bytes = fs::read(path).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(SECRET));
        }
        drop(lock);
        let lock = env.lock();
        lock.recover().unwrap();
        lock.redact_generation_configs(redact).unwrap();
        for (number, generation) in fixtures {
            assert_redacted(&env, number, generation);
        }
        assert_eq!(inode, fs::metadata(env.root.gen_dir(1)).unwrap().ino());
        assert_eq!(fs::read_dir(state).unwrap().count(), 0);
    }
}

#[test]
fn malformed_records_fail_closed_and_can_be_repaired() {
    for failure in [
        "generation-json",
        "format",
        "number",
        "config-json",
        "hash",
        "callback",
    ] {
        let env = Env::new();
        let lock = env.lock();
        let (number, generation) = legacy(&lock, 1);
        let dir = env.root.gen_dir(number);
        let config = fs::read(dir.join("config.json")).unwrap();
        fsx::set_mode(&dir, 0o700).unwrap();
        match failure {
            "generation-json" => fsx::write_atomic(&dir.join("gen.json"), b"{", 0o444).unwrap(),
            "format" | "number" => {
                let mut invalid = generation.clone();
                if failure == "format" {
                    invalid.format = 3;
                } else {
                    invalid.generation += 1;
                }
                fsx::write_atomic(
                    &dir.join("gen.json"),
                    &to_json(&dir, &invalid).unwrap(),
                    0o444,
                )
                .unwrap();
            }
            "config-json" => fsx::write_atomic(&dir.join("config.json"), b"{", 0o444).unwrap(),
            "hash" => fsx::write_atomic(&dir.join("config.json"), b"{}", 0o444).unwrap(),
            "callback" => (),
            _ => unreachable!(),
        }
        fsx::set_mode(&dir, 0o555).unwrap();
        let result = lock.redact_generation_configs(|value| {
            assert_mode(&dir, 0o755);
            assert_mode(&dir.join("config.json"), 0o600);
            if failure == "callback" {
                return Err(Error::Invalid("schema rejected configuration".into()));
            }
            redact(value)
        });
        assert!(result.is_err(), "{failure}");
        assert_mode(&dir, 0o755);
        assert_mode(&dir.join("accounts.json"), 0o600);
        assert_eq!(fs::read(dir.join("accounts.json")).unwrap(), ACCOUNTS);
        fsx::write_atomic(&dir.join("config.json"), &config, 0o444).unwrap();
        fsx::write_atomic(
            &dir.join("gen.json"),
            &to_json(&dir, &generation).unwrap(),
            0o444,
        )
        .unwrap();
        lock.redact_generation_configs(redact).unwrap();
        assert_redacted(&env, number, generation);
    }
}

#[test]
fn original_sealed_mode_is_restored_after_restart() {
    let env = Env::new();
    let lock = env.lock();
    let (number, _) = legacy(&lock, 1);
    let dir = env.root.gen_dir(number);
    fsx::set_mode(&dir, 0o550).unwrap();
    fault::fail_at(Some("redact.config"));
    let result = lock.redact_generation_configs(redact);
    fault::fail_at(None);
    assert!(matches!(result, Err(Error::Injected("redact.config"))));
    assert_mode(&dir, 0o750);
    assert_mode(&dir.join("config.json"), 0o600);
    drop(lock);
    env.lock().redact_generation_configs(redact).unwrap();
    assert_mode(&dir, 0o550);
}

#[test]
fn incomplete_and_symlinked_records_are_not_skipped_or_followed() {
    for failure in [
        "missing-generation",
        "missing-config",
        "symlink-generation",
        "symlink-config",
    ] {
        let env = Env::new();
        let lock = env.lock();
        let (number, _) = legacy(&lock, 1);
        let dir = env.root.gen_dir(number);
        let record = if failure.ends_with("generation") {
            "gen.json"
        } else {
            "config.json"
        };
        let path = dir.join(record);
        let outside = env.root.path().join("outside.json");
        fs::write(&outside, b"private outside file").unwrap();
        let outside_before = metadata_snapshot(&outside);
        fsx::set_mode(&dir, 0o700).unwrap();
        fs::remove_file(&path).unwrap();
        if failure.starts_with("symlink") {
            std::os::unix::fs::symlink(&outside, &path).unwrap();
        }
        fsx::set_mode(&dir.join("accounts.json"), 0o644).unwrap();
        fsx::write_new(&dir.join(".config.json.tmp"), SECRET.as_bytes(), 0o444).unwrap();
        fsx::write_new(&dir.join(".gen.json.tmp"), SECRET.as_bytes(), 0o444).unwrap();
        fsx::set_mode(&dir, 0o555).unwrap();
        assert!(lock.redact_generation_configs(redact).is_err(), "{failure}");
        assert_mode(&dir, 0o755);
        assert_mode(&dir.join("accounts.json"), 0o600);
        assert_eq!(fs::read(&outside).unwrap(), b"private outside file");
        assert_eq!(metadata_snapshot(&outside), outside_before);
        if failure == "symlink-config" {
            assert!(!path.try_exists().unwrap());
        }
        assert!(!dir.join(".config.json.tmp").exists());
        assert!(!dir.join(".gen.json.tmp").exists());
    }
}

#[test]
fn legacy_records_gain_no_fields_other_than_the_updated_hash() {
    let env = Env::new();
    let lock = env.lock();
    let (number, _) = legacy(&lock, 1);
    let dir = env.root.gen_dir(number);
    let path = dir.join("gen.json");
    let mut expected: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let object = expected.as_object_mut().unwrap();
    object.remove("message");
    object.remove("parent");
    fsx::set_mode(&dir, 0o700).unwrap();
    fsx::write_atomic(&path, &to_json(&path, &expected).unwrap(), 0o444).unwrap();
    fsx::set_mode(&dir, 0o555).unwrap();
    lock.redact_generation_configs(redact).unwrap();
    expected["config"]["hash"] =
        Value::String(Blake3Hash::of(&fs::read(dir.join("config.json")).unwrap()).to_string());
    let actual: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn restarted_redaction_removes_abandoned_state_temps_without_touching_other_files() {
    for point in [
        "redact.private",
        "redact.staged",
        "redact.generation",
        "redact.restored",
        "redact.sealed",
    ] {
        let env = Env::new();
        let lock = env.lock();
        let (number, generation) = legacy(&lock, 1);
        fault::fail_at(Some(point));
        let result = lock.redact_generation_configs(redact);
        fault::fail_at(None);
        assert!(matches!(result, Err(Error::Injected(found)) if found == point));
        let state_dir = env.root.state_dir().join("config-redaction");
        let abandoned = state_dir.join(format!(".{number}.json.tmp"));
        fsx::write_atomic(&abandoned, b"interrupted private staging write", 0o600).unwrap();
        let unrelated = state_dir.join("operator-note");
        fsx::write_atomic(&unrelated, b"preserve this unrelated file", 0o600).unwrap();
        drop(lock);
        let lock = env.lock();
        lock.recover().unwrap();
        let mut calls = 0;
        lock.redact_generation_configs(|config| {
            calls += 1;
            redact(config)
        })
        .unwrap();
        assert_eq!(calls, usize::from(point == "redact.private"));
        assert_redacted(&env, number, generation);
        assert!(!abandoned.exists());
        assert!(!state_dir.join(format!("{number}.json")).exists());
        assert_eq!(
            fs::read(&unrelated).unwrap(),
            b"preserve this unrelated file"
        );
        assert_eq!(fs::read_dir(state_dir).unwrap().count(), 1);
    }
}

fn metadata_snapshot(root: &Path) -> BTreeMap<PathBuf, (u64, i64, i64, u32)> {
    let metadata = fs::symlink_metadata(root).unwrap();
    let mut records = BTreeMap::from([(
        root.to_path_buf(),
        (
            metadata.ino(),
            metadata.ctime(),
            metadata.ctime_nsec(),
            metadata.mode(),
        ),
    )]);
    if metadata.is_dir() {
        for entry in fs::read_dir(root).unwrap() {
            records.extend(metadata_snapshot(&entry.unwrap().path()));
        }
    }
    records
}

#[test]
fn canonical_legacy_configuration_is_redacted_again_after_restriction() {
    for reject in [false, true] {
        let env = Env::new();
        let lock = env.lock();
        let (number, mut generation) = legacy(&lock, 1);
        let dir = env.root.gen_dir(number);
        let config_path = dir.join("config.json");
        let config: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        let bytes = laft_core::to_config_json(&config).unwrap();
        generation.config.hash = Blake3Hash::of(&bytes);
        fsx::set_mode(&dir, 0o700).unwrap();
        fsx::write_atomic(&config_path, &bytes, 0o444).unwrap();
        fsx::write_atomic(
            &dir.join("gen.json"),
            &to_json(&dir, &generation).unwrap(),
            0o444,
        )
        .unwrap();
        fsx::set_mode(&dir, 0o555).unwrap();
        let mut calls = 0;
        let result = lock.redact_generation_configs(|config| {
            assert_mode(&dir, if calls == 0 { 0o555 } else { 0o755 });
            assert_mode(&config_path, if calls == 0 { 0o444 } else { 0o600 });
            calls += 1;
            if reject {
                Err(Error::Invalid("schema rejected configuration".into()))
            } else {
                redact(config)
            }
        });
        assert_eq!(calls, 2);
        if reject {
            let message = result.unwrap_err().to_string();
            assert!(
                message.contains(&format!("generation {number}")),
                "{message}"
            );
            assert!(
                message.contains(&config_path.display().to_string()),
                "{message}"
            );
            assert!(
                message.contains("schema rejected configuration"),
                "{message}"
            );
            assert_mode(&dir, 0o755);
            assert_mode(&dir.join("config.json"), 0o600);
        } else {
            result.unwrap();
            assert_redacted(&env, number, generation);
        }
    }
}

#[test]
fn unsafe_permissions_and_abandoned_temps_bypass_the_read_only_callback() {
    for unsafe_record in [
        "accounts",
        "config",
        "generation",
        "config-temp",
        "generation-temp",
        "state-temp",
    ] {
        let env = Env::new();
        let lock = env.lock();
        let (number, generation) = legacy(&lock, 1);
        lock.redact_generation_configs(redact).unwrap();
        let dir = env.root.gen_dir(number);
        let state_dir = env.root.state_dir().join("config-redaction");
        match unsafe_record {
            "accounts" => fsx::set_mode(&dir.join("accounts.json"), 0o644).unwrap(),
            "config" => fsx::set_mode(&dir.join("config.json"), 0o644).unwrap(),
            "generation" => fsx::set_mode(&dir.join("gen.json"), 0o644).unwrap(),
            "state-temp" => fsx::write_new(
                &state_dir.join(format!(".{number}.json.tmp")),
                b"abandoned staging write",
                0o600,
            )
            .unwrap(),
            "config-temp" | "generation-temp" => {
                fsx::set_mode(&dir, 0o700).unwrap();
                let name = if unsafe_record == "config-temp" {
                    ".config.json.tmp"
                } else {
                    ".gen.json.tmp"
                };
                fsx::write_new(&dir.join(name), SECRET.as_bytes(), 0o444).unwrap();
                fsx::set_mode(&dir, 0o555).unwrap();
            }
            _ => unreachable!(),
        }
        let mut calls = 0;
        lock.redact_generation_configs(|config| {
            assert_mode(&dir, 0o755);
            assert_mode(&dir.join("config.json"), 0o600);
            calls += 1;
            redact(config)
        })
        .unwrap();
        assert_eq!(calls, 1, "{unsafe_record}");
        assert_redacted(&env, number, generation);
        assert_eq!(fs::read_dir(state_dir).unwrap().count(), 0);
    }
}

#[test]
fn unsupported_private_state_fails_with_config_private_and_usr_accessible() {
    let env = Env::new();
    let lock = env.lock();
    let (number, _) = legacy(&lock, 1);
    let dir = env.root.gen_dir(number);
    fault::fail_at(Some("redact.private"));
    let result = lock.redact_generation_configs(redact);
    fault::fail_at(None);
    assert!(matches!(result, Err(Error::Injected("redact.private"))));
    let state_path = env
        .root
        .state_dir()
        .join(format!("config-redaction/{number}.json"));
    let mut state: Value = serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    assert_eq!(state["format"], 1);
    state["format"] = json!(2);
    fsx::write_atomic(&state_path, &serde_json::to_vec(&state).unwrap(), 0o600).unwrap();
    let mut calls = 0;
    assert!(
        lock.redact_generation_configs(|_| {
            calls += 1;
            Ok(())
        })
        .is_err()
    );
    assert_eq!(calls, 0);
    assert_mode(&dir, 0o755);
    assert_mode(&dir.join("config.json"), 0o600);
    assert_eq!(
        fs::read(dir.join("usr/redaction-access")).unwrap(),
        b"available"
    );
}

#[test]
fn failed_migration_restricts_every_unmigrated_private_record_without_changing_usr() {
    for failed_index in [0, 1] {
        for failure in ["generation-json", "config-json", "callback"] {
            let env = Env::new();
            let lock = env.lock();
            let fixtures: Vec<_> = (0..4).map(|_| legacy(&lock, 1)).collect();
            let failed_number = fixtures[failed_index].0;
            let failed_dir = env.root.gen_dir(failed_number);
            let original_config = fs::read(failed_dir.join("config.json")).unwrap();
            fsx::set_mode(&failed_dir, 0o755).unwrap();
            match failure {
                "generation-json" => {
                    fsx::write_atomic(&failed_dir.join("gen.json"), b"{", 0o444).unwrap();
                }
                "config-json" => {
                    fsx::write_atomic(&failed_dir.join("config.json"), b"{", 0o444).unwrap();
                }
                "callback" => (),
                _ => unreachable!(),
            }
            fsx::set_mode(&failed_dir, 0o555).unwrap();
            let links: Vec<_> = fixtures
                .iter()
                .map(|(number, _)| {
                    let link = env.root.path().join(format!("old-config-{number}"));
                    fs::hard_link(env.root.gen_dir(*number).join("config.json"), &link).unwrap();
                    link
                })
                .collect();
            let account_links: Vec<_> = fixtures
                .iter()
                .map(|(number, _)| {
                    let accounts = env.root.gen_dir(*number).join("accounts.json");
                    fsx::set_mode(&accounts, 0o644).unwrap();
                    let link = env.root.path().join(format!("old-accounts-{number}"));
                    fs::hard_link(accounts, &link).unwrap();
                    link
                })
                .collect();
            let usr_before: Vec<_> = fixtures
                .iter()
                .map(|(number, _)| metadata_snapshot(&env.root.gen_dir(*number).join("usr")))
                .collect();
            let active_usr = env.root.path().join("active-usr");
            std::os::unix::fs::symlink(
                env.root.gen_dir(fixtures.last().unwrap().0).join("usr"),
                &active_usr,
            )
            .unwrap();
            let mut callbacks = 0;
            let error = lock
                .redact_generation_configs(|config| {
                    callbacks += 1;
                    if failure == "callback" && callbacks == failed_index + 1 {
                        Err(Error::Invalid("schema rejected configuration".into()))
                    } else {
                        redact(config)
                    }
                })
                .unwrap_err();
            for (index, (number, generation)) in fixtures.iter().enumerate() {
                let dir = env.root.gen_dir(*number);
                assert_eq!(metadata_snapshot(&dir.join("usr")), usr_before[index]);
                assert_ne!(fs::metadata(&dir).unwrap().mode() & 0o005, 0);
                assert_mode(&links[index], 0o600);
                assert_mode(&account_links[index], 0o600);
                assert_mode(&dir.join("accounts.json"), 0o600);
                assert_eq!(fs::read(dir.join("accounts.json")).unwrap(), ACCOUNTS);
                if index < failed_index {
                    assert_redacted(&env, *number, generation.clone());
                } else {
                    assert_mode(&dir.join("config.json"), 0o600);
                }
            }
            assert_eq!(
                fs::read(active_usr.join("redaction-access")).unwrap(),
                b"available"
            );
            let message = error.to_string();
            assert!(
                message.contains(&format!("generation {failed_number}")),
                "{message}"
            );
            if failure == "callback" {
                assert!(message.contains(&failed_dir.join("config.json").display().to_string()));
                assert!(message.contains("schema rejected configuration"));
            }
            fsx::write_atomic(&failed_dir.join("config.json"), &original_config, 0o600).unwrap();
            fsx::write_atomic(
                &failed_dir.join("gen.json"),
                &to_json(&failed_dir, &fixtures[failed_index].1).unwrap(),
                0o444,
            )
            .unwrap();
            lock.redact_generation_configs(redact).unwrap();
            for (number, generation) in fixtures {
                assert_redacted(&env, number, generation);
            }
        }
    }
}

#[test]
fn failure_cleanup_does_not_follow_later_private_record_symlinks_or_skip_hardlinks() {
    for record in ["config.json", "accounts.json"] {
        let env = Env::new();
        let lock = env.lock();
        let fixtures: Vec<_> = (0..4).map(|_| legacy(&lock, 1)).collect();
        let failed_dir = env.root.gen_dir(fixtures[0].0);
        fsx::set_mode(&failed_dir, 0o755).unwrap();
        fsx::write_atomic(&failed_dir.join("gen.json"), b"{", 0o444).unwrap();
        fsx::set_mode(&failed_dir, 0o555).unwrap();
        let outside = env.root.path().join("outside-record.json");
        fsx::write_new(&outside, b"outside configuration", 0o644).unwrap();
        let before = metadata_snapshot(&outside);
        let symlink_dir = env.root.gen_dir(fixtures[1].0);
        let symlink_path = symlink_dir.join(record);
        fsx::set_mode(&symlink_dir, 0o755).unwrap();
        fs::remove_file(&symlink_path).unwrap();
        std::os::unix::fs::symlink(&outside, &symlink_path).unwrap();
        fsx::set_mode(&symlink_dir, 0o555).unwrap();
        let hardlink = env.root.path().join("linked-record.json");
        fs::hard_link(env.root.gen_dir(fixtures[2].0).join(record), &hardlink).unwrap();

        for (number, _) in &fixtures {
            let accounts = env.root.gen_dir(*number).join("accounts.json");
            if fs::symlink_metadata(&accounts).unwrap().is_file() {
                fsx::set_mode(&accounts, 0o644).unwrap();
            }
        }
        assert!(lock.redact_generation_configs(redact).is_err());

        assert_eq!(metadata_snapshot(&outside), before);
        assert_eq!(fs::read(&outside).unwrap(), b"outside configuration");
        assert!(fs::symlink_metadata(&symlink_path).is_err());
        assert_mode(&symlink_dir, 0o555);
        assert_mode(&hardlink, 0o600);
        for (number, _) in &fixtures[2..] {
            let dir = env.root.gen_dir(*number);
            assert_mode(&dir.join("config.json"), 0o600);
            assert_mode(&dir.join("accounts.json"), 0o600);
            assert_mode(&dir, 0o555);
            assert_eq!(
                fs::read(dir.join("usr/redaction-access")).unwrap(),
                b"available"
            );
        }
    }
}
