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
