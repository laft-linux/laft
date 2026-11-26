use super::*;

#[test]
fn atomic_write_replaces_the_file_and_leaves_no_temporary_file() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("a/b/index.json.zst");
    write_atomic(&path, b"old", FILE_MODE).unwrap();
    write_atomic(&path, b"new", FILE_MODE).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(list(&dir.path().join("a/b")).unwrap(), ["index.json.zst"]);
}

#[test]
fn copy_keeps_the_content_and_hash() {
    let dir = laft_test::tempdir();
    let from = dir.path().join("from");
    fs::write(&from, b"payload").unwrap();
    let to = dir.path().join("pool/x.lpkg");
    copy_atomic(&from, &to).unwrap();
    assert_eq!(hash_file(&to).unwrap(), (7, Blake3Hash::of(b"payload")));
}

#[test]
fn missing_files_are_reported_as_absent() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("missing");
    assert_eq!(read_optional(&path).unwrap(), None);
    assert_eq!(size(&path).unwrap(), None);
    assert!(!remove(&path).unwrap());
    assert!(list(&path).unwrap().is_empty());
}

#[test]
fn interrupted_replacement_keeps_complete_evidence_and_retry_cleans_up() {
    const CHILD_DIR: &str = "LAFT_REPO_ATOMIC_TEST_DIR";
    const CHILD_STEP: &str = "LAFT_REPO_ATOMIC_TEST_STEP";
    const OLD: &[u8] = br#"{"format":1,"recipe_repos":[]}"#;
    const NEW: &[u8] = br#"{"format":2,"recipe_repos":[{"dirty":false}]}"#;
    if let Some(dir) = std::env::var_os(CHILD_DIR) {
        let path = Path::new(&dir).join("buildinfo.json");
        let step = std::env::var(CHILD_STEP).unwrap();
        if step == "published" {
            write_atomic(&path, NEW, FILE_MODE).unwrap();
            std::process::exit(73);
        }
        write_with(&path, FILE_MODE, |file| {
            if step == "partial" {
                file.write_all(&NEW[..NEW.len() / 2])?;
            } else {
                file.write_all(NEW)?;
                file.sync_all()?;
            }
            std::process::exit(73);
        })
        .unwrap();
        unreachable!("the child exits during replacement");
    }
    for step in ["partial", "synced", "published"] {
        let dir = laft_test::tempdir();
        let path = dir.path().join("buildinfo.json");
        write_atomic(&path, OLD, FILE_MODE).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "fsx::tests::interrupted_replacement_keeps_complete_evidence_and_retry_cleans_up",
            ])
            .env(CHILD_DIR, dir.path())
            .env(CHILD_STEP, step)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(73), "{output:?}");
        assert_eq!(
            fs::read(&path).unwrap(),
            if step == "published" { NEW } else { OLD }
        );
        let source = dir.path().join("incoming.json");
        fs::write(&source, NEW).unwrap();
        copy_atomic(&source, &path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), NEW);
        assert_eq!(
            list(dir.path()).unwrap(),
            ["buildinfo.json", "incoming.json"]
        );
    }
}

#[test]
fn failed_replacement_preserves_retained_evidence_and_removes_partial_file() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("buildinfo.json");
    write_atomic(&path, b"retained", FILE_MODE).unwrap();
    let result = write_with(&path, FILE_MODE, |file| {
        file.write_all(b"incomplete")?;
        Err(io::Error::other("interrupted copy"))
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), b"retained");
    assert_eq!(list(dir.path()).unwrap(), ["buildinfo.json"]);
}
