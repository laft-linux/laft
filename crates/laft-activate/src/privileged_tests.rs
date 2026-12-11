use std::os::unix::fs::{MetadataExt, fchown};

use super::*;
use crate::test_support::{Env, base_users};

fn declared() -> Declared {
    let env = Env::new();
    crate::declare(&env.lock(), &base_users()).unwrap()
}

fn entry(caps: Option<&str>) -> Privileged {
    Privileged {
        caps: caps.map(str::to_owned),
        ..Privileged::default()
    }
}

#[test]
fn a_copy_is_not_published_when_its_configured_owner_cannot_be_set() {
    if !fsx::is_root() {
        println!("skipping: the ownership check needs root in a user namespace");
        return;
    }
    let dir = laft_test::tempdir();
    let probe = File::create(dir.path().join("probe")).unwrap();
    match fchown(&probe, Some(1), None) {
        Ok(()) => {
            println!("skipping: the fixture needs uid 1 to be unmapped");
            return;
        }
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => {}
        Err(error) => panic!("checking for an unmapped uid: {error}"),
    }
    let original = dir.path().join("original");
    let path = dir.path().join("copy");
    fs::write(&original, b"fixture").unwrap();
    fs::set_permissions(&original, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&original, &path).unwrap();

    // Use a plain read-only mode and no capabilities to check ownership
    // and publication without granting privileges to anything.
    let error = copy(dir.path(), "copy", 1, 0, 0o400, None, true).unwrap_err();
    assert!(matches!(error, Error::Io { path, source }
        if path == fsx::sibling(&dir.path().join("copy"), COPY_SUFFIX)
        && source.kind() == io::ErrorKind::InvalidInput));
    let meta = fs::metadata(&path).unwrap();
    assert_eq!(meta.ino(), fs::metadata(&original).unwrap().ino());
    assert_eq!(meta.mode() & 0o7777, 0o600);
}

#[test]
fn a_copy_with_mapped_ownership_replaces_only_the_generation_link() {
    let dir = laft_test::tempdir();
    let original = dir.path().join("original");
    let path = dir.path().join("copy");
    fs::write(&original, b"fixture").unwrap();
    fs::set_permissions(&original, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&original, &path).unwrap();
    let uid = rustix::process::geteuid().as_raw();
    let gid = rustix::process::getegid().as_raw();

    copy(dir.path(), "copy", uid, gid, 0o400, None, fsx::is_root()).unwrap();
    let meta = fs::metadata(&path).unwrap();
    let old = fs::metadata(&original).unwrap();
    assert_ne!(meta.ino(), old.ino());
    assert_eq!((meta.uid(), meta.gid()), (uid, gid));
    assert_eq!(meta.mode() & 0o7777, 0o400);
    assert_eq!(old.mode() & 0o7777, 0o600);
    assert_eq!(fs::read(&path).unwrap(), b"fixture");
}

#[test]
fn entries_resolve_owners_and_parse_capabilities() {
    let mut errors = Vec::new();
    let unix_chkpwd = Privileged {
        group: "shadow".into(),
        mode: 0o2755,
        ..Privileged::default()
    };
    let planned = plan(
        "/usr/bin/unix_chkpwd",
        &unix_chkpwd,
        &declared(),
        &mut errors,
    )
    .unwrap();
    assert_eq!((planned.1, planned.3), (0, 0o2755));
    assert_eq!(
        Some(planned.2),
        declared().groups.get("shadow").map(|g| g.gid)
    );
    let planned = plan(
        "/usr/lib/helper",
        &entry(Some("cap_setuid=ep")),
        &declared(),
        &mut errors,
    )
    .unwrap();
    assert_eq!(planned.4.unwrap().1.permitted, 1 << 7);
    assert!(errors.is_empty());
}

#[test]
fn invalid_entries_are_reported_together() {
    let declared = declared();
    let mut errors = Vec::new();
    for path in [
        "/opt/x",
        "/usr/bin",
        "/usr/bin/../sbin/x",
        "usr/bin/x",
        "/usr/bin//x",
        "/usr/bin/x/",
    ] {
        assert!(
            plan(path, &entry(None), &declared, &mut errors).is_none(),
            "{path}"
        );
    }
    assert!(
        plan(
            "/usr/bin/a",
            &entry(Some("cap_setuid+x")),
            &declared,
            &mut errors
        )
        .is_none()
    );
    let stranger = Privileged {
        owner: "stranger".into(),
        ..Privileged::default()
    };
    assert!(plan("/usr/bin/b", &stranger, &declared, &mut errors).is_none());
    assert_eq!(errors.len(), 8);
    assert!(
        errors[..6]
            .iter()
            .all(|e| matches!(e, ConfigError::PrivilegedPath(_)))
    );
    assert!(matches!(&errors[6], ConfigError::InvalidCaps { caps, .. } if caps == "cap_setuid+x"));
    assert!(matches!(&errors[7], ConfigError::UnknownAccount { name, .. } if name == "stranger"));
    assert_eq!(errors[7].code(), Some("C0492"));
}
