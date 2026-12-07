use super::*;
use laft_core::{Timestamp, Variant};
use std::collections::{BTreeMap, BTreeSet};

use std::fs;

use laft_core::{Blake3Hash, OptionValue};
use laft_index::{Index, PublicKey, Signature};
use laft_pkg::{Compression, Manifest, Meta, scan, write_package};
use minisign::{SecretKey, SecretKeyBox};

/// The package `file` with its buildinfo, as `add` takes them.
fn package_of(file: &Path, buildinfo: &Path) -> PackageFile {
    PackageFile {
        path: file.to_path_buf(),
        buildinfo: buildinfo.to_path_buf(),
        built_now: true,
    }
}

/// The metadata of one test package.
fn meta(name: &str) -> Meta {
    Meta {
        format: laft_pkg::FORMAT,
        name: name.parse().expect("a name"),
        version: "1.0".parse().expect("a version"),
        rev: 1,
        variant: Variant::default(),
        arch: ARCH,
        origin: name.parse().expect("a name"),
        summary: format!("The {name} test package"),
        homepage: None,
        license: vec!["MIT".to_owned()],
        depends: Vec::new(),
        provides: Vec::new(),
        conflicts: Vec::new(),
        replaces: Vec::new(),
        alternatives: Vec::new(),
        triggers: Vec::new(),
        static_deps: Vec::new(),
        abi: BTreeMap::new(),
        abi_epoch: 0,
        options: BTreeMap::from([("llvm".to_owned(), OptionValue::Bool(false))]),
        requested_privileges: Vec::new(),
        installed_size: 0,
    }
}

/// Writes the package of `meta`, with a buildinfo next to it, into `out`.
fn write_package_file(meta: &Meta, out: &Path) -> (PathBuf, PathBuf, laft_core::StoreId) {
    write_package_encoded(meta, out, Compression::DEVELOPMENT)
}

fn write_package_encoded(
    meta: &Meta,
    out: &Path,
    compression: Compression,
) -> (PathBuf, PathBuf, StoreId) {
    let payload = laft_test::tempdir();
    let path = "usr/bin/laft";
    let file = payload.path().join(path);
    fs::create_dir_all(file.parent().expect("a parent")).expect("writable");
    fs::write(&file, b"binary").expect("writable");
    let executable = path.starts_with("usr/bin/") || path.starts_with("usr/lib/laft/");
    let mode = if executable { 0o555 } else { 0o444 };
    fs::set_permissions(&file, fs::Permissions::from_mode(mode)).expect("chmod");
    let entries = scan(payload.path()).expect("the payload scans");
    let installed_size = entries
        .iter()
        .map(|e| match e {
            laft_pkg::Entry::File { size, .. } => *size,
            _ => 0,
        })
        .sum();
    let meta = Meta {
        installed_size,
        ..meta.clone()
    };
    let meta_json = meta.to_json().expect("valid metadata");
    let manifest = Manifest::new(meta.identity(), Blake3Hash::of(&meta_json), entries)
        .expect("valid manifest");
    let identity = meta.identity();
    let path = out.join(identity.file_name());
    let mut bytes = Vec::new();
    write_package(&mut bytes, payload.path(), &meta, &manifest, compression)
        .expect("the package writes");
    fs::write(&path, &bytes).expect("writable");
    let buildinfo = out.join(format!("{}.buildinfo.json", identity.file_name()));
    let id = manifest.store_id();
    let info = laft_build::Buildinfo {
        format: 3,
        package: laft_build::BuiltPackage {
            name: meta.name.clone(),
            version: meta.version.clone(),
            rev: meta.rev,
            variant: meta.variant,
        },
        build_key: Blake3Hash::of(b"key"),
        plan_hash: Blake3Hash::of(b"plan"),
        recipe_inputs: Some(Blake3Hash::of(b"recipe")),
        recipe_repos: Vec::new(),
        sources: Vec::new(),
        vendors: Vec::new(),
        patches: Vec::new(),
        toolchain_epoch: 1,
        abi_epoch: 0,
        build_view: Vec::new(),
        env: Default::default(),
        outputs: vec![laft_build::Output {
            name: meta.name.clone(),
            variant: meta.variant,
            id,
            file: identity.file_name(),
        }],
        abi: Default::default(),
        host: laft_build::BuildinfoHost {
            laft_build: "0.1.0".into(),
            kernel: "test".into(),
            jobs: 1,
            started: "2026-01-01T00:00:00Z".parse().expect("a timestamp"),
            finished: "2026-01-01T00:00:01Z".parse().expect("a timestamp"),
        },
        bootstrap: false,
    };
    fs::write(&buildinfo, info.to_json()).expect("writable");
    (path, buildinfo, id)
}

#[test]
fn a_local_key_is_generated_once_and_stays_secret() {
    let dir = laft_test::tempdir();
    let local = Local::of(&dir.path().join("root"));
    let first = local.public_key().expect("a key");
    let secret = dir.path().join("root/laft/state/local.key");
    let mode = fs::metadata(&secret).expect("the key exists").permissions();
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(mode.mode() & 0o777, 0o600);
    let second = local.public_key().expect("a key");
    assert_eq!(first, second);
    let public = dir.path().join("root/laft/state/local.key.pub");
    let text = fs::read_to_string(&public).expect("the public key exists");
    let line = text.lines().last().expect("a key line").trim();
    let listed: PublicKey = line.parse().expect("a public key");
    assert_eq!(listed, first);
}

#[test]
fn a_key_is_written_without_following_a_leftover_temporary_path() {
    let dir = laft_test::tempdir();
    let root = dir.path().join("root");
    let state = root.join("laft/state");
    fs::create_dir_all(&state).expect("writable");
    let victim = state.join("victim");
    fs::write(&victim, b"do not touch").expect("writable");
    std::os::unix::fs::symlink(&victim, state.join(".local.key.laft-tmp")).expect("writable");

    let local = Local::of(&root);
    let key = local.public_key().expect("a key");
    assert_eq!(
        fs::read(&victim).expect("readable"),
        b"do not touch",
        "the temporary path of the key file is not followed"
    );
    let entries: BTreeSet<String> = fs::read_dir(&state)
        .expect("readable")
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_string_lossy().into_owned().parse().ok())
        .collect();
    assert_eq!(
        entries,
        BTreeSet::from([
            ".local.key.laft-tmp".to_owned(),
            "local.key".to_owned(),
            "local.key.pub".to_owned(),
            "victim".to_owned(),
        ]),
        "no temporary file is left behind"
    );
    let boxed = SecretKeyBox::from_string(
        &fs::read_to_string(state.join("local.key")).expect("the key exists"),
    )
    .expect("the key is complete");
    let secret = SecretKey::from_unencrypted_box(boxed).expect("the key is readable");
    let public = minisign::PublicKey::from_secret_key(&secret).expect("a public key");
    let listed: PublicKey = public.to_base64().parse().expect("a listed key");
    assert_eq!(listed, key);
}

#[test]
fn an_index_near_expiry_is_resigned_before_it_expires() {
    let dir = laft_test::tempdir();
    let out = dir.path().join("build/out");
    fs::create_dir_all(&out).expect("writable");
    let (file, buildinfo, _) = write_package_file(&meta("mesa"), &out);
    let local = Local::of(&dir.path().join("root"));
    local
        .add(
            &[package_of(&file, &buildinfo)],
            &[],
            &Publication::default(),
        )
        .expect("the package is added");

    // Rewind the expiry to an hour from now, as if nothing had been added
    // for weeks.
    let entry = local.entry();
    let mut index = Index::decode(&fs::read(&entry).expect("readable")).expect("an index");
    index.expires = Timestamp::from_secs(Timestamp::now().as_secs() + 3_600);
    let stale = index.encode().expect("the index encodes");
    write_new(&entry, &stale).expect("writable");

    let before = fs::read(&entry).expect("readable");
    assert!(local.refresh().expect("the index is re-signed"));
    let bytes = fs::read(&entry).expect("readable");
    assert_ne!(bytes, before, "the index is rewritten");
    let index = Index::decode(&bytes).expect("a valid index");
    assert!(
        index.expires.as_secs() >= Timestamp::now().as_secs() + 86_400,
        "the index is valid again"
    );
    let signature = fs::read_to_string(signed(&entry)).expect("the index is signed");
    let decoded = Signature::decode(signature.as_bytes()).expect("a signature");
    assert!(
        local
            .public_key()
            .expect("a key")
            .verifies(&bytes, &decoded),
        "the fresh signature verifies"
    );

    // An index with validity left is left alone.
    assert!(!local.refresh().expect("readable"));
    assert_eq!(fs::read(&entry).expect("readable"), bytes);
}

#[test]
fn refreshing_a_repository_without_an_index_does_nothing() {
    let dir = laft_test::tempdir();
    let local = Local::of(&dir.path().join("root"));
    assert!(!local.refresh().expect("nothing to refresh"));
}

#[test]
fn an_unreadable_key_is_never_replaced() {
    if rustix::process::getuid().is_root() {
        return;
    }
    let dir = laft_test::tempdir();
    let root = dir.path().join("root");
    let local = Local::of(&root);
    local.public_key().expect("a key");
    let key = root.join("laft/state/local.key");
    let public = root.join("laft/state/local.key.pub");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&key, fs::Permissions::from_mode(0o000)).expect("chmod");
    fs::remove_file(&public).expect("the public key is removed");
    local
        .public_key()
        .expect_err("the key cannot be read, and no key is generated");
    assert!(
        fs::read(&key).is_err(),
        "the unreadable key is still in place"
    );
}

#[test]
fn a_public_key_that_vanished_is_derived_from_the_key() {
    let dir = laft_test::tempdir();
    let root = dir.path().join("root");
    let local = Local::of(&root);
    let first = local.public_key().expect("a key");
    let key = root.join("laft/state/local.key");
    let public = root.join("laft/state/local.key.pub");
    let before = fs::read(&key).expect("readable");
    fs::remove_file(&public).expect("the public key is removed");
    let second = local.public_key().expect("a key");
    assert_eq!(first, second);
    assert_eq!(
        before,
        fs::read(&key).expect("readable"),
        "the key is not rewritten"
    );
}

#[test]
fn an_added_package_is_listed_by_a_signed_index() {
    let dir = laft_test::tempdir();
    let out = dir.path().join("build/out");
    fs::create_dir_all(&out).expect("writable");
    let (file, buildinfo, id) = write_package_file(&meta("mesa"), &out);
    let local = Local::of(&dir.path().join("root"));
    local
        .add(
            &[package_of(&file, &buildinfo)],
            &[],
            &Publication::default(),
        )
        .expect("the package is added");
    let index = local.index().expect("readable").expect("an index");
    assert_eq!(index.packages.len(), 1);
    let entry = &index.packages[0];
    assert_eq!(entry.id, id);
    assert_eq!(entry.size, fs::metadata(&file).expect("readable").len());
    assert_eq!(
        entry.blake3,
        laft_core::Blake3Hash::of(&fs::read(&file).expect("readable"))
    );
    let pool = dir.path().join(format!("root/laft/local/pool/{}.lpkg", id));
    assert!(pool.is_file(), "{} is missing", pool.display());
    let info = dir
        .path()
        .join(format!("root/laft/local/buildinfo/{id}.json"));
    assert!(info.is_file(), "{} is missing", info.display());
    let bytes = fs::read(dir.path().join(format!(
        "root/laft/local/channels/current/{}/index.json.zst",
        ARCH
    )))
    .expect("the index exists");
    let signature = fs::read_to_string(dir.path().join(format!(
        "root/laft/local/channels/current/{}/index.json.zst.minisig",
        ARCH
    )))
    .expect("the index is signed");
    let decoded = Signature::decode(signature.as_bytes()).expect("a signature");
    assert!(
        local
            .public_key()
            .expect("a key")
            .verifies(&bytes, &decoded),
        "the signature verifies"
    );
    let decoded_index = Index::decode(&bytes).expect("a valid index");
    assert_eq!(decoded_index.repo.to_string(), "local");
    assert_eq!(decoded_index.channel.to_string(), "current");
}

#[test]
fn local_publication_preserves_unknown_dirty_and_bootstrap_provenance() {
    for (format, repos, bootstrap) in [
        (1, serde_json::json!([]), false),
        (2, serde_json::json!([]), false),
        (
            2,
            serde_json::json!([{"name": "local", "commit": null, "dirty": true}]),
            false,
        ),
        (
            2,
            serde_json::json!([{"name": "local", "commit": "4be14be14be14be14be14be14be14be14be14be1", "dirty": true}]),
            true,
        ),
    ] {
        let dir = laft_test::tempdir();
        let out = dir.path().join("out");
        fs::create_dir_all(&out).expect("writable");
        let (file, buildinfo, id) = write_package_file(&meta("mesa"), &out);
        let mut info: serde_json::Value =
            serde_json::from_slice(&fs::read(&buildinfo).expect("readable")).expect("valid JSON");
        info["format"] = format.into();
        if let Some(info) = info.as_object_mut() {
            info.remove("recipe_inputs");
        }
        info["recipe_repos"] = repos;
        info["bootstrap"] = bootstrap.into();
        let bytes = serde_json::to_vec(&info).expect("serializable");
        fs::write(&buildinfo, &bytes).expect("writable");
        let local = Local::of(&dir.path().join("root"));
        local
            .add(
                &[package_of(&file, &buildinfo)],
                &[],
                &Publication::default(),
            )
            .expect("private local builds do not require release provenance");
        assert_eq!(
            fs::read(
                dir.path()
                    .join(format!("root/laft/local/buildinfo/{id}.json"))
            )
            .expect("retained evidence"),
            bytes
        );
        assert_eq!(local.index().unwrap().unwrap().packages[0].id, id);
    }
}

#[test]
fn adding_a_package_again_adds_nothing() {
    let dir = laft_test::tempdir();
    let out = dir.path().join("build/out");
    fs::create_dir_all(&out).expect("writable");
    let (file, buildinfo, _) = write_package_file(&meta("mesa"), &out);
    let local = Local::of(&dir.path().join("root"));
    assert_eq!(
        local
            .add(
                &[package_of(&file, &buildinfo)],
                &[],
                &Publication::default()
            )
            .expect("added")
            .added,
        1
    );
    assert_eq!(
        local
            .add(
                &[package_of(&file, &buildinfo)],
                &[],
                &Publication::default()
            )
            .expect("added again")
            .added,
        0
    );
    let index = local.index().expect("readable").expect("an index");
    assert_eq!(index.generation, 1);
    assert_eq!(index.packages.len(), 1);
    let snapshots = fs::read_dir(dir.path().join(format!(
        "root/laft/local/channels/current/{}/snapshots",
        ARCH
    )))
    .expect("readable")
    .filter_map(Result::ok)
    .filter(|e| e.file_name().to_string_lossy().ends_with(".json.zst"))
    .count();
    assert_eq!(snapshots, 1);
}

#[test]
fn a_newer_version_of_a_listed_package_is_added() {
    let dir = laft_test::tempdir();
    let out = dir.path().join("build/out");
    fs::create_dir_all(&out).expect("writable");
    let older = Meta {
        version: "25.1".parse().expect("a version"),
        ..meta("mesa")
    };
    let newer = Meta {
        version: "25.2".parse().expect("a version"),
        ..meta("mesa")
    };
    let local = Local::of(&dir.path().join("root"));
    for m in [&older, &newer] {
        let (file, buildinfo, _) = write_package_file(m, &out);
        local
            .add(
                &[package_of(&file, &buildinfo)],
                &[],
                &Publication::default(),
            )
            .expect("added");
    }
    let index = local.index().expect("readable").expect("an index");
    assert_eq!(
        index
            .packages
            .iter()
            .map(|e| e.meta.version.to_string())
            .collect::<Vec<_>>(),
        ["25.2", "25.1"],
        "{index:?}"
    );
}

#[test]
fn the_option_sets_of_one_revision_stay_in_the_index_order() {
    let dir = laft_test::tempdir();
    let out = dir.path().join("build/out");
    fs::create_dir_all(&out).expect("writable");
    let with_llvm = meta("mesa");
    let default = Meta {
        options: BTreeMap::new(),
        ..meta("mesa")
    };
    let local = Local::of(&dir.path().join("root"));
    for m in [&with_llvm, &default] {
        let (file, buildinfo, _) = write_package_file(m, &out);
        local
            .add(
                &[package_of(&file, &buildinfo)],
                &[],
                &Publication::default(),
            )
            .expect("added");
    }
    let index = local.index().expect("readable").expect("an index");
    assert_eq!(
        index
            .packages
            .iter()
            .map(|e| e.meta.options.is_empty())
            .collect::<Vec<_>>(),
        [true, false],
        "{index:?}"
    );
}

#[test]
fn a_symlink_at_a_package_path_is_refused() {
    let dir = laft_test::tempdir();
    let out = dir.path().join("build/out");
    fs::create_dir_all(&out).expect("writable");
    let (file, _, _) = write_package_file(&meta("mesa"), &out);
    let link = out.join("linked.lpkg");
    std::os::unix::fs::symlink(&file, &link).expect("the symlink is created");
    let local = Local::of(&dir.path().join("root"));
    let error = local
        .add(
            &[PackageFile {
                path: link.clone(),
                buildinfo: link,
                built_now: true,
            }],
            &[],
            &Publication::default(),
        )
        .expect_err("a symlinked package path is refused");
    assert!(error.message.contains("symlink"), "{}", error.message);
    assert!(local.index().expect("readable").is_none());
}

#[test]
fn a_package_file_with_setuid_mode_lands_as_0644_in_the_pool() {
    let dir = laft_test::tempdir();
    let out = dir.path().join("build/out");
    fs::create_dir_all(&out).expect("writable");
    let (file, buildinfo, id) = write_package_file(&meta("mesa"), &out);
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o4755)).expect("chmod");
    let local = Local::of(&dir.path().join("root"));
    local
        .add(
            &[package_of(&file, &buildinfo)],
            &[],
            &Publication::default(),
        )
        .expect("the package is added");
    let pool = dir
        .path()
        .join("root")
        .join("laft/local/pool")
        .join(format!("{id}.lpkg"));
    assert_eq!(
        fs::metadata(&pool)
            .expect("the pool file exists")
            .permissions()
            .mode()
            & 0o7777,
        0o644,
        "the pool file has the mode of the source"
    );
    let info = dir
        .path()
        .join("root")
        .join("laft/local/buildinfo")
        .join(format!("{id}.json"));
    assert_eq!(
        fs::metadata(&info)
            .expect("the buildinfo exists")
            .permissions()
            .mode()
            & 0o7777,
        0o644,
        "the published buildinfo has another mode"
    );
    assert_eq!(
        fs::read(&info).expect("readable"),
        fs::read(&buildinfo).expect("readable"),
        "the published buildinfo is not the checked file"
    );
}

#[test]
fn a_fifo_at_a_package_path_is_refused_without_hanging() {
    let dir = laft_test::tempdir();
    let out = dir.path().join("build/out");
    fs::create_dir_all(&out).expect("writable");
    let (file, _, _) = write_package_file(&meta("mesa"), &out);
    let fifo = out.join(file.file_name().expect("a file name"));
    fs::remove_file(&fifo).expect("removed");
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .expect("the fifo is created");
    let local = Local::of(&dir.path().join("root"));
    let (done, received) = std::sync::mpsc::channel();
    let root = dir.path().join("root");
    let path = fifo.clone();
    std::thread::spawn(move || {
        let local = Local::of(&root);
        done.send(
            local
                .add(
                    &[PackageFile {
                        path: path.clone(),
                        buildinfo: path,
                        built_now: true,
                    }],
                    &[],
                    &Publication::default(),
                )
                .is_err(),
        )
        .expect("sending");
    });
    let refused = received
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("add returns instead of hanging on the fifo");
    assert!(refused, "the fifo is refused");
    assert!(local.index().expect("readable").is_none());
}

#[test]
fn a_buildinfo_naming_other_outputs_is_refused() {
    let dir = laft_test::tempdir();
    let out = dir.path().join("build/out");
    fs::create_dir_all(&out).expect("writable");
    let (file, buildinfo, id) = write_package_file(&meta("mesa"), &out);
    let other = laft_core::StoreId::from_manifest_hash(&Blake3Hash::of(b"another package"));
    let mut info = laft_build::Buildinfo::from_json(&fs::read(&buildinfo).expect("readable"))
        .expect("a buildinfo");
    info.outputs[0].id = other;
    fs::write(&buildinfo, info.to_json()).expect("writable");
    let local = Local::of(&dir.path().join("root"));
    let error = local
        .add(
            &[package_of(&file, &buildinfo)],
            &[],
            &Publication::default(),
        )
        .expect_err("a buildinfo with other outputs is refused");
    assert!(error.message.contains(&id.to_string()), "{}", error.message);
    assert!(local.index().expect("readable").is_none());
}

#[test]
fn a_corrupt_package_is_refused_and_nothing_is_added() {
    let dir = laft_test::tempdir();
    let out = dir.path().join("build/out");
    fs::create_dir_all(&out).expect("writable");
    let (file, _, _) = write_package_file(&meta("mesa"), &out);
    let mut bytes = fs::read(&file).expect("readable");
    let cut = bytes.len() / 2;
    bytes.truncate(cut);
    fs::write(&file, &bytes).expect("writable");
    let local = Local::of(&dir.path().join("root"));
    let error = local
        .add(
            &[PackageFile {
                path: file.clone(),
                buildinfo: file,
                built_now: true,
            }],
            &[],
            &Publication::default(),
        )
        .expect_err("a corrupt package is refused");
    assert!(error.message.contains("mesa"), "{}", error.message);
    assert!(local.index().expect("readable").is_none());
}

fn sourced_package(
    meta: &Meta,
    out: &Path,
    repos: &[&str],
    recipe: &[u8],
) -> (PackageFile, StoreId) {
    fs::create_dir(out).expect("writable");
    let (file, buildinfo, id) = write_package_file(meta, out);
    let mut info = Buildinfo::from_json(&fs::read(&buildinfo).unwrap()).unwrap();
    info.recipe_inputs = Some(Blake3Hash::of(recipe));
    info.recipe_repos = repos
        .iter()
        .map(|name| laft_build::RepoState {
            name: name.parse().unwrap(),
            commit: None,
            dirty: true,
            overlay: None,
        })
        .collect();
    fs::write(&buildinfo, info.to_json()).unwrap();
    (package_of(&file, &buildinfo), id)
}

fn publication() -> Publication {
    Publication {
        repo_names: ["core", "disabled"]
            .into_iter()
            .map(|name| name.parse().unwrap())
            .collect(),
        masked_overlays: BTreeSet::new(),
    }
}

fn expected<'a>(meta: &'a Meta, merged: Option<&[u8]>) -> ExpectedOutput<'a> {
    ExpectedOutput {
        name: &meta.name,
        origin: &meta.origin,
        variant: meta.variant,
        values: &meta.options,
        overlay_inputs: merged.map(Blake3Hash::of),
    }
}

fn check_replacement(
    old_repos: &[&str],
    new_repos: &[&str],
    merged: bool,
    exclude_old: bool,
    replace: bool,
) {
    let dir = laft_test::tempdir();
    let local = Local::of(dir.path());
    let old_meta = meta("mesa");
    let mut new_meta = old_meta.clone();
    new_meta.summary.push_str(" (rebuilt)");
    let (old, old_id) = sourced_package(&old_meta, &dir.path().join("old"), old_repos, b"old");
    let (new, new_id) = sourced_package(&new_meta, &dir.path().join("new"), new_repos, b"new");
    assert_ne!(old_id, new_id);
    let mut publication = publication();
    local
        .add(std::slice::from_ref(&old), &[], &publication)
        .expect("old build published");
    if exclude_old {
        publication.masked_overlays.insert(old_id);
    }
    let first = fs::read(local.snapshot(1)).unwrap();
    let result = local.add(
        &[new],
        &[expected(&new_meta, merged.then_some(b"new"))],
        &publication,
    );
    if replace {
        assert_eq!(result.expect("the build replaces the old entry").added, 1);
        let bytes = fs::read(local.entry()).unwrap();
        let signature = Signature::decode(&fs::read(signed(&local.entry())).unwrap()).unwrap();
        assert!(local.public_key().unwrap().verifies(&bytes, &signature));
        let index = Index::decode(&bytes).unwrap();
        assert_eq!(index.generation, 2);
        assert_eq!(index.packages.len(), 1);
        assert_eq!(index.packages[0].id, new_id);
    } else {
        let failure = result.expect_err("the build needs a new revision");
        assert!(failure.message.contains("publish a new revision instead"));
        assert_eq!(fs::read(local.entry()).unwrap(), first);
        assert!(!local.pool(new_id).exists());
    }
    assert_eq!(
        fs::read(local.pool(old_id)).unwrap(),
        fs::read(old.path).unwrap()
    );
    assert_eq!(fs::read(local.snapshot(1)).unwrap(), first);
}

#[test]
fn an_overlay_build_replaces_an_earlier_overlay_without_removing_its_pool_file() {
    check_replacement(&["core", "mine"], &["core", "mine"], true, false, true);
}

#[test]
fn an_overlay_build_can_replace_an_ordinary_build() {
    check_replacement(&["core"], &["core", "mine"], true, false, true);
}

#[test]
fn an_ordinary_build_can_replace_an_excluded_overlay_build() {
    check_replacement(&["core", "mine"], &["core"], false, true, true);
}

#[test]
fn a_build_from_a_disabled_repo_still_requires_a_new_revision() {
    check_replacement(&["disabled"], &["core"], false, true, false);
}

#[test]
fn ordinary_builds_cannot_replace_one_another() {
    check_replacement(&["core"], &["core"], false, false, false);
}

#[test]
fn changed_overlay_inputs_refresh_buildinfo_for_the_same_store_id() {
    let dir = laft_test::tempdir();
    let local = Local::of(dir.path());
    let meta = meta("mesa");
    let (old, id) = sourced_package(&meta, &dir.path().join("old"), &["mine"], b"old");
    let (new, same_id) = sourced_package(&meta, &dir.path().join("new"), &["mine"], b"new");
    assert_eq!(id, same_id);
    local
        .add(&[old], &[], &Publication::default())
        .expect("old build published");
    let before = fs::read(local.entry()).unwrap();
    let new_info = fs::read(&new.buildinfo).unwrap();
    assert_eq!(
        local
            .add(&[new], &[expected(&meta, Some(b"new"))], &publication())
            .expect("buildinfo refreshed")
            .added,
        0
    );
    assert_eq!(fs::read(local.entry()).unwrap(), before);
    assert_eq!(
        fs::read(local.repo.join(format!("buildinfo/{id}.json"))).unwrap(),
        new_info
    );
}

#[test]
fn only_a_new_build_refreshes_overlay_identity_for_the_same_store_id() {
    let dir = laft_test::tempdir();
    let local = Local::of(dir.path());
    let meta = meta("mesa");
    let (mut old, id) = sourced_package(&meta, &dir.path().join("old"), &["mine"], b"same inputs");
    let (new, same_id) = sourced_package(&meta, &dir.path().join("new"), &["mine"], b"same inputs");
    assert_eq!(id, same_id);
    let mut info = Buildinfo::from_json(&fs::read(&new.buildinfo).unwrap()).unwrap();
    info.recipe_repos[0].overlay = Some(laft_build::OverlayIdentity::Tree {
        blake3: Blake3Hash::of(b"captured tree"),
    });
    info.recipe_repos[0].dirty = false;
    let new_info = info.to_json();
    fs::write(&new.buildinfo, &new_info).unwrap();
    local
        .add(std::slice::from_ref(&old), &[], &publication())
        .unwrap();
    let index = fs::read(local.entry()).unwrap();
    let route = [expected(&meta, Some(b"same inputs"))];
    local.add(&[new], &route, &publication()).unwrap();
    assert_eq!(fs::read(local.buildinfo_path(id)).unwrap(), new_info);
    old.built_now = false;
    local.add(&[old], &route, &publication()).unwrap();
    assert_eq!(fs::read(local.buildinfo_path(id)).unwrap(), new_info);
    assert_eq!(fs::read(local.entry()).unwrap(), index);
}

#[test]
fn conflicting_results_in_one_batch_do_not_write_pool_files() {
    let dir = laft_test::tempdir();
    let local = Local::of(dir.path());
    let mut meta = meta("mesa");
    let (first, id) = sourced_package(&meta, &dir.path().join("first"), &["mine"], b"first");
    meta.summary.push_str(" (rebuilt)");
    let (second, other) = sourced_package(&meta, &dir.path().join("second"), &["mine"], b"second");
    local
        .add(&[first, second], &[], &Publication::default())
        .expect_err("one result per identity");
    assert!(!local.pool(id).exists());
    assert!(!local.pool(other).exists());
    assert!(local.index().unwrap().is_none());
}

#[test]
fn overlay_provenance_alone_cannot_replace_an_ordinary_build() {
    check_replacement(&["core"], &["core", "mine"], false, false, false);
}

#[test]
fn an_ordinary_build_cannot_replace_an_overlay_that_was_not_excluded() {
    check_replacement(&["core", "mine"], &["core"], false, false, false);
}

#[test]
fn mismatched_merged_recipe_inputs_cannot_publish() {
    let dir = laft_test::tempdir();
    let local = Local::of(dir.path());
    let meta = meta("mesa");
    let (new, id) = sourced_package(
        &meta,
        &dir.path().join("new"),
        &["mine"],
        b"previous inputs",
    );
    let error = local
        .add(
            &[new],
            &[expected(&meta, Some(b"new inputs"))],
            &publication(),
        )
        .unwrap_err();
    assert!(
        error
            .message
            .contains("does not describe the merged recipe")
    );
    assert!(!local.pool(id).exists());
    assert!(local.index().unwrap().is_none());
}

#[test]
fn relisting_a_retained_store_id_preserves_its_pool_digest() {
    let dir = laft_test::tempdir();
    let local = Local::of(dir.path());
    let meta = meta("mesa");
    let mut overlay = meta.clone();
    overlay.summary.push_str(" (overlay)");
    let ordinary = dir.path().join("ordinary");
    let (first, id) = sourced_package(&meta, &ordinary, &["core"], b"ordinary");
    let (second, overlay_id) =
        sourced_package(&overlay, &dir.path().join("overlay"), &["mine"], b"overlay");
    let mut policy = publication();
    local
        .add(std::slice::from_ref(&first), &[], &policy)
        .unwrap();
    let first_bytes = fs::read(local.pool(id)).unwrap();
    local
        .add(&[second], &[expected(&overlay, Some(b"overlay"))], &policy)
        .unwrap();
    policy.masked_overlays.insert(overlay_id);
    let (file, _, same_id) = write_package_encoded(&meta, &ordinary, Compression::PUBLISH);
    assert_eq!(same_id, id);
    assert_ne!(fs::read(file).unwrap(), first_bytes);
    let mut info = Buildinfo::from_json(&fs::read(&first.buildinfo).unwrap()).unwrap();
    info.recipe_repos.push(laft_build::RepoState {
        name: "core".parse().unwrap(),
        commit: None,
        dirty: true,
        overlay: None,
    });
    fs::write(&first.buildinfo, info.to_json()).unwrap();
    local
        .add(&[first], &[expected(&meta, None)], &policy)
        .unwrap();
    let latest = local.index().unwrap().unwrap();
    assert_eq!(latest.generation, 3);
    let original = Index::decode(&fs::read(local.snapshot(1)).unwrap()).unwrap();
    assert_eq!(latest.packages, original.packages);
    assert_eq!(fs::read(local.pool(id)).unwrap(), first_bytes);
}

#[test]
fn a_masked_id_without_verified_overlay_buildinfo_is_not_replaceable() {
    let dir = laft_test::tempdir();
    let local = Local::of(dir.path());
    let mut meta = meta("mesa");
    let (first, first_id) =
        sourced_package(&meta, &dir.path().join("first"), &["mine"], b"overlay");
    meta.summary.push_str(" (ordinary)");
    let (second, second_id) =
        sourced_package(&meta, &dir.path().join("second"), &["core"], b"ordinary");
    let mut policy = publication();
    local.add(&[first], &[], &policy).unwrap();
    policy.masked_overlays.insert(first_id);
    let prev = local.buildinfo_path(first_id);
    let mut info = Buildinfo::from_json(&fs::read(&prev).unwrap()).unwrap();
    info.outputs[0].id = second_id;
    fs::write(prev, info.to_json()).unwrap();
    let error = local
        .add(&[second], &[expected(&meta, None)], &policy)
        .unwrap_err();
    assert!(error.message.contains("publish a new revision instead"));
    assert_eq!(local.index().unwrap().unwrap().packages[0].id, first_id);
    assert!(!local.pool(second_id).exists());
}

#[test]
fn retained_provenance_requires_a_bounded_published_sidecar_for_the_exact_output() {
    let dir = laft_test::tempdir();
    let local = Local::of(dir.path());
    let (file, id) = sourced_package(&meta("mesa"), &dir.path().join("out"), &["mine"], b"recipe");
    let policy = publication();
    local.add(&[file], &[], &policy).unwrap();
    let entry = local.index().unwrap().unwrap().packages.remove(0);
    let path = local.buildinfo_path(id);
    let published = fs::read(&path).unwrap();
    let checked = || local.overlay_buildinfo(&entry.meta, id, &policy.repo_names);
    assert!(checked().is_some());

    let info = Buildinfo::from_json(&published).unwrap();
    let mut legacy = info.clone();
    legacy.recipe_inputs = None;
    fs::write(&path, legacy.to_json()).unwrap();
    assert!(
        checked().unwrap().recipe_inputs.is_none(),
        "old evidence may classify provenance, not eligibility"
    );

    let mut wrong_id = info.clone();
    wrong_id.outputs[0].id = StoreId::from_manifest_hash(&Blake3Hash::of(b"different"));
    let mut wrong_origin = info.clone();
    wrong_origin.package.name = "different".parse().unwrap();
    let mut wrong_variant = info.clone();
    wrong_variant.package.variant = Variant::Static;
    let mut disabled = info;
    disabled.recipe_repos[0].name = "disabled".parse().unwrap();
    for other in [wrong_id, wrong_origin, wrong_variant, disabled] {
        fs::write(&path, other.to_json()).unwrap();
        assert!(checked().is_none());
    }
    fs::File::create(&path)
        .unwrap()
        .set_len(BUILDINFO_MAX_BYTES + 1)
        .unwrap();
    assert!(checked().is_none());
    fs::remove_file(&path).unwrap();
    assert!(checked().is_none());
    let elsewhere = dir.path().join("elsewhere.json");
    fs::write(&elsewhere, &published).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
    assert!(checked().is_none());
}
