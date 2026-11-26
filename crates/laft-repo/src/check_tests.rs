use super::*;
use laft_core::Blake3Hash;
use laft_pkg::Arch;
use serde_json::json;

#[test]
fn incoming_buildinfo_findings_have_only_the_basename_in_both_reports() {
    let dir = laft_test::tempdir();
    let repo = Repository::new(dir.path().join("repo"));
    let channel = crate::layout::Channel {
        name: "current".parse().unwrap(),
        arch: Arch::X86_64V3,
        profile: None,
    };
    let mut index = crate::index::empty("core".parse().unwrap(), &channel);
    let id = StoreId::from_manifest_hash(&Blake3Hash::of(b"output"));
    index.packages.push(IndexEntry {
        id,
        file: crate::layout::pool_file(id),
        size: 0,
        blake3: Blake3Hash::of(b""),
        meta: Meta {
            format: laft_pkg::FORMAT,
            name: "hello".parse().unwrap(),
            version: "1.0".parse().unwrap(),
            rev: 1,
            variant: Variant::Dynamic,
            arch: Arch::X86_64V3,
            origin: "hello".parse().unwrap(),
            summary: String::new(),
            homepage: None,
            license: vec![],
            depends: vec![],
            provides: vec![],
            conflicts: vec![],
            replaces: vec![],
            alternatives: vec![],
            triggers: vec![],
            static_deps: vec![],
            abi: BTreeMap::new(),
            options: BTreeMap::new(),
            abi_epoch: 0,
            requested_privileges: vec![],
            installed_size: 0,
        },
    });
    let path = dir.path().join("incoming.buildinfo.json");
    let staged = BTreeMap::new();
    let staged_buildinfo = BTreeMap::from([(id, vec![path.clone()])]);
    let input = Input {
        repo: &repo,
        index: &index,
        staged: &staged,
        staged_buildinfo: &staged_buildinfo,
        published: None,
        others: &[],
        bases: &[],
        recipes: None,
        allow_bootstrap: false,
        allow_dirty: false,
    };
    for (bytes, code) in [
        (
            json!({"format": 2, "outputs": [{"id": id}], "recipe_repos": []}).to_string(),
            "CI001",
        ),
        (
            json!({"format": 2, "outputs": [], "recipe_repos": []}).to_string(),
            "CI003",
        ),
        ("not buildinfo".to_owned(), "CI003"),
    ] {
        std::fs::write(&path, bytes).unwrap();
        let mut findings = Vec::new();
        buildinfo(&input, &mut findings);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, code);
        assert_eq!(findings[0].paths, ["incoming.buildinfo.json"]);
        let report = Report {
            repo: index.repo.clone(),
            channel: index.channel.clone(),
            arch: index.arch,
            generation: index.generation,
            errors: 1,
            warnings: 0,
            findings,
        };
        let mut text = Vec::new();
        report.write_text(&mut text).unwrap();
        for output in [
            String::from_utf8(text).unwrap(),
            serde_json::to_string(&report).unwrap(),
        ] {
            assert!(output.contains("incoming.buildinfo.json"), "{output}");
            assert!(!output.contains(dir.path().to_str().unwrap()), "{output}");
        }
    }
}
