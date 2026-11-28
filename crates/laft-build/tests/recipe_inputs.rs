//! The recipe inputs name what a recipe contributes to a build, and
//! nothing that the checkout location or `laft-build` adds.

mod support;

use std::fs;
use std::path::Path;

use laft_build::Repos;
use laft_core::Blake3Hash;

/// The recipe inputs of the dynamic build of `package` in the repository
/// at `root`.
fn inputs(root: &Path, package: &str) -> Blake3Hash {
    let repos = Repos::open(&[root]).expect("the repository opens");
    support::evaluate(&repos, package)[0]
        .recipe_inputs
        .expect("an evaluated recipe has recipe inputs")
}

/// Copies the directory tree `from` to `to`.
fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("writable");
    for entry in fs::read_dir(from).expect("readable") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a type").is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copied");
        }
    }
}

/// A copy of the example repository below `dir`, in a directory that is
/// not named after the repository.
fn checkout(dir: &Path) -> std::path::PathBuf {
    let root = dir.join("elsewhere");
    copy(&support::core(), &root);
    root
}

/// Replaces `from` with `to` in the recipe of `package` below `root`.
fn edit(root: &Path, package: &str, from: &str, to: &str) {
    let file = root.join("recipes").join(package).join("package.stav");
    let text = fs::read_to_string(&file).expect("readable");
    assert!(text.contains(from), "{from} is in {}", file.display());
    fs::write(&file, text.replacen(from, to, 1)).expect("writable");
}

#[test]
fn the_recipe_inputs_of_zlib_are_the_vector() {
    assert_eq!(
        inputs(&support::core(), "zlib").to_string(),
        "b3:k3qrcpfxgdz2co7lrbvnozq6b7e3yecot4tcuzaso55hqrqowqua"
    );
}

#[test]
fn the_checkout_location_does_not_change_the_recipe_inputs() {
    let dir = laft_test::tempdir();
    let root = checkout(dir.path());
    for package in ["zlib", "linux", "openssl"] {
        assert_eq!(
            inputs(&root, package),
            inputs(&support::core(), package),
            "{package}"
        );
    }
}

#[test]
fn what_the_recipe_writes_changes_the_recipe_inputs() {
    let dir = laft_test::tempdir();
    let root = checkout(dir.path());
    let zlib = inputs(&root, "zlib");
    edit(
        &root,
        "zlib",
        "Compression library",
        "A compression library",
    );
    assert_ne!(inputs(&root, "zlib"), zlib, "the summary counts");

    let linux = inputs(&root, "linux");
    edit(
        &root,
        "linux",
        "  build kernel {",
        "  check = false\n  build kernel {",
    );
    let unchecked = inputs(&root, "linux");
    assert_ne!(
        unchecked, linux,
        "a field the style forces anyway still counts"
    );
    fs::write(
        root.join("recipes/linux/files/config-x86_64"),
        "CONFIG_CHANGED=y\n",
    )
    .expect("writable");
    assert_ne!(
        inputs(&root, "linux"),
        unchecked,
        "the content of a named file counts"
    );
}

#[test]
fn the_buildinfo_of_a_recipe_carries_its_recipe_inputs() {
    let repos = Repos::open(&[support::core()]).expect("the repository opens");
    let recipe = support::evaluate(&repos, "zlib").remove(0);
    let info = laft_build::Buildinfo::for_recipe(
        &recipe,
        Blake3Hash::of(b"key"),
        laft_build::BuildinfoHost {
            laft_build: "0.1.0".into(),
            kernel: "6.17.5".into(),
            jobs: 1,
            started: "2026-10-28T10:00:00Z".parse().expect("a timestamp"),
            finished: "2026-10-28T10:03:12Z".parse().expect("a timestamp"),
        },
    );
    assert_eq!(info.recipe_inputs, recipe.recipe_inputs);
    assert_eq!(info.format, laft_build::BUILDINFO_FORMAT);
    let read = laft_build::Buildinfo::from_json(&info.to_json()).expect("it reads back");
    assert_eq!(read.recipe_inputs, recipe.recipe_inputs);
}
