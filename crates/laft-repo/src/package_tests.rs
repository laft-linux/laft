use super::*;
use serde_json::{Value, json};

fn read(format: u32, repos: Value) -> Result<Buildinfo> {
    let dir = laft_test::tempdir();
    let path = dir.path().join("buildinfo.json");
    std::fs::write(
        &path,
        json!({"format": format, "outputs": [], "recipe_repos": repos}).to_string(),
    )
    .expect("the buildinfo fixture is valid and accessible");
    Buildinfo::read(&path)
}

#[test]
fn clean_requires_valid_commit_evidence_from_every_repository() {
    let clean = json!({"dirty": false, "commit": "a".repeat(40)});
    for format in [1, 2] {
        for length in [40, 64] {
            assert!(
                !read(
                    format,
                    json!([{"dirty": false, "commit": "b".repeat(length)}])
                )
                .expect("the buildinfo fixture is valid and accessible")
                .dirty()
            );
        }
        assert!(
            read(format, json!([]))
                .expect("the buildinfo fixture is valid and accessible")
                .dirty()
        );
        for commit in ["", "unknown", "4be1", &"g".repeat(40), &"a".repeat(41)] {
            let unknown = json!({"dirty": false, "commit": commit});
            assert!(
                read(format, json!([clean, unknown]))
                    .expect("the buildinfo fixture is valid and accessible")
                    .dirty()
            );
        }
        assert!(
            read(
                format,
                json!([clean, {"dirty": true, "commit": "a".repeat(40)}])
            )
            .expect("the buildinfo fixture is valid and accessible")
            .dirty()
        );
    }
    assert!(
        read(2, json!([clean, {"dirty": false, "commit": null}]))
            .expect("the buildinfo fixture is valid and accessible")
            .dirty()
    );
}

#[test]
fn reader_accepts_legacy_strings_and_nullable_current_commits() {
    assert!(read(1, json!([{"dirty": false, "commit": "a".repeat(40)}])).is_ok());
    assert!(read(2, json!([{"dirty": false, "commit": null}])).is_ok());
    assert!(read(1, json!([{"dirty": false, "commit": null}])).is_err());
    for format in [0, 3, 4] {
        assert!(read(format, json!([])).is_err());
    }
    let dir = laft_test::tempdir();
    let path = dir.path().join("buildinfo.json");
    let inputs = laft_core::Blake3Hash::of(b"recipe").to_string();
    for (format, ok) in [(2, false), (3, true), (4, false)] {
        let info = json!({"format": format, "outputs": [], "recipe_repos": [],
            "recipe_inputs": inputs});
        std::fs::write(&path, info.to_string()).expect("writable");
        assert_eq!(Buildinfo::read(&path).is_ok(), ok, "format {format}");
    }
    for format in [1, 2] {
        for invalid in [
            json!([{"dirty": false}]),
            json!([{"commit": "a".repeat(40)}]),
            json!([{"dirty": false, "commit": 42}]),
        ] {
            assert!(read(format, invalid).is_err());
        }
    }
}

#[test]
fn publication_reader_requires_well_formed_overlay_evidence_only_in_format_4() {
    let hash = Blake3Hash::of(b"overlay");
    let mut info = json!({
        "format": 4,
        "recipe_inputs": Blake3Hash::of(b"recipe"),
        "outputs": [],
        "recipe_repos": [{"commit": null, "dirty": false}],
    });
    let read = |value: &Value| Buildinfo::from_json(&serde_json::to_vec(value).unwrap());
    assert!(read(&info).is_err(), "{info}");
    for kind in ["tree", "snapshot"] {
        info["recipe_repos"][0]["overlay"] = json!({"kind": kind, "blake3": hash});
        assert!(read(&info).unwrap().dirty(), "{info}");
    }
    for overlay in [
        json!(null),
        json!("tree"),
        json!(["tree", hash]),
        json!({"kind": "snapshot"}),
        json!({"blake3": hash}),
        json!({"kind": "commit", "blake3": hash}),
        json!({"kind": "tree", "blake3": "b3:short"}),
        json!({"kind": "tree", "blake3": hash, "extra": true}),
    ] {
        info["recipe_repos"][0]["overlay"] = overlay;
        assert!(read(&info).is_err(), "{info}");
    }
    info["recipe_repos"][0] = json!({
        "commit": "a".repeat(40), "dirty": false,
        "overlay": {"kind": "tree", "blake3": hash},
    });
    assert!(!read(&info).unwrap().dirty(), "{info}");
    info["format"] = json!(3);
    assert!(read(&info).is_err(), "{info}");
    info.as_object_mut().unwrap().remove("recipe_inputs");
    for format in [1, 2, 4] {
        info["format"] = json!(format);
        assert!(read(&info).is_err(), "{info}");
    }
}
