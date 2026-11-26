use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

use super::{Trust, acl, inspect_path};
use crate::LoadOptions;

#[test]
fn non_root_ownership_is_unsafe_even_without_write_bits() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skipping: this test needs a non-root-owned fixture");
        return;
    }
    let dir = laft_test::tempdir();
    let file = dir.path().join("configuration");
    fs::write(&file, "content").expect("write");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).expect("chmod");
    let message = inspect_path(&file)
        .expect("metadata is readable")
        .expect("only root ownership is trusted");
    assert!(
        message.starts_with(&file.display().to_string()),
        "{message}"
    );
    assert!(message.contains(" is writable by user \""), "{message}");
}

#[test]
fn symlink_ownership_is_checked_without_following_its_target() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skipping: this test needs a non-root-owned fixture");
        return;
    }
    let dir = laft_test::tempdir();
    let link = dir.path().join("link");
    fs::write(dir.path().join("target"), "fixture").expect("write target");
    symlink("target", &link).expect("symlink");
    let message = inspect_path(&link)
        .expect("symlink metadata is readable")
        .expect("a non-root owner can replace the link");
    assert!(
        message.starts_with(&link.display().to_string()),
        "{message}"
    );
    assert!(message.contains(" is writable by user \""), "{message}");
}

fn fixture_acl(tag: u16, id: u32, permissions: u16, mask: u16) -> Vec<u8> {
    let named = (tag, permissions, id);
    let group = (4, 6, u32::MAX);
    let mut entries = vec![(1_u16, 6_u16, u32::MAX)];
    if tag == 2 {
        entries.extend([named, group]);
    } else {
        entries.extend([group, named]);
    }
    entries.extend([(16, mask, u32::MAX), (32, 4, u32::MAX)]);
    let mut bytes = 2_u32.to_le_bytes().to_vec();
    for (tag, permissions, id) in entries {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(permissions.to_le_bytes());
        bytes.extend(id.to_le_bytes());
    }
    bytes
}

fn set_acl(path: &std::path::Path, bytes: &[u8]) -> bool {
    match rustix::fs::setxattr(
        path,
        "system.posix_acl_access",
        bytes,
        rustix::fs::XattrFlags::empty(),
    ) {
        Ok(()) => true,
        Err(rustix::io::Errno::OPNOTSUPP) => {
            eprintln!("skipping: fixture filesystem does not support POSIX ACLs");
            false
        }
        Err(error) => panic!("set fixture ACL: {error}"),
    }
}

#[test]
fn synthetic_file_and_directory_acls_obey_the_effective_mask() {
    let dir = laft_test::tempdir();
    let file = dir.path().join("configuration");
    let directory = dir.path().join("parts");
    fs::write(&file, "fixture").expect("write");
    fs::create_dir(&directory).expect("mkdir");
    for path in [&file, &directory] {
        for (tag, id, expected) in [
            (2, 12345, acl::Writer::User(12345)),
            (8, 54321, acl::Writer::Group(54321)),
        ] {
            for mask in [4, 6] {
                let bytes = fixture_acl(tag, id, 6, mask);
                if !set_acl(path, &bytes) {
                    return;
                }
                let observed = acl::read_path(path).expect("read ACL").expect("access ACL");
                assert_eq!(observed, bytes);
                assert_eq!(
                    acl::writer(&observed, 0).expect("kernel ACL is valid"),
                    (mask & 2 != 0).then_some(expected)
                );
            }
        }
    }
}

#[test]
fn descriptor_acl_stays_with_the_open_inode_after_path_replacement() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("configuration");
    let moved = dir.path().join("opened");
    fs::write(&path, "fixture").expect("write");
    let bytes = fixture_acl(2, 12345, 6, 6);
    if !set_acl(&path, &bytes) {
        return;
    }
    let file = fs::File::open(&path).expect("open fixture");
    fs::rename(&path, &moved).expect("move opened inode");
    fs::write(&path, "replacement fixture").expect("write replacement");
    let observed = acl::read_file(&file)
        .expect("descriptor ACL")
        .expect("ACL remains on opened inode");
    assert_eq!(observed, bytes);
    assert!(
        acl::read_path(&path)
            .expect("replacement has no ACL")
            .is_none()
    );
    assert_eq!(
        acl::writer(&observed, 0).expect("valid ACL"),
        Some(acl::Writer::User(12345))
    );
}

#[test]
fn descriptor_checks_use_open_inode_metadata_and_share_findings() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("configuration");
    fs::write(&path, "fixture").expect("write");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).expect("chmod");
    let file = fs::File::open(&path).expect("open fixture");
    fs::remove_file(&path).expect("unlink fixture");
    for allow in [false, true] {
        let mut trust = Trust::new(LoadOptions {
            allow_unsafe_permissions: allow,
        });
        trust.enabled = true;
        for _ in 0..2 {
            assert_eq!(
                trust
                    .check_file(&path, &file, None)
                    .expect("opened inode remains accessible"),
                allow
            );
        }
        let findings = trust.findings();
        assert_eq!(findings.len(), 1);
        let diagnostic = &findings[0].diagnostic;
        assert_eq!(diagnostic.code, "C1304");
        assert_eq!(
            diagnostic.severity,
            if allow {
                stav::Severity::Warning
            } else {
                stav::Severity::Error
            }
        );
        assert_eq!(diagnostic.help.as_deref(), Some(super::HELP));
        assert!(diagnostic.message.starts_with(&path.display().to_string()));
        let reason = if file.metadata().expect("metadata").uid() == 0 {
            "other users"
        } else {
            "user \""
        };
        assert!(
            diagnostic.message.contains(reason),
            "{}",
            diagnostic.message
        );
    }
}

#[test]
fn disabled_descriptor_checks_do_not_record_findings() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("configuration");
    fs::write(&path, "fixture").expect("write");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).expect("chmod");
    let file = fs::File::open(&path).expect("open fixture");
    let mut trust = Trust::new(LoadOptions::default());
    trust.enabled = false;
    assert!(
        trust
            .check_file(&path, &file, None)
            .expect("disabled trust")
    );
    assert!(trust.findings().is_empty());
}
