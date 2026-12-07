use serde_json::{Value, json};

use super::*;
use crate::test_support::recipe;
use crate::{Fetch, Source, Vendor};

fn host(started: &str) -> BuildinfoHost {
    BuildinfoHost {
        laft_build: "0.1.0".into(),
        kernel: "6.17.5".into(),
        jobs: 16,
        started: started.parse().expect("a timestamp"),
        finished: "2026-10-28T10:03:12Z".parse().expect("a timestamp"),
    }
}

fn ripgrep() -> Buildinfo {
    let mut r = recipe("ripgrep:static");
    r.version = "14.1.1".parse().expect("a version");
    r.toolchain_epoch = 1;
    r.recipe_inputs = Some(Blake3Hash::of(b"recipe"));
    r.sources = vec![Source {
        label: "main".into(),
        fetch: Fetch::Url {
            urls: vec!["https://example.org/ripgrep-14.1.1.tar.gz".into()],
            sha256: Sha256Hash::from_bytes([0xab; 32]),
            file: "ripgrep-14.1.1.tar.gz".into(),
            extract: true,
        },
        dest: String::new(),
        strip_components: None,
    }];
    r.vendors = vec![Vendor {
        kind: VendorKind::Cargo,
        sha256: Sha256Hash::from_bytes([0xcd; 32]),
        dir: String::new(),
        source: "main".into(),
    }];
    let id = |b| StoreId::from_manifest_hash(&Blake3Hash::from_bytes([b; 32]));
    let mut info = Buildinfo::for_recipe(&r, Blake3Hash::of(b"key"), host("2026-10-28T10:00:00Z"));
    info.recipe_repos = vec![RepoState {
        name: "core".parse().expect("a name"),
        commit: Some("4be1".into()),
        dirty: false,
        overlay: None,
    }];
    info.build_view = vec![ViewPackage {
        name: "pcre2".parse().expect("a name"),
        version: "10.46".parse().expect("a version"),
        rev: 1,
        variant: Variant::Static,
        id: id(1),
    }];
    info.env = BTreeMap::from([("SOURCE_DATE_EPOCH".into(), "315532800".into())]);
    info.outputs = vec![Output {
        name: "ripgrep".parse().expect("a name"),
        variant: Variant::Static,
        id: id(2),
        file: "ripgrep-14.1.1-r1+static.x86_64-v3.lpkg".into(),
    }];
    info.abi = BTreeMap::from([(
        "libpcre2-8.so.0".parse().expect("a soname"),
        Blake3Hash::of(b"abi"),
    )]);
    info
}

#[test]
fn buildinfo_is_written_as_canonical_json() {
    let info = ripgrep();
    let json = String::from_utf8(info.to_json()).expect("UTF-8");
    insta::assert_snapshot!(json);
    assert_eq!(info.file_name(), "ripgrep-14.1.1-r1+static.buildinfo.json");
    assert_eq!(Buildinfo::from_json(json.as_bytes()).ok(), Some(info));
}

#[test]
fn bootstrap_builds_say_so_and_others_do_not() {
    let mut info = ripgrep();
    assert!(!String::from_utf8_lossy(&info.to_json()).contains("bootstrap"));
    info.bootstrap = true;
    assert!(String::from_utf8_lossy(&info.to_json()).contains("\"bootstrap\":true"));
}

/// The JSON of [`ripgrep`] without recipe inputs, in `format`.
fn legacy(format: u32) -> String {
    let mut info = ripgrep();
    info.recipe_inputs = None;
    let json = String::from_utf8(info.to_json()).expect("UTF-8");
    assert!(json.contains("\"format\":2"), "{json}");
    json.replacen("\"format\":2", &format!("\"format\":{format}"), 1)
}

#[test]
fn other_formats_and_unknown_fields_are_refused() {
    let json = String::from_utf8(ripgrep().to_json()).expect("UTF-8");
    let newer = json.replacen("\"format\":3", "\"format\":5", 1);
    assert!(matches!(
        Buildinfo::from_json(newer.as_bytes()),
        Err(BuildinfoError::Format(5))
    ));
    let extra = json.replacen("{", "{\"extra\":1,", 1);
    assert!(matches!(
        Buildinfo::from_json(extra.as_bytes()),
        Err(BuildinfoError::Json(_))
    ));
}

#[test]
fn build_comparison_ignores_the_host_but_rejects_changed_outputs() {
    let first = ripgrep();
    let mut again = ripgrep();
    again.host = host("2026-10-29T08:00:00Z");
    assert!(first.same_build(&again));
    again.outputs[0].file = "other.lpkg".into();
    assert!(!first.same_build(&again));
}

#[test]
fn legacy_buildinfos_keep_their_string_commits_and_write_format_2() {
    let info = Buildinfo::from_json(legacy(1).as_bytes()).unwrap();
    assert_eq!(info.format, 1);
    assert_eq!(info.recipe_repos[0].commit.as_deref(), Some("4be1"));
    assert_eq!(info.recipe_inputs, None);
    let current = Buildinfo::from_json(&info.to_json()).unwrap();
    assert_eq!(current.format, 2);
    assert_eq!(current.recipe_repos, info.recipe_repos);
}

#[test]
fn format_3_requires_recipe_inputs_and_older_formats_do_not_allow_them() {
    let info = ripgrep();
    let json = String::from_utf8(info.to_json()).unwrap();
    assert!(json.contains("\"format\":3"), "{json}");
    let read = Buildinfo::from_json(json.as_bytes()).unwrap();
    assert_eq!(read.recipe_inputs, Some(Blake3Hash::of(b"recipe")));
    let two = Buildinfo::from_json(legacy(2).as_bytes()).unwrap();
    assert_eq!(two.format, 2);
    assert_eq!(two.recipe_inputs, None);
    let without = legacy(3);
    assert!(matches!(
        Buildinfo::from_json(without.as_bytes()),
        Err(BuildinfoError::Json(_))
    ));
    let early = json.replacen("\"format\":3", "\"format\":2", 1);
    assert!(matches!(
        Buildinfo::from_json(early.as_bytes()),
        Err(BuildinfoError::Json(_))
    ));
}

#[test]
fn format_4_writes_typed_overlay_content_evidence_and_recipe_inputs() {
    let mut info = ripgrep();
    let hash = Blake3Hash::of(b"overlay");
    for (kind, identity) in [
        ("tree", OverlayIdentity::Tree { blake3: hash }),
        ("snapshot", OverlayIdentity::Snapshot { blake3: hash }),
    ] {
        info.recipe_repos.push(RepoState {
            name: "overlay".parse().unwrap(),
            commit: None,
            dirty: true,
            overlay: Some(identity),
        });
        let json = info.to_json();
        let written: Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(written["format"], 4);
        assert_eq!(written["recipe_inputs"], json!(info.recipe_inputs));
        assert!(written["recipe_repos"][0].get("overlay").is_none());
        assert_eq!(
            written["recipe_repos"][1]["overlay"],
            json!({"kind": kind, "blake3": hash})
        );
        let read = Buildinfo::from_json(&json).unwrap();
        assert_eq!(read.recipe_repos, info.recipe_repos);
        assert_eq!(read.to_json(), json);
        assert!(ripgrep().same_build(&read));
        info.recipe_repos.pop();
    }
}

#[test]
fn build_reader_rejects_misversioned_or_malformed_overlay_evidence() {
    let valid = json!({"kind": "tree", "blake3": Blake3Hash::of(b"overlay")});
    let mut info: Value = serde_json::from_slice(&ripgrep().to_json()).unwrap();
    let rejects = |value: &Value| {
        assert!(
            matches!(
                Buildinfo::from_json(&serde_json::to_vec(value).unwrap()),
                Err(BuildinfoError::Json(_))
            ),
            "{value}"
        );
    };
    info["recipe_repos"][0]["overlay"] = valid.clone();
    rejects(&info);
    info.as_object_mut().unwrap().remove("recipe_inputs");
    for format in [1, 2, 4] {
        info["format"] = json!(format);
        rejects(&info);
    }
    info["recipe_inputs"] = json!(Blake3Hash::of(b"recipe"));
    for overlay in [
        json!(null),
        json!("tree"),
        json!(["tree", valid["blake3"]]),
        json!({"kind": "tree"}),
        json!({"blake3": valid["blake3"]}),
        json!({"kind": "commit", "blake3": valid["blake3"]}),
        json!({"kind": "snapshot", "blake3": "b3:short"}),
        json!({"kind": "tree", "blake3": valid["blake3"], "extra": true}),
    ] {
        info["recipe_repos"][0]["overlay"] = overlay;
        rejects(&info);
    }
    info["recipe_repos"][0]
        .as_object_mut()
        .unwrap()
        .remove("overlay");
    rejects(&info);
}

#[test]
fn unknown_commits_are_explicit_nulls_in_the_current_format() {
    let mut info = ripgrep();
    info.recipe_repos[0].commit = None;
    info.recipe_repos[0].dirty = true;
    let json = String::from_utf8(info.to_json()).unwrap();
    assert!(json.contains("\"commit\":null"));
    assert_eq!(Buildinfo::from_json(json.as_bytes()).unwrap(), info);
    info.recipe_inputs = None;
    let legacy =
        String::from_utf8(info.to_json())
            .unwrap()
            .replacen("\"format\":2", "\"format\":1", 1);
    assert!(matches!(
        Buildinfo::from_json(legacy.as_bytes()),
        Err(BuildinfoError::Json(_))
    ));
    let missing = json.replace("\"commit\":null,", "");
    assert!(matches!(
        Buildinfo::from_json(missing.as_bytes()),
        Err(BuildinfoError::Json(_))
    ));
}

#[test]
fn build_comparison_ignores_repository_provenance() {
    let first = ripgrep();
    let mut changed = first.clone();
    changed.recipe_repos[0].commit = Some("different".into());
    assert!(first.same_build(&changed));
    changed = first.clone();
    changed.recipe_repos[0].dirty = true;
    assert!(first.same_build(&changed));
    changed = first.clone();
    changed.recipe_repos[0].commit = None;
    assert!(first.same_build(&changed));
    changed.recipe_repos.clear();
    assert!(first.same_build(&changed));
    assert_ne!(first, changed);
    assert_ne!(first.to_json(), changed.to_json());
}
