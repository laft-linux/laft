use super::*;

use crate::env::ARCH;
use laft_core::Timestamp;
use laft_index::Index;

fn request(text: &str, origin: &str) -> Request {
    Request {
        pkg: text.parse().expect("valid reference"),
        origin: origin.into(),
    }
}

fn texts(requests: &[Request]) -> Vec<String> {
    requests.iter().map(|r| r.pkg.to_string()).collect()
}

fn config() -> SystemConfig {
    let dir = laft_test::tempdir();
    std::fs::write(
        dir.path().join("system.stav"),
        "system {\n  packages = [ripgrep, llvm]\n  alternatives.vi = neovim\n  \
         fs \"/\" { device = \"UUID=1\", fstype = ext4 }\n  \
         fs \"/boot\" { device = \"UUID=2\", fstype = vfat }\n  \
         view legacy { packages = [llvm@19, openssl] }\n  \
         view bare { inherit = none, packages = [cmake] }\n}\n",
    )
    .expect("writable");
    laft_config::load_with_options(
        dir.path(),
        &|_| Ok(()),
        &|_| Ok(Vec::new()),
        &laft_config::IndexOptions::default(),
        laft_config::LoadOptions {
            allow_unsafe_permissions: true,
            ..Default::default()
        },
    )
    .expect("valid")
    .config
}

#[test]
fn a_view_that_inherits_replaces_system_requests_of_the_same_name() {
    let config = config();
    let system = vec![request("ripgrep", "a"), request("llvm", "b")];
    let (requests, alternatives) =
        view_requests(&config, &"legacy".parse().expect("valid"), &system);
    assert_eq!(texts(&requests), ["ripgrep", "llvm@19", "openssl"]);
    assert_eq!(
        alternatives
            .get(&"vi".parse().expect("valid"))
            .map(Name::as_str),
        Some("neovim")
    );
    let (requests, alternatives) = view_requests(&config, &"bare".parse().expect("valid"), &system);
    assert_eq!(texts(&requests), ["cmake"]);
    assert!(alternatives.is_empty());
}

#[test]
fn the_system_requests_add_the_kernel_and_service_packages_once() {
    let config = config();
    let services = services(&config).expect("valid services");
    let requests = system_requests(&config, &services);
    assert_eq!(texts(&requests)[..3], ["llvm", "ripgrep", "linux"]);
    let kernel = requests.iter().find(|r| r.pkg.name().as_str() == "linux");
    assert_eq!(kernel.map(|r| r.origin.as_str()), Some("boot.kernel"));
    let names: Vec<&str> = requests.iter().map(|r| r.pkg.name().as_str()).collect();
    let unique: std::collections::BTreeSet<&&str> = names.iter().collect();
    assert_eq!(unique.len(), names.len());
}

/// The metadata of one published package of `name`, with the recorded
/// option values `options`.
fn meta_of(
    name: &str,
    version: &str,
    options: &[(&str, laft_core::OptionValue)],
) -> laft_pkg::Meta {
    laft_pkg::Meta {
        format: laft_pkg::FORMAT,
        name: name.parse().expect("a name"),
        version: version.parse().expect("a version"),
        rev: 1,
        variant: Variant::default(),
        arch: ARCH,
        origin: name.parse().expect("a name"),
        summary: format!("The {name} test package"),
        homepage: None,
        license: vec!["MIT".to_owned()],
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
            .map(|(o, v)| ((*o).to_owned(), v.clone()))
            .collect(),
        requested_privileges: Vec::new(),
        installed_size: 0,
    }
}

/// The declaration of one bool option.
fn bool_decl(name: &str, default: bool) -> laft_index::OptionDecl {
    laft_index::OptionDecl {
        name: name.to_owned(),
        kind: laft_index::OptionType::Bool("bool".to_owned()),
        default: laft_core::OptionValue::Bool(default),
        doc: "d".to_owned(),
    }
}

/// The snapshot member of an index that publishes recipe snapshots.
fn snapshot() -> laft_index::RecipeSnapshot {
    laft_index::RecipeSnapshot {
        file: "recipes/aa.tar.zst".to_owned(),
        size: 1,
        blake3: laft_core::Blake3Hash::of(b"aa"),
    }
}

/// The parts of an index every buildable test needs.
fn index_base(repo: &str) -> Index {
    Index {
        format: Index::FORMAT,
        repo: repo.parse().expect("a name"),
        channel: "current".parse().expect("a name"),
        arch: ARCH,
        generation: 1,
        timestamp: Timestamp::now(),
        expires: laft_core::Timestamp::from_secs(
            laft_core::Timestamp::now().as_secs() + laft_index::MAX_VALIDITY_SECS,
        ),
        defaults: Default::default(),
        packages: Vec::new(),
        yanked: Vec::new(),
        options: BTreeMap::new(),
        recipes: None,
        profile: None,
    }
}

/// An accepted index of `repo` that publishes `packages` and `options`
/// from a recipe snapshot, unless `recipes` says otherwise.
fn repo_index(
    repo: &str,
    priority: i64,
    packages: Vec<laft_index::IndexEntry>,
    options: BTreeMap<Name, Vec<laft_index::OptionDecl>>,
    recipes: bool,
) -> RepoIndex {
    let none: Vec<String> = Vec::new();
    let mut index = index_base(repo);
    index.packages = packages;
    index.options = options;
    index.recipes = recipes.then(snapshot);
    RepoIndex {
        implicit_local: false,
        name: repo.parse().expect("a name"),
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
        accepted: laft_index::AcceptedIndex {
            index,
            record: laft_index::IndexRecord {
                channel: "current".parse().expect("a name"),
                profile: None,
                arch: ARCH,
                generation: 1,
                blake3: Some(laft_core::Blake3Hash::of(b"x")),
                signer: "0123456789abcdef".parse().expect("a key id"),
            },
            expired: false,
        },
        mirrors: laft_fetch::Mirrors::new("file:///tmp/none", &none, false).expect("a mirror"),
        synced: None,
    }
}

/// One entry of an index.
fn entry(meta: laft_pkg::Meta, id: &str) -> laft_index::IndexEntry {
    laft_index::IndexEntry {
        meta,
        id: laft_core::StoreId::from_manifest_hash(&laft_core::Blake3Hash::of(id.as_bytes())),
        file: format!("pool/{}.lpkg", id),
        size: 1,
        blake3: laft_core::Blake3Hash::of(id.as_bytes()),
    }
}

#[test]
fn buildables_come_from_the_repository_that_owns_the_name() {
    // The overlay owns mesa: the highest priority that lists it, even
    // though core publishes a newer version with a snapshot.
    let overlay = repo_index(
        "overlay",
        10,
        vec![entry(meta_of("mesa", "25.1.0", &[]), "low")],
        BTreeMap::from([(
            "mesa".parse().expect("a name"),
            vec![bool_decl("llvm", false)],
        )]),
        true,
    );
    let core = repo_index(
        "core",
        0,
        vec![entry(meta_of("mesa", "25.3.0", &[]), "high")],
        BTreeMap::from([(
            "mesa".parse().expect("a name"),
            vec![bool_decl("llvm", true)],
        )]),
        true,
    );
    let found = buildables(&[overlay, core]).0;
    assert_eq!(found.len(), 1);
    let mesa = &found[0];
    assert_eq!(mesa.version.to_string(), "25.1.0");
    assert_eq!(mesa.rev, 1);
    assert_eq!(mesa.variant, Variant::default());
    assert_eq!(
        mesa.defaults.get("llvm"),
        Some(&laft_core::OptionValue::Bool(false))
    );
}

#[test]
fn a_name_owned_by_a_repository_without_a_snapshot_is_not_buildable() {
    // bare owns mesa and publishes no snapshot, so no repository builds
    // it, whatever the lower priority repositories carry.
    let bare = repo_index(
        "bare",
        7,
        vec![entry(meta_of("mesa", "25.3.0", &[]), "bare")],
        BTreeMap::new(),
        false,
    );
    let high = repo_index(
        "high",
        5,
        vec![entry(meta_of("mesa", "25.2.0", &[]), "high")],
        BTreeMap::from([(
            "mesa".parse().expect("a name"),
            vec![bool_decl("llvm", true)],
        )]),
        true,
    );
    assert!(buildables(&[high, bare]).0.is_empty());
}

#[test]
fn a_priority_tie_leaves_the_name_without_a_buildable() {
    let high = repo_index(
        "high",
        5,
        vec![entry(meta_of("mesa", "25.2.0", &[]), "high")],
        BTreeMap::new(),
        true,
    );
    let twin = repo_index(
        "twin",
        5,
        vec![entry(meta_of("mesa", "25.1.0", &[]), "low")],
        BTreeMap::new(),
        true,
    );
    let indexes = [high, twin];
    let universe = universe(&indexes);
    assert_eq!(universe.owners("mesa").len(), 2);
    assert!(buildables(&indexes).0.is_empty());
}

#[test]
fn a_name_its_owner_lists_only_as_withdrawn_has_no_buildable() {
    let core = repo_index(
        "core",
        0,
        vec![entry(meta_of("mesa", "25.2.0", &[]), "core")],
        BTreeMap::new(),
        true,
    );
    let mut withdrawn = repo_index("withdrawn", 5, Vec::new(), BTreeMap::new(), true);
    let meta = meta_of("mesa", "25.3.0", &[]);
    withdrawn.accepted.index.yanked = vec![laft_index::Yank {
        id: entry(meta.clone(), "withdrawn").id,
        name: meta.name.clone(),
        version: meta.version.clone(),
        rev: meta.rev,
        variant: meta.variant,
        options: meta.options.clone(),
        reason: "broken".to_owned(),
        time: laft_core::Timestamp::from_secs(0),
    }];
    let indexes = [core, withdrawn];
    let universe = universe(&indexes);
    let owners: Vec<&str> = universe.owners("mesa").iter().map(|n| n.as_str()).collect();
    assert_eq!(owners, ["withdrawn"]);
    assert!(buildables(&indexes).0.is_empty());
}

/// The local repository is never an owner: it publishes no snapshot, so
/// a name it lists with its owner keeps the owner's buildable. Before
/// the ownership rule, the implicit local repository took the name away
/// and nothing could build it again.
#[test]
fn the_local_repository_never_takes_a_buildable_from_its_owner() {
    let mut local = repo_index(
        "local",
        i64::MAX,
        vec![entry(meta_of("mesa", "25.1.0", &[]), "local")],
        BTreeMap::from([(
            "mesa".parse().expect("a name"),
            vec![bool_decl("llvm", false)],
        )]),
        false,
    );
    let core = repo_index(
        "core",
        0,
        vec![entry(meta_of("mesa", "25.3.0", &[]), "core")],
        BTreeMap::from([(
            "mesa".parse().expect("a name"),
            vec![bool_decl("llvm", true)],
        )]),
        true,
    );
    local.implicit_local = true;
    let found = buildables(&[local, core]).0;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].version.to_string(), "25.3.0");
    assert_eq!(
        found[0].defaults.get("llvm"),
        Some(&laft_core::OptionValue::Bool(true))
    );
}

#[test]
fn the_owner_contributes_its_newest_entry() {
    let core = repo_index(
        "core",
        1,
        vec![
            entry(meta_of("mesa", "25.1.0", &[]), "low"),
            entry(
                laft_pkg::Meta {
                    rev: 2,
                    ..meta_of("mesa", "25.2.0", &[])
                },
                "high",
            ),
        ],
        BTreeMap::new(),
        true,
    );
    let found = buildables(&[core]).0;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].version.to_string(), "25.2.0");
    assert_eq!(found[0].rev, 2);
}

/// The initrd closure resolves with the system view's option values, the
/// same buildables and the same `allow_builds`, so that a package in both
/// closures, the kernel included, is built with the same values.
#[test]
fn the_initrd_resolves_with_the_systems_option_values_and_buildables() {
    let dir = laft_test::tempdir();
    std::fs::write(
        dir.path().join("system.stav"),
        "system {\n  packages = [busybox]\n  \
         fs \"/\" { device = \"UUID=1\", fstype = ext4 }\n  \
         fs \"/boot\" { device = \"UUID=2\", fstype = vfat }\n}\n",
    )
    .expect("writable");
    let config = laft_config::load_with_options(
        dir.path(),
        &|_| Ok(()),
        &|_| Ok(Vec::new()),
        &laft_config::IndexOptions::default(),
        laft_config::LoadOptions {
            allow_unsafe_permissions: true,
            ..Default::default()
        },
    )
    .expect("valid")
    .config;
    let mut static_meta = meta_of(
        "busybox",
        "1.37.0",
        &[("x", laft_core::OptionValue::Bool(true))],
    );
    static_meta.variant = Variant::Static;
    let mut e2fsprogs = meta_of("e2fsprogs", "1.47.0", &[]);
    e2fsprogs.variant = Variant::Static;
    let core = repo_index(
        "core",
        1,
        vec![
            entry(
                meta_of(
                    "busybox",
                    "1.37.0",
                    &[("x", laft_core::OptionValue::Bool(true))],
                ),
                "d",
            ),
            entry(static_meta, "s"),
            entry(e2fsprogs, "e"),
            entry(meta_of("intel-ucode", "20261001", &[]), "u"),
            entry(meta_of("linux", "6.12.0", &[]), "k"),
        ],
        BTreeMap::new(),
        false,
    );
    let mut options = BTreeMap::new();
    options.insert(
        "system".parse().expect("a name"),
        laft_config::OptionValues {
            fixed: BTreeMap::from([(
                "busybox".parse().expect("a name"),
                BTreeMap::from([(
                    "x".to_owned(),
                    laft_config::FixedSetting {
                        value: laft_core::OptionValue::Bool(false),
                        origin: "/etc/laft/system.stav:2:21".to_owned(),
                    },
                )]),
            )]),
            preferred: BTreeMap::new(),
        },
    );
    let buildable = |variant| laft_resolve::Buildable {
        name: "busybox".parse().expect("a name"),
        origin: "busybox".parse().expect("a name"),
        version: "1.38.0".parse().expect("a version"),
        rev: 1,
        variant,
        defaults: BTreeMap::from([("x".to_owned(), laft_core::OptionValue::Bool(true))]),
        replaces: Vec::new(),
    };
    let context = ViewContext {
        options: &options,
        buildable: &[buildable(Variant::Dynamic), buildable(Variant::Static)],
        allow_builds: true,
        overlays: &OverlayInputs::default(),
    };
    let installed = InstalledMetas {
        views: BTreeMap::new(),
    };
    let services = ServiceSet::new(&config.services).expect("valid services");
    let host = laft_activate::Host {
        cpu_vendor: Some("GenuineIntel".to_owned()),
        ..Default::default()
    };
    let indexes = [core];
    let resolved = resolve(
        &universe(&indexes),
        &config,
        &context,
        &services,
        &installed,
        &Upgrade::None,
        &host,
    )
    .expect("the views resolve");
    assert_eq!(
        resolved.system.builds[0].values.get("x"),
        Some(&laft_core::OptionValue::Bool(false))
    );
    assert_eq!(resolved.initrd.builds.len(), 1);
    assert_eq!(resolved.initrd.builds[0].buildable.variant, Variant::Static);
    assert_eq!(
        resolved.initrd.builds[0].values.get("x"),
        Some(&laft_core::OptionValue::Bool(false))
    );
}

#[test]
fn a_repository_without_a_snapshot_contributes_no_buildables() {
    let plain = repo_index(
        "core",
        1,
        vec![entry(meta_of("mesa", "25.2.0", &[]), "c")],
        BTreeMap::new(),
        false,
    );
    assert!(buildables(&[plain]).0.is_empty());
}

#[test]
fn preferred_values_of_a_package_nothing_fixes_still_reach_the_resolver() {
    let values = laft_config::OptionValues {
        fixed: BTreeMap::new(),
        preferred: BTreeMap::from([(
            "mesa".parse().expect("a name"),
            BTreeMap::from([(
                "vulkan".to_owned(),
                laft_core::OptionValue::Tag("amd".to_owned()),
            )]),
        )]),
    };
    let input = option_request(&values);
    assert_eq!(input.len(), 1, "{input:?}");
    let mesa = &input[&"mesa".parse::<Name>().expect("a name")];
    assert_eq!(
        mesa.preferred["vulkan"],
        laft_core::OptionValue::Tag("amd".to_owned())
    );
    assert!(mesa.fixed.is_empty());
}

#[test]
fn every_variant_of_a_buildable_name_is_offered() {
    let mut static_meta = meta_of("mesa", "25.2.0", &[]);
    static_meta.variant = Variant::Static;
    let index = repo_index(
        "core",
        1,
        vec![
            entry(meta_of("mesa", "25.2.0", &[]), "d"),
            entry(static_meta, "s"),
        ],
        BTreeMap::new(),
        true,
    );
    let (found, snapshots) = buildables(&[index]);
    assert_eq!(found.len(), 2, "{found:?}");
    let mesa = "mesa".parse::<Name>().expect("a name");
    assert!(snapshots.contains_key(&(mesa.clone(), Variant::default())));
    assert!(snapshots.contains_key(&(mesa.clone(), Variant::Static)));
    assert!(
        found
            .iter()
            .any(|buildable| buildable.variant == Variant::Static)
    );
}

#[test]
fn the_options_of_a_view_become_the_fixed_and_preferred_values_of_the_resolver() {
    let values = laft_config::OptionValues {
        fixed: BTreeMap::from([(
            "mesa".parse().expect("a name"),
            BTreeMap::from([(
                "llvm".to_owned(),
                laft_config::FixedSetting {
                    value: laft_core::OptionValue::Bool(false),
                    origin: "/etc/laft/system.stav:9:5".to_owned(),
                },
            )]),
        )]),
        preferred: BTreeMap::from([(
            "mesa".parse().expect("a name"),
            BTreeMap::from([(
                "vulkan".to_owned(),
                laft_core::OptionValue::Tag("amd".to_owned()),
            )]),
        )]),
    };
    let input = option_request(&values);
    assert_eq!(input.len(), 1);
    let mesa = &input[&"mesa".parse::<Name>().expect("a name")];
    assert_eq!(
        mesa.fixed["llvm"].value,
        laft_core::OptionValue::Bool(false)
    );
    assert_eq!(mesa.fixed["llvm"].origin, "/etc/laft/system.stav:9:5");
    assert_eq!(
        mesa.preferred["vulkan"],
        laft_core::OptionValue::Tag("amd".to_owned())
    );
    assert!(option_request(&laft_config::OptionValues::default()).is_empty());
}

#[test]
fn store_reasons_carry_the_option_deviation() {
    let reasons = crate::resolve::reasons(&[laft_resolve::Reason::OptionMoved {
        option: "vulkan".into(),
        chosen: laft_core::OptionValue::Tag("all".into()),
        preferred: laft_core::OptionValue::Tag("amd".into()),
        why: "needed by blender 4.5.0-r1 (mesa{vulkan=all})".into(),
    }]);
    assert_eq!(
        reasons,
        vec![laft_store::Reason::OptionMoved {
            option: "vulkan".into(),
            chosen: laft_core::OptionValue::Tag("all".into()),
            preferred: laft_core::OptionValue::Tag("amd".into()),
            why: "needed by blender 4.5.0-r1 (mesa{vulkan=all})".into(),
        }]
    );
}

#[test]
fn every_closure_shares_overlay_ownership_and_verified_ids() {
    let mut config = config();
    config.packages = vec![request("shell-extra", "system.stav")];
    config.alternatives.clear();
    let view_name: Name = "legacy".parse().unwrap();
    config.views.retain(|name, _| *name == view_name);
    config.views.get_mut(&view_name).unwrap().packages.clear();
    let mut busybox = meta_of("busybox", "1.37.0", &[]);
    busybox.variant = Variant::Static;
    busybox.depends.push("shell-extra".parse().unwrap());
    let mut fsck = meta_of("e2fsprogs", "1.47.0", &[]);
    fsck.variant = Variant::Static;
    let mut published = meta_of("shell-extra", "2.0", &[]);
    published.origin = "shell".parse().unwrap();
    let published = entry(published, "published split");
    let local_build = entry(
        Meta {
            version: "1.0".parse().unwrap(),
            options: BTreeMap::from([("mode".to_owned(), OptionValue::Tag("default".to_owned()))]),
            ..published.meta.clone()
        },
        "local split",
    );
    let core = repo_index(
        "core",
        1,
        vec![
            entry(busybox, "initrd shell"),
            entry(fsck, "fsck"),
            entry(meta_of("linux", "6.12.0", &[]), "kernel"),
            entry(meta_of("intel-ucode", "20261001", &[]), "microcode"),
            published.clone(),
        ],
        BTreeMap::new(),
        false,
    );
    let services = services(&config).unwrap();
    let host = laft_activate::Host {
        cpu_vendor: Some("GenuineIntel".to_owned()),
        ..Default::default()
    };
    let name = published.meta.name.clone();
    let merged = Buildable {
        name: name.clone(),
        origin: local_build.meta.origin.clone(),
        version: local_build.meta.version.clone(),
        rev: local_build.meta.rev,
        variant: Variant::Dynamic,
        defaults: BTreeMap::from([("mode".to_owned(), OptionValue::Tag("default".to_owned()))]),
        replaces: Vec::new(),
    };
    let overlay = laft_resolve::Overlaid {
        overlays: vec!["custom".parse().unwrap()],
        buildable: BTreeMap::from([(Variant::Dynamic, merged.clone())]),
        builds: BTreeSet::new(),
    };
    let origin = published.meta.origin.clone();
    let options = BTreeMap::from([
        (
            SYSTEM.parse().unwrap(),
            laft_config::OptionValues {
                fixed: BTreeMap::from([(
                    origin.clone(),
                    BTreeMap::from([(
                        "mode".to_owned(),
                        laft_config::FixedSetting {
                            value: OptionValue::Tag("system".to_owned()),
                            origin: "system.stav:8:5".to_owned(),
                        },
                    )]),
                )]),
                ..Default::default()
            },
        ),
        (
            view_name.clone(),
            laft_config::OptionValues {
                preferred: BTreeMap::from([(
                    origin,
                    BTreeMap::from([("mode".to_owned(), OptionValue::Tag("legacy".to_owned()))]),
                )]),
                ..Default::default()
            },
        ),
    ]);
    let no_options = BTreeMap::new();
    let overlay_artifacts = BTreeSet::from([local_build.id]);
    let empty = InstalledMetas::default();
    let installed = InstalledMetas {
        views: [SYSTEM, INITRD, view_name.as_str()]
            .into_iter()
            .map(|view| {
                (
                    view.to_owned(),
                    BTreeMap::from([(name.clone(), (local_build.id, local_build.meta.clone()))]),
                )
            })
            .collect(),
    };
    let mut local = repo_index(
        "local",
        i64::MAX,
        vec![local_build.clone()],
        BTreeMap::new(),
        false,
    );
    local.implicit_local = true;
    let indexes = [core, local];
    let mut qualified = overlay.clone();
    qualified.builds.insert(local_build.id);
    for (overlaid, indexes, installed, expected) in [
        (
            BTreeMap::from([(name.clone(), overlay)]),
            &indexes[..1],
            &empty,
            None,
        ),
        (
            BTreeMap::from([(name.clone(), qualified)]),
            &indexes[..],
            &empty,
            Some(local_build.id),
        ),
        (
            BTreeMap::new(),
            &indexes[..1],
            &installed,
            Some(published.id),
        ),
    ] {
        let overlays = OverlayInputs {
            origins: overlaid
                .keys()
                .map(|n| (n.clone(), &published.meta.origin))
                .collect(),
            system: overlaid,
            named: BTreeMap::new(),
            artifacts: overlay_artifacts.clone(),
            labels: Default::default(),
        };
        let context = ViewContext {
            options: if expected.is_none() {
                &options
            } else {
                &no_options
            },
            buildable: &[],
            allow_builds: false,
            overlays: &overlays,
        };
        let universe = universe(indexes);
        if expected.is_none() {
            let mut input = context
                .input(SYSTEM, &SYSTEM.parse().unwrap(), installed, &Upgrade::None)
                .unwrap();
            input.requests = vec![request("shell-extra{mode=legacy}", "system.stav:12:7")];
            let error = universe.resolve(&input).unwrap_err();
            assert_eq!(error.code(), Some("S013"));
            assert!(error.to_string().contains("system.stav:8:5"), "{error}");

            let system_name: Name = SYSTEM.parse().unwrap();
            let mut conflicting = options.clone();
            conflicting.get_mut(&system_name).unwrap().fixed.insert(
                name.clone(),
                BTreeMap::from([(
                    "mode".to_owned(),
                    laft_config::FixedSetting {
                        value: OptionValue::Tag("legacy".to_owned()),
                        origin: "system.stav:9:5".to_owned(),
                    },
                )]),
            );
            let conflict_context = ViewContext {
                options: &conflicting,
                ..context
            };
            let failure = conflict_context
                .input(SYSTEM, &system_name, installed, &Upgrade::None)
                .unwrap_err();
            assert_eq!(failure.exit, crate::failure::exit::CONFIG);
            assert_eq!(
                failure.context,
                [
                    "shell.mode was fixed at system.stav:8:5",
                    "shell-extra.mode was fixed at system.stav:9:5"
                ]
            );
        }
        let resolved = resolve(
            &universe,
            &config,
            &context,
            &services,
            installed,
            &Upgrade::None,
            &host,
        )
        .expect("every view resolves using the same overlay evidence");
        for closure in [
            &resolved.system,
            &resolved.initrd,
            &resolved.views[&view_name],
        ] {
            assert_eq!(
                closure.packages.get(&name).map(|p| p.candidate.id),
                expected,
                "{}",
                closure.view
            );
            if expected.is_some() {
                assert!(closure.builds.is_empty(), "{}", closure.view);
            } else {
                let [build] = closure.builds.as_slice() else {
                    panic!("{} needs exactly the merged split", closure.view)
                };
                assert_eq!(build.buildable, merged, "{}", closure.view);
                let mode = if closure.view == view_name.as_str() {
                    "legacy"
                } else {
                    "system"
                };
                assert_eq!(
                    build.values["mode"],
                    OptionValue::Tag(mode.to_owned()),
                    "the split uses its origin's option values in {}",
                    closure.view
                );
            }
        }
    }
}

#[test]
fn published_overlay_buildinfo_controls_split_reuse() {
    use std::fs;

    use crate::local::Local;
    use crate::overlays::{self, ViewMerges};
    use laft_build::{Buildinfo, BuildinfoHost, Output, RepoState};
    use laft_core::Blake3Hash;

    let dir = laft_test::tempdir();
    let core: Name = "core".parse().unwrap();
    let custom: Name = "custom".parse().unwrap();
    let origin: Name = "shell".parse().unwrap();
    let tools: Name = "tools".parse().unwrap();
    let system: Name = SYSTEM.parse().unwrap();
    let base = dir.path().join("core");
    let path = dir.path().join("custom");
    for (root, descriptor, recipe) in [
        (
            &base,
            "recipe_repo core {}\n",
            r#"package shell {
  version = "1.0"
  summary = "Test shell"
  license = [MIT]
  source main {
    url = ["https://example.org/shell.tar.gz"]
    sha256 = "sha256:1111111111111111111111111111111111111111111111111111111111111111"
  }
  build custom {}
}
"#,
        ),
        (
            &path,
            "recipe_repo custom { extends = [\"core\"] }\n",
            r#"import "laft/options" as opt

package shell {
  if opt.extras {
    subpackage extra { files = ["usr/share/**"] }
  }
}
"#,
        ),
    ] {
        let recipes = root.join("recipes/shell");
        fs::create_dir_all(&recipes).unwrap();
        fs::write(root.join("recipes.stav"), descriptor).unwrap();
        fs::write(recipes.join("package.stav"), recipe).unwrap();
    }
    fs::write(
        base.join("recipes/shell/options.stav"),
        "struct Options {\n  ## Include the extra output.\n  extras: Bool = false\n}\n",
    )
    .unwrap();
    let enabled = overlays::ordered(
        overlays::path_overlays(&BTreeMap::from([(
            custom.clone(),
            laft_config::Overlay {
                source: laft_config::OverlaySource::Path(path),
                order: 0,
                enable: true,
            },
        )]))
        .unwrap(),
    );
    let (contributors, ignored) =
        overlays::contributors(&enabled, &BTreeMap::from([(origin.clone(), core.clone())]));
    assert!(ignored.is_empty());
    let merged = overlays::merge_all(
        &enabled,
        contributors,
        &BTreeMap::from([(core.clone(), base)]),
        &|_| BTreeMap::new(),
    )
    .unwrap();

    let values = BTreeMap::from([("extras".to_owned(), OptionValue::TRUE)]);
    let options = BTreeMap::from([(
        tools.clone(),
        laft_config::OptionValues {
            preferred: BTreeMap::from([(origin.clone(), values.clone())]),
            ..Default::default()
        },
    )]);
    let merges = ViewMerges::of(merged, &Default::default(), &options).unwrap();
    let mut meta = meta_of("shell-extra", "1.0", &[]);
    meta.options = values;
    meta.origin = origin;
    let name = &meta.name;
    let current = entry(meta.clone(), "current split");
    let stale = entry(meta.clone(), "stale split");
    let published = entry(
        Meta {
            version: "2.0".parse().unwrap(),
            ..meta.clone()
        },
        "published split",
    );
    let mut local_index = repo_index(
        "local",
        i64::MAX,
        vec![stale.clone()],
        BTreeMap::new(),
        false,
    );
    local_index.implicit_local = true;
    let indexes = [
        repo_index("core", 1, vec![published.clone()], BTreeMap::new(), true),
        local_index,
    ];
    let routes = ViewRoutes::of(&merges, &indexes).unwrap();
    let route = routes
        .routes(Some(&tools))
        .get(name, meta.variant)
        .expect("the split has a merged route");
    let buildable = Buildable {
        name: name.clone(),
        origin: route.recipe.name.clone(),
        version: route.recipe.version.clone(),
        rev: route.recipe.rev,
        variant: route.recipe.variant,
        defaults: route.source.defaults.clone(),
        replaces: Vec::new(),
    };

    let local = Local::of(dir.path());
    let sidecars = dir.path().join("laft/local/buildinfo");
    fs::create_dir_all(&sidecars).unwrap();
    let write = |id: StoreId, info: &Buildinfo| {
        fs::write(sidecars.join(format!("{id}.json")), info.to_json()).unwrap();
    };
    let mut info = Buildinfo::for_recipe(
        route.recipe,
        Blake3Hash::of(b"build key"),
        BuildinfoHost {
            laft_build: "test".into(),
            kernel: "test".into(),
            jobs: 1,
            started: "2026-01-01T00:00:00Z".parse().unwrap(),
            finished: "2026-01-01T00:00:01Z".parse().unwrap(),
        },
    );
    assert!(info.recipe_inputs.is_some());
    info.recipe_repos = route
        .recipe
        .repos
        .iter()
        .map(|repo| RepoState {
            name: repo.clone(),
            commit: None,
            dirty: true,
            overlay: None,
        })
        .collect();
    info.outputs.push(Output {
        name: name.clone(),
        variant: meta.variant,
        id: current.id,
        file: meta.identity().file_name(),
    });
    write(current.id, &info);
    let wrong = entry(meta.clone(), "wrong split").id;
    write(wrong, &info);
    let mut old = info.clone();
    old.outputs[0].id = stale.id;
    old.recipe_inputs = Some(Blake3Hash::of(b"old recipe inputs"));
    assert_ne!(old.recipe_inputs, info.recipe_inputs);
    write(stale.id, &old);

    let repo_names = BTreeSet::from([core.clone()]);
    let disabled = ViewRoutes::default();
    let system_routes = ViewRoutes::system_only(&merges.named()[&tools], &indexes).unwrap();
    let system_options = BTreeMap::from([(system.clone(), options[&tools].clone())]);
    // A configured repository named custom need not have an accepted index.
    let with_disabled_repo = BTreeSet::from([core, custom]);
    for (case, routes, indexes, view, repo_names, id, expected) in [
        (
            "matching inputs in tools",
            &routes,
            &indexes[..1],
            &tools,
            &repo_names,
            current.id,
            Some(current.id),
        ),
        (
            "matching inputs in system",
            &system_routes,
            &indexes[..1],
            &system,
            &repo_names,
            current.id,
            Some(current.id),
        ),
        (
            "stale inputs",
            &routes,
            &indexes[..],
            &tools,
            &repo_names,
            stale.id,
            None,
        ),
        (
            "overlay disabled",
            &disabled,
            &indexes[..1],
            &system,
            &repo_names,
            current.id,
            Some(published.id),
        ),
        (
            "sidecar for a different ID",
            &disabled,
            &indexes[..1],
            &system,
            &repo_names,
            wrong,
            Some(wrong),
        ),
        (
            "ordinary provenance from a disabled repository",
            &disabled,
            &indexes[..1],
            &system,
            &with_disabled_repo,
            current.id,
            Some(current.id),
        ),
    ] {
        let installed = InstalledMetas {
            views: [SYSTEM, INITRD, tools.as_str()]
                .into_iter()
                .map(|view| {
                    (
                        view.to_owned(),
                        BTreeMap::from([(name.clone(), (id, meta.clone()))]),
                    )
                })
                .collect(),
        };
        let overlays = OverlayInputs::collect(routes, indexes, &installed, &local, repo_names);
        let context = ViewContext {
            options: if case == "matching inputs in system" {
                &system_options
            } else {
                &options
            },
            buildable: &[],
            allow_builds: false,
            overlays: &overlays,
        };
        let mut input = context
            .input(view.as_str(), view, &installed, &Upgrade::None)
            .unwrap();
        input.requests = vec![request("shell-extra", "test")];
        let resolved = universe(indexes).resolve(&input).unwrap();
        assert_eq!(
            resolved.packages.get(name).map(|p| p.candidate.id),
            expected,
            "{case}"
        );
        if let Some(selected) = resolved.packages.get(name) {
            let names = overlays.artifact_overlays(&selected.candidate);
            if case.starts_with("matching inputs") {
                assert_eq!(selected.candidate.source, Source::Installed, "{case}");
                assert_eq!(
                    names.iter().map(Name::as_str).collect::<Vec<_>>(),
                    ["custom"],
                    "{case}"
                );
            } else {
                assert!(names.is_empty(), "{case}");
            }
        }
        if let Some(expected) = expected {
            assert!(resolved.builds.is_empty());
            assert_eq!(resolved.packages[name].kept_installed, expected == id);
        } else {
            let [build] = resolved.builds.as_slice() else {
                panic!("a stale split needs exactly one merged build");
            };
            assert_eq!(build.buildable, buildable);
        }
        if case == "matching inputs in tools" {
            assert_eq!(
                resolved.packages[name].candidate.source,
                laft_resolve::Source::Installed
            );
            for closure in [SYSTEM, INITRD] {
                let mut input = context
                    .input(closure, &system, &installed, &Upgrade::None)
                    .unwrap();
                input.requests = vec![request("shell-extra", "test")];
                let error = universe(indexes).resolve(&input).unwrap_err();
                assert_eq!(error.code(), Some("S001"), "{closure}: {error}");
            }
        }
    }
}

#[test]
fn a_followed_repository_named_local_owns_its_published_recipes() {
    let index = repo_index(
        "local",
        1,
        vec![entry(meta_of("mesa", "1.0", &[]), "published")],
        BTreeMap::new(),
        true,
    );
    let indexes = [index];
    let (offers, routes) = buildables(&indexes);
    assert_eq!(offers.len(), 1);
    assert_eq!(
        routes[&(offers[0].name.clone(), Variant::Dynamic)]
            .repo
            .as_str(),
        "local"
    );
}

#[test]
fn installed_metadata_requires_matching_store_id_and_package_name_in_every_view() {
    use std::fs;

    use laft_core::{Blake3Hash, to_canonical_json};
    use laft_pkg::{Compression, Manifest, write_package};
    use laft_store::{
        GenerationInput, Init, PackageInput, PackageRecord, Plan, Transaction, ViewInput,
    };

    let dir = laft_test::tempdir();
    let root = Root::new(dir.path());
    let payload = laft_test::tempdir();
    let view_name: Name = "workbench".parse().expect("a view name");
    let kept = meta_of("kept", "1.0", &[]);
    let subject = meta_of("subject", "1.0", &[]);
    let lock = root.lock("test").expect("a temporary root lock");
    let mut tx = Transaction::begin(
        &lock,
        &Plan {
            command: "test".into(),
            previous: None,
            views: [view_name.clone()].into(),
        },
    )
    .expect("the transaction begins");
    let [(kept_input, kept_id), (subject_input, _)] = [&kept, &subject].map(|meta| {
        let meta_json = meta.to_json().expect("valid metadata");
        let manifest = Manifest::new(meta.identity(), Blake3Hash::of(&meta_json), vec![])
            .expect("a valid manifest");
        let path = dir.path().join(manifest.package().file_name());
        let mut bytes = Vec::new();
        write_package(
            &mut bytes,
            payload.path(),
            meta,
            &manifest,
            Compression::DEVELOPMENT,
        )
        .expect("the package writes");
        fs::write(&path, bytes).expect("a writable fixture directory");
        let id = manifest.store_id();
        let dir = tx.add(&path, &id).expect("the store accepts the package");
        (
            PackageInput {
                dir,
                reasons: vec![],
            },
            id,
        )
    });
    let packages = vec![kept_input, subject_input];
    let version = tx
        .assemble_view(&ViewInput {
            name: view_name.clone(),
            packages: packages.clone(),
            alternatives: BTreeMap::new(),
            users: BTreeMap::new(),
            groups: BTreeMap::new(),
        })
        .expect("the declared view assembles");
    tx.assemble_generation(&GenerationInput {
        packages: packages.clone(),
        initrd_packages: packages,
        carry_over: vec![],
        alternatives: BTreeMap::new(),
        views: BTreeMap::from([(view_name.clone(), version)]),
        message: None,
        laft_version: "0.1.0".into(),
        arch: "x86_64-v3".into(),
        init: Init {
            backend: "runit".into(),
            exec: vec!["/usr/bin/runit".into()],
        },
        config: b"{}\n".to_vec(),
        config_files: vec![],
        indexes: vec![],
        etc: Default::default(),
    })
    .expect("the generation assembles");
    let number = tx.close().expect("the transaction closes");
    let mut generation = root
        .generation(number)
        .expect("the generation record loads");
    let mut view = root
        .view(&view_name, version)
        .expect("the view record loads");

    let mismatch_records = |records: &mut Vec<PackageRecord>| {
        let record = records
            .iter_mut()
            .find(|record| record.name == subject.name)
            .expect("the subject was recorded");
        let wrong_name = PackageRecord {
            name: "unrelated".parse().expect("a package name"),
            ..record.clone()
        };
        record.id = kept_id;
        records.push(wrong_name);
    };
    mismatch_records(&mut generation.packages);
    mismatch_records(&mut generation.initrd_packages);
    mismatch_records(&mut view.packages);

    view.view_gen += 1;
    let view_dir = root
        .path()
        .join("laft/views")
        .join(view_name.as_str())
        .join(view.view_gen.to_string());
    fs::create_dir(&view_dir).expect("a fresh fixture view directory");
    fs::write(
        view_dir.join("view.json"),
        to_canonical_json(&view).expect("the fixture view record serializes"),
    )
    .expect("the fixture view record writes");
    generation.views.insert(view_name.clone(), view.view_gen);

    let installed = InstalledMetas::of(&root, Some(&generation));
    let expected = BTreeMap::from([(
        kept.name.clone(),
        Installed {
            id: kept_id,
            meta: &kept,
        },
    )]);
    for name in [SYSTEM, INITRD, view_name.as_str()] {
        assert_eq!(
            installed.view(name),
            expected,
            "installed records for {name}"
        );
    }
}

#[test]
fn merged_split_availability_follows_the_view_without_unmasking_base_outputs() {
    use std::fs;

    use crate::overlays::{self, Routes};
    use laft_config::{LoadOptions, Overlay, OverlaySource, PkgError};

    let dir = laft_test::tempdir();
    let name = |text: &str| text.parse::<Name>().unwrap();
    let origin = name("routepkg");
    let system = name(SYSTEM);
    let tools = name("tools");
    let extra = name("routepkg-extra");
    let doc = name("routepkg-doc");
    let removed = name("routepkg-dev");
    let variant = Variant::Dynamic;
    let core = name("core");
    let base = dir.path().join("core");
    let overlay = dir.path().join("custom");
    for (root, descriptor, recipe) in [
        (
            &base,
            "recipe_repo core {}\n",
            r#"package routepkg {
  version = "1.0"
  summary = "Route fixture"
  license = [MIT]
  source main {
    url = ["https://example.org/routepkg.tar.gz"]
    sha256 = "sha256:1111111111111111111111111111111111111111111111111111111111111111"
  }
  build custom {}
  split = [dev]
}
"#,
        ),
        (
            &overlay,
            "recipe_repo custom { extends = [\"core\"] }\n",
            r#"import "laft/options" as opt

package routepkg {
  split = force([doc])
  if opt.extras {
    subpackage extra { files = ["usr/bin/routepkg-extra"] }
  }
}
"#,
        ),
    ] {
        let recipes = root.join("recipes/routepkg");
        fs::create_dir_all(&recipes).unwrap();
        fs::write(root.join("recipes.stav"), descriptor).unwrap();
        fs::write(recipes.join("package.stav"), recipe).unwrap();
    }
    fs::write(
        base.join("recipes/routepkg/options.stav"),
        "struct Options {\n  ## Include the extra output.\n  extras: Bool = false\n}\n",
    )
    .unwrap();
    let enabled = overlays::ordered(
        overlays::path_overlays(&BTreeMap::from([(
            name("custom"),
            Overlay {
                source: OverlaySource::Path(overlay.clone()),
                order: 0,
                enable: true,
            },
        )]))
        .unwrap(),
    );
    let (contributors, ignored) =
        overlays::contributors(&enabled, &BTreeMap::from([(origin.clone(), core.clone())]));
    assert!(ignored.is_empty());

    let fallback = |output: &Name, version: &str, id: &str| {
        let mut meta = meta_of(
            output.as_str(),
            version,
            &[("extras", OptionValue::Bool(false))],
        );
        meta.origin = origin.clone();
        entry(meta, id)
    };
    let published_extra = fallback(&extra, "2.0", "published-extra");
    let published_removed = fallback(&removed, "1.0", "published-dev");
    let indexes_for = |system_dep: Option<&Name>, initrd_dep: Option<&Name>| {
        let mut consumer = meta_of("route-consumer", "1.0", &[]);
        consumer
            .depends
            .extend(system_dep.map(|dep| dep.as_str().parse::<laft_core::Dep>().unwrap()));
        let mut busybox = meta_of("busybox", "1.37.0", &[]);
        busybox.variant = Variant::Static;
        busybox
            .depends
            .extend(initrd_dep.map(|dep| dep.as_str().parse::<laft_core::Dep>().unwrap()));
        let mut fsck = meta_of("e2fsprogs", "1.47.0", &[]);
        fsck.variant = Variant::Static;
        [
            repo_index(
                "core",
                10,
                vec![
                    entry(meta_of("routepkg", "1.0", &[]), "origin"),
                    published_removed.clone(),
                    entry(consumer, "consumer"),
                    entry(busybox, "busybox"),
                    entry(fsck, "e2fsprogs"),
                    entry(meta_of("linux", "6.12.0", &[]), "kernel"),
                    entry(meta_of("intel-ucode", "20261001", &[]), "microcode"),
                ],
                BTreeMap::from([(origin.clone(), vec![bool_decl("extras", false)])]),
                false,
            ),
            repo_index(
                "fallback",
                1,
                vec![published_extra.clone()],
                BTreeMap::new(),
                false,
            ),
        ]
    };
    let indexes = indexes_for(None, Some(&doc));
    let config_path = dir.path().join("system.stav");
    fs::write(
        &config_path,
        r#"system {
  fs "/" { device = "UUID=1", fstype = ext4 }
  fs "/boot" { device = "UUID=2", fstype = vfat }
  package.routepkg.extras = false
  packages = [routepkg-doc]
  view tools {
    inherit = none
    package.routepkg.extras = true
    packages = [routepkg-doc, routepkg-extra]
  }
}
"#,
    )
    .unwrap();
    let discovery = laft_config::discover(
        dir.path(),
        &config_path,
        &|_| Ok(Vec::new()),
        LoadOptions {
            allow_unsafe_permissions: true,
            ..Default::default()
        },
    )
    .unwrap();
    let declarations = crate::env::options_of(&indexes);
    let prepared = discovery.prepare(&declarations).unwrap();
    let values = &prepared.view_options()[&system];
    let system_merged = overlays::merge_all(
        &enabled,
        contributors,
        &BTreeMap::from([(core, base.clone())]),
        &|origin| {
            let mut selected = values.preferred.get(origin).cloned().unwrap_or_default();
            if let Some(fixed) = values.fixed.get(origin) {
                selected.extend(fixed.iter().map(|(k, v)| (k.clone(), v.value.clone())));
            }
            selected
        },
    )
    .unwrap();
    let merged = overlays::ViewMerges::of(system_merged, values, prepared.view_options()).unwrap();
    let catalog = merged.output_catalog().unwrap();
    assert_eq!(
        catalog,
        BTreeSet::from([origin.clone(), doc.clone(), extra.clone()])
    );
    let loaded = prepared
        .finish(&|pkg| {
            let name = pkg.name();
            let indexed = indexes.iter().any(|repo| {
                repo.accepted
                    .index
                    .packages
                    .iter()
                    .any(|p| &p.meta.name == name)
            });
            if catalog.contains(name) || indexed {
                Ok(())
            } else {
                Err(PkgError {
                    message: format!("unknown fixture package {name}"),
                    help: None,
                })
            }
        })
        .unwrap();

    // Route construction must not need to open recipe files after replay.
    fs::remove_dir_all(base).unwrap();
    fs::remove_dir_all(overlay).unwrap();
    let system_routes = Routes::of(&merged.system, &indexes).unwrap();
    let tools_routes = Routes::for_view(&merged.system, &merged.named()[&tools]).unwrap();
    assert!(!system_routes.owns(&extra));
    assert!(system_routes.get(&extra, variant).is_none());
    assert_eq!(
        tools_routes.get(&extra, variant).unwrap().recipe.name,
        origin
    );
    for routes in [&system_routes, &tools_routes] {
        assert_eq!(routes.get(&doc, variant).unwrap().recipe.name, origin);
        assert!(routes.get(&removed, variant).is_none());
    }
    let overlays = OverlayInputs::of(&ViewRoutes::of(&merged, &indexes).unwrap());
    assert_eq!(overlays.origins.get(&extra).copied(), Some(&origin));
    assert_eq!(overlays.origins.get(&removed).copied(), Some(&origin));

    let host = laft_activate::Host {
        cpu_vendor: Some("GenuineIntel".to_owned()),
        ..Default::default()
    };
    let empty = InstalledMetas::default();
    let resolved = resolve_route_fixture(
        &indexes,
        &loaded.config,
        &loaded.options,
        &merged,
        &empty,
        &host,
    )
    .expect("each closure can use outputs of its own merge");
    for (closure, outputs, extras) in [
        (&resolved.system, vec![&doc], false),
        (&resolved.initrd, vec![&doc], false),
        (&resolved.views[&tools], vec![&doc, &extra], true),
    ] {
        assert_eq!(closure.builds.len(), outputs.len(), "{}", closure.view);
        for output in outputs {
            assert!(!closure.packages.contains_key(output), "{}", closure.view);
            let build = closure
                .builds
                .iter()
                .find(|b| &b.buildable.name == output)
                .unwrap();
            assert_eq!(build.buildable.variant, variant);
            assert_eq!(build.buildable.version.as_str(), "1.0");
            assert_eq!(build.buildable.defaults["extras"], OptionValue::Bool(false));
            assert_eq!(build.values["extras"], OptionValue::Bool(extras));
        }
    }

    for (output, published) in [(&extra, &published_extra), (&removed, &published_removed)] {
        let previous = fallback(output, "0.9", "installed-base");
        let installed = InstalledMetas {
            views: [SYSTEM, INITRD]
                .into_iter()
                .map(|view| {
                    (
                        view.to_owned(),
                        BTreeMap::from([(output.clone(), (previous.id, previous.meta.clone()))]),
                    )
                })
                .collect(),
        };
        for (view, consumer, code) in [
            (SYSTEM, None, "S001"),
            (SYSTEM, Some("route-consumer"), "S003"),
            (INITRD, Some("busybox"), "S003"),
        ] {
            let indexes = indexes_for(
                (consumer == Some("route-consumer")).then_some(output),
                (view == INITRD).then_some(output),
            );
            let mut config = loaded.config.clone();
            config.packages = if view == SYSTEM {
                vec![request(
                    consumer.unwrap_or(output.as_str()),
                    "route fixture",
                )]
            } else {
                Vec::new()
            };
            let mut control = config.clone();
            control.views.clear();
            let mut candidates = vec![
                (&empty, published.id, &indexes[..]),
                (&installed, previous.id, &indexes[..]),
            ];
            // The named-view output stays owned even without its fallback index.
            if output == &extra {
                candidates.push((&installed, previous.id, &indexes[..1]));
            }
            for (installed, base_id, indexes) in candidates {
                let base = resolve_route_fixture(
                    indexes,
                    &control,
                    &loaded.options,
                    &overlays::ViewMerges::default(),
                    installed,
                    &host,
                )
                .expect("the base candidate really satisfies this closure without overlays");
                let closure = if view == SYSTEM {
                    &base.system
                } else {
                    &base.initrd
                };
                assert_eq!(closure.packages[output].candidate.id, base_id);

                let failure = resolve_route_fixture(
                    indexes,
                    &config,
                    &loaded.options,
                    &merged,
                    installed,
                    &host,
                )
                .expect_err("an owned output with no route cannot fall back to base");
                assert_eq!(failure.exit, crate::failure::exit::RESOLVE, "{failure:?}");
                assert_eq!(failure.code.as_deref(), Some(code), "{failure:?}");
                assert!(
                    failure.message.contains(&format!("view {view:?}:")),
                    "{failure:?}"
                );
                assert!(failure.message.contains(output.as_str()), "{failure:?}");
                if let Some(consumer) = consumer {
                    assert!(
                        failure.context.iter().any(|line| line
                            .trim_start()
                            .strip_prefix("needed by ")
                            .and_then(|line| line.split([' ', ':']).next())
                            == Some(consumer)),
                        "{failure:?}"
                    );
                }
            }
        }
    }
}

fn resolve_route_fixture<'i>(
    indexes: &'i [RepoIndex],
    config: &SystemConfig,
    options: &BTreeMap<Name, laft_config::OptionValues>,
    merged: &crate::overlays::ViewMerges,
    installed: &'i InstalledMetas,
    host: &laft_activate::Host,
) -> Result<Resolved<'i>, Failure> {
    let overlays = OverlayInputs::of(&ViewRoutes::of(merged, indexes)?);
    let context = ViewContext {
        options,
        buildable: &[],
        allow_builds: false,
        overlays: &overlays,
    };
    resolve(
        &universe(indexes),
        config,
        &context,
        &services(config)?,
        installed,
        &Upgrade::None,
        host,
    )
}

fn evidence_buildinfo(meta: &Meta, id: StoreId, contributor: &str) -> laft_build::Buildinfo {
    use laft_build::{Buildinfo, BuildinfoHost, BuiltPackage, Output, RepoState};
    use laft_core::Blake3Hash;

    Buildinfo {
        format: 3,
        package: BuiltPackage {
            name: meta.origin.clone(),
            version: meta.version.clone(),
            rev: meta.rev,
            variant: meta.variant,
        },
        build_key: Blake3Hash::of(b"build key"),
        plan_hash: Blake3Hash::of(b"plan"),
        recipe_inputs: Some(Blake3Hash::of(b"inputs")),
        recipe_repos: ["core", contributor]
            .map(|name| RepoState {
                name: name.parse().unwrap(),
                commit: None,
                dirty: true,
                overlay: None,
            })
            .into(),
        sources: vec![],
        vendors: vec![],
        patches: vec![],
        toolchain_epoch: 0,
        abi_epoch: meta.abi_epoch,
        build_view: vec![],
        env: BTreeMap::new(),
        outputs: vec![Output {
            name: meta.name.clone(),
            variant: meta.variant,
            id,
            file: meta.identity().file_name(),
        }],
        abi: BTreeMap::new(),
        host: BuildinfoHost {
            laft_build: "test".into(),
            kernel: "test".into(),
            jobs: 1,
            started: "2026-01-01T00:00:00Z".parse().unwrap(),
            finished: "2026-01-01T00:00:01Z".parse().unwrap(),
        },
        bootstrap: false,
    }
}

fn write_published_evidence(root: &std::path::Path, id: StoreId, info: &laft_build::Buildinfo) {
    let sidecars = root.join("laft/local/buildinfo");
    std::fs::create_dir_all(&sidecars).unwrap();
    std::fs::write(sidecars.join(format!("{id}.json")), info.to_json()).unwrap();
}

#[test]
fn no_overlay_routes_hide_only_the_verified_local_source() {
    use crate::local::Local;

    let dir = laft_test::tempdir();
    let local = Local::of(dir.path());
    let mut core_packages = Vec::new();
    let mut local_packages = Vec::new();
    let mut expected = Vec::new();
    for (name, contributor) in [
        ("local-overlay", "custom"),
        ("shared-id", "custom"),
        ("from-disabled-repo", "disabled"),
        ("unbound-sidecar", "custom"),
        ("missing-sidecar", "custom"),
    ] {
        let artifact = entry(meta_of(name, "2.0", &[]), name);
        let ordinary = if name == "shared-id" {
            artifact.clone()
        } else {
            entry(meta_of(name, "1.0", &[]), &format!("{name}-ordinary"))
        };
        let mut info = evidence_buildinfo(&artifact.meta, artifact.id, contributor);
        if name == "unbound-sidecar" {
            let mut wrong_name = info.outputs[0].clone();
            let other = meta_of("other-output", "2.0", &[]);
            wrong_name.file = other.identity().file_name();
            wrong_name.name = other.name;
            info.outputs[0].id = ordinary.id;
            info.outputs.push(wrong_name);
        }
        if name != "missing-sidecar" {
            write_published_evidence(dir.path(), artifact.id, &info);
        }
        let stays_local = matches!(
            name,
            "from-disabled-repo" | "unbound-sidecar" | "missing-sidecar"
        );
        let id = if stays_local {
            artifact.id
        } else {
            ordinary.id
        };
        expected.push((name, id, stays_local));
        core_packages.push(ordinary);
        local_packages.push(artifact);
    }
    let mut local_index = repo_index("local", i64::MAX, local_packages, BTreeMap::new(), false);
    local_index.implicit_local = true;
    let indexes = [
        repo_index("core", 0, core_packages, BTreeMap::new(), false),
        local_index,
    ];
    let installed = InstalledMetas::default();
    let routes = ViewRoutes::default();
    let repo_names = ["core", "disabled"]
        .map(|name| name.parse().unwrap())
        .into();
    let overlays = OverlayInputs::collect(&routes, &indexes, &installed, &local, &repo_names);
    let context = ViewContext {
        options: &BTreeMap::new(),
        buildable: &[],
        allow_builds: false,
        overlays: &overlays,
    };
    let mut input = context
        .input(SYSTEM, &SYSTEM.parse().unwrap(), &installed, &Upgrade::None)
        .unwrap();
    input.requests = expected
        .iter()
        .map(|(name, _, _)| request(name, "test"))
        .collect();
    let found = universe(&indexes).resolve(&input).unwrap();
    for (name, id, is_local) in expected {
        let name: Name = name.parse().unwrap();
        let candidate = found.packages[&name].candidate;
        assert_eq!(candidate.id, id, "{name}");
        assert!(overlays.artifact_overlays(&candidate).is_empty(), "{name}");
        let expected_repo = if is_local { "local" } else { "core" };
        assert!(
            matches!(candidate.source, Source::Index { repo, local, .. }
                if local == is_local && repo.as_str() == expected_repo),
            "{name}: selected {:?}",
            candidate.source
        );
    }
    assert!(found.builds.is_empty());
}

#[test]
fn no_overlay_routes_hide_installed_only_artifacts_in_every_closure() {
    use std::fs;

    use crate::local::Local;
    use laft_core::Blake3Hash;
    use laft_pkg::{Compression, Manifest, write_package};
    use laft_store::{GenerationInput, Init, PackageInput, Plan, Transaction, ViewInput};

    let dir = laft_test::tempdir();
    let payload = laft_test::tempdir();
    let root = Root::new(dir.path());
    let local = Local::of(dir.path());
    let tools: Name = "tools".parse().unwrap();
    let system: Name = SYSTEM.parse().unwrap();
    let lock = root.lock("test").unwrap();
    let mut tx = Transaction::begin(
        &lock,
        &Plan {
            command: "test".into(),
            previous: None,
            views: [tools.clone()].into(),
        },
    )
    .unwrap();
    let [
        (system_pkg, system_id),
        (initrd_pkg, initrd_id),
        (tools_pkg, tools_id),
    ] = ["2.0", "3.0", "4.0"].map(|version| {
        let meta = meta_of("retired", version, &[]);
        let manifest = Manifest::new(
            meta.identity(),
            Blake3Hash::of(&meta.to_json().unwrap()),
            vec![],
        )
        .unwrap();
        let id = manifest.store_id();
        let path = dir.path().join(meta.identity().file_name());
        let mut bytes = Vec::new();
        write_package(
            &mut bytes,
            payload.path(),
            &meta,
            &manifest,
            Compression::DEVELOPMENT,
        )
        .unwrap();
        fs::write(&path, bytes).unwrap();
        let dir_entry = tx.add(&path, &id).unwrap();
        write_published_evidence(dir.path(), id, &evidence_buildinfo(&meta, id, "custom"));
        (
            PackageInput {
                dir: dir_entry,
                reasons: vec![],
            },
            id,
        )
    });
    let tools_version = tx
        .assemble_view(&ViewInput {
            name: tools.clone(),
            packages: vec![tools_pkg],
            alternatives: BTreeMap::new(),
            users: BTreeMap::new(),
            groups: BTreeMap::new(),
        })
        .unwrap();
    tx.assemble_generation(&GenerationInput {
        packages: vec![system_pkg],
        initrd_packages: vec![initrd_pkg],
        carry_over: vec![],
        alternatives: BTreeMap::new(),
        views: BTreeMap::from([(tools.clone(), tools_version)]),
        message: None,
        laft_version: "0.1.0".into(),
        arch: "x86_64-v3".into(),
        init: Init {
            backend: "runit".into(),
            exec: vec!["/usr/bin/runit".into()],
        },
        config: b"{}\n".to_vec(),
        config_files: vec![],
        indexes: vec![],
        etc: Default::default(),
    })
    .unwrap();
    let generation = root.generation(tx.close().unwrap()).unwrap();
    let installed = InstalledMetas::of(&root, Some(&generation));

    let ordinary = entry(meta_of("retired", "1.0", &[]), "retired-ordinary");
    let name = ordinary.meta.name.clone();
    let expected = ordinary.id;
    let indexes = [repo_index(
        "core",
        0,
        vec![ordinary],
        BTreeMap::new(),
        false,
    )];
    let routes = ViewRoutes::default();
    let repo_names = BTreeSet::from(["core".parse().unwrap()]);
    let overlays = OverlayInputs::collect(&routes, &indexes, &installed, &local, &repo_names);
    let context = ViewContext {
        options: &BTreeMap::new(),
        buildable: &[],
        allow_builds: false,
        overlays: &overlays,
    };
    let universe = universe(&indexes);
    for (closure, option_view, previous) in [
        (SYSTEM, &system, system_id),
        (INITRD, &system, initrd_id),
        (tools.as_str(), &tools, tools_id),
    ] {
        let mut input = context
            .input(closure, option_view, &installed, &Upgrade::None)
            .unwrap();
        assert_eq!(
            input.installed.get(&name).map(|p| p.id),
            Some(previous),
            "{closure}"
        );
        input.requests = vec![request(name.as_str(), "test")];
        let found = universe.resolve(&input).unwrap();
        let selected = &found.packages[&name];
        assert_eq!(selected.candidate.id, expected, "{closure}");
        assert!(!selected.kept_installed, "{closure}");
        assert!(found.builds.is_empty(), "{closure}");
    }
}
