use super::*;
use crate::test_support::{TestPkg, recipe, refs};
use laft_core::OptionValue;
use laft_index::OptionType;
use laft_resolve::FixedValue;

fn none() -> BTreeSet<StoreId> {
    BTreeSet::new()
}

/// The option knowledge of a view that resolves with the declared
/// defaults of `declarations` and no fixed or preferred values.
fn defaults_of(declarations: BTreeMap<Name, Vec<OptionDecl>>) -> ViewOptions {
    ViewOptions {
        values: OptionContext::new(),
        declarations,
    }
}

fn no_options() -> ViewOptions {
    ViewOptions::default()
}

fn names(refs: &[PkgRef]) -> Vec<String> {
    refs.iter()
        .map(ToString::to_string)
        .filter(|r| !BUILD_BASE.contains(&r.as_str()))
        .collect()
}

#[test]
fn a_dynamic_view_requests_build_base_tools_and_dev_packages() {
    let mut recipe = recipe("app");
    recipe.build_deps = refs(&["meson", "pkgconf"]);
    recipe.link_deps = refs(&["zlib", "pcre2@10"]);
    recipe.check_deps = refs(&["python"]);
    let available = ["zlib-dev".parse().unwrap()].into_iter().collect();
    let requested = requests(&recipe, false, &available);
    for base in BUILD_BASE {
        assert!(requested.iter().any(|r| r.to_string() == *base), "{base}");
    }
    assert_eq!(names(&requested), ["meson", "zlib", "zlib-dev", "pcre2@10"]);
    assert_eq!(
        names(&requests(&recipe, true, &available)),
        ["meson", "zlib", "zlib-dev", "pcre2@10", "python"]
    );
}

#[test]
fn a_static_view_requests_static_libraries_and_the_cross_toolchain() {
    let mut recipe = recipe("app:static");
    recipe.build_deps = refs(&["meson"]);
    recipe.link_deps = refs(&["zlib:static"]);
    let available = ["zlib-dev".parse().unwrap()].into_iter().collect();
    assert_eq!(
        names(&requests(&recipe, false, &available)),
        ["meson", "zlib:static"]
    );
    let available = [
        "zlib-dev".parse().unwrap(),
        "toolchain-musl".parse().unwrap(),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        names(&requests(&recipe, false, &available)),
        ["meson", "zlib:static", "toolchain-musl"]
    );
}

/// The option constraints of the recipe's dependencies survive into the
/// view requests, and a `-dev` request follows the option set of its
/// library, so a view never pairs `mesa{llvm=false}` with an
/// `llvm=true` `mesa-dev`.
#[test]
fn view_requests_carry_option_constraints() {
    let mut recipe = recipe("app");
    recipe.build_deps = refs(&["meson{docs}"]);
    recipe.link_deps = refs(&["mesa{!llvm}", "lua5.4{jit}"]);
    recipe.check_deps = refs(&["python{!docs}"]);
    let available = ["mesa-dev".parse().unwrap()].into_iter().collect();
    let requested = requests(&recipe, true, &available);
    let want = [
        "meson{docs}",
        "mesa{!llvm}",
        "mesa-dev{!llvm}",
        "lua5.4{jit}",
        "python{!docs}",
    ];
    for reference in want {
        assert!(
            requested.iter().any(|r| r.to_string() == reference),
            "{reference} is not requested"
        );
    }
}

fn store_with_base(dir: &Path) -> Store {
    let store = Store::at(dir.join("store"));
    for name in BUILD_BASE {
        TestPkg::new(name).add(&store, dir);
    }
    store
}

#[test]
fn select_takes_the_exact_revision_through_static_fallback_without_a_store() {
    let (mut entries, app, lib) = {
        let dir = laft_test::tempdir();
        let store = Store::at(dir.path().join("store"));
        let app = TestPkg {
            depends: &["lib=1.0-r1"],
            ..TestPkg::new("app")
        }
        .add(&store, dir.path());
        let lib = TestPkg {
            variant: Variant::Static,
            ..TestPkg::new("lib")
        }
        .add(&store, dir.path());
        (store_entries(&store).unwrap(), app, lib)
    };
    let mut newer = entries
        .iter()
        .find(|entry| entry.id == lib)
        .unwrap()
        .clone();
    newer.meta.rev = 2;
    newer.id = StoreId::from_manifest_hash(&laft_core::Blake3Hash::of(b"lib 1.0-r2"));
    entries.push(newer);

    let selection = select(
        &entries,
        &refs(&["app"]),
        "app view",
        None,
        &no_options(),
        vec![],
    )
    .unwrap();
    assert_eq!(selection.packages, BTreeSet::from([app, lib]));
    assert!(selection.builds.is_empty());
}

#[test]
fn select_reports_missing_build_outputs_separately_from_packaged_candidates() {
    let (entries, gcc) = {
        let dir = laft_test::tempdir();
        let store = Store::at(dir.path().join("store"));
        let gcc = TestPkg {
            files: &[("usr/bin/cc", b"gcc")],
            alternative: Some(("cc", &["usr/bin/cc"], 100)),
            ..TestPkg::new("gcc")
        }
        .add(&store, dir.path());
        (store_entries(&store).unwrap(), gcc)
    };
    let missing = laft_resolve::Buildable {
        name: "lib-dev".parse().unwrap(),
        origin: "lib".parse().unwrap(),
        version: "2.0".parse().unwrap(),
        rev: 1,
        variant: Variant::Dynamic,
        defaults: BTreeMap::new(),
        replaces: Vec::new(),
    };
    let newer_gcc = laft_resolve::Buildable {
        name: "gcc".parse().unwrap(),
        origin: "gcc".parse().unwrap(),
        ..missing.clone()
    };

    let selection = select(
        &entries,
        &refs(&["gcc", "lib-dev"]),
        "app view",
        None,
        &no_options(),
        vec![newer_gcc, missing.clone()],
    )
    .unwrap();
    assert_eq!(selection.packages, BTreeSet::from([gcc]));
    assert_eq!(
        selection.alternatives,
        BTreeMap::from([("cc".parse().unwrap(), "gcc".parse().unwrap())])
    );
    let [build] = selection.builds.as_slice() else {
        panic!("expected one build request, got {:?}", selection.builds);
    };
    assert_eq!(build.buildable, missing);
}

#[test]
fn the_view_holds_the_closure_of_the_requests() {
    let dir = laft_test::tempdir();
    let store = store_with_base(dir.path());
    TestPkg {
        files: &[("usr/lib/libz.so.1", b"z")],
        provides: &["so:libz.so.1"],
        ..TestPkg::new("zlib")
    }
    .add(&store, dir.path());
    TestPkg {
        files: &[("usr/include/zlib.h", b"h")],
        depends: &["zlib"],
        ..TestPkg::new("zlib-dev")
    }
    .add(&store, dir.path());
    TestPkg::new("unrelated").add(&store, dir.path());
    let mut recipe = recipe("app");
    recipe.link_deps = refs(&["zlib"]);
    let view = assemble(
        &store,
        &none(),
        &recipe,
        false,
        &dir.path().join("view"),
        None,
        &no_options(),
    )
    .unwrap();
    assert!(view.usr.join("lib/libz.so.1").is_file());
    assert!(view.usr.join("include/zlib.h").is_file());
    assert!(view.usr.join("share/dash/file").is_file());
    assert!(!view.usr.join("share/unrelated").exists());
    let names: Vec<&str> = view.packages.iter().map(|p| p.name.as_str()).collect();
    assert!(names.contains(&"zlib-dev") && !names.contains(&"unrelated"));
    assert_eq!(
        view.sonames.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
        ["libz.so.1"]
    );
    assert!(view.statics.is_empty());
}

#[test]
fn a_static_view_records_the_static_libraries_it_links() {
    let dir = laft_test::tempdir();
    let store = store_with_base(dir.path());
    TestPkg::new("toolchain-musl").add(&store, dir.path());
    let pcre = TestPkg {
        variant: Variant::Static,
        depends: &["zlib"],
        ..TestPkg::new("pcre2")
    }
    .add(&store, dir.path());
    let zlib = TestPkg {
        variant: Variant::Static,
        ..TestPkg::new("zlib")
    }
    .add(&store, dir.path());
    let mut recipe = recipe("rg:static");
    recipe.link_deps = refs(&["pcre2:static"]);
    let view = assemble(
        &store,
        &none(),
        &recipe,
        false,
        &dir.path().join("view"),
        None,
        &no_options(),
    )
    .unwrap();
    let statics: Vec<(&str, StoreId)> = view
        .statics
        .iter()
        .map(|s| (s.name.as_str(), s.id))
        .collect();
    assert_eq!(statics, [("pcre2", pcre), ("zlib", zlib)]);
}

#[test]
fn a_view_the_store_cannot_satisfy_fails() {
    let dir = laft_test::tempdir();
    let store = Store::at(dir.path().join("store"));
    TestPkg::new("dash").add(&store, dir.path());
    let error = assemble(
        &store,
        &none(),
        &recipe("app"),
        false,
        &dir.path().join("view"),
        None,
        &no_options(),
    )
    .unwrap_err();
    assert_eq!(error.code(), Some("B050"));
}

#[test]
fn a_smoke_view_holds_the_package_and_its_runtime_closure() {
    let dir = laft_test::tempdir();
    let store = Store::at(dir.path().join("store"));
    for name in ["dash", "coreutils", "zlib", "gcc"] {
        TestPkg::new(name).add(&store, dir.path());
    }
    TestPkg {
        depends: &["zlib"],
        ..TestPkg::new("app")
    }
    .add(&store, dir.path());
    let entries = store_entries(&store).unwrap();
    let app = entries
        .iter()
        .find(|e| e.meta.name.as_str() == "app")
        .unwrap();
    let usr = assemble_smoke(
        &store,
        &none(),
        app,
        &dir.path().join("smoke"),
        &no_options(),
    )
    .unwrap();
    for present in ["app", "zlib", "dash", "coreutils"] {
        assert!(usr.join("share").join(present).exists(), "{present}");
    }
    assert!(!usr.join("share/gcc").exists());
}

#[test]
fn key_inputs_take_link_dependencies_from_the_store() {
    let dir = laft_test::tempdir();
    let store = Store::at(dir.path().join("store"));
    TestPkg {
        provides: &["so:libz.so.1"],
        ..TestPkg::new("zlib")
    }
    .add(&store, dir.path());
    let mut recipe = recipe("app");
    recipe.link_deps = refs(&["zlib", "missing"]);
    let inputs = key_inputs(&recipe, &store, &none(), &no_options()).unwrap();
    assert_eq!(inputs.links.len(), 1);
    assert_eq!(inputs.links[0].abi_epoch, 2);
    assert_eq!(
        inputs.links[0].sonames.iter().collect::<Vec<_>>(),
        ["libz.so.1"]
    );
    assert!(inputs.statics.is_empty());
}

/// A link dependency with option constraints takes its key input from a
/// package whose option values hold them, not from the newest entry.
#[test]
fn key_inputs_follow_the_option_constraints_of_the_link() {
    let dir = laft_test::tempdir();
    let store = Store::at(dir.path().join("store"));
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    TestPkg {
        version: "1.1",
        options: [("llvm".to_owned(), OptionValue::TRUE)]
            .into_iter()
            .collect(),
        ..TestPkg::new("mesa")
    }
    .add(&store, &first);
    TestPkg {
        options: [("llvm".to_owned(), OptionValue::FALSE)]
            .into_iter()
            .collect(),
        ..TestPkg::new("mesa")
    }
    .add(&store, &second);
    let mut recipe = recipe("app");
    recipe.link_deps = refs(&["mesa{!llvm}"]);
    let inputs = key_inputs(&recipe, &store, &none(), &no_options()).unwrap();
    assert_eq!(inputs.links.len(), 1);
    assert_eq!(
        inputs.links[0].options.get("llvm"),
        Some(&OptionValue::FALSE)
    );
}

#[test]
fn the_link_key_and_view_respect_the_split_origins_fixed_options() {
    let dir = laft_test::tempdir();
    let store = store_with_base(dir.path());
    let add = |version, llvm| {
        TestPkg {
            origin: Some("mesa"),
            version,
            options: BTreeMap::from([("llvm".to_owned(), OptionValue::Bool(llvm))]),
            ..TestPkg::new("mesa-extra")
        }
        .add(&store, &dir.path().join(version))
    };
    let expected = add("1.0", false);
    assert_ne!(expected, add("2.0", true));
    let mut options = no_options();
    options.values.insert(
        name("mesa"),
        OptionRequest {
            fixed: BTreeMap::from([(
                "llvm".to_owned(),
                FixedValue {
                    value: OptionValue::FALSE,
                    origin: "the build view".to_owned(),
                },
            )]),
            ..Default::default()
        },
    );
    let mut recipe = recipe("app");
    recipe.link_deps = refs(&["mesa-extra"]);
    let inputs = key_inputs(&recipe, &store, &none(), &options).unwrap();
    assert_eq!(
        inputs.links[0].options.get("llvm"),
        Some(&OptionValue::FALSE)
    );
    let view = assemble(
        &store,
        &none(),
        &recipe,
        false,
        &dir.path().join("view"),
        None,
        &options,
    )
    .unwrap();
    assert!(view.packages.iter().any(|p| p.id == expected));
}

#[test]
fn the_view_takes_an_alternative_from_its_highest_priority_member() {
    let dir = laft_test::tempdir();
    let store = store_with_base(dir.path());
    for (name, priority) in [("gcc", 100), ("clang", 10)] {
        TestPkg {
            files: &[("usr/bin/cc", name.as_bytes())],
            alternative: Some(("cc", &["usr/bin/cc"], priority)),
            ..TestPkg::new(name)
        }
        .add(&store, dir.path());
    }
    let mut recipe = recipe("app");
    recipe.build_deps = refs(&["clang", "gcc"]);
    let view = assemble(
        &store,
        &none(),
        &recipe,
        false,
        &dir.path().join("view"),
        None,
        &no_options(),
    )
    .unwrap();
    assert_eq!(std::fs::read(view.usr.join("bin/cc")).unwrap(), b"gcc");
}

#[test]
fn a_pinned_view_keeps_the_packages_of_an_earlier_build() {
    let dir = laft_test::tempdir();
    let store = store_with_base(dir.path());
    let old = TestPkg {
        files: &[("usr/lib/libz.so.1", b"old")],
        ..TestPkg::new("zlib")
    }
    .add(&store, dir.path());
    let mut pinned: BTreeSet<StoreId> = store_entries(&store)
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect();
    std::fs::remove_dir_all(dir.path().join("payload-zlib-dynamic")).unwrap();
    TestPkg {
        files: &[("usr/lib/libz.so.1", b"new")],
        ..TestPkg::new("zlib")
    }
    .add(&store, dir.path());
    let mut recipe = recipe("app");
    recipe.link_deps = refs(&["zlib"]);
    let view = assemble(
        &store,
        &none(),
        &recipe,
        false,
        &dir.path().join("view"),
        Some(&pinned),
        &no_options(),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(view.usr.join("lib/libz.so.1")).unwrap(),
        b"old"
    );
    assert!(view.packages.iter().any(|p| p.id == old));

    pinned.insert(StoreId::from_manifest_hash(&laft_core::Blake3Hash::of(
        b"gone",
    )));
    let error = assemble(
        &store,
        &none(),
        &recipe,
        false,
        &dir.path().join("again"),
        Some(&pinned),
        &no_options(),
    )
    .unwrap_err();
    assert_eq!(error.code(), Some("B050"));
}

#[test]
fn a_seed_serves_views_until_a_build_makes_a_package_of_its_origin() {
    let dir = laft_test::tempdir();
    let store = store_with_base(dir.path());
    let seed = TestPkg {
        files: &[("usr/lib/libz.so.1", b"seed")],
        ..TestPkg::new("zlib")
    }
    .add(&store, dir.path());
    let seed_dev = TestPkg {
        files: &[("usr/include/zlib.h", b"seed")],
        origin: Some("zlib"),
        ..TestPkg::new("zlib-dev")
    }
    .add(&store, dir.path());
    let seeds = BTreeSet::from([seed, seed_dev]);
    let mut recipe = recipe("app");
    recipe.link_deps = refs(&["zlib"]);
    let view = assemble(
        &store,
        &seeds,
        &recipe,
        false,
        &dir.path().join("a"),
        None,
        &no_options(),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(view.usr.join("lib/libz.so.1")).unwrap(),
        b"seed"
    );
    assert!(view.usr.join("include/zlib.h").is_file());

    std::fs::remove_dir_all(dir.path().join("payload-zlib-dynamic")).unwrap();
    let built = TestPkg {
        files: &[("usr/lib/libz.so.1", b"built")],
        ..TestPkg::new("zlib")
    }
    .add(&store, dir.path());
    let view = assemble(
        &store,
        &seeds,
        &recipe,
        false,
        &dir.path().join("b"),
        None,
        &no_options(),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(view.usr.join("lib/libz.so.1")).unwrap(),
        b"built"
    );
    assert!(
        !view.usr.join("include/zlib.h").exists(),
        "the seeded zlib-dev leaves with the seeded zlib"
    );
    let ids: Vec<StoreId> = view.packages.iter().map(|p| p.id).collect();
    assert!(ids.contains(&built) && !ids.contains(&seed) && !ids.contains(&seed_dev));

    let pinned: BTreeSet<StoreId> = store_entries(&store)
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .filter(|id| *id != built)
        .collect();
    let view = assemble(
        &store,
        &seeds,
        &recipe,
        false,
        &dir.path().join("c"),
        Some(&pinned),
        &no_options(),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(view.usr.join("lib/libz.so.1")).unwrap(),
        b"seed",
        "a pinned view keeps the seeds it used"
    );
}

/// A seed stands in for its origin and option set only until a build
/// makes that set: a build of another option set leaves the seed usable.
#[test]
fn a_seed_of_one_option_set_survives_a_build_of_another() {
    let dir = laft_test::tempdir();
    let store = Store::at(dir.path().join("store"));
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    let llvm = |on: bool| {
        [(
            "llvm".to_owned(),
            if on {
                OptionValue::TRUE
            } else {
                OptionValue::FALSE
            },
        )]
        .into_iter()
        .collect::<BTreeMap<String, OptionValue>>()
    };
    let seed = TestPkg {
        options: llvm(true),
        ..TestPkg::new("mesa")
    }
    .add(&store, &first);
    let seeds = BTreeSet::from([seed]);

    // A build of another option set does not replace the seed.
    let other = TestPkg {
        options: llvm(false),
        ..TestPkg::new("mesa")
    }
    .add(&store, &second);
    let kept = usable(store_entries(&store).unwrap(), &seeds);
    let ids: BTreeSet<StoreId> = kept.iter().map(|e| e.id).collect();
    assert!(ids.contains(&seed), "the seed stays usable");
    assert!(ids.contains(&other));

    // A build of the seed's own option set replaces it.
    let same = dir.path().join("same");
    let built = TestPkg {
        files: &[("usr/share/mesa/other", b"x")],
        options: llvm(true),
        ..TestPkg::new("mesa")
    }
    .add(&store, &same);
    assert_ne!(built, seed, "a different build gives another store id");
    let kept = usable(store_entries(&store).unwrap(), &seeds);
    let ids: BTreeSet<StoreId> = kept.iter().map(|e| e.id).collect();
    assert!(!ids.contains(&seed), "the built set replaces the seed");
    assert!(ids.contains(&built));
}

#[test]
fn key_inputs_follow_the_usable_packages() {
    let dir = laft_test::tempdir();
    let store = Store::at(dir.path().join("store"));
    let seed = TestPkg {
        provides: &["so:libz.so.1"],
        ..TestPkg::new("zlib")
    }
    .add(&store, dir.path());
    let seeds = BTreeSet::from([seed]);
    let mut recipe = recipe("app");
    recipe.link_deps = refs(&["zlib"]);
    let inputs = key_inputs(&recipe, &store, &seeds, &no_options()).unwrap();
    assert_eq!(
        inputs.links[0].sonames.iter().collect::<Vec<_>>(),
        ["libz.so.1"]
    );

    std::fs::remove_dir_all(dir.path().join("payload-zlib-dynamic")).unwrap();
    TestPkg {
        files: &[("usr/lib/libz.so.2", b"z")],
        provides: &["so:libz.so.2"],
        ..TestPkg::new("zlib")
    }
    .add(&store, dir.path());
    let inputs = key_inputs(&recipe, &store, &seeds, &no_options()).unwrap();
    assert_eq!(
        inputs.links[0].sonames.iter().collect::<Vec<_>>(),
        ["libz.so.2"]
    );
}

#[test]
fn the_newest_entry_decides_the_options_of_a_link_dependency() {
    let dir = laft_test::tempdir();
    let store = Store::at(dir.path().join("store"));
    let old = BTreeMap::from([("ssl".to_owned(), OptionValue::Bool(false))]);
    TestPkg {
        version: "1.0",
        options: old,
        provides: &["so:libz.so.1"],
        ..TestPkg::new("zlib")
    }
    .add(&store, dir.path());
    std::fs::remove_dir_all(dir.path().join("payload-zlib-dynamic")).unwrap();
    let new = BTreeMap::from([("ssl".to_owned(), OptionValue::TRUE)]);
    TestPkg {
        version: "2.0",
        options: new,
        provides: &["so:libz.so.1"],
        ..TestPkg::new("zlib")
    }
    .add(&store, dir.path());
    let mut recipe = recipe("app");
    recipe.link_deps = refs(&["zlib"]);
    let inputs = key_inputs(&recipe, &store, &none(), &no_options()).unwrap();
    assert_eq!(inputs.links[0].options.get("ssl"), Some(&OptionValue::TRUE));
}

#[test]
fn a_pinned_view_holds_every_package_of_the_earlier_view_without_its_checks() {
    let dir = laft_test::tempdir();
    let store = store_with_base(dir.path());
    TestPkg::new("expect").add(&store, dir.path());
    let mut recipe = recipe("app");
    recipe.check_deps = refs(&["expect"]);
    let checked = assemble(
        &store,
        &none(),
        &recipe,
        true,
        &dir.path().join("checked"),
        None,
        &no_options(),
    )
    .unwrap();
    assert!(checked.packages.iter().any(|p| p.name.as_str() == "expect"));
    let pinned = checked.packages.iter().map(|p| p.id).collect();
    let again = assemble(
        &store,
        &none(),
        &recipe,
        false,
        &dir.path().join("again"),
        Some(&pinned),
        &no_options(),
    )
    .unwrap();
    assert_eq!(again.packages, checked.packages);
}

/// Test 14 of the options work: with `x11 = false` fixed for gtk4, the
/// app's build view holds the X11-free gtk4; with the declared defaults
/// it holds the default gtk4; and the two builds have different keys.
#[test]
fn the_option_context_and_the_defaults_decide_which_option_set_a_view_takes() {
    let dir = laft_test::tempdir();
    let store = store_with_base(dir.path());
    let values = |on: bool| BTreeMap::from([("x11".to_owned(), OptionValue::Bool(on))]);
    let seeded = TestPkg {
        options: values(true),
        ..TestPkg::new("gtk4")
    }
    .add(&store, dir.path());
    std::fs::remove_dir_all(dir.path().join("payload-gtk4-dynamic")).unwrap();
    let built = TestPkg {
        options: values(false),
        ..TestPkg::new("gtk4")
    }
    .add(&store, dir.path());
    let declarations = BTreeMap::from([(
        "gtk4".parse().unwrap(),
        vec![OptionDecl {
            name: "x11".to_owned(),
            kind: OptionType::Bool("bool".to_owned()),
            default: OptionValue::Bool(true),
            doc: "whether gtk4 was built with X11".to_owned(),
        }],
    )]);
    let defaults = defaults_of(declarations);
    let context = ViewOptions {
        values: BTreeMap::from([(
            "gtk4".parse().unwrap(),
            OptionRequest {
                fixed: BTreeMap::from([(
                    "x11".to_owned(),
                    FixedValue {
                        value: OptionValue::Bool(false),
                        origin: "the configuration".to_owned(),
                    },
                )]),
                preferred: BTreeMap::new(),
            },
        )]),
        declarations: defaults.declarations.clone(),
    };
    let mut recipe = recipe("app");
    recipe.link_deps = refs(&["gtk4"]);

    let gtk_of = |options: &ViewOptions, name: &str| {
        assemble(
            &store,
            &none(),
            &recipe,
            false,
            &dir.path().join(name),
            None,
            options,
        )
        .unwrap()
        .packages
        .iter()
        .find(|p| p.name.as_str() == "gtk4")
        .unwrap()
        .id
    };
    assert_eq!(gtk_of(&context, "context"), built, "the context fixes x11");
    assert_eq!(
        gtk_of(&defaults, "defaults"),
        seeded,
        "the defaults prefer the declared default"
    );

    let entries = usable(store_entries(&store).unwrap(), &none());
    let context_key = key_inputs_from(&recipe, &entries, &context).build_key();
    let defaults_key = key_inputs_from(&recipe, &entries, &defaults).build_key();
    assert_ne!(context_key, defaults_key);
    let links_of = |options: &ViewOptions| {
        key_inputs_from(&recipe, &entries, options)
            .links
            .first()
            .expect("the link input is there")
            .options
            .clone()
    };
    assert_eq!(
        links_of(&context).get("x11"),
        Some(&OptionValue::Bool(false))
    );
    assert_eq!(
        links_of(&defaults).get("x11"),
        Some(&OptionValue::Bool(true))
    );
}

#[test]
fn an_authorized_producer_must_supply_the_requested_output_and_identity() {
    let mut lib = recipe("lib");
    lib.option_values.insert("tool".into(), OptionValue::TRUE);
    let lib_dev: Name = "lib-dev".parse().unwrap();
    let lib_extra: Name = "lib-extra".parse().unwrap();
    let mut admission = StoreAdmission {
        owned: BTreeSet::from([lib.name.clone(), lib_dev.clone(), lib_extra.clone()]),
        producers: [lib.name.clone(), lib_dev.clone(), lib_extra]
            .into_iter()
            .map(|name| (name, BTreeMap::from([(Variant::Dynamic, lib.name.clone())])))
            .collect(),
        ..StoreAdmission::default()
    };
    for reference in refs(&["lib", "lib-dev@1{tool}"]) {
        assert!(admission.supplies(&reference, &lib), "{reference}");
    }
    for reference in refs(&["lib-dev@2", "lib-dev{!tool}", "lib-dev:static", "lib-extra"]) {
        assert!(!admission.supplies(&reference, &lib), "{reference}");
    }
    assert!(!admission.supplies(&"lib-dev".parse().unwrap(), &recipe("other")));
    lib.outputs.split.clear();
    assert!(!admission.supplies(&"lib-dev".parse().unwrap(), &lib));
    admission.owned.remove(&lib_dev);
    assert!(!admission.authorizes(&lib_dev, &Item::of(&lib)));
}

#[test]
fn admission_records_preserve_producers_without_relaxing_format_checks() {
    let legacy = br#"{"format":1,"admission":{"owned":["greet-dev"],"allowed":[],"hidden":[]}}"#;
    let mut admission = StoreAdmission::from_json(legacy).unwrap();
    assert!(admission.producers.is_empty());
    admission.producers.insert(
        "greet-dev".parse().unwrap(),
        BTreeMap::from([(Variant::Dynamic, "greet".parse().unwrap())]),
    );
    let encoded = admission.to_json().unwrap();
    assert_eq!(StoreAdmission::from_json(&encoded).unwrap(), admission);
    for invalid in [
        r#"{"format":1,"admission":{"owned":[],"allowed":[],"hidden":[],"producers":{}}}"#,
        r#"{"format":2,"admission":{"owned":[],"allowed":[],"hidden":[]}}"#,
        r#"{"format":2,"admission":{"owned":[],"allowed":[],"hidden":[],"producers":{},"unknown":[]}}"#,
        r#"{"format":2,"admission":{"owned":[],"allowed":[],"hidden":[],"producers":{}},"unknown":[]}"#,
        r#"{"format":3,"admission":{"owned":[],"allowed":[],"hidden":[],"producers":{}}}"#,
    ] {
        assert!(
            StoreAdmission::from_json(invalid.as_bytes()).is_err(),
            "{invalid}"
        );
    }
}

fn split_preference_parity_add(store: &Store, dir: &Path, origin: &str, x11: bool) -> StoreId {
    TestPkg {
        origin: Some(origin),
        options: BTreeMap::from([("x11".to_owned(), OptionValue::Bool(x11))]),
        ..TestPkg::new("mesa-extra")
    }
    .add(
        store,
        &dir.join(if x11 { "with-x11" } else { "without-x11" }),
    )
}

fn split_preference_parity_decl(default: bool) -> Vec<OptionDecl> {
    vec![OptionDecl {
        name: "x11".to_owned(),
        kind: OptionType::Bool("bool".to_owned()),
        default: OptionValue::Bool(default),
        doc: "Whether the package was built with X11.".to_owned(),
    }]
}

fn split_preference_parity_request(x11: bool) -> OptionRequest {
    OptionRequest {
        preferred: BTreeMap::from([("x11".to_owned(), OptionValue::Bool(x11))]),
        ..Default::default()
    }
}

fn split_preference_parity_selection(
    store: &Store,
    tree: &Path,
    options: &ViewOptions,
) -> (StoreId, OptionValue) {
    let mut recipe = recipe("app");
    recipe.link_deps = refs(&["mesa-extra"]);
    let entries = store_entries(store).unwrap();
    let view = assemble_from(
        &entries,
        store,
        &none(),
        &recipe,
        false,
        tree,
        None,
        options,
    )
    .unwrap();
    let selected = view
        .packages
        .iter()
        .find(|package| package.name.as_str() == "mesa-extra")
        .expect("the view contains mesa-extra");
    let inputs = key_inputs_from(&recipe, &entries, options);
    let [link] = inputs.links.as_slice() else {
        panic!("expected one link input, got {:?}", inputs.links);
    };
    assert_eq!(link.name.as_str(), "mesa-extra");
    (selected.id, link.options["x11"].clone())
}

#[test]
fn split_preference_parity_ranks_each_candidate_by_its_own_origin() {
    let dir = laft_test::tempdir();
    let store = store_with_base(dir.path());
    let mesa = split_preference_parity_add(&store, dir.path(), "mesa", true);
    let mesa_alt = split_preference_parity_add(&store, dir.path(), "mesa-alt", false);
    assert_ne!(mesa, mesa_alt);

    let mut options = defaults_of(BTreeMap::from([
        (name("mesa"), split_preference_parity_decl(false)),
        (name("mesa-alt"), split_preference_parity_decl(true)),
    ]));
    options
        .values
        .insert(name("mesa"), split_preference_parity_request(true));

    assert_eq!(
        split_preference_parity_selection(&store, &dir.path().join("view"), &options),
        (mesa, OptionValue::TRUE),
    );
}

#[test]
fn split_preference_parity_output_preference_overrides_soft_origin_value_but_not_fix() {
    let dir = laft_test::tempdir();
    let store = store_with_base(dir.path());
    let with_x11 = split_preference_parity_add(&store, dir.path(), "mesa", true);
    let without_x11 = split_preference_parity_add(&store, dir.path(), "mesa", false);
    assert_ne!(with_x11, without_x11);

    let mut options = defaults_of(BTreeMap::from([(
        name("mesa"),
        split_preference_parity_decl(false),
    )]));
    options.values = BTreeMap::from([
        (name("mesa"), split_preference_parity_request(false)),
        (name("mesa-extra"), split_preference_parity_request(true)),
    ]);
    assert_eq!(
        split_preference_parity_selection(&store, &dir.path().join("preferred"), &options),
        (with_x11, OptionValue::TRUE),
    );

    options.values.insert(
        name("mesa"),
        OptionRequest {
            fixed: BTreeMap::from([(
                "x11".to_owned(),
                FixedValue {
                    value: OptionValue::FALSE,
                    origin: "the build view".to_owned(),
                },
            )]),
            ..Default::default()
        },
    );
    assert_eq!(
        split_preference_parity_selection(&store, &dir.path().join("fixed"), &options),
        (without_x11, OptionValue::FALSE),
    );
}

#[test]
fn split_preference_parity_ignores_undeclared_output_preferences() {
    let dir = laft_test::tempdir();
    let store = store_with_base(dir.path());
    split_preference_parity_add(&store, dir.path(), "mesa", true);
    let without_x11 = split_preference_parity_add(&store, dir.path(), "mesa-alt", false);
    let mut options = no_options();
    options
        .values
        .insert(name("mesa-extra"), split_preference_parity_request(true));

    assert_eq!(
        split_preference_parity_selection(&store, &dir.path().join("view"), &options),
        (without_x11, OptionValue::FALSE),
    );
}

#[test]
fn split_preference_parity_breaks_ties_by_store_id_in_either_order() {
    let dir = laft_test::tempdir();
    let store = Store::at(dir.path().join("store"));
    let add = |origin| {
        TestPkg {
            origin: Some(origin),
            variant: Variant::Static,
            options: BTreeMap::from([("x11".to_owned(), OptionValue::TRUE)]),
            ..TestPkg::new("mesa-extra")
        }
        .add(&store, &dir.path().join(origin))
    };
    let a = add("mesa");
    let b = add("mesa-alt");
    assert_ne!(a, b);
    let expected = a.min(b);
    let options = defaults_of(BTreeMap::from([
        (name("mesa"), split_preference_parity_decl(true)),
        (name("mesa-alt"), split_preference_parity_decl(true)),
    ]));
    let mut recipe = recipe("app");
    recipe.variant = Variant::Static;
    recipe.link_deps = refs(&["mesa-extra:static"]);
    let mut entries = store_entries(&store).unwrap();
    for _ in 0..2 {
        let selected = select(
            &entries,
            &recipe.link_deps,
            "app",
            None,
            &options,
            Vec::new(),
        )
        .unwrap();
        assert_eq!(selected.packages, BTreeSet::from([expected]));
        let inputs = key_inputs_from(&recipe, &entries, &options);
        assert_eq!(inputs.statics.len(), 1);
        assert_eq!(inputs.statics[0].id, expected);
        entries.reverse();
    }
}
