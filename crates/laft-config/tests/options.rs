//! The generated `PackageOptions` module: what it type checks, and what
//! a load records about it.

mod support;

use std::collections::BTreeMap;

use laft_config::IndexOptions;
use laft_core::{Name, OptionValue};
use laft_index::{OptionDecl, OptionType};
use support::{DISKS, config_dir};

/// The declarations of mesa, as an index records them.
fn mesa_options() -> IndexOptions {
    let name = "mesa".parse::<Name>().expect("a name");
    IndexOptions {
        options: [(
            name,
            vec![
                OptionDecl {
                    name: "llvm".to_owned(),
                    kind: OptionType::Bool("bool".to_owned()),
                    default: OptionValue::Bool(true),
                    doc: "Build the LLVM pipe.".to_owned(),
                },
                OptionDecl {
                    name: "vulkan".to_owned(),
                    kind: OptionType::Tags(vec![
                        "all".to_owned(),
                        "amd".to_owned(),
                        "intel".to_owned(),
                    ]),
                    default: OptionValue::Tag("all".to_owned()),
                    doc: "The Vulkan drivers.".to_owned(),
                },
            ],
        )]
        .into_iter()
        .collect(),
        profile: BTreeMap::new(),
    }
}

/// Writes a configuration whose body is `body` and loads it with the
/// declarations of `options`.
fn load(body: &str, options: &IndexOptions) -> Result<laft_config::Loaded, laft_config::Report> {
    let dir = config_dir(&[("system.stav", &format!("system {{\n{DISKS}\n{body}\n}}\n"))]);
    support::load_with(dir.path(), options)
}

#[test]
fn discovery_accepts_option_assignments_and_a_service_read() {
    let dir = config_dir(&[
        (
            "system.stav",
            &format!(
                r#"fn display_options() -> Part<System> = part {{
  package {{ mesa {{ llvm = false }} }}
}}

system {{
  {DISKS}
  include display_options()
  package.mesa.vulkan = default(amd)
  package {{ mesa {{ llvm = force(true) }} }}
  view work {{ package.mesa.llvm = false }}
  service display {{ enable = self.package.mesa.llvm, exec = ["/usr/bin/true"] }}
  overlay local {{ path = ./overlay }}
}}
"#
            ),
        ),
        ("overlay/recipes.stav", "extends = [\"core\"]\n"),
    ]);
    let discovered = laft_config::discover(
        dir.path(),
        &dir.path().join("system.stav"),
        &support::recipe_repo,
        support::fixture_options(),
    )
    .unwrap_or_else(|report| panic!("discovery failed:\n{report}"));
    assert!(
        discovered
            .repos()
            .contains_key(&"core".parse().expect("a valid name"))
    );
    assert!(
        discovered
            .overlays()
            .contains_key(&"local".parse().expect("a valid name"))
    );

    let loaded = discovered
        .load(&support::any_package, &mesa_options())
        .unwrap_or_else(|error| panic!("typed load failed:\n{error}"));
    assert_eq!(discovered.repos(), &loaded.config.repos);
    assert_eq!(discovered.overlays(), &loaded.config.overlays);
    assert!(loaded.config.services.services["display"].enable);
    let mesa = &"mesa".parse::<Name>().expect("a valid name");
    let system = &loaded.options[&"system".parse::<Name>().expect("a valid name")];
    let work = &loaded.options[&"work".parse::<Name>().expect("a valid name")];
    assert_eq!(system.fixed[mesa]["llvm"].value, OptionValue::Bool(true));
    assert_eq!(
        system.preferred[mesa]["vulkan"],
        OptionValue::Tag("amd".into())
    );
    assert_eq!(work.fixed[mesa]["llvm"].value, OptionValue::Bool(false));
}

#[test]
fn discovery_reports_a_repository_read_of_package_at_the_source() {
    let dir = config_dir(&[(
        "system.stav",
        r#"system {
  let use_mirror = self.package.mesa.llvm
  repo core { url = if use_mirror { "https://example.org/mirror" } else { "https://example.org/core" } }
}
"#,
    )]);
    let report = laft_config::repos_with_options(dir.path(), support::fixture_options())
        .expect_err("repositories cannot depend on package options");
    let report = support::without_fixture_permissions(&report);
    assert_eq!(support::codes(&report), ["C1707"]);
    let diagnostic = &report
        .iter()
        .next()
        .expect("the discovery diagnostic")
        .diagnostic;
    assert!(diagnostic.message.contains("System.package"), "{report}");
    assert!(
        report
            .iter()
            .next()
            .expect("the discovery diagnostic")
            .file
            .is_some(),
        "{report}"
    );
    assert!(!diagnostic.labels.is_empty(), "{report}");
}

fn opaque_repository_read(source: &str) -> laft_config::Report {
    let dir = config_dir(&[("system.stav", source)]);
    let report = laft_config::discover(
        dir.path(),
        &dir.path().join("system.stav"),
        &support::recipe_repo,
        support::fixture_options(),
    )
    .expect_err("repositories cannot depend on package options");
    let report = support::without_fixture_permissions(&report);
    assert_eq!(support::codes(&report), ["C1707"], "{report}");
    let item = report.iter().next().expect("the discovery diagnostic");
    assert!(
        item.diagnostic.message.contains("System.package"),
        "{report}"
    );
    let file = item.file.expect("the read has a source location");
    assert_eq!(
        report.file_name(file),
        dir.path().join("system.stav").to_str()
    );
    report
}

#[test]
fn discovery_rejects_a_direct_package_read_in_repos() {
    let report = opaque_repository_read(
        r#"system {
  repos = if self.package.mesa.llvm { {} } else {
    { extra = { url = "https://example.org/extra",
                key = "RWSO9Zvh1ju0E6MO5PDnzQFYnptNxsLpLdwYSfm5Cs4Jc+14umRuka1M" } }
  }
}
"#,
    );
    assert_eq!(support::pointed_at(&report, 0), "self.package");
}

#[test]
fn discovery_rejects_a_repository_url_reading_package_through_a_function() {
    opaque_repository_read(
        r#"fn mirror() -> Str = if (System {}).package.mesa.llvm {
  "https://example.org/mirror"
} else {
  "https://example.org/core"
}

system { repo core { url = mirror() } }
"#,
    );
}

#[test]
fn discovery_rejects_a_repository_url_reading_package_through_a_field_default() {
    let source = r#"struct Mirror {
  url: Str = if (System {}).package.mesa.llvm {
    "https://example.org/mirror"
  } else {
    "https://example.org/core"
  }
}

system { repo core { url = (Mirror {}).url } }
"#;
    let dir = config_dir(&[("system.stav", source)]);
    let typed = laft_config::evaluate_with_options(
        dir.path(),
        &dir.path().join("system.stav"),
        &mesa_options(),
        support::fixture_options(),
    )
    .unwrap_or_else(|report| panic!("the field default works with typed options:\n{report}"));
    let url = typed
        .evaluated
        .value_at(&stav::AttrPath::new(["system", "repos", "core", "url"]))
        .expect("the typed repository has a URL");
    assert_eq!(url.to_canonical_json(), r#""https://example.org/mirror""#);
    opaque_repository_read(source);
}

#[test]
fn discovery_rejects_a_generated_option_type_in_a_function_signature() {
    let dir = config_dir(&[(
        "system.stav",
        "fn use_driver(driver: Mesa_Vulkan) -> Bool = driver == amd\nsystem {}\n",
    )]);
    let entry = dir.path().join("system.stav");
    laft_config::evaluate_with_options(
        dir.path(),
        &entry,
        &mesa_options(),
        support::fixture_options(),
    )
    .unwrap_or_else(|report| {
        panic!("the generated type is valid in a typed evaluation:\n{report}")
    });
    let report = laft_config::discover(
        dir.path(),
        &entry,
        &support::recipe_repo,
        support::fixture_options(),
    )
    .expect_err("generated types are unavailable outside package assignments during discovery");
    let report = support::without_fixture_permissions(&report);
    assert_eq!(support::codes(&report), ["E0302"], "{report}");
    assert_eq!(support::pointed_at(&report, 0), "Mesa_Vulkan");
}

#[test]
fn typed_evaluation_replays_the_discovered_imports_after_an_edit() {
    let dir = config_dir(&[
        ("system.stav", "system { include \"./settings.stav\" }\n"),
        (
            "settings.stav",
            &format!("{DISKS}\nhostname = \"original\"\npackage.mesa.llvm = false\n"),
        ),
    ]);
    let discovery = laft_config::discover(
        dir.path(),
        &dir.path().join("system.stav"),
        &support::recipe_repo,
        support::fixture_options(),
    )
    .unwrap_or_else(|report| panic!("discovery failed:\n{report}"));
    std::fs::write(dir.path().join("settings.stav"), "hostname = \"edited\"\n")
        .expect("the import is writable");
    let loaded = discovery
        .load(&support::any_package, &mesa_options())
        .unwrap_or_else(|error| panic!("typed load failed:\n{error}"));
    assert_eq!(loaded.config.etc.hostname, "original");
    assert_eq!(loaded.files.len(), 2);
}

#[test]
fn a_typo_in_an_option_name_suggests_the_declared_one() {
    let report = load("package.mesa.llvn = false", &mesa_options()).unwrap_err();
    assert_eq!(support::codes(&report), ["E0302"]);
    let error = report.iter().next().expect("one diagnostic");
    assert!(
        error.diagnostic.message.contains("has no field `llvn`"),
        "{}",
        error.diagnostic.message
    );
    assert_eq!(
        error.diagnostic.help.as_deref(),
        Some("did you mean `llvm`?")
    );
}

#[test]
fn a_typo_in_a_bool_value_suggests_the_literal() {
    let report = load("package.mesa.llvm = flase", &mesa_options()).unwrap_err();
    assert_eq!(support::codes(&report), ["E0302"]);
    assert_eq!(
        report.iter().next().unwrap().diagnostic.help.as_deref(),
        Some("did you mean `false`?")
    );
}

#[test]
fn a_tag_the_option_does_not_declare_is_a_type_error() {
    let report = load("package.mesa.vulkan = nvidia", &mesa_options()).unwrap_err();
    let message = report.iter().next().unwrap().diagnostic.message.clone();
    assert!(
        message.contains("which is not a variant of `Mesa_Vulkan`"),
        "{message}"
    );
}

#[test]
fn an_option_no_repository_declares_is_an_unknown_field() {
    let report = load("package.mesa.llvm = false", &support::no_options()).unwrap_err();
    assert_eq!(support::codes(&report), ["E0302"]);
    let message = report.iter().next().unwrap().diagnostic.message.clone();
    assert!(message.contains("has no field `mesa`"), "{message}");
}

#[test]
fn declared_options_type_check_and_take_their_defaults() {
    let loaded =
        load("package { mesa { vulkan = amd } }", &mesa_options()).expect("the options check");
    assert!(loaded.warnings.is_empty());
}

#[test]
fn a_view_can_set_its_own_options() {
    let body = "view web { groups = [], package.mesa.llvm = false }";
    let loaded = load(body, &mesa_options()).expect("the view checks");
    assert!(
        loaded
            .config
            .views
            .contains_key(&"web".parse().expect("a name"))
    );
}

#[test]
fn the_generated_module_is_recorded_and_not_a_file() {
    let loaded = load("package.mesa.llvm = false", &mesa_options()).expect("loads");
    assert!(
        loaded
            .package_module
            .contains("type Mesa_Vulkan = all | amd | intel")
    );
    assert!(loaded.package_module.contains("struct Mesa_Options {"));
    assert!(loaded.package_module.contains("llvm:   Bool = true"));
    assert!(
        !loaded
            .files
            .iter()
            .any(|f| f.path.contains("package-options")),
        "the generated module is not a file of the configuration: {:?}",
        loaded.files
    );
}

#[test]
fn the_schema_describes_the_generated_options() {
    let schema = laft_config::schema(&mesa_options()).expect("the prelude checks");
    let package = schema
        .structs
        .iter()
        .find(|s| s.name == "PackageOptions")
        .expect("the generated struct is in the schema");
    assert_eq!(package.fields.len(), 1);
    assert_eq!(package.fields[0].name, "mesa");
    assert_eq!(package.fields[0].ty, "Mesa_Options");
    let options = schema
        .structs
        .iter()
        .find(|s| s.name == "Mesa_Options")
        .expect("the options struct is in the schema");
    assert_eq!(
        options
            .fields
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>(),
        ["llvm", "vulkan"]
    );
    assert_eq!(
        options.fields[0].doc.as_deref(),
        Some("Build the LLVM pipe.")
    );
    assert!(schema.sums.iter().any(|s| s.name == "Mesa_Vulkan"));
}

#[test]
fn unset_options_prefer_their_declared_defaults() {
    let loaded = load("", &mesa_options()).expect("loads");
    let values = &loaded.options[&"system".parse::<Name>().expect("a name")];
    assert!(values.fixed.is_empty());
    assert_eq!(
        values.preferred[&"mesa".parse::<Name>().expect("a name")]["llvm"],
        OptionValue::Bool(true)
    );
    assert_eq!(
        values.preferred[&"mesa".parse::<Name>().expect("a name")]["vulkan"],
        OptionValue::Tag("all".to_owned())
    );
}

#[test]
fn plain_and_forced_values_are_fixed_and_defaults_are_preferred() {
    let body = "package { mesa { llvm = false, vulkan = default(amd) } }";
    let loaded = load(body, &mesa_options()).expect("loads");
    let values = &loaded.options[&"system".parse::<Name>().expect("a name")];
    let mesa = &"mesa".parse::<Name>().expect("a name");
    assert_eq!(values.fixed[mesa]["llvm"].value, OptionValue::Bool(false));
    assert_eq!(
        values.preferred[mesa]["vulkan"],
        OptionValue::Tag("amd".to_owned())
    );
    let body = "package.mesa.llvm = force(false)";
    let loaded = load(body, &mesa_options()).expect("loads");
    let values = &loaded.options[&"system".parse::<Name>().expect("a name")];
    assert_eq!(
        values.fixed[&"mesa".parse::<Name>().expect("a name")]["llvm"].value,
        OptionValue::Bool(false)
    );
}

#[test]
fn profile_values_are_preferred_and_lose_to_the_configuration() {
    let mut options = mesa_options();
    options.profile.insert(
        "mesa".parse::<Name>().expect("a name"),
        [("llvm".to_owned(), OptionValue::Bool(false))]
            .into_iter()
            .collect(),
    );
    let loaded = load("", &options).expect("loads");
    let values = &loaded.options[&"system".parse::<Name>().expect("a name")];
    let mesa = &"mesa".parse::<Name>().expect("a name");
    assert_eq!(values.preferred[mesa]["llvm"], OptionValue::Bool(false));
    assert_eq!(
        values.preferred[mesa]["vulkan"],
        OptionValue::Tag("all".to_owned())
    );
    let loaded = load("package.mesa.llvm = default(true)", &options).expect("loads");
    let values = &loaded.options[&"system".parse::<Name>().expect("a name")];
    assert_eq!(values.preferred[mesa]["llvm"], OptionValue::Bool(true));
    let loaded = load("package.mesa.llvm = false", &options).expect("loads");
    let values = &loaded.options[&"system".parse::<Name>().expect("a name")];
    assert_eq!(values.fixed[mesa]["llvm"].value, OptionValue::Bool(false));
    assert_eq!(
        values.preferred[mesa]["llvm"],
        OptionValue::Bool(false),
        "the profile's value stays preferred beside the fixed value"
    );
}

#[test]
fn every_view_resolves_from_the_system_and_merges_over_it() {
    let mut options = mesa_options();
    options.profile.insert(
        "mesa".parse::<Name>().expect("a name"),
        [("llvm".to_owned(), OptionValue::Bool(false))]
            .into_iter()
            .collect(),
    );
    let body = concat!(
        "package.mesa.vulkan = amd\n",
        "view web { package.mesa.vulkan = default(intel), package.mesa.llvm = false }\n",
        "view bare { inherit = none }\n",
    );
    let loaded = load(body, &options).expect("loads");
    let mesa = &"mesa".parse::<Name>().expect("a name");
    let web = &loaded.options[&"web".parse::<Name>().expect("a name")];
    assert_eq!(web.fixed[mesa]["llvm"].value, OptionValue::Bool(false));
    assert_eq!(
        web.fixed[mesa]["vulkan"].value,
        OptionValue::Tag("amd".to_owned())
    );
    assert_eq!(
        web.preferred[mesa]["vulkan"],
        OptionValue::Tag("all".to_owned()),
        "the declared default stays preferred beside the fixed value"
    );
    let bare = &loaded.options[&"bare".parse::<Name>().expect("a name")];
    assert_eq!(
        bare.fixed[mesa]["vulkan"].value,
        OptionValue::Tag("amd".to_owned()),
        "inherit = none governs package requests, not option values"
    );
    assert_eq!(bare.preferred[mesa]["llvm"], OptionValue::Bool(false));
    assert_eq!(
        bare.preferred[mesa]["vulkan"],
        OptionValue::Tag("all".to_owned()),
        "the declared default stays preferred beside the fixed value"
    );
    let system = &loaded.options[&"system".parse::<Name>().expect("a name")];
    assert_eq!(
        system.fixed[mesa]["vulkan"].value,
        OptionValue::Tag("amd".to_owned())
    );
    assert_eq!(system.preferred[mesa]["llvm"], OptionValue::Bool(false));
}

#[test]
fn a_view_default_does_not_lift_a_fixed_value_of_the_system() {
    let body = concat!(
        "package.mesa.llvm = false\n",
        "view web { package.mesa.vulkan = default(intel) }\n",
    );
    let loaded = load(body, &mesa_options()).expect("loads");
    let mesa = &"mesa".parse::<Name>().expect("a name");
    let web = &loaded.options[&"web".parse::<Name>().expect("a name")];
    assert_eq!(web.fixed[mesa]["llvm"].value, OptionValue::Bool(false));
    assert_eq!(
        web.preferred[mesa]["vulkan"],
        OptionValue::Tag("intel".to_owned()),
        "the view's default holds for the options nothing fixes"
    );
    assert_eq!(
        web.preferred[mesa]["llvm"],
        OptionValue::Bool(true),
        "the declared default stays preferred beside the fixed value"
    );
}

#[test]
fn the_schema_without_options_has_no_package_field() {
    let schema = laft_config::schema(&support::no_options()).expect("the prelude checks");
    let package = schema
        .structs
        .iter()
        .find(|s| s.name == "PackageOptions")
        .expect("the empty struct is in the schema");
    assert!(package.fields.is_empty());
}

#[test]
fn a_package_whose_option_is_named_options_still_type_checks() {
    let mesa = "mesa".parse::<Name>().expect("a name");
    let options = IndexOptions {
        options: [(
            mesa.clone(),
            vec![OptionDecl {
                name: "options".to_owned(),
                kind: OptionType::Tags(vec!["full".to_owned(), "slim".to_owned()]),
                default: OptionValue::Tag("full".to_owned()),
                doc: "The package shape.".to_owned(),
            }],
        )]
        .into_iter()
        .collect(),
        profile: BTreeMap::new(),
    };
    let loaded = load("package.mesa.options = slim", &options).expect("loads");
    let values = &loaded.options[&"system".parse::<Name>().expect("a name")];
    assert_eq!(
        values.fixed[&mesa]["options"].value,
        OptionValue::Tag("slim".to_owned())
    );
}

#[test]
fn the_repositories_are_readable_when_the_options_do_not_type_check() {
    let body = concat!(
        "repo core { url = \"https://example.invalid/core\", ",
        "key = \"RWSO9Zvh1ju0E6MO5PDnzQFYnptNxsLpLdwYSfm5Cs4Jc+14umRuka1M\" }\n",
        "package.mesa.vulkan = amd\n",
    );
    let dir = config_dir(&[("system.stav", &format!("system {{\n{DISKS}\n{body}\n}}\n"))]);
    assert!(support::load(dir.path()).is_err());
    let repos = laft_config::repos_with_options(dir.path(), support::fixture_options())
        .expect("the repositories are read")
        .repos;
    let core = repos[&"core".parse::<Name>().expect("a name")].clone();
    assert_eq!(core.url, "https://example.invalid/core");
    assert_eq!(core.channel.to_string(), "current");
}

#[test]
fn an_option_the_module_leaves_out_is_reported() {
    let mesa = "mesa".parse::<Name>().expect("a name");
    let options = IndexOptions {
        options: [(
            mesa,
            vec![
                OptionDecl {
                    name: "type".to_owned(),
                    kind: OptionType::Bool("bool".to_owned()),
                    default: OptionValue::Bool(true),
                    doc: "d".to_owned(),
                },
                OptionDecl {
                    name: "flavor".to_owned(),
                    kind: OptionType::Tags(vec!["one".to_owned(), "none".to_owned()]),
                    default: OptionValue::Tag("one".to_owned()),
                    doc: "d".to_owned(),
                },
                OptionDecl {
                    name: "keep".to_owned(),
                    kind: OptionType::Bool("bool".to_owned()),
                    default: OptionValue::Bool(true),
                    doc: "d".to_owned(),
                },
            ],
        )]
        .into_iter()
        .collect(),
        profile: BTreeMap::new(),
    };
    let loaded = load("package.mesa.keep = false", &options).expect("loads");
    let notes: Vec<String> = loaded
        .warnings
        .iter()
        .filter(|d| d.diagnostic.code == "C0905")
        .map(|d| d.diagnostic.message.clone())
        .collect();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(
        notes[0].contains("the option type of package mesa is left out: type is a Stav keyword"),
        "{notes:?}"
    );
    assert!(
        notes[1].contains(
            "the option flavor of package mesa is left out: the tag none cannot be a variant"
        ),
        "{notes:?}"
    );
}

#[test]
fn fixed_values_remember_where_the_configuration_set_them() {
    let loaded = load("package { mesa { llvm = false } }", &mesa_options()).expect("loads");
    let values = &loaded.options[&"system".parse::<Name>().expect("a name")];
    let llvm = &values.fixed[&"mesa".parse::<Name>().expect("a name")]["llvm"];
    assert_eq!(llvm.value, OptionValue::Bool(false));
    assert!(llvm.origin.contains("system.stav"), "{}", llvm.origin);
    let (rest, col) = llvm.origin.rsplit_once(':').expect("a column");
    let (_, line) = rest.rsplit_once(':').expect("a line");
    assert!(line.parse::<usize>().is_ok(), "{}", llvm.origin);
    assert!(line != "0" && !col.is_empty(), "{}", llvm.origin);
    let parsed: usize = col.parse().expect("a numeric column");
    assert!(parsed >= 1, "{}", llvm.origin);
}
