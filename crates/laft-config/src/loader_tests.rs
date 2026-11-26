use std::os::unix::fs::symlink;

use super::*;

fn rel(path: &str) -> RelPath {
    RelPath::new(path).expect("a relative path")
}

fn setup() -> (laft_test::TempDir, DiskLoader, ImportRoot) {
    let dir = laft_test::tempdir();
    let root = dir.path().join("laft");
    fs::create_dir_all(root.join("lib")).expect("mkdir");
    fs::create_dir_all(root.join("secrets")).expect("mkdir");
    fs::write(root.join("lib/net.stav"), "# net\n").expect("write");
    fs::write(root.join("secrets/alice.stav"), "# secret\n").expect("write");
    fs::write(dir.path().join("outside.stav"), "# outside\n").expect("write");
    let loader = DiskLoader::with_options(
        &root,
        crate::LoadOptions {
            allow_unsafe_permissions: true,
            ..crate::LoadOptions::default()
        },
    );
    (dir, loader, ImportRoot::new(root))
}

#[test]
fn files_inside_the_configuration_directory_are_read() {
    let (_dir, loader, root) = setup();
    assert_eq!(
        loader.read(&root, &rel("lib/net.stav")).as_deref(),
        Ok("# net\n")
    );
    assert_eq!(
        loader.read(&root, &rel("lib/none.stav")),
        Err(LoadError::NotFound)
    );
    assert_eq!(loader.read(&root, &rel("lib")), Err(LoadError::NotAFile));
}

#[test]
fn symbolic_links_cannot_leave_the_configuration_directory() {
    let (dir, loader, root) = setup();
    symlink(
        dir.path().join("outside.stav"),
        root.path().join("lib/out.stav"),
    )
    .expect("symlink");
    symlink("net.stav", root.path().join("lib/in.stav")).expect("symlink");
    assert_eq!(
        loader.read(&root, &rel("lib/out.stav")),
        Err(LoadError::OutsideRoot)
    );
    assert_eq!(
        loader.read(&root, &rel("lib/in.stav")).as_deref(),
        Ok("# net\n")
    );
}

#[test]
fn secrets_are_never_read() {
    let (_dir, loader, root) = setup();
    symlink("../secrets/alice.stav", root.path().join("lib/alias.stav")).expect("symlink");
    for path in ["secrets/alice.stav", "lib/alias.stav"] {
        assert!(
            matches!(loader.read(&root, &rel(path)), Err(LoadError::Other(_))),
            "{path}"
        );
    }
}

#[test]
fn other_import_roots_are_refused() {
    let (dir, loader, _root) = setup();
    let other = ImportRoot::new(dir.path());
    assert_eq!(
        loader.read(&other, &rel("outside.stav")),
        Err(LoadError::OutsideRoot)
    );
}

#[test]
fn the_std_catalog_is_served_from_the_binary() {
    let (_dir, loader, _root) = setup();
    assert!(
        loader
            .std_module("services")
            .is_some_and(|s| s.contains("fn sshd("))
    );
    assert!(
        loader
            .std_module("desktop")
            .is_some_and(|s| s.contains("fn wayland("))
    );
    assert!(loader.std_module("base").is_none());
}

#[test]
fn aliases_to_a_symlinked_secrets_directory_are_never_read() {
    let (_dir, loader, root) = setup();
    fs::rename(
        root.path().join("secrets"),
        root.path().join("private-data"),
    )
    .expect("move synthetic secrets");
    symlink("private-data", root.path().join("secrets")).expect("symlink");
    symlink("private-data/alice.stav", root.path().join("alias.stav")).expect("symlink");
    for path in [
        "secrets/alice.stav",
        "private-data/alice.stav",
        "alias.stav",
    ] {
        assert!(
            matches!(loader.read(&root, &rel(path)), Err(LoadError::Other(_))),
            "{path}"
        );
    }
}

#[test]
fn a_file_replaced_by_an_outside_symlink_cannot_be_opened() {
    let (dir, loader, root) = setup();
    let path = root.path().join("lib/net.stav");
    let canonical = loader.confined(&path).expect("inside root");
    fs::remove_file(&path).expect("remove checked file");
    symlink(dir.path().join("outside.stav"), &path).expect("replace with symlink");
    assert!(loader.open_confined(&canonical).is_err());
}

#[test]
fn an_ancestor_replaced_by_an_outside_symlink_cannot_be_opened() {
    let (dir, loader, root) = setup();
    let canonical = loader
        .confined(&root.path().join("lib/net.stav"))
        .expect("inside root");
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).expect("mkdir");
    fs::write(outside.join("net.stav"), "# outside\n").expect("write");
    fs::rename(root.path().join("lib"), root.path().join("old-lib")).expect("rename");
    symlink(&outside, root.path().join("lib")).expect("replace ancestor with symlink");
    assert!(loader.open_confined(&canonical).is_err());
}

#[test]
fn reads_remain_anchored_to_the_original_root_after_its_replacement() {
    let (dir, loader, root) = setup();
    fs::rename(root.path(), dir.path().join("old-root")).expect("rename original root");
    fs::create_dir_all(root.path().join("lib")).expect("mkdir replacement");
    fs::write(root.path().join("lib/net.stav"), "# replacement\n").expect("write");
    assert_eq!(
        loader.read(&root, &rel("lib/net.stav")).as_deref(),
        Ok("# net\n")
    );
}

#[test]
fn a_fifo_replacing_a_checked_source_is_rejected_without_blocking() {
    let (_dir, loader, root) = setup();
    let path = root.path().join("lib/net.stav");
    let canonical = loader.confined(&path).expect("inside root");
    fs::remove_file(&path).expect("remove checked file");
    rustix::fs::mkfifoat(rustix::fs::CWD, &path, Mode::RUSR | Mode::WUSR)
        .expect("create synthetic FIFO");
    assert!(matches!(
        loader.open_confined(&canonical),
        Err(LoadError::NotAFile)
    ));
}
