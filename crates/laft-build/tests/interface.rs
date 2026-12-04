//! The host interfaces of recipes, repository descriptors and stage files.

use std::fs;
use std::path::Path;

use stav::{Diagnostics, Host, ImportRoot, MemoryLoader};

/// Checks `text` as the file `repo/<file>` against the interface `name`.
fn check(name: &str, file: &str, text: &str) -> Result<stav::Checked, Diagnostics> {
    let interfaces = laft_build::interfaces().expect("the interfaces are written");
    let (_, interface) = interfaces
        .iter()
        .find(|(n, _)| *n == name)
        .expect("the interface exists");
    let loader = MemoryLoader::new().with_file(format!("repo/{file}"), text);
    let (host, mut root) =
        Host::from_interface(name, interface, loader).expect("the interface is valid");
    root.entries.push(Path::new("repo").join(file));
    root.import_roots.push(ImportRoot::new("repo"));
    stav::check(&host, &root)
}

#[test]
fn every_fixture_recipe_and_descriptor_checks_against_its_interface() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core");
    let descriptor = fs::read_to_string(dir.join("recipes.stav")).expect("readable");
    let checked = check("laft/recipe-repo", "recipes.stav", &descriptor);
    assert!(checked.is_ok(), "{}", checked.err().unwrap());
    for entry in fs::read_dir(dir.join("recipes")).expect("readable") {
        let path = entry.expect("listed").path().join("package.stav");
        let text = fs::read_to_string(&path).expect("readable");
        let checked = check("laft/recipe", "package.stav", &text);
        assert!(
            checked.is_ok(),
            "{}: {}",
            path.display(),
            checked.err().unwrap()
        );
    }
}

#[test]
fn a_stage_file_checks_against_its_interface() {
    let stage = "stage demo {\n  recipes = \"repo\"\n  steps = [\n    \
                 { name = \"build\", packages = [greet] }\n  ]\n}\n";
    let checked = check("laft/stage", "demo.stav", stage);
    assert!(checked.is_ok(), "{}", checked.err().unwrap());
}

#[test]
fn a_recipe_with_a_wrong_field_type_is_reported() {
    let errors = check(
        "laft/recipe",
        "package.stav",
        "package demo {\n  version = 1\n}\n",
    )
    .expect_err("a version is a string");
    let codes: Vec<&str> = errors.iter().map(|item| item.diagnostic.code).collect();
    assert_eq!(codes, ["E0401"], "{errors}");
}

#[test]
fn the_interfaces_are_the_same_every_time() {
    let first = laft_build::interfaces().expect("written");
    assert_eq!(first, laft_build::interfaces().expect("written"));
    let names: Vec<&str> = first.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, ["laft/recipe", "laft/recipe-repo", "laft/stage"]);
    assert!(first[0].1.contains("#! module std/build\n"));
    assert!(first[0].1.contains("#! module laft/target\n"));
}
