use std::path::PathBuf;

use laft_core::Variant;

use super::*;
use crate::Target;
use crate::loader::Scope;

/// The example recipe repository of the integration tests.
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core")
}

/// The evaluated `package` value of `name` in the repository at `root`,
/// for `variant`.
fn evaluated(root: &Path, name: &str, variant: Variant) -> Value {
    let host = host::host(vec![root.to_path_buf()], Scope::Package(name.to_owned()));
    let spec = RootSpec {
        root_struct: "Recipes".to_owned(),
        entries: vec![root.join("recipes").join(name).join("package.stav")],
        import_roots: vec![ImportRoot::new(root)],
    };
    let checked = stav::check(&host, &spec).expect("the recipe checks");
    let evaluated = checked
        .eval_with(&Limits::default(), &Target::new(variant).values())
        .expect("the recipe evaluates");
    evaluated
        .value_at(&AttrPath::new(["packages", name]))
        .expect("the package is declared")
        .clone()
}

/// Maps a path below `root` the way the sandbox sees it, as the repository
/// `core`, and hashes the file.
fn sandbox(root: &Path) -> impl FnMut(&[&str], &Path) -> Option<FileRef> + '_ {
    move |_, path| {
        let rel = path.strip_prefix(root).ok()?.to_str()?;
        let rel = rel.strip_prefix("recipes/")?;
        Some(FileRef {
            path: format!("/build/recipes/core/{rel}"),
            blake3: Blake3Hash::of(&std::fs::read(path).ok()?),
        })
    }
}

fn record_of(root: &Path, name: &str, variant: Variant) -> Json {
    let value = evaluated(root, name, variant);
    let name: Name = name.parse().expect("a name");
    record(&name, &value, Defaults::prelude(), &mut sandbox(root)).expect("a record")
}

#[test]
fn the_record_of_zlib_is_the_vector() {
    let record = record_of(&fixtures(), "zlib", Variant::Dynamic);
    let json = String::from_utf8(laft_core::to_canonical_json(&record).unwrap()).unwrap();
    assert_eq!(
        json,
        concat!(
            r#"{"build":{"args":["--prefix=/usr","--libdir=/usr/lib"],"standard_args":false,"#,
            r#""style":"configure"},"format":1,"homepage":"https://zlib.net","license":["Zlib"],"#,
            r#""name":"zlib","sources":{"main":{"#,
            r#""sha256":"sha256:9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23"}},"#,
            r#""summary":"Compression library implementing the deflate method","#,
            r#""variants":["dynamic","static"],"version":"1.3.1"}"#
        )
    );
    assert_eq!(
        Blake3Hash::of(json.as_bytes()).to_string(),
        "b3:k3qrcpfxgdz2co7lrbvnozq6b7e3yecot4tcuzaso55hqrqowqua"
    );
}

#[test]
fn operations_urls_and_defaults_stay_out_of_the_record() {
    let record = record_of(&fixtures(), "zlib", Variant::Dynamic);
    let object = record.as_object().expect("an object");
    for field in ["update", "cpe", "maintainers", "ci", "rev", "lto", "phases"] {
        assert!(!object.contains_key(field), "{field} is left out: {record}");
    }
    assert!(!record.to_string().contains("zlib.net/zlib-"), "{record}");
}

#[test]
fn the_variant_reaches_the_record_through_what_the_recipe_reads() {
    let dynamic = record_of(&fixtures(), "zlib", Variant::Dynamic);
    let static_ = record_of(&fixtures(), "zlib", Variant::Static);
    assert_eq!(
        static_["build"]["args"],
        serde_json::json!(["--prefix=/usr", "--libdir=/usr/lib", "--static"])
    );
    assert_ne!(dynamic, static_);
}

#[test]
fn a_field_is_left_out_whenever_it_equals_its_default() {
    let value = |lto: bool| Value::Struct {
        name: "Package".to_owned(),
        fields: vec![
            ("version".to_owned(), Value::Str("1.0".to_owned())),
            ("lto".to_owned(), Value::Bool(lto)),
        ],
    };
    let defaults = |lto: bool| Defaults {
        structs: BTreeMap::from([(
            "Package".to_owned(),
            BTreeMap::from([("lto".to_owned(), Value::Bool(lto))]),
        )]),
        styles: BTreeMap::new(),
    };
    let name: Name = "hello".parse().unwrap();
    let mut none = |_: &[&str], _: &Path| None;
    let before = record(&name, &value(false), &defaults(false), &mut none);
    let after = record(&name, &value(true), &defaults(true), &mut none);
    assert_eq!(before, after, "a new default changes no record");
    let set = record(&name, &value(true), &defaults(false), &mut none).unwrap();
    assert_eq!(set["lto"], serde_json::json!(true));
}

#[test]
fn sets_are_sorted_and_paths_are_sandbox_paths_with_their_hashes() {
    let dir = laft_test::tempdir();
    let file = dir.path().join("recipes/hello/fix.patch");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "a patch").unwrap();
    let value = Value::Struct {
        name: "Package".to_owned(),
        fields: vec![
            (
                "provides".to_owned(),
                Value::Set(vec![
                    Value::Str("virtual:b".to_owned()),
                    Value::Str("virtual:a".to_owned()),
                ]),
            ),
            (
                "patches".to_owned(),
                Value::List(vec![Value::Path {
                    root: dir.path().to_path_buf(),
                    rel: "recipes/hello/fix.patch".to_owned(),
                }]),
            ),
        ],
    };
    let name: Name = "hello".parse().unwrap();
    let got = record(
        &name,
        &value,
        &Defaults::default(),
        &mut sandbox(dir.path()),
    )
    .unwrap();
    assert_eq!(
        got["provides"],
        serde_json::json!(["virtual:a", "virtual:b"])
    );
    assert_eq!(
        got["patches"],
        serde_json::json!([{
            "path": "/build/recipes/core/hello/fix.patch",
            "blake3": Blake3Hash::of(b"a patch").to_string(),
        }])
    );
}

#[test]
fn the_prelude_defaults_cover_every_build_style_and_block() {
    let defaults = Defaults::prelude();
    let schema = checked(String::new()).schema();
    let build = schema.sums.iter().find(|s| s.name == BUILD).unwrap();
    for variant in &build.variants {
        assert!(
            defaults.styles.contains_key(&variant.name),
            "{}: {defaults:?}",
            variant.name
        );
    }
    let package = schema.structs.iter().find(|s| s.name == "Package").unwrap();
    for field in &package.fields {
        if OPERATIONS.contains(&field.name.as_str()) {
            continue;
        }
        for other in &schema.structs {
            let named = field
                .ty
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| word == other.name);
            assert!(
                !named || defaults.structs.contains_key(&other.name),
                "{} of {}: {defaults:?}",
                other.name,
                field.name
            );
        }
    }
    assert_eq!(
        defaults.styles["kernel"].get("make_args"),
        Some(&Value::List(vec![]))
    );
    assert!(!defaults.styles["kernel"].contains_key("config"));
    let package = &defaults.structs["Package"];
    assert_eq!(package.get("check"), Some(&Value::Bool(true)));
    assert!(!package.contains_key("version"));
    assert_eq!(
        package.get("sources"),
        Some(&Value::Map(vec![])),
        "a block probe sets no package default"
    );
    assert_eq!(
        defaults.structs["Vendor"].get("source"),
        Some(&Value::Str("main".to_owned()))
    );
    assert!(!defaults.structs["Subpackage"].contains_key("files"));
}

#[test]
fn the_blocks_of_a_recipe_keep_only_what_the_recipe_sets() {
    let openssl = record_of(&fixtures(), "openssl", Variant::Dynamic);
    let libs = openssl["subpackages"]["libs"].as_object().unwrap();
    let mut keys: Vec<&str> = libs.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["files", "summary"], "{openssl}");
    let phases = openssl["phases"].as_object().unwrap();
    let mut keys: Vec<&str> = phases.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["build", "check", "configure", "install", "post_install"]
    );
    let ripgrep = record_of(&fixtures(), "ripgrep", Variant::Dynamic);
    let vendor = ripgrep["vendors"]["cargo"].as_object().unwrap();
    assert_eq!(vendor.keys().collect::<Vec<_>>(), ["sha256"], "{ripgrep}");
}

#[test]
fn the_record_holds_the_dependencies_as_the_recipe_writes_them() {
    let repos = crate::Repos::open(&[fixtures()]).unwrap();
    let converted = |name: &str, variant: Variant| {
        repos
            .evaluate(&name.parse().unwrap())
            .unwrap()
            .recipes
            .into_iter()
            .find(|r| r.variant == variant)
            .unwrap()
    };
    let texts = |deps: &[laft_core::PkgRef]| -> Vec<String> {
        deps.iter().map(ToString::to_string).collect()
    };
    let linux = record_of(&fixtures(), "linux", Variant::Dynamic);
    assert_eq!(
        linux["build_deps"],
        serde_json::json!([
            "bc", "bison", "cpio", "elfutils", "flex", "kmod", "openssl", "pahole", "perl"
        ])
    );
    assert!(texts(&converted("linux", Variant::Dynamic).build_deps).contains(&"bash".to_owned()));
    let ripgrep = record_of(&fixtures(), "ripgrep", Variant::Static);
    assert_eq!(
        ripgrep["build_deps"],
        serde_json::json!(["pkgconf", "rust"])
    );
    assert_eq!(ripgrep["link_deps"], serde_json::json!(["pcre2"]));
    assert_eq!(
        texts(&converted("ripgrep", Variant::Static).link_deps),
        ["pcre2:static"]
    );
}
