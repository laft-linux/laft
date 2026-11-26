//! Renewal of signed indexes without rebuilding their package lists.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use laft_core::{Blake3Hash, OptionValue, Timestamp, to_canonical_json};
use laft_index::{
    Defaults, ErrorKind, Index, IndexComment, IndexState, KeysFetch, OptionDecl, OptionType,
    ProfileMember, RecipeSnapshot, Repo, Signature, Yank,
};
use laft_pkg::Arch;
use serde_json::{Value, json};
use support::{DAY, HOUR, T0, at, fails, fixture, keygen, ok, pkg, public, run, s};

fn index(arch: Arch, profile: Option<&str>, offset: u64) -> Index {
    Index {
        format: Index::FORMAT,
        repo: "core".parse().expect("valid test name"),
        channel: "current".parse().expect("valid test name"),
        arch,
        generation: T0 + offset,
        timestamp: Timestamp::from_secs(T0 + offset),
        expires: Timestamp::from_secs(T0 + offset + 14 * DAY),
        defaults: Defaults::default(),
        packages: vec![],
        yanked: vec![],
        options: BTreeMap::new(),
        recipes: None,
        profile: profile.map(|name| ProfileMember {
            name: name.to_owned(),
            values: BTreeMap::new(),
        }),
    }
}

fn entry_path(repo: &Path, index: &Index) -> PathBuf {
    let base = repo.join(format!("channels/{}/{}", index.channel, index.arch));
    match &index.profile {
        Some(profile) => base.join(format!("profiles/{}/index.json.zst", profile.name)),
        None => base.join("index.json.zst"),
    }
}

fn signature_path(path: &Path) -> PathBuf {
    path.with_extension("zst.minisig")
}

fn sign(key: &Path, bytes: &[u8], comment: &str) -> Vec<u8> {
    let boxed = minisign::SecretKeyBox::from_string(
        &fs::read_to_string(key).expect("the generated secret key is readable"),
    )
    .expect("keygen wrote a valid secret key");
    let secret =
        minisign::SecretKey::from_unencrypted_box(boxed).expect("the generated key is unencrypted");
    let public =
        minisign::PublicKey::from_secret_key(&secret).expect("the generated key has a public key");
    minisign::sign(Some(&public), &secret, bytes, Some(comment), None)
        .expect("the temporary fixture is usable")
        .into_string()
        .into_bytes()
}

fn install_bytes(repo: &Path, key: &Path, index: &Index, bytes: &[u8]) {
    let entry = entry_path(repo, index);
    let snapshots = entry
        .parent()
        .expect("index paths have a parent")
        .join("snapshots");
    fs::create_dir_all(&snapshots).expect("the temporary fixture is usable");
    let snapshot = snapshots.join(format!("{}.json.zst", index.generation));
    let signature = sign(key, bytes, &index.comment().to_string());
    for path in [&entry, &snapshot] {
        fs::write(path, bytes).expect("the temporary fixture is usable");
        fs::write(signature_path(path), &signature).expect("the temporary fixture is usable");
    }
}

fn install(repo: &Path, key: &Path, index: &Index) {
    install_bytes(
        repo,
        key,
        index,
        &index.encode().expect("test indexes are valid"),
    );
}

fn install_json(repo: &Path, key: &Path, index: &Index, value: &Value) {
    let json = to_canonical_json(value).expect("fixture JSON canonicalizes");
    let bytes =
        zstd::stream::encode_all(json.as_slice(), 1).expect("the temporary fixture is usable");
    install_bytes(repo, key, index, &bytes);
}

fn read_json(path: &Path) -> Value {
    let bytes = fs::read(path).expect("the temporary fixture is usable");
    let json = zstd::stream::decode_all(bytes.as_slice()).expect("the temporary fixture is usable");
    serde_json::from_slice(&json).expect("indexes contain JSON")
}

fn args<'a>(repo: &'a Path, key: &'a Path, now: &'a str) -> Vec<&'a str> {
    vec![
        "resign",
        "--repo",
        s(repo),
        "--channel",
        "current",
        "--key",
        s(key),
        "--now",
        now,
    ]
}

fn json_output(args: &[&str]) -> Vec<Value> {
    let mut args = args.to_vec();
    args.push("--json");
    serde_json::from_str(&ok(&args)).expect("resign --json prints an array")
}

fn expected_result(index: &Index, action: &str, generation: u64, expires: u64) -> Value {
    json!({
        "channel": index.channel,
        "arch": index.arch,
        "profile": index.profile.as_ref().map(|profile| &profile.name),
        "action": action,
        "previous_generation": index.generation,
        "generation": generation,
        "expires": Timestamp::from_secs(expires),
    })
}

#[derive(Debug, PartialEq, Eq)]
struct FileState {
    bytes: Option<Vec<u8>>,
    modified: SystemTime,
}

fn tree(root: &Path) -> BTreeMap<PathBuf, FileState> {
    fn visit(root: &Path, dir: &Path, files: &mut BTreeMap<PathBuf, FileState>) {
        for entry in fs::read_dir(dir).expect("the temporary fixture is usable") {
            let path = entry
                .expect("temporary directory entries are readable")
                .path();
            let metadata = fs::metadata(&path).expect("the temporary fixture is usable");
            files.insert(
                path.strip_prefix(root)
                    .expect("visited paths are within the fixture")
                    .to_owned(),
                FileState {
                    bytes: metadata
                        .is_file()
                        .then(|| fs::read(&path).expect("the temporary fixture is usable")),
                    modified: metadata
                        .modified()
                        .expect("fixture modification times are available"),
                },
            );
            if metadata.is_dir() {
                visit(root, &path, files);
            }
        }
    }
    let mut files = BTreeMap::new();
    visit(root, root, &mut files);
    files
}

fn assert_signed_snapshot(repo: &Path, key: &Path, index: &Index) {
    let entry = entry_path(repo, index);
    let bytes = fs::read(&entry).expect("the temporary fixture is usable");
    let signature_bytes =
        fs::read(signature_path(&entry)).expect("the temporary fixture is usable");
    let signature = Signature::decode(&signature_bytes).expect("the signature is valid minisign");
    assert!(public(key).verifies(&bytes, &signature));
    assert_eq!(
        signature
            .trusted_comment()
            .parse::<IndexComment>()
            .expect("the signature has an index comment"),
        index.comment()
    );
    let snapshot = entry
        .parent()
        .expect("the temporary fixture is usable")
        .join(format!("snapshots/{}.json.zst", index.generation));
    assert_eq!(
        fs::read(&snapshot).expect("the temporary fixture is usable"),
        bytes
    );
    assert_eq!(
        fs::read(signature_path(&snapshot)).expect("the temporary fixture is usable"),
        signature_bytes
    );
}

fn rich_fixture(root: &Path, repo: &Path, key: &Path) -> Index {
    let out = root.join("out");
    let available = pkg("hello", "1.0")
        .option("tool", OptionValue::TRUE)
        .alternative("hello", &["usr/bin/hello"])
        .provides("pc:hello=1.0")
        .file("usr/bin/hello", "hello")
        .write(&out);
    let withdrawn = support::entry(&pkg("hello", "0.9").write(&out));
    let archive = b"unchanged recipe archive";
    let hash = Blake3Hash::of(archive);
    let index = fixture(repo, "current", 0, &[available], |index| {
        index.yanked.push(Yank {
            id: withdrawn.id,
            name: withdrawn.meta.name,
            version: withdrawn.meta.version,
            rev: withdrawn.meta.rev,
            variant: withdrawn.meta.variant,
            options: withdrawn.meta.options,
            reason: "broken old build".to_owned(),
            time: Timestamp::from_secs(T0 - DAY),
        });
        index.defaults.alternatives.insert(
            "hello".parse().expect("valid test name"),
            "hello".parse().expect("valid test name"),
        );
        index.defaults.providers.insert(
            "pc:hello".to_owned(),
            "hello".parse().expect("valid test name"),
        );
        index.options.insert(
            "hello".parse().expect("valid test name"),
            vec![OptionDecl {
                name: "tool".to_owned(),
                kind: OptionType::Bool("bool".to_owned()),
                default: OptionValue::TRUE,
                doc: "Build the tool.".to_owned(),
            }],
        );
        index.recipes = Some(RecipeSnapshot {
            file: format!("recipes/{hash}.tar.zst"),
            size: archive.len() as u64,
            blake3: hash,
        });
    });
    fs::create_dir_all(repo.join("recipes")).expect("the temporary fixture is usable");
    fs::write(
        repo.join(
            &index
                .recipes
                .as_ref()
                .expect("the fixture records recipes")
                .file,
        ),
        archive,
    )
    .expect("the temporary fixture is usable");
    install(repo, key, &index);
    index
}

#[test]
fn renewal_preserves_packages_defaults_recipes_options_and_old_yanks() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let original = rich_fixture(dir.path(), &repo, &key);
    let entry = entry_path(&repo, &original);
    let pool = tree(&repo.join("pool"));
    let buildinfo = tree(&repo.join("buildinfo"));
    let recipes = tree(&repo.join("recipes"));
    let previous_bytes = fs::read(&entry).unwrap();
    let previous_signature = fs::read(signature_path(&entry)).unwrap();
    let mut expected = serde_json::to_value(&original).unwrap();
    let offset = 120 * DAY;
    let generation = T0 + offset;
    expected["generation"] = json!(generation);
    expected["timestamp"] = json!(Timestamp::from_secs(generation));
    expected["expires"] = json!(Timestamp::from_secs(generation + 14 * DAY));

    let output = json_output(&args(&repo, &key, &at(offset)));
    assert_eq!(
        output,
        [expected_result(
            &original,
            "resigned",
            generation,
            generation + 14 * DAY
        )]
    );
    assert_eq!(read_json(&entry), expected);
    let renewed = Index::decode(&fs::read(&entry).unwrap()).unwrap();
    assert_eq!(
        renewed.yanked, original.yanked,
        "renewal never prunes old yanks"
    );
    assert_signed_snapshot(&repo, &key, &renewed);
    assert_eq!(tree(&repo.join("pool")), pool);
    assert_eq!(tree(&repo.join("buildinfo")), buildinfo);
    assert_eq!(tree(&repo.join("recipes")), recipes);
    let old_snapshot = entry
        .parent()
        .unwrap()
        .join(format!("snapshots/{T0}.json.zst"));
    assert_eq!(fs::read(&old_snapshot).unwrap(), previous_bytes);
    assert_eq!(
        fs::read(signature_path(&old_snapshot)).unwrap(),
        previous_signature
    );
}

#[test]
fn renewal_preserves_unknown_members_at_every_nesting_level() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let mut original = rich_fixture(dir.path(), &repo, &key);
    original.profile = Some(ProfileMember {
        name: "minimal".to_owned(),
        values: BTreeMap::from([(
            "hello".parse().unwrap(),
            BTreeMap::from([("tool".to_owned(), OptionValue::TRUE)]),
        )]),
    });
    let mut value = serde_json::to_value(&original).unwrap();
    let extension = json!({"nested": [null, true, {"version": 2, "label": "future"}]});
    value["future"] = extension.clone();
    value["defaults"]["future"] = extension.clone();
    value["packages"][0]["future"] = extension.clone();
    value["yanked"][0]["future"] = extension.clone();
    value["recipes"]["future"] = extension.clone();
    value["options"]["hello"][0]["future"] = extension.clone();
    value["profile"]["future"] = extension;
    install_json(&repo, &key, &original, &value);
    let entry = entry_path(&repo, &original);
    assert!(Index::decode(&fs::read(&entry).unwrap()).is_err());
    let generation = T0 + HOUR;
    let now = at(HOUR);
    let mut command = args(&repo, &key, &now);
    command.extend(["--expires-in", "7d"]);
    ok(&command);
    value["generation"] = json!(generation);
    value["timestamp"] = json!(Timestamp::from_secs(generation));
    value["expires"] = json!(Timestamp::from_secs(generation + 7 * DAY));
    assert_eq!(read_json(&entry), value);
    let bytes = fs::read(&entry).unwrap();
    let signature = Signature::decode(&fs::read(signature_path(&entry)).unwrap()).unwrap();
    assert!(public(&key).verifies(&bytes, &signature));
    let mut renewed = original;
    renewed.generation = generation;
    assert_signed_snapshot(&repo, &key, &renewed);
}

#[test]
fn omitted_architecture_renews_every_architecture_and_profile() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let mut originals = vec![];
    for arch in [Arch::X86_64V3, Arch::Any] {
        for profile in [None, Some("minimal"), Some("server")] {
            let original = index(arch, profile, 0);
            install(&repo, &key, &original);
            originals.push(original);
        }
    }
    let output = json_output(&args(&repo, &key, &at(HOUR)));
    assert_eq!(output.len(), originals.len());
    for original in originals {
        let expected = expected_result(&original, "resigned", T0 + HOUR, T0 + HOUR + 14 * DAY);
        assert!(
            output.contains(&expected),
            "missing {expected} in {output:?}"
        );
        let renewed = Index::decode(&fs::read(entry_path(&repo, &original)).unwrap()).unwrap();
        assert_eq!(renewed.profile, original.profile);
        assert_eq!(renewed.arch, original.arch);
        assert_eq!(renewed.generation, T0 + HOUR);
        assert_signed_snapshot(&repo, &key, &renewed);
    }
}

#[test]
fn explicit_architecture_includes_its_profiles_and_leaves_other_targets_alone() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let other = index(Arch::Any, Some("server"), 0);
    install(&repo, &key, &other);
    let other_tree = tree(entry_path(&repo, &other).parent().unwrap());
    let mut testing = index(Arch::X86_64V3, None, 0);
    testing.channel = "testing".parse().unwrap();
    install(&repo, &key, &testing);
    let testing_tree = tree(&repo.join("channels/testing"));
    for profile in [None, Some("minimal")] {
        install(&repo, &key, &index(Arch::X86_64V3, profile, 0));
    }
    let now = at(HOUR);
    let mut command = args(&repo, &key, &now);
    command.extend(["--arch", "x86_64-v3"]);
    let output = json_output(&command);
    assert_eq!(output.len(), 2);
    assert!(output.iter().all(|item| item["arch"] == "x86_64-v3"));
    assert!(output.iter().any(|item| item["profile"] == "minimal"));
    assert!(output.iter().any(|item| item["profile"].is_null()));
    assert_eq!(
        tree(entry_path(&repo, &other).parent().unwrap()),
        other_tree
    );
    assert_eq!(tree(&repo.join("channels/testing")), testing_tree);
}

#[test]
fn expiry_window_skips_without_touching_any_repository_file() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let original = index(Arch::X86_64V3, None, 0);
    install(&repo, &key, &original);
    let before = tree(&repo);
    let now = at(DAY);
    let mut command = args(&repo, &key, &now);
    command.extend(["--if-expires-within", "2d", "--keep-snapshots", "1"]);
    let output = json_output(&command);
    assert_eq!(
        output,
        [expected_result(&original, "skipped", T0, T0 + 14 * DAY)]
    );
    assert_eq!(tree(&repo), before);
}

#[test]
fn expiry_equal_to_the_window_is_renewed_while_later_expiry_is_skipped() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let boundary = index(Arch::X86_64V3, None, 0);
    let mut later = index(Arch::X86_64V3, Some("minimal"), 0);
    later.expires = Timestamp::from_secs(T0 + 14 * DAY + 1);
    install(&repo, &key, &boundary);
    install(&repo, &key, &later);
    let later_before = tree(entry_path(&repo, &later).parent().unwrap());
    let now = at(12 * DAY);
    let mut command = args(&repo, &key, &now);
    command.extend(["--if-expires-within", "2d"]);
    let output = json_output(&command);
    assert_eq!(output.len(), 2);
    assert!(output.contains(&expected_result(
        &boundary,
        "resigned",
        T0 + 12 * DAY,
        T0 + 26 * DAY
    )));
    assert!(output.contains(&expected_result(&later, "skipped", T0, T0 + 14 * DAY + 1)));
    assert_eq!(
        tree(entry_path(&repo, &later).parent().unwrap()),
        later_before
    );
}

#[test]
fn tampered_or_unsigned_indexes_are_rejected_before_any_target_is_written() {
    for damage in ["bytes", "signature", "missing"] {
        let dir = laft_test::tempdir();
        let repo = dir.path().join("repo");
        let key = keygen(dir.path(), "online");
        let good = index(Arch::X86_64V3, None, 0);
        let bad = index(Arch::X86_64V3, Some("zz_last"), 0);
        install(&repo, &key, &good);
        install(&repo, &key, &bad);
        let entry = entry_path(&repo, &bad);
        match damage {
            "bytes" => {
                let mut value = read_json(&entry);
                value["expires"] = json!(Timestamp::from_secs(T0 + DAY));
                let json = to_canonical_json(&value).unwrap();
                fs::write(
                    &entry,
                    zstd::stream::encode_all(json.as_slice(), 1).unwrap(),
                )
                .unwrap();
            }
            "signature" => {
                let other = keygen(dir.path(), "other");
                let bytes = fs::read(&entry).unwrap();
                fs::write(
                    signature_path(&entry),
                    sign(&other, &bytes, &bad.comment().to_string()),
                )
                .unwrap();
            }
            "missing" => fs::remove_file(signature_path(&entry)).unwrap(),
            _ => unreachable!(),
        }
        let before = tree(&repo);
        fails(&args(&repo, &key, &at(HOUR)));
        assert_eq!(tree(&repo), before, "damage: {damage}");
    }
}

#[test]
fn generation_must_increase_for_every_selected_target() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    install(&repo, &key, &index(Arch::X86_64V3, None, 0));
    install(
        &repo,
        &key,
        &index(Arch::X86_64V3, Some("zz_last"), 2 * HOUR),
    );
    let before = tree(&repo);
    for offset in [HOUR, 2 * HOUR] {
        fails(&args(&repo, &key, &at(offset)));
        assert_eq!(tree(&repo), before);
    }
}

#[test]
fn malformed_generation_and_expiry_are_rejected_without_writes() {
    for (field, invalid) in [
        ("generation", json!(-1)),
        ("generation", json!(1.5)),
        ("generation", json!("1761652800")),
        ("generation", json!(null)),
        ("generation", json!((1_u64 << 53) + 2)),
        ("expires", json!("not a timestamp")),
        ("expires", json!(Timestamp::from_secs(T0))),
        ("expires", json!(Timestamp::from_secs(T0 + 31 * DAY))),
    ] {
        let dir = laft_test::tempdir();
        let repo = dir.path().join("repo");
        let key = keygen(dir.path(), "online");
        install(&repo, &key, &index(Arch::X86_64V3, None, 0));
        let bad = index(Arch::X86_64V3, Some("zz_last"), 0);
        let mut value = serde_json::to_value(&bad).unwrap();
        value[field] = invalid.clone();
        install_json(&repo, &key, &bad, &value);
        let before = tree(&repo);
        fails(&args(&repo, &key, &at(HOUR)));
        assert_eq!(tree(&repo), before, "{field}: {invalid}");
    }
}

#[test]
fn invalid_renewal_validity_is_rejected_without_writes() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    install(&repo, &key, &index(Arch::X86_64V3, None, 0));
    ok(&args(&repo, &key, &at(HOUR)));
    let before = tree(&repo);
    let now = at(2 * HOUR);
    for duration in ["0d", "31d", "garbage"] {
        let mut command = args(&repo, &key, &now);
        command.extend(["--expires-in", duration]);
        assert!(!run(&command).status.success(), "accepted {duration}");
        assert_eq!(tree(&repo), before);
    }
}

fn add_online(repo: &Path, root: &Path, online: &Path, not_after: u64) {
    ok(&[
        "keys",
        "add",
        "--repo",
        s(repo),
        "--name",
        "core",
        "--public",
        s(&online.with_extension("pub")),
        "--not-before",
        &at(0),
        "--not-after",
        &at(not_after),
        "--key",
        s(root),
    ]);
}

#[test]
fn root_signed_keys_require_an_explicit_authenticating_root_key() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let root = keygen(dir.path(), "root");
    let wrong = keygen(dir.path(), "wrong");
    let online = keygen(dir.path(), "online");
    add_online(&repo, &root, &online, 365 * DAY);
    install(&repo, &online, &index(Arch::X86_64V3, None, 0));
    let before = tree(&repo);
    let now = at(HOUR);
    fails(&args(&repo, &online, &now));
    assert_eq!(tree(&repo), before);
    let mut command = args(&repo, &online, &now);
    let wrong_public = wrong.with_extension("pub");
    command.extend(["--root-key", s(&wrong_public)]);
    fails(&command);
    assert_eq!(tree(&repo), before);
    let root_public = root.with_extension("pub");
    let mut command = args(&repo, &online, &now);
    command.extend(["--root-key", s(&root_public)]);
    ok(&command);
    let renewed =
        Index::decode(&fs::read(entry_path(&repo, &index(Arch::X86_64V3, None, 0))).unwrap())
            .unwrap();
    assert_eq!(renewed.generation, T0 + HOUR);
    assert_signed_snapshot(&repo, &online, &renewed);
}

#[test]
fn modified_keys_json_cannot_authorize_a_renewal() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let root = keygen(dir.path(), "root");
    let online = keygen(dir.path(), "online");
    add_online(&repo, &root, &online, 365 * DAY);
    install(&repo, &online, &index(Arch::X86_64V3, None, 0));
    let mut keys: Value =
        serde_json::from_slice(&fs::read(repo.join("keys.json")).unwrap()).unwrap();
    keys["version"] = json!(keys["version"].as_u64().unwrap() + 1);
    fs::write(repo.join("keys.json"), to_canonical_json(&keys).unwrap()).unwrap();
    let before = tree(&repo);
    let now = at(HOUR);
    let root_public = root.with_extension("pub");
    let mut command = args(&repo, &online, &now);
    command.extend(["--root-key", s(&root_public)]);
    fails(&command);
    assert_eq!(tree(&repo), before);
}

#[test]
fn rotation_verifies_the_old_online_key_and_signs_with_the_new_one() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let root = keygen(dir.path(), "root");
    let old = keygen(dir.path(), "old");
    let new = keygen(dir.path(), "new");
    add_online(&repo, &root, &old, DAY);
    add_online(&repo, &root, &new, 365 * DAY);
    let original = index(Arch::X86_64V3, None, 0);
    install(&repo, &old, &original);
    let keys_before = fs::read(repo.join("keys.json")).unwrap();
    let now = at(2 * DAY);
    let root_public = root.with_extension("pub");
    let mut command = args(&repo, &new, &now);
    command.extend(["--root-key", s(&root_public)]);
    ok(&command);
    let renewed = Index::decode(&fs::read(entry_path(&repo, &original)).unwrap()).unwrap();
    assert_eq!(renewed.generation, T0 + 2 * DAY);
    assert_signed_snapshot(&repo, &new, &renewed);
    assert_eq!(fs::read(repo.join("keys.json")).unwrap(), keys_before);
    let old_snapshot = entry_path(&repo, &original)
        .parent()
        .unwrap()
        .join(format!("snapshots/{T0}.json.zst"));
    let signature = Signature::decode(&fs::read(signature_path(&old_snapshot)).unwrap()).unwrap();
    assert!(public(&old).verifies(&fs::read(old_snapshot).unwrap(), &signature));
}

#[test]
fn an_online_key_outside_its_signing_window_cannot_renew() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let root = keygen(dir.path(), "root");
    let online = keygen(dir.path(), "online");
    add_online(&repo, &root, &online, DAY);
    install(&repo, &online, &index(Arch::X86_64V3, None, 0));
    let before = tree(&repo);
    let now = at(2 * DAY);
    let root_public = root.with_extension("pub");
    let mut command = args(&repo, &online, &now);
    command.extend(["--root-key", s(&root_public)]);
    fails(&command);
    assert_eq!(tree(&repo), before);
}

#[test]
fn client_accepts_the_renewal_and_rejects_the_previous_generation_as_rollback() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let original = index(Arch::X86_64V3, None, 0);
    install(&repo, &key, &original);
    let entry = entry_path(&repo, &original);
    let old_bytes = fs::read(&entry).unwrap();
    let old_signature = fs::read(signature_path(&entry)).unwrap();
    let state = IndexState::new(dir.path().join("state"));
    let config = Repo {
        name: original.repo.clone(),
        channel: original.channel.clone(),
        profile: None,
        arch: original.arch,
        key: public(&key),
        keys: vec![],
    };
    let trust = state.accept_keys(&config, KeysFetch::NotFound).unwrap();
    state
        .accept_index(
            &config,
            &trust,
            &old_bytes,
            &old_signature,
            Timestamp::from_secs(T0),
            false,
        )
        .unwrap();
    ok(&args(&repo, &key, &at(20 * DAY)));
    let renewed_bytes = fs::read(&entry).unwrap();
    let renewed_signature = fs::read(signature_path(&entry)).unwrap();
    let now = Timestamp::from_secs(T0 + 20 * DAY + HOUR);
    let accepted = state
        .accept_index(
            &config,
            &trust,
            &renewed_bytes,
            &renewed_signature,
            now,
            false,
        )
        .unwrap();
    assert_eq!(accepted.index.generation, T0 + 20 * DAY);
    assert!(!accepted.expired);
    let error = state
        .accept_index(&config, &trust, &old_bytes, &old_signature, now, false)
        .unwrap_err();
    assert!(
        matches!(error.kind(), ErrorKind::Rollback { generation: T0, accepted, .. } if *accepted == T0 + 20 * DAY),
        "{error}"
    );
}

#[test]
fn snapshot_signature_failure_leaves_the_previous_entry_point_intact() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let original = index(Arch::X86_64V3, None, 0);
    install(&repo, &key, &original);
    let entry = entry_path(&repo, &original);
    let before_bytes = fs::read(&entry).unwrap();
    let before_signature = fs::read(signature_path(&entry)).unwrap();
    let snapshot = entry
        .parent()
        .unwrap()
        .join(format!("snapshots/{}.json.zst", T0 + HOUR));
    fs::create_dir(signature_path(&snapshot)).unwrap();
    fs::write(
        signature_path(&snapshot).join("blocker"),
        b"cannot replace this directory with a signature",
    )
    .unwrap();
    fails(&args(&repo, &key, &at(HOUR)));
    assert_eq!(fs::read(&entry).unwrap(), before_bytes);
    assert_eq!(fs::read(signature_path(&entry)).unwrap(), before_signature);
    assert_signed_snapshot(&repo, &key, &original);
}

#[test]
fn snapshot_retention_removes_old_snapshot_and_signature_pairs() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let original = index(Arch::X86_64V3, None, 0);
    install(&repo, &key, &original);
    for hour in 1..=3 {
        let now = at(hour * HOUR);
        let mut command = args(&repo, &key, &now);
        command.extend(["--keep-snapshots", "2"]);
        ok(&command);
    }
    let snapshots = entry_path(&repo, &original)
        .parent()
        .unwrap()
        .join("snapshots");
    let mut names: Vec<_> = fs::read_dir(&snapshots)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    let mut expected = vec![];
    for hour in [2, 3] {
        expected.push(format!("{}.json.zst", T0 + hour * HOUR));
        expected.push(format!("{}.json.zst.minisig", T0 + hour * HOUR));
    }
    expected.sort();
    assert_eq!(names, expected);
    let renewed = Index::decode(&fs::read(entry_path(&repo, &original)).unwrap()).unwrap();
    assert_signed_snapshot(&repo, &key, &renewed);
}

#[test]
fn retained_snapshot_generations_prevent_reusing_an_older_signing_time() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let original = index(Arch::X86_64V3, None, 0);
    let newer = index(Arch::X86_64V3, None, 2 * HOUR);
    install(&repo, &key, &newer);
    install(&repo, &key, &original);
    let before = tree(&repo);
    for offset in [HOUR, 2 * HOUR] {
        fails(&args(&repo, &key, &at(offset)));
        assert_eq!(tree(&repo), before);
    }
    ok(&args(&repo, &key, &at(3 * HOUR)));
    let renewed = Index::decode(&fs::read(entry_path(&repo, &original)).unwrap()).unwrap();
    assert_eq!(renewed.generation, T0 + 3 * HOUR);
}

#[test]
fn a_window_skip_does_not_bypass_signature_verification() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let original = index(Arch::X86_64V3, None, 0);
    install(&repo, &key, &original);
    fs::remove_file(signature_path(&entry_path(&repo, &original))).unwrap();
    let before = tree(&repo);
    let now = at(HOUR);
    let mut command = args(&repo, &key, &now);
    command.extend(["--if-expires-within", "1d"]);
    fails(&command);
    assert_eq!(tree(&repo), before);
}

#[test]
fn revoked_keys_and_invalid_original_signing_windows_are_rejected() {
    for revoke in [false, true] {
        let dir = laft_test::tempdir();
        let repo = dir.path().join("repo");
        let root = keygen(dir.path(), "root");
        let online = keygen(dir.path(), "online");
        let next = keygen(dir.path(), "next");
        add_online(&repo, &root, &online, DAY);
        add_online(&repo, &root, &next, 365 * DAY);
        let original = index(Arch::X86_64V3, None, if revoke { 0 } else { 2 * DAY });
        install(&repo, &online, &original);
        if revoke {
            ok(&[
                "keys",
                "revoke",
                "--repo",
                s(&repo),
                "--key",
                s(&root),
                &public(&online).id().to_string(),
            ]);
        }
        let before = tree(&repo);
        let now = at(3 * DAY);
        let root_public = root.with_extension("pub");
        let mut command = args(&repo, &next, &now);
        command.extend(["--root-key", s(&root_public)]);
        fails(&command);
        assert_eq!(tree(&repo), before);
    }
}

#[test]
fn signed_identity_must_match_the_entry_point_location_and_repository() {
    for field in ["repo", "channel", "arch", "profile", "generation"] {
        let dir = laft_test::tempdir();
        let repo = dir.path().join("repo");
        let key = keygen(dir.path(), "online");
        let original = index(Arch::X86_64V3, None, 0);
        install(&repo, &key, &original);
        let mut different = original.clone();
        match field {
            "repo" => different.repo = "other".parse().unwrap(),
            "channel" => different.channel = "testing".parse().unwrap(),
            "arch" => different.arch = Arch::Any,
            "profile" => {
                different.profile = Some(ProfileMember {
                    name: "minimal".to_owned(),
                    values: BTreeMap::new(),
                })
            }
            "generation" => different.generation += HOUR,
            _ => unreachable!(),
        }
        let bytes = different.encode().unwrap();
        let entry = entry_path(&repo, &original);
        fs::write(&entry, &bytes).unwrap();
        fs::write(
            signature_path(&entry),
            sign(&key, &bytes, &original.comment().to_string()),
        )
        .unwrap();
        let before = tree(&repo);
        fails(&args(&repo, &key, &at(2 * HOUR)));
        assert_eq!(tree(&repo), before, "{field}");
    }
}

#[test]
fn unknown_nested_fractions_and_large_integers_are_refused_without_writes() {
    for number in [
        "0.1",
        "0.12345678901234567890123456789",
        "1.0",
        "1e0",
        "-0",
        "9007199254740993",
        "9007199254740994",
        "-9007199254740993",
        "18446744073709551616",
    ] {
        let dir = laft_test::tempdir();
        let repo = dir.path().join("repo");
        let key = keygen(dir.path(), "online");
        install(&repo, &key, &index(Arch::X86_64V3, None, 0));
        let bad = index(Arch::X86_64V3, Some("zz_last"), 0);
        let mut value = serde_json::to_value(&bad).unwrap();
        value["future"] = json!({"nested": [{"number": "RAW_NUMBER"}]});
        let json = serde_json::to_string(&value)
            .unwrap()
            .replace("\"RAW_NUMBER\"", number);
        let bytes = zstd::stream::encode_all(json.as_bytes(), 1).unwrap();
        install_bytes(&repo, &key, &bad, &bytes);
        let before = tree(&repo);
        let now = at(HOUR);
        let command = args(&repo, &key, &now);
        for skip in [false, true] {
            let mut command = command.clone();
            if skip {
                command.extend(["--if-expires-within", "1d"]);
            }
            let (_, error) = fails(&command);
            assert!(
                error.contains("integer JSON numbers between -2^53 and 2^53"),
                "{number}: {error}"
            );
            assert_eq!(tree(&repo), before, "number: {number}, skip: {skip}");
        }
    }
}

#[test]
fn unknown_nested_safe_integers_keep_their_exact_canonical_bytes() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    let original = index(Arch::X86_64V3, None, 0);
    let mut value = serde_json::to_value(&original).unwrap();
    value["future"] = json!({"nested": [
        -(1_i64 << 53), -(1_i64 << 53) + 1, -1, 0, 1,
        (1_i64 << 53) - 1, 1_i64 << 53,
    ]});
    install_json(&repo, &key, &original, &value);
    ok(&args(&repo, &key, &at(HOUR)));
    value["generation"] = json!(T0 + HOUR);
    value["timestamp"] = json!(Timestamp::from_secs(T0 + HOUR));
    value["expires"] = json!(Timestamp::from_secs(T0 + HOUR + 14 * DAY));
    let bytes = fs::read(entry_path(&repo, &original)).unwrap();
    let json = zstd::stream::decode_all(bytes.as_slice()).unwrap();
    assert_eq!(json, to_canonical_json(&value).unwrap());
}

#[test]
fn pruning_failure_warns_in_json_and_text_and_continues_publication() {
    for json in [false, true] {
        let dir = laft_test::tempdir();
        let repo = dir.path().join("repo");
        let key = keygen(dir.path(), "online");
        let base = index(Arch::X86_64V3, None, 0);
        let profile = index(Arch::X86_64V3, Some("minimal"), 0);
        install(&repo, &key, &base);
        install(&repo, &key, &profile);
        let old_signature = entry_path(&repo, &base)
            .parent()
            .unwrap()
            .join(format!("snapshots/{T0}.json.zst.minisig"));
        fs::remove_file(&old_signature).unwrap();
        fs::create_dir(&old_signature).unwrap();
        fs::write(old_signature.join("blocker"), b"cleanup must fail").unwrap();
        let now = at(HOUR);
        let mut command = args(&repo, &key, &now);
        command.extend(["--keep-snapshots", "1"]);
        if json {
            command.push("--json");
        }
        let result = run(&command);
        let stderr = String::from_utf8(result.stderr).unwrap();
        assert!(result.status.success(), "{stderr}");
        assert!(stderr.contains("warning: current/x86_64-v3"), "{stderr}");
        assert!(stderr.contains("snapshot pruning failed"), "{stderr}");
        assert!(stderr.contains(s(&old_signature)), "{stderr}");
        if json {
            let outcomes: Vec<Value> = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(outcomes.len(), 2);
            let warning = outcomes[0]["warnings"][0].as_str().unwrap();
            assert!(warning.contains("snapshot pruning failed"), "{warning}");
            assert!(warning.contains(s(&old_signature)), "{warning}");
            assert!(outcomes[1].get("warnings").is_none());
        }
        for original in [&base, &profile] {
            let renewed = Index::decode(&fs::read(entry_path(&repo, original)).unwrap()).unwrap();
            assert_eq!(renewed.generation, T0 + HOUR);
            assert_signed_snapshot(&repo, &key, &renewed);
        }
    }
}

#[test]
fn pruning_warning_is_printed_when_a_later_index_fails_publication() {
    for json in [false, true] {
        let dir = laft_test::tempdir();
        let repo = dir.path().join("repo");
        let key = keygen(dir.path(), "online");
        let base = index(Arch::X86_64V3, None, 0);
        let profile = index(Arch::X86_64V3, Some("minimal"), 0);
        install(&repo, &key, &base);
        install(&repo, &key, &profile);
        let old_signature = entry_path(&repo, &base)
            .parent()
            .unwrap()
            .join(format!("snapshots/{T0}.json.zst.minisig"));
        fs::remove_file(&old_signature).unwrap();
        fs::create_dir(&old_signature).unwrap();
        fs::write(old_signature.join("blocker"), b"cleanup must fail").unwrap();
        let blocker = entry_path(&repo, &profile)
            .parent()
            .unwrap()
            .join(".index.json.zst.tmp");
        fs::create_dir(&blocker).unwrap();
        let now = at(HOUR);
        let mut command = args(&repo, &key, &now);
        command.extend(["--keep-snapshots", "1"]);
        if json {
            command.push("--json");
        }
        let result = run(&command);
        let stderr = String::from_utf8(result.stderr).unwrap();
        assert!(!result.status.success(), "{stderr}");
        assert!(stderr.contains(s(&blocker)), "{stderr}");
        assert_eq!(
            stderr.matches("snapshot pruning failed").count(),
            1,
            "{stderr}"
        );
        assert!(stderr.contains(s(&old_signature)), "{stderr}");
        let renewed = Index::decode(&fs::read(entry_path(&repo, &base)).unwrap()).unwrap();
        assert_eq!(renewed.generation, T0 + HOUR);
        assert_signed_snapshot(&repo, &key, &renewed);
        let unchanged = Index::decode(&fs::read(entry_path(&repo, &profile)).unwrap()).unwrap();
        assert_eq!(unchanged.generation, T0);
    }
}

#[test]
fn partial_publication_can_be_retried_after_fixing_io_and_advancing_time() {
    for signature in [false, true] {
        let dir = laft_test::tempdir();
        let repo = dir.path().join("repo");
        let key = keygen(dir.path(), "online");
        let base = index(Arch::X86_64V3, None, 0);
        let profile = index(Arch::X86_64V3, Some("minimal"), 0);
        install(&repo, &key, &base);
        install(&repo, &key, &profile);
        let entry = entry_path(&repo, &profile);
        let name = if signature {
            ".index.json.zst.minisig.tmp"
        } else {
            ".index.json.zst.tmp"
        };
        let blocker = entry.parent().unwrap().join(name);
        fs::create_dir(&blocker).unwrap();
        let (_, error) = fails(&args(&repo, &key, &at(HOUR)));
        assert!(error.contains(s(&blocker)), "{error}");
        let renewed = Index::decode(&fs::read(entry_path(&repo, &base)).unwrap()).unwrap();
        assert_eq!(renewed.generation, T0 + HOUR);
        assert_signed_snapshot(&repo, &key, &renewed);
        assert_eq!(
            read_json(&entry)["generation"],
            if signature { T0 + HOUR } else { T0 }
        );
        fs::remove_dir(&blocker).unwrap();
        if signature {
            let before = tree(&repo);
            fails(&args(&repo, &key, &at(2 * HOUR)));
            assert_eq!(tree(&repo), before);
            let snapshot_signature = entry
                .parent()
                .unwrap()
                .join(format!("snapshots/{}.json.zst.minisig", T0 + HOUR));
            fs::copy(snapshot_signature, signature_path(&entry)).unwrap();
        }
        let before = tree(&repo);
        fails(&args(&repo, &key, &at(HOUR)));
        assert_eq!(tree(&repo), before);
        ok(&args(&repo, &key, &at(2 * HOUR)));
        for original in [&base, &profile] {
            let renewed = Index::decode(&fs::read(entry_path(&repo, original)).unwrap()).unwrap();
            assert_eq!(renewed.generation, T0 + 2 * HOUR);
            assert_signed_snapshot(&repo, &key, &renewed);
        }
    }
}

#[test]
fn skipped_text_explains_the_expiry_window() {
    let dir = laft_test::tempdir();
    let repo = dir.path().join("repo");
    let key = keygen(dir.path(), "online");
    install(&repo, &key, &index(Arch::X86_64V3, None, 0));
    let now = at(HOUR);
    let mut command = args(&repo, &key, &now);
    command.extend(["--if-expires-within", "1d"]);
    assert!(ok(&command).ends_with(" (expires later than the window)\n"));
}
