use std::collections::BTreeMap;
use std::os::unix::fs::symlink;

use laft_core::OptionValue;
use laft_fetch::Mirrors;
use laft_index::AcceptedIndex;

use super::*;

#[test]
fn names_one_edit_apart_are_similar() {
    assert!(similar("htop", "hto"));
    assert!(similar("htop", "htoq"));
    assert!(!similar("htop", "htpo"), "a transposition is two edits");
    assert!(similar("ripgrep", "ripgre"));
    assert!(similar("vim", "vin"));
    assert!(!similar("vim", "emacs"));
    assert!(!similar("abc", "abcde"));
}

#[test]
fn generation_links_are_read_by_their_last_component() {
    let dir = laft_test::tempdir();
    let link = dir.path().join("system");
    assert_eq!(link_number(&link).expect("absent is fine"), None);
    symlink("mounts/42", &link).expect("can link");
    assert_eq!(link_number(&link).expect("a number"), Some(42));
    let bad = dir.path().join("bad");
    symlink("mounts/x", &bad).expect("can link");
    assert!(link_number(&bad).is_err());
}

#[test]
fn the_esp_comes_from_the_default_generation_s_configuration() {
    let dir = laft_test::tempdir();
    let root = Root::new(dir.path());
    assert_eq!(recorded_esp(&root), None);
    for (number, esp) in [(1, "/efi"), (2, "/boot/efi")] {
        let gen_dir = dir.path().join(format!("laft/gens/{number}"));
        std::fs::create_dir_all(&gen_dir).expect("writable");
        let config = format!("{{\"boot\": {{\"esp\": \"{esp}\"}}}}");
        std::fs::write(gen_dir.join("config.json"), config).expect("writable");
    }
    assert_eq!(
        recorded_esp(&root).as_deref(),
        Some("/boot/efi"),
        "the newest"
    );
    symlink("1", dir.path().join("laft/gens/default")).expect("can link");
    assert_eq!(recorded_esp(&root).as_deref(), Some("/efi"), "the default");
}

#[test]
fn only_paths_below_the_root_are_renamed() {
    let root = Path::new("/mnt");
    let seen = |path: &str| seen_from(root, path);
    assert_eq!(
        seen("/mnt/etc/laft/system.stav:9:31").as_deref(),
        Some("/etc/laft/system.stav:9:31")
    );
    assert_eq!(seen("/mntx/etc/laft/system.stav"), None);
    assert_eq!(seen("/srv/etc/laft/system.stav"), None);
    assert_eq!(seen("boot.kernel"), None);
    assert_eq!(seen_from(Path::new("/"), "/etc/laft/system.stav"), None);
}

/// The environment of a root, quiet so that tests print nothing.
fn env_of(root: &Path) -> Env {
    let global = crate::cli::Global {
        config: None,
        root: Some(root.to_path_buf()),
        json: false,
        color: None,
        ascii: false,
        verbose: 0,
        quiet: true,
        yes: false,
        offline: false,
        no_wait: false,
        no_pager: false,
        message_format: crate::cli::MessageFormat::Human,
    };
    let mut env = Env::new(&global);
    env.load_options.allow_unsafe_permissions = true;
    env
}

/// An index of `repo` with the option declarations `options`.
fn index_of(
    repo: &str,
    options: BTreeMap<Name, Vec<laft_index::OptionDecl>>,
    profile: Option<laft_index::ProfileMember>,
) -> Index {
    Index {
        format: Index::FORMAT,
        repo: repo.parse().expect("a name"),
        channel: "current".parse().expect("a name"),
        arch: ARCH,
        generation: 1,
        timestamp: Timestamp::now(),
        expires: Timestamp::from_secs(Timestamp::now().as_secs() + laft_index::MAX_VALIDITY_SECS),
        defaults: Default::default(),
        packages: Vec::new(),
        yanked: Vec::new(),
        options,
        recipes: None,
        profile,
    }
}

/// The declaration of one bool option.
fn bool_option(name: &str, default: bool) -> laft_index::OptionDecl {
    laft_index::OptionDecl {
        name: name.to_owned(),
        kind: laft_index::OptionType::Bool("bool".to_owned()),
        default: OptionValue::Bool(default),
        doc: "d".to_owned(),
    }
}

/// Writes the index of `repo` into the cache and the state of `env`, as
/// a sync that accepted it would have.
fn put_index(env: &Env, repo: &str, index: &Index) {
    let bytes = index.encode().expect("the index encodes");
    let dir = env
        .path("/laft/cache/index")
        .join(repo)
        .join("channels/current")
        .join(ARCH.as_str());
    fs::create_dir_all(&dir).expect("writable");
    fs::write(dir.join("index.json.zst"), &bytes).expect("writable");
    let record = serde_json::json!({
        "format": 1,
        "records": [{
            "channel": "current",
            "arch": ARCH.as_str(),
            "generation": 1,
            "blake3": Blake3Hash::of(&bytes).to_string(),
            "signer": "0123456789abcdef",
        }],
    });
    let state = env.path("/laft/state/index");
    fs::create_dir_all(&state).expect("writable");
    fs::write(
        state.join(format!("{repo}.json")),
        serde_json::to_vec(&record).expect("the record is JSON"),
    )
    .expect("writable");
}

fn mesa_options(llvm: bool) -> BTreeMap<Name, Vec<laft_index::OptionDecl>> {
    let decls = vec![
        bool_option("llvm", llvm),
        laft_index::OptionDecl {
            name: "vulkan".to_owned(),
            kind: laft_index::OptionType::Tags(vec![
                "all".to_owned(),
                "amd".to_owned(),
                "intel".to_owned(),
            ]),
            default: OptionValue::Tag("all".to_owned()),
            doc: "d".to_owned(),
        },
    ];
    [("mesa".parse::<Name>().expect("a name"), decls)]
        .into_iter()
        .collect()
}

#[test]
fn cached_options_come_from_the_cache_and_the_later_repository_wins() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let first = index_of("aaa", mesa_options(true), None);
    let mut second = index_of("zzz", mesa_options(false), None);
    let values = [(
        "mesa".parse::<Name>().expect("a name"),
        [("vulkan".to_owned(), OptionValue::Tag("amd".to_owned()))]
            .into_iter()
            .collect::<BTreeMap<String, OptionValue>>(),
    )]
    .into_iter()
    .collect();
    second.profile = Some(laft_index::ProfileMember {
        name: "wayland_only".parse().expect("a name"),
        values,
    });
    put_index(&env, "aaa", &first);
    put_index(&env, "zzz", &second);
    let options = env.cached_options();
    let mesa = "mesa".parse::<Name>().expect("a name");
    assert_eq!(
        options.options[&mesa][0].default,
        OptionValue::Bool(false),
        "the later repository wins"
    );
    assert_eq!(options.options[&mesa].len(), 2);
    let values = &options.profile[&mesa];
    assert_eq!(values["vulkan"], OptionValue::Tag("amd".to_owned()));
}

#[test]
fn a_cached_index_that_no_longer_matches_its_pin_contributes_nothing() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let mut index = index_of("core", mesa_options(true), None);
    index.options.clear();
    put_index(&env, "core", &index);
    let bytes = index_of("core", mesa_options(true), None)
        .encode()
        .expect("the index encodes");
    let tampered = env
        .path("/laft/cache/index")
        .join("core/channels/current")
        .join(ARCH.as_str())
        .join("index.json.zst");
    fs::write(&tampered, &bytes).expect("writable");
    assert!(env.cached_options().options.is_empty());
}

#[test]
fn the_options_of_the_synced_indexes_follow_the_repository_priority() {
    let index = |llvm: bool| AcceptedIndex {
        index: index_of("repo", mesa_options(llvm), None),
        record: IndexRecord {
            channel: "current".parse().expect("a name"),
            profile: None,
            arch: ARCH,
            generation: 1,
            blake3: Some(Blake3Hash::of(b"x")),
            signer: "0123456789abcdef".parse().expect("a key id"),
        },
        expired: false,
    };
    let mirrors = || {
        let none: Vec<String> = Vec::new();
        Mirrors::new("file:///tmp/none", &none, false).expect("a mirror")
    };
    let repo = |name: &str, priority: i64, index| RepoIndex {
        implicit_local: false,
        name: name.parse().expect("a name"),
        repo: laft_config::Repo {
            url: "file:///tmp/none".to_owned(),
            mirrors: Vec::new(),
            key: "RWSO9Zvh1ju0E6MO5PDnzQFYnptNxsLpLdwYSfm5Cs4Jc+14umRuka1M"
                .parse()
                .expect("a key"),
            keys: Vec::new(),
            channel: "current".parse().expect("a name"),
            profile: None,
            priority,
            enable: true,
            allow_http: false,
        },
        accepted: index,
        mirrors: mirrors(),
        synced: None,
    };
    let indexes = vec![repo("low", 0, index(true)), repo("high", 5, index(false))];
    let options = options_of(&indexes);
    let mesa = "mesa".parse::<Name>().expect("a name");
    assert_eq!(options.options[&mesa][0].default, OptionValue::Bool(false));
}

#[test]
fn an_equal_priority_tie_breaks_by_the_first_name() {
    let index = |llvm: bool| AcceptedIndex {
        index: index_of("repo", mesa_options(llvm), None),
        record: IndexRecord {
            channel: "current".parse().expect("a name"),
            profile: None,
            arch: ARCH,
            generation: 1,
            blake3: Some(Blake3Hash::of(b"x")),
            signer: "0123456789abcdef".parse().expect("a key id"),
        },
        expired: false,
    };
    let none: Vec<String> = Vec::new();
    let mirrors = Mirrors::new("file:///tmp/none", &none, false).expect("a mirror");
    let repo = |name: &str, index| RepoIndex {
        implicit_local: false,
        name: name.parse().expect("a name"),
        repo: laft_config::Repo {
            url: "file:///tmp/none".to_owned(),
            mirrors: Vec::new(),
            key: "RWSO9Zvh1ju0E6MO5PDnzQFYnptNxsLpLdwYSfm5Cs4Jc+14umRuka1M"
                .parse()
                .expect("a key"),
            keys: Vec::new(),
            channel: "current".parse().expect("a name"),
            profile: None,
            priority: 5,
            enable: true,
            allow_http: false,
        },
        accepted: index,
        mirrors: mirrors.clone(),
        synced: None,
    };
    let indexes = vec![repo("zzz", index(false)), repo("aaa", index(true))];
    let options = options_of(&indexes);
    let mesa = "mesa".parse::<Name>().expect("a name");
    assert_eq!(
        options.options[&mesa][0].default,
        OptionValue::Bool(true),
        "the first name wins, as the resolver's Universe breaks ties"
    );
}

#[test]
fn typed_load_reports_a_missing_package_after_discovery() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    put_index(&env, "core", &index_of("core", mesa_options(true), None));
    fs::create_dir_all(env.config_dir()).expect("writable");
    fs::write(
        env.config_dir().join("system.stav"),
        "system {\n  fs \"/\" { device = \"UUID=1\", fstype = ext4 }\n  \
         fs \"/boot\" { device = \"UUID=2\", fstype = vfat }\n  \
         packages = [gone]\n  repo core {\n      \
         url = \"file:///tmp/none\"\n      mirrors = []\n      \
         key = \"RWSO9Zvh1ju0E6MO5PDnzQFYnptNxsLpLdwYSfm5Cs4Jc+14umRuka1M\"\n      \
         keys = []\n      channel = current\n      priority = 10\n      \
         enable = true\n      allow_http = false\n  }\n}\n",
    )
    .expect("writable");
    let failure = env
        .load_with_indexes(SyncMode::Cached, None)
        .expect_err("gone is not in the cached index");
    assert_eq!(failure.exit, exit::CONFIG);
    let report = failure.report.expect("configuration diagnostics");
    assert!(report.iter().any(|item| item.diagnostic.code == "C0901"));
}

#[test]
fn config_directory_preserves_the_symlink_path() {
    let dir = laft_test::tempdir();
    let real = dir.path().join("real");
    let link = dir.path().join("linked");
    fs::create_dir(&real).expect("writable");
    symlink(&real, &link).expect("can link");
    let mut env = env_of(dir.path());
    env.config = link.join("system.stav");
    assert_eq!(env.config_dir(), link);
    let default = env_of(&link);
    assert_eq!(default.config_dir(), link.join("etc/laft"));
}

#[test]
fn discovery_reports_unsafe_configuration_permissions() {
    if !rustix::process::geteuid().is_root() {
        eprintln!("skipping root-only configuration trust check");
        return;
    }
    let dir = laft_test::tempdir();
    let mut env = env_of(dir.path());
    env.load_options = LoadOptions::default();
    fs::create_dir_all(env.config_dir()).expect("writable");
    fs::write(env.config.clone(), "system {\n").expect("writable");
    let failure = env
        .load_with_indexes(SyncMode::Cached, None)
        .expect_err("the unsafe configuration is rejected");
    assert_eq!(failure.exit, exit::CONFIG);
    assert!(
        failure
            .report
            .expect("configuration report")
            .iter()
            .any(|item| { item.diagnostic.code == "C1304" })
    );
    assert!(failure.hints.is_empty());
}

#[test]
fn typed_load_reports_unknown_options_after_discovery() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    fs::create_dir_all(env.config_dir()).expect("writable");
    fs::write(
        &env.config,
        "system {\n  fs \"/\" { device = \"UUID=1\", fstype = ext4 }\n  \
         fs \"/boot\" { device = \"UUID=2\", fstype = vfat }\n  \
         package.mesa.vulkan = amd\n  repo core { enable = false }\n}\n",
    )
    .expect("writable");
    let failure = env
        .load_with_indexes(SyncMode::Cached, None)
        .expect_err("the index has no mesa declarations");
    let report = failure.report.expect("configuration diagnostics");
    assert!(report.iter().any(|item| item.diagnostic.code == "E0302"));
}

#[test]
fn relative_configuration_paths_have_an_absolute_nonempty_directory() {
    use clap::Parser as _;

    let cwd = std::env::current_dir().expect("the working directory exists");
    for config in ["system.stav", "configuration/system.stav"] {
        let cli = crate::cli::Cli::try_parse_from(["laft", "--config", config, "check"])
            .expect("a relative configuration path");
        let env = Env::new(&cli.global);
        assert_eq!(env.config, cwd.join(config));
        assert_eq!(
            env.config_dir(),
            cwd.join(config).parent().expect("a parent")
        );
        assert!(env.config_dir().is_absolute());
    }
}

#[test]
fn symlinked_roots_record_paths_as_seen_inside_the_system() {
    let dir = laft_test::tempdir();
    let root = dir.path().join("system");
    fs::create_dir_all(root.join("etc/laft")).expect("mkdir");
    fs::write(
        root.join("etc/laft/system.stav"),
        "system {\n  repo core { enable = false }\n  packages = [tool]\n  fs \"/\" { device = \"UUID=3f1c\", fstype = ext4 }\n  fs \"/boot\" { device = \"UUID=1A2B\", fstype = vfat }\n}\n",
    )
    .expect("write");
    let alias = dir.path().join("alias");
    symlink(&root, &alias).expect("symlink");
    let env = env_of(&alias);
    let loaded = env.load(&|_| Ok(())).expect("fixture configuration loads");
    assert_eq!(loaded.files.len(), 1);
    assert_eq!(loaded.files[0].path, "/etc/laft/system.stav");
    let request = loaded
        .config
        .packages
        .iter()
        .find(|request| request.pkg.name().as_str() == "tool")
        .expect("declared request");
    assert!(
        request.origin.starts_with("/etc/laft/system.stav:"),
        "{}",
        request.origin
    );
}

#[test]
fn account_names_are_only_resolved_for_the_host_root() {
    use clap::Parser as _;

    let dir = laft_test::tempdir();
    let alias = dir.path().join("host-root");
    symlink("/", &alias).expect("host-root alias");
    for (root, numeric) in [
        (None, false),
        (Some(Path::new("/")), false),
        (Some(alias.as_path()), false),
        (Some(dir.path()), true),
    ] {
        let mut args = vec!["laft"];
        if let Some(root) = root {
            args.extend(["--root", root.to_str().expect("fixture path")]);
        }
        args.push("check");
        let cli = crate::cli::Cli::try_parse_from(args).expect("valid arguments");
        let env = Env::new(&cli.global);
        assert_eq!(env.load_options.numeric_ids, numeric, "{root:?}");
    }
}

fn path_overlay_admission_env(root: &Path, extras: bool) -> Env {
    let mut env = env_of(root);
    env.config = env.path("/etc/laft/system.stav");
    let mut index = index_of("core", BTreeMap::new(), None);
    index.yanked.push(laft_index::Yank {
        id: laft_core::StoreId::from_manifest_hash(&Blake3Hash::of(b"linux")),
        name: "linux".parse().expect("a name"),
        version: "1".parse().expect("a version"),
        rev: 1,
        variant: Default::default(),
        options: BTreeMap::new(),
        reason: "fixture".to_owned(),
        time: index.timestamp,
    });
    put_index(&env, "core", &index);

    let overlay = env.config_dir().join("overlays/fixture");
    let recipe = overlay.join("recipes/admission");
    fs::create_dir_all(&recipe).expect("writable");
    fs::write(
        overlay.join("recipes.stav"),
        "recipe_repo fixture { extends = [] }\n",
    )
    .expect("writable");
    fs::write(
        recipe.join("options.stav"),
        "struct Options {\n  ## Include the extra static output.\n  extras: Bool = false\n}\n",
    )
    .expect("writable");
    fs::write(
        recipe.join("package.stav"),
        r#"import "laft/options" as opt
import "laft/target" as target

package admission {
  version = "1.0"
  summary = "Exercise package admission"
  license = [MIT]
  variants = [dynamic, static]
  source main {
    url = ["https://example.org/admission-1.0.tar.gz"]
    sha256 = "sha256:1111111111111111111111111111111111111111111111111111111111111111"
  }
  build custom {}
  split = [doc]
  if opt.extras && target.variant == static {
    subpackage extra { files = ["usr/bin/admission-extra"] }
  }
}
"#,
    )
    .expect("writable");
    fs::write(
        &env.config,
        format!(
            r#"system {{
  fs "/" {{ device = "UUID=1", fstype = ext4 }}
  fs "/boot" {{ device = "UUID=2", fstype = vfat }}
  repo core {{
    url = "file:///tmp/none"
    key = "RWSO9Zvh1ju0E6MO5PDnzQFYnptNxsLpLdwYSfm5Cs4Jc+14umRuka1M"
  }}
  overlay fixture {{ path = ./overlays/fixture }}
  package.admission.extras = {extras}
  packages = [admission, admission-doc, admission-extra:static]
}}
"#
        ),
    )
    .expect("writable");
    env
}

#[test]
fn typed_load_path_overlay_accepts_the_origin_and_evaluated_splits() {
    let dir = laft_test::tempdir();
    let env = path_overlay_admission_env(dir.path(), true);
    let (loaded, indexes, _) = env
        .load_with_indexes(SyncMode::Cached, None)
        .expect("the overlay origin and both evaluated splits are known");
    assert_eq!(indexes.len(), 1, "an index must participate in validation");
    assert_eq!(indexes[0].name.as_str(), "core");
    let mut requests: Vec<_> = loaded
        .config
        .packages
        .iter()
        .map(|request| request.pkg.to_string())
        .collect();
    requests.sort();
    assert_eq!(
        requests,
        ["admission", "admission-doc", "admission-extra:static"]
    );
}

#[test]
fn typed_load_path_overlay_rejects_only_the_disabled_split_at_its_reference() {
    let dir = laft_test::tempdir();
    let env = path_overlay_admission_env(dir.path(), false);
    let failure = env
        .load_with_indexes(SyncMode::Cached, None)
        .expect_err("the disabled split is not known");
    assert_eq!(failure.exit, exit::CONFIG);
    let report = failure.report.expect("configuration diagnostics");
    let mut errors = report
        .iter()
        .filter(|item| item.diagnostic.severity == stav::Severity::Error);
    let item = errors.next().expect("the disabled split is reported");
    assert_eq!(item.diagnostic.code, "C0901");
    assert!(errors.next().is_none(), "unexpected diagnostics: {report}");
    let file = item.file.expect("the diagnostic has a source file");
    let (_, path) = report
        .files()
        .find(|&(id, _)| id == file)
        .expect("the source file is in the report");
    assert_eq!(
        Path::new(path).file_name().and_then(|name| name.to_str()),
        Some("system.stav")
    );
    let source = report.source(file).expect("the source is in the report");
    assert_eq!(
        &source[item.diagnostic.span.range()],
        "admission-extra:static"
    );
}

#[test]
fn typed_load_path_overlay_accepts_a_split_emitted_only_by_a_named_view() {
    let dir = laft_test::tempdir();
    let env = path_overlay_admission_env(dir.path(), false);
    let config = fs::read_to_string(&env.config).expect("read the admission fixture");
    let config = config
        .strip_suffix("  packages = [admission, admission-doc, admission-extra:static]\n}\n")
        .expect("the fixture requests the static split in the system");
    fs::write(
        &env.config,
        [
            config,
            r#"  packages = [admission, admission-doc]
  view tools {
    inherit = none
    package.admission.extras = true
    packages = [admission-extra:static]
  }
  view plain {
    inherit = none
    package.admission.extras = false
    packages = [admission-doc]
  }
}
"#,
        ]
        .concat(),
    )
    .expect("writable");

    let (loaded, indexes, merged) = env
        .load_with_indexes(SyncMode::Cached, None)
        .expect("the named view's evaluated static split is known");
    let tools = "tools".parse::<laft_core::Name>().expect("a view name");
    let view = &loaded.config.views[&tools];
    let requests: Vec<_> = view
        .packages
        .iter()
        .map(|request| request.pkg.to_string())
        .collect();
    assert_eq!(requests, ["admission-extra:static"]);

    let extra = "admission-extra".parse().expect("a split name");
    let system = overlays::Routes::of(&merged.system, &indexes).expect("system routes");
    assert!(system.get(&extra, laft_core::Variant::Static).is_none());

    let plain = "plain".parse().expect("a view name");
    assert!(loaded.config.views.contains_key(&plain));
    assert!(
        !merged.named().contains_key(&plain),
        "reuse the system evaluation"
    );

    let named = merged
        .named()
        .get(&tools)
        .expect("retain the evaluated recipes for tools");
    let routes = overlays::Routes::of(named, &indexes).expect("tools routes");
    let route = routes
        .get(&extra, laft_core::Variant::Static)
        .expect("the named view emits the split");
    assert_eq!(route.recipe.name.as_str(), "admission");
    assert_eq!(
        route.recipe.option_values["extras"],
        laft_core::OptionValue::TRUE
    );
    assert!(routes.get(&extra, laft_core::Variant::Dynamic).is_none());
    let automatic = "admission-doc".parse().expect("a split name");
    assert!(
        routes
            .get(&automatic, laft_core::Variant::Dynamic)
            .is_some()
    );
}
