use std::fs;

use super::*;

#[test]
fn invalid_relative_literal_is_rejected_by_the_literal_check_itself() {
    let dir = laft_test::tempdir();
    let nested = dir.path().join("nested");
    fs::create_dir(&nested).expect("mkdir");
    let source = "let unused = ../outside\nsystem {}\n";
    fs::write(nested.join("system.stav"), source).expect("write source");
    fs::write(dir.path().join("outside"), "fixture").expect("write target");
    let options = LoadOptions {
        allow_unsafe_permissions: true,
        ..LoadOptions::default()
    };
    let mut host = host::host(dir.path(), "struct PackageOptions {}\n");
    host.loader = Box::new(loader::DiskLoader::with_options(dir.path(), options));
    let checked = stav::check(
        &host,
        &stav::RootSpec {
            root_struct: "Root".to_owned(),
            entries: vec![nested.join("system.stav")],
            import_roots: vec![stav::ImportRoot::new(dir.path())],
        },
    )
    .expect("the literal stays within the checker's broader import root");
    let loader = loader::DiskLoader::with_options(&nested, options);
    let diagnostics = path_literals(&nested, &checked, &loader);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let item = &diagnostics[0];
    assert_eq!(item.diagnostic.code, "E0702");
    assert_eq!(item.diagnostic.severity, stav::Severity::Error);
    assert_eq!(
        item.diagnostic.message,
        "the path `../outside` leaves its import root"
    );
    assert_eq!(&source[item.diagnostic.span.range()], "../outside");
    assert_eq!(
        checked.source(item.file.expect("source file")),
        Some(source)
    );
}
