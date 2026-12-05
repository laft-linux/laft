//! In store mode, the plan leaves a dependency unsatisfied unless an
//! option set in the build-side store holds its constraints.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use laft_build::{BuildRoot, Builder, Mode, Repos, SourceCache};
use laft_core::{Blake3Hash, OptionValue, Variant};
use laft_fetch::{Config, Fetcher};
use laft_pkg::{Compression, Manifest, Meta, scan, write_package};
use support::SOURCE;

/// Writes the package `name` at `version` with `options` and seeds it
/// into `root`, as a repository would.
fn seed_with(root: &BuildRoot, name: &str, version: &str, options: &[(&str, OptionValue)]) {
    let payload = laft_test::tempdir();
    let mut meta = Meta {
        format: laft_pkg::FORMAT,
        name: name.parse().expect("a valid name"),
        version: version.parse().expect("a valid version"),
        rev: 1,
        variant: Variant::default(),
        arch: laft_pkg::Arch::X86_64V3,
        origin: name.parse().expect("a valid name"),
        summary: format!("The {name} package"),
        homepage: None,
        license: vec!["MIT".into()],
        depends: Vec::new(),
        provides: Vec::new(),
        conflicts: Vec::new(),
        replaces: Vec::new(),
        alternatives: Vec::new(),
        triggers: Vec::new(),
        static_deps: Vec::new(),
        abi: BTreeMap::new(),
        abi_epoch: 0,
        options: options
            .iter()
            .map(|(option, value)| ((*option).to_owned(), value.clone()))
            .collect(),
        requested_privileges: Vec::new(),
        installed_size: 0,
    };
    meta.summary = format!("The {name} package");
    let entries = scan(payload.path()).expect("the payload scans");
    let meta_json = meta.to_json().expect("valid metadata");
    let manifest =
        Manifest::new(meta.identity(), Blake3Hash::of(&meta_json), entries).expect("valid");
    let mut bytes = Vec::new();
    write_package(
        &mut bytes,
        payload.path(),
        &meta,
        &manifest,
        Compression::DEVELOPMENT,
    )
    .expect("the package writes");
    let file = root.path().join(format!("{name}.lpkg"));
    fs::create_dir_all(root.path()).expect("writable");
    fs::write(&file, bytes).expect("writable");
    laft_build::seed(root, &file).expect("the package is seeded");
}

#[test]
fn a_plan_counts_only_the_option_set_that_holds() {
    let dir = laft_test::tempdir();
    let repo = support::write_repo(
        dir.path().join("core").as_path(),
        "core",
        "",
        &[(
            "recipes/hello/package.stav",
            &support::recipe(
                "hello",
                &format!("{SOURCE}  build_deps = [greet{{!tool}}]\n  build custom {{}}"),
            ),
        )],
    );
    let repos = Repos::open(&[repo]).expect("the repository opens");

    // The store holds greet with the tool on, which does not satisfy the
    // dependency that refuses the tool.
    let root = BuildRoot::new(dir.path().join("root"));
    seed_with(&root, "greet", "1.0", &[("tool", OptionValue::TRUE)]);

    let config = Config {
        offline: true,
        ..Config::new(dir.path().join("cache"))
    };
    let cache = SourceCache::new(root.sources(), Fetcher::new(config));
    let builder = Builder::new(&repos, &cache, &root, Mode::Store);
    let none = BTreeSet::new();
    let recipes = support::evaluate(&repos, "hello");
    let (_, _, unsatisfied) = builder
        .plan_open(recipes, &root.db(), &none, &none)
        .expect("the plan scans");
    assert_eq!(unsatisfied.len(), 1, "{unsatisfied:?}");
    let reference = &unsatisfied[0];
    assert_eq!(reference.name().as_str(), "greet");
    assert_eq!(reference.options().to_string(), "{!tool}");
}

#[test]
fn a_plan_demands_the_prefix_a_link_dependency_names() {
    let dir = laft_test::tempdir();
    let repo = support::write_repo(
        dir.path().join("core").as_path(),
        "core",
        "",
        &[(
            "recipes/hello/package.stav",
            &support::recipe(
                "hello",
                &format!("{SOURCE}  build_deps = [greet@1]\n  build custom {{}}"),
            ),
        )],
    );
    let repos = Repos::open(&[repo]).expect("the repository opens");

    // The store holds greet at 2.0, which the prefix refuses, so the plan
    // must leave greet@1 unsatisfied for the run to build.
    let root = BuildRoot::new(dir.path().join("root"));
    seed_with(&root, "greet", "2.0", &[]);

    let config = Config {
        offline: true,
        ..Config::new(dir.path().join("cache"))
    };
    let cache = SourceCache::new(root.sources(), Fetcher::new(config));
    let builder = Builder::new(&repos, &cache, &root, Mode::Store);
    let none = BTreeSet::new();
    let recipes = support::evaluate(&repos, "hello");
    let (_, _, unsatisfied) = builder
        .plan_open(recipes, &root.db(), &none, &none)
        .expect("the plan scans");
    assert_eq!(unsatisfied.len(), 1, "{unsatisfied:?}");
    let reference = &unsatisfied[0];
    assert_eq!(reference.name().as_str(), "greet");
    assert_eq!(reference.to_string(), "greet@1");
}

#[test]
fn a_plan_demands_the_options_a_link_dependency_records() {
    let dir = laft_test::tempdir();
    let repo = support::write_repo(
        dir.path().join("core").as_path(),
        "core",
        "",
        &[(
            "recipes/hello/package.stav",
            &support::recipe(
                "hello",
                &format!("{SOURCE}  build_deps = [greet{{tool}}]\n  build custom {{}}"),
            ),
        )],
    );
    let repos = Repos::open(&[repo]).expect("the repository opens");

    // The store holds greet without the tool option recorded, which the
    // view refuses, so the plan must leave greet{tool} unsatisfied.
    let root = BuildRoot::new(dir.path().join("root"));
    seed_with(&root, "greet", "1.0", &[]);

    let config = Config {
        offline: true,
        ..Config::new(dir.path().join("cache"))
    };
    let cache = SourceCache::new(root.sources(), Fetcher::new(config));
    let builder = Builder::new(&repos, &cache, &root, Mode::Store);
    let none = BTreeSet::new();
    let recipes = support::evaluate(&repos, "hello");
    let (_, _, unsatisfied) = builder
        .plan_open(recipes, &root.db(), &none, &none)
        .expect("the plan scans");
    assert_eq!(unsatisfied.len(), 1, "{unsatisfied:?}");
    let reference = &unsatisfied[0];
    assert_eq!(reference.name().as_str(), "greet");
    assert_eq!(reference.options().to_string(), "{tool}");
}

#[test]
fn the_admission_file_controls_which_residents_can_satisfy_the_plan() {
    let dir = laft_test::tempdir();
    let repo = support::write_repo(
        &dir.path().join("core"),
        "core",
        "",
        &[(
            "recipes/hello/package.stav",
            &support::recipe(
                "hello",
                &format!("{SOURCE}  build_deps = [greet]\n  build custom {{}}"),
            ),
        )],
    );
    let root = BuildRoot::new(dir.path().join("root"));
    seed_with(&root, "greet", "1.0", &[]);
    let entries = laft_build::view::store_entries(&root.store()).unwrap();
    let [entry] = entries.as_slice() else {
        panic!("expected exactly one seed");
    };
    let file = dir.path().join("admission.json");
    let plan = |admit: bool| {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_laft-build"));
        cmd.arg("--root")
            .arg(root.path())
            .arg("--recipes")
            .arg(&repo)
            .args(["plan", "hello"]);
        if admit {
            cmd.arg("--store-admission").arg(&file);
        }
        cmd.output().unwrap()
    };
    assert!(plan(false).status.success());
    fs::write(
        &file,
        br#"{"format":1,"admission":{"owned":["greet"],"allowed":[],"hidden":[]}}"#,
    )
    .unwrap();
    let masked = plan(true);
    assert_eq!(masked.status.code(), Some(2), "{masked:?}");
    let text = String::from_utf8_lossy(&masked.stderr);
    assert!(text.contains("R021") && text.contains("greet"), "{text}");
    fs::write(
        &file,
        laft_build::view::StoreAdmission {
            owned: BTreeSet::from(["greet".parse().unwrap()]),
            allowed: BTreeSet::from([entry.id]),
            hidden: BTreeSet::new(),
            producers: BTreeMap::new(),
        }
        .to_json()
        .unwrap(),
    )
    .unwrap();
    let admitted = plan(true);
    assert!(admitted.status.success(), "{admitted:?}");
}

#[test]
fn an_incidental_split_does_not_satisfy_an_owned_build_dependency() {
    let dir = laft_test::tempdir();
    let repo = support::write_repo(
        &dir.path().join("core"),
        "core",
        "",
        &[
            (
                "recipes/hello/package.stav",
                &support::recipe(
                    "hello",
                    &format!("{SOURCE}  build_deps = [greet-extra]\n  build custom {{}}"),
                ),
            ),
            (
                "recipes/greet/package.stav",
                &support::recipe(
                    "greet",
                    &format!(
                        "{SOURCE}  build custom {{}}\n  subpackage extra {{ files = [\"x\"] }}"
                    ),
                ),
            ),
        ],
    );
    let root = BuildRoot::new(dir.path().join("root"));
    let repos = Repos::open(&[repo]).unwrap();
    let cache = SourceCache::new(root.sources(), Fetcher::new(Config::new(root.cache())));
    let mut builder = Builder::new(&repos, &cache, &root, Mode::Store);
    builder.admission.owned.insert(support::name("greet-extra"));
    let none = BTreeSet::new();
    let recipes = ["greet", "hello"]
        .iter()
        .flat_map(|name| support::evaluate(&repos, name))
        .collect();
    let (_, _, unsatisfied) = builder
        .plan_open(recipes, &root.db(), &none, &none)
        .unwrap();
    assert_eq!(unsatisfied, ["greet-extra".parse().unwrap()]);
}

#[test]
fn a_clean_producer_is_rebuilt_when_its_required_owned_output_is_not_admitted() {
    let dir = laft_test::tempdir();
    let repo = support::write_repo(
        &dir.path().join("core"),
        "core",
        "",
        &[
            (
                "recipes/hello/package.stav",
                &support::recipe(
                    "hello",
                    &format!("{SOURCE}  build_deps = [greet-extra]\n  build custom {{}}"),
                ),
            ),
            (
                "recipes/greet/package.stav",
                &support::recipe(
                    "greet",
                    &format!(
                        "{SOURCE}  build custom {{}}\n  subpackage extra {{ files = [\"x\"] }}"
                    ),
                ),
            ),
        ],
    );
    let root = BuildRoot::new(dir.path().join("root"));
    seed_with(&root, "greet-extra", "1.0", &[]);
    let [resident]: [_; 1] = laft_build::view::store_entries(&root.store())
        .unwrap()
        .try_into()
        .unwrap();
    let repos = Repos::open(&[repo]).unwrap();
    let cache = SourceCache::new(root.sources(), Fetcher::new(Config::new(root.cache())));
    let mut builder = Builder::new(&repos, &cache, &root, Mode::Store);
    let [greet]: [_; 1] = support::evaluate(&repos, "greet").try_into().unwrap();
    let producer = laft_build::Item::of(&greet);
    let output = support::name("greet-extra");
    let db = root.db();
    let inputs = builder.key_inputs(&greet).unwrap();
    db.record(&laft_build::Stored {
        record: laft_build::BuildRecord {
            item: producer.clone(),
            key: inputs.build_key(),
            inputs,
            outputs: BTreeMap::from([(output.clone(), resident.id)]),
            imports: BTreeMap::new(),
            peak_memory: 0,
            seconds: 0,
        },
        buildinfo: String::new(),
        files: Vec::new(),
    })
    .unwrap();
    builder.admission.owned.insert(output.clone());
    builder.admission.producers.insert(
        output,
        BTreeMap::from([(producer.variant, producer.name.clone())]),
    );
    let none = BTreeSet::new();
    let mut recipes = support::evaluate(&repos, "hello");
    let consumer = laft_build::Item::of(&recipes[0]);
    recipes.push(greet);
    let policy = dir.path().join("admission.json");
    fs::write(&policy, builder.admission.to_json().unwrap()).unwrap();
    let cli_plan = |use_published: bool| {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_laft-build"));
        cmd.arg("--root")
            .arg(root.path())
            .arg("--recipes")
            .arg(dir.path().join("core"))
            .args([
                "plan",
                "greet:dynamic",
                "hello:dynamic",
                "--store-admission",
            ])
            .arg(&policy);
        if use_published {
            cmd.args(["--use-published", "greet:dynamic"]);
        }
        cmd.output().unwrap()
    };
    let normal = cli_plan(false);
    assert!(normal.status.success(), "{normal:?}");
    let published = cli_plan(true);
    assert_eq!(published.status.code(), Some(2), "{published:?}");
    let stderr = String::from_utf8_lossy(&published.stderr);
    assert!(
        stderr.contains("R021") && stderr.contains("greet-extra"),
        "{stderr}"
    );

    let (graph, schedule) = builder.plan(recipes.clone(), &db, &none, &none).unwrap();
    assert_eq!(
        graph.deps(&consumer).unwrap().build,
        BTreeSet::from([producer.clone()])
    );
    assert_eq!(
        schedule.triggers(&producer),
        Some(&BTreeSet::from([laft_build::Trigger::Forced]))
    );
    assert_eq!(schedule.order(), [producer.clone(), consumer]);

    builder.admission.allowed.insert(resident.id);
    let (_, schedule) = builder.plan(recipes, &db, &none, &none).unwrap();
    assert_eq!(schedule.triggers(&producer), None);
}
