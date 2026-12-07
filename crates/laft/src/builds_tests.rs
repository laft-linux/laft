//! Tests of the pure parts of a build run: requests, constraints, group
//! order, and snapshot verification.

use super::*;
use laft_core::{Blake3Hash, OptionValue, Variant};
use laft_resolve::{BuildRequest, Buildable, Reason};
use std::fs;
use std::fs::File;

/// A buildable package, as a resolution reports it.
fn buildable(name: &str, version: &str, variant: Variant) -> Buildable {
    Buildable {
        name: name.parse().expect("a name"),
        origin: name.parse().expect("a name"),
        version: version.parse().expect("a version"),
        rev: 1,
        variant,
        defaults: BTreeMap::new(),
        replaces: Vec::new(),
    }
}

/// A resolution with builds and nothing else.
fn resolution(view: &str, builds: Vec<BuildRequest>) -> laft_resolve::Resolution<'static> {
    laft_resolve::Resolution {
        view: view.to_owned(),
        packages: BTreeMap::new(),
        alternatives: BTreeMap::new(),
        learned: Vec::new(),
        warnings: Vec::new(),
        builds,
    }
}

/// A build request for `name`, built with one bool option.
fn request_of(name: &str, llvm: bool) -> BuildRequest {
    BuildRequest {
        buildable: buildable(name, "1.0", Variant::default()),
        values: BTreeMap::from([("llvm".to_owned(), OptionValue::Bool(llvm))]),
        reasons: vec![Reason::Requested {
            origin: "/etc/laft/system.stav:1:1".to_owned(),
            text: name.to_owned(),
        }],
    }
}

#[test]
fn a_request_is_written_as_an_item_with_sets_and_a_signature() {
    let values = BTreeMap::from([
        ("llvm".to_owned(), OptionValue::Bool(true)),
        (
            "backends".to_owned(),
            OptionValue::Tag("x11".parse().expect("a tag")),
        ),
    ]);
    let mut request = Request {
        name: "mesa".parse().expect("a name"),
        variant: Variant::default(),
        values: values.clone(),
        view: "system".to_owned(),
        reasons: Vec::new(),
    };
    assert_eq!(request.item(), "mesa");
    assert_eq!(request.signature(), "backends=x11,llvm=true");
    request.variant = Variant::Static;
    assert_eq!(request.item(), "mesa:static");
    let mut static_values = BTreeMap::new();
    static_values.insert("llvm".to_owned(), OptionValue::Bool(false));
    let static_request = Request {
        variant: Variant::Static,
        values: static_values,
        ..request
    };
    assert_eq!(static_request.signature(), "llvm=false");
}

#[test]
fn the_requests_of_a_resolution_come_in_view_order() {
    let resolved = crate::resolve::Resolved {
        system: resolution("system", vec![request_of("mesa", true)]),
        initrd: resolution("initrd", vec![request_of("busybox", false)]),
        views: BTreeMap::from([
            (
                "desk".parse().expect("a name"),
                resolution("desk", vec![request_of("wayland", false)]),
            ),
            (
                "cli".parse().expect("a name"),
                resolution("cli", vec![request_of("neovim", false)]),
            ),
        ]),
    };
    let requests = requests_of(&resolved);
    let views: Vec<&str> = requests
        .iter()
        .map(|request| request.view.as_str())
        .collect();
    assert_eq!(views, vec!["system", "initrd", "cli", "desk"]);
}

#[test]
fn a_constraint_sets_a_value_and_refuses_a_contradiction() {
    let reference = PkgRef::new_with_options(
        "mesa".parse().expect("a name"),
        None,
        Variant::default(),
        laft_core::OptionConstraints::from(vec![laft_core::OptionConstraint::True {
            name: "llvm".to_owned(),
        }]),
    );
    let mut values = BTreeMap::from([("llvm".to_owned(), OptionValue::Bool(false))]);
    constrain(
        &reference.options().as_slice()[0],
        &mut values,
        &BTreeSet::new(),
        &reference,
    )
    .expect("a constraint the values can take");
    assert_eq!(values.get("llvm"), Some(&OptionValue::Bool(true)));
    let fixed = BTreeSet::from(["llvm".to_owned()]);
    values.insert("llvm".to_owned(), OptionValue::Bool(false));
    let error = constrain(
        &reference.options().as_slice()[0],
        &mut values,
        &fixed,
        &reference,
    )
    .expect_err("a fixed value is refused");
    assert!(error.message.contains("fixes it to false"));
}

/// The build settings the tests use.
fn build_options() -> laft_config::Build {
    laft_config::Build {
        missing: laft_config::Missing::Build,
        dep_options: laft_config::DepOptions::Context,
        jobs: 0,
        workers: 0,
    }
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

/// The metadata of one published package of `name`.
fn meta_of(name: &str, version: &str) -> laft_pkg::Meta {
    laft_pkg::Meta {
        format: laft_pkg::FORMAT,
        name: name.parse().expect("a name"),
        version: version.parse().expect("a version"),
        rev: 1,
        variant: Variant::default(),
        arch: crate::env::ARCH,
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
        options: BTreeMap::new(),
        requested_privileges: Vec::new(),
        installed_size: 0,
    }
}

/// One entry of an index.
fn entry_of(meta: laft_pkg::Meta, id: laft_core::StoreId) -> laft_index::IndexEntry {
    laft_index::IndexEntry {
        meta,
        id,
        file: format!("pool/{id}.lpkg"),
        size: 1,
        blake3: laft_core::Blake3Hash::of(b"m"),
    }
}

/// The accepted index of one repository at `url` that lists `entry`.
fn index_of(url: &str, entry: laft_index::IndexEntry) -> RepoIndex {
    let none: Vec<String> = Vec::new();
    let index = laft_index::Index {
        format: laft_index::Index::FORMAT,
        repo: "core".parse().expect("a name"),
        channel: "current".parse().expect("a name"),
        arch: crate::env::ARCH,
        generation: 1,
        timestamp: laft_core::Timestamp::now(),
        expires: laft_core::Timestamp::from_secs(
            laft_core::Timestamp::now().as_secs() + laft_index::MAX_VALIDITY_SECS,
        ),
        defaults: Default::default(),
        packages: vec![entry],
        yanked: Vec::new(),
        options: BTreeMap::new(),
        recipes: None,
        profile: None,
    };
    RepoIndex {
        implicit_local: false,
        name: "core".parse().expect("a name"),
        repo: laft_config::Repo {
            url: url.to_owned(),
            mirrors: Vec::new(),
            key: "RWSO9Zvh1ju0E6MO5PDnzQFYnptNxsLpLdwYSfm5Cs4Jc+14umRuka1M"
                .parse()
                .expect("a key"),
            keys: Vec::new(),
            channel: "current".parse().expect("a name"),
            profile: None,
            priority: 1,
            enable: true,
            allow_http: false,
        },
        accepted: laft_index::AcceptedIndex {
            index,
            record: laft_index::IndexRecord {
                channel: "current".parse().expect("a name"),
                profile: None,
                arch: crate::env::ARCH,
                generation: 1,
                blake3: Some(laft_core::Blake3Hash::of(b"x")),
                signer: "0123456789abcdef".parse().expect("a key id"),
            },
            expired: false,
        },
        mirrors: laft_fetch::Mirrors::new(url, &none, true).expect("a mirror"),
        synced: None,
    }
}

/// An index named `local`, either configured or implicit.
fn local_index_of(url: &str, package: &str, implicit_local: bool) -> RepoIndex {
    let mut index = index_of(
        url,
        entry_of(
            meta_of(package, "1.0"),
            laft_core::StoreId::from_manifest_hash(&Blake3Hash::of(package.as_bytes())),
        ),
    );
    index.name = "local".parse().expect("a name");
    index.accepted.index.repo = index.name.clone();
    index.implicit_local = implicit_local;
    index
}

/// The source of the snapshot whose archive is `bytes`, published by
/// `core`.
fn source_of(bytes: &[u8]) -> SnapshotSource {
    SnapshotSource {
        repo: "core".parse().expect("a name"),
        snapshot: laft_index::RecipeSnapshot {
            file: format!("recipes/{}.tar.zst", Blake3Hash::of(bytes)),
            size: bytes.len() as u64,
            blake3: Blake3Hash::of(bytes),
        },
        name: "mesa".parse().expect("a name"),
        origin: "mesa".parse().expect("a name"),
        version: "1.0".parse().expect("a version"),
        variant: Variant::default(),
        defaults: BTreeMap::new(),
    }
}

/// The repository tree that publishes the archive `bytes` under
/// `dir/repo`, with its `file://` URL.
fn publish_snapshot(dir: &Path, bytes: &[u8]) -> String {
    let repo = dir.join("repo");
    let file = repo.join(format!("recipes/{}.tar.zst", Blake3Hash::of(bytes)));
    fs::create_dir_all(file.parent().expect("the file has a parent")).expect("writable");
    fs::write(file, bytes).expect("writable");
    format!("file://{}", repo.display())
}

/// The bytes of a tar.zst holding `files`.
fn archive_of(dir: &Path, files: &[(&str, &[u8])]) -> Vec<u8> {
    let raw = dir.join("snapshot.tar");
    {
        let file = File::create(&raw).expect("writable");
        let mut builder = tar::Builder::new(file);
        for (name, content) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, name, *content)
                .expect("writable");
        }
        builder
            .into_inner()
            .expect("writable")
            .sync_all()
            .expect("writable");
    }
    let mut bytes = Vec::new();
    let mut writer = zstd::stream::write::Encoder::new(&mut bytes, 3).expect("an encoder");
    std::io::copy(&mut File::open(&raw).expect("readable"), &mut writer).expect("compressed");
    writer.finish().expect("finished");
    bytes
}

#[test]
fn a_snapshot_that_cannot_be_unpacked_leaves_no_tree_behind() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let bytes = b"this is not an archive".as_slice();
    let url = publish_snapshot(dir.path(), bytes);
    let source = source_of(bytes);
    let snapshots = SnapshotMap::new();
    let mut run = Run {
        env: &env,
        sources: Sources::snapshots(&snapshots),
        indexes: &[index_of(
            &url,
            entry_of(
                meta_of("mesa", "1.0"),
                laft_core::StoreId::from_manifest_hash(&laft_core::Blake3Hash::of(b"m")),
            ),
        )],
        options: &build_options(),
        values: &BTreeMap::new(),
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    run.unpack(&source)
        .expect_err("the bytes are not a tarball");
    let target = snapshot_dir(&env, &source.snapshot.blake3);
    assert!(!target.exists(), "no tree is left behind: {target:?}");
    let staging = target.with_file_name(format!(
        "{}.part",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
    ));
    assert!(!staging.exists(), "the staging tree is removed");
}

#[test]
fn a_snapshot_unpacks_into_the_cache_of_its_hash() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let bytes = archive_of(
        dir.path(),
        &[("recipes/mesa/package.stav", b"package mesa {}")],
    );
    let url = publish_snapshot(dir.path(), &bytes);
    let source = source_of(&bytes);
    let snapshots = SnapshotMap::new();
    let mut run = Run {
        env: &env,
        sources: Sources::snapshots(&snapshots),
        indexes: &[index_of(
            &url,
            entry_of(
                meta_of("mesa", "1.0"),
                laft_core::StoreId::from_manifest_hash(&laft_core::Blake3Hash::of(b"m")),
            ),
        )],
        options: &build_options(),
        values: &BTreeMap::new(),
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    run.unpack(&source).expect("the snapshot unpacks");
    let target = snapshot_dir(&env, &source.snapshot.blake3);
    assert!(
        target.join("recipes/mesa/package.stav").is_file(),
        "{target:?}"
    );
    let downloaded = run.built.bytes;
    run.unpack(&source).expect("the snapshot is cached");
    assert_eq!(run.built.bytes, downloaded, "nothing downloads twice");
}

#[test]
fn a_published_snapshot_uses_the_mirrors_of_a_configured_repo_named_local() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let bytes = b"snapshot";
    let mut source = source_of(bytes);
    source.repo = "local".parse().expect("a name");
    let implicit_url = format!("file://{}/implicit", dir.path().display());
    let indexes = [
        local_index_of(&implicit_url, "mesa", true),
        local_index_of(&publish_snapshot(dir.path(), bytes), "mesa", false),
    ];
    let cached = fetch_snapshot(&env, &indexes, &source.repo, &source.snapshot, "repo local")
        .expect("the configured repository serves the snapshot");
    assert_eq!(fs::read(cached).expect("a cached snapshot"), bytes);
}

#[test]
fn a_fetch_plan_routes_packages_to_each_index_named_local() {
    let dir = laft_test::tempdir();
    let root = laft_store::Root::new(dir.path());
    let indexes = [
        local_index_of("file:///implicit", "built", true),
        local_index_of("file:///published", "published", false),
    ];
    let repos = indexes.each_ref().map(|index| laft_resolve::Repository {
        index: &index.accepted.index,
        priority: index.repo.priority,
        local: index.implicit_local,
    });
    let universe = laft_resolve::Universe::new(&repos);
    let mut input = laft_resolve::ResolveInput::new(crate::resolve::SYSTEM);
    input.requests = ["built", "published"]
        .into_iter()
        .map(|name| laft_resolve::Request {
            pkg: name.parse().expect("a reference"),
            origin: "test".to_owned(),
        })
        .collect();
    let resolved = crate::resolve::Resolved {
        system: universe.resolve(&input).expect("both packages resolve"),
        initrd: resolution(crate::resolve::INITRD, Vec::new()),
        views: BTreeMap::new(),
    };
    let services = laft_svc::ServiceSet::new(&laft_svc::ServiceConfig {
        getty: laft_svc::Getty { ttys: Vec::new() },
        ..Default::default()
    })
    .expect("a valid service set");
    let plan = crate::plan::plan(&crate::plan::Inputs {
        root: &root,
        active: None,
        resolved: &resolved,
        indexes: &indexes,
        snapshots: &SnapshotMap::new(),
        routes: &Default::default(),
        overlays: &Default::default(),
        config: b"",
        services: &services,
        view_access: BTreeMap::new(),
    })
    .expect("a plan");
    let routes: Vec<_> = plan
        .fetch
        .iter()
        .map(|fetch| {
            (
                fetch.entry.meta.name.as_str(),
                indexes[fetch.repo].repo.url.as_str(),
            )
        })
        .collect();
    assert_eq!(
        routes,
        [
            ("built", "file:///implicit"),
            ("published", "file:///published")
        ]
    );
}

#[test]
fn a_published_dependency_is_not_marked_before_it_is_seeded() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let indexes = vec![index_of(
        "file:///tmp/none",
        entry_of(
            meta_of("mesa", "1.0"),
            laft_core::StoreId::from_manifest_hash(&laft_core::Blake3Hash::of(b"m")),
        ),
    )];
    let snapshots = SnapshotMap::new();
    let run = Run {
        env: &env,
        sources: Sources::snapshots(&snapshots),
        indexes: &indexes,
        options: &build_options(),
        values: &BTreeMap::new(),
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let reference = PkgRef::new("mesa".parse().expect("a name"), None, Variant::default());
    assert_eq!(
        run.index_offers(
            &Need::View(reference),
            &view::ViewOptions::default(),
            &run.sources.admission_for(None)
        )
        .len(),
        1
    );
    assert!(
        run.seeded.is_empty(),
        "the reference is marked only when it is actually seeded"
    );
}

#[test]
fn the_seed_of_an_equal_offer_follows_the_repository_priority() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let entry = entry_of(
        meta_of("mesa", "1.0"),
        laft_core::StoreId::from_manifest_hash(&laft_core::Blake3Hash::of(b"m")),
    );
    let low = index_of("file:///tmp/low", entry.clone());
    let mut high = index_of("file:///tmp/high", entry);
    high.repo.priority = 9;
    let indexes = vec![low, high];
    let snapshots = SnapshotMap::new();
    let run = Run {
        env: &env,
        sources: Sources::snapshots(&snapshots),
        indexes: &indexes,
        options: &build_options(),
        values: &BTreeMap::new(),
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let reference = PkgRef::new("mesa".parse().expect("a name"), None, Variant::default());
    let (_, index) = run
        .index_offers(
            &Need::View(reference),
            &view::ViewOptions::default(),
            &run.sources.admission_for(None),
        )
        .into_iter()
        .next()
        .expect("an offer exists");
    assert_eq!(index.repo.priority, 9, "the higher priority wins");
}

#[test]
fn a_view_that_refuses_a_candidate_does_not_shadow_another_view() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let id = laft_core::StoreId::from_manifest_hash(&laft_core::Blake3Hash::of(b"m"));
    let mut plain = entry_of(meta_of("mesa", "1.0"), id);
    plain
        .meta
        .options
        .insert("llvm".to_owned(), laft_core::OptionValue::Bool(false));
    let mut llvm = entry_of(meta_of("mesa", "2.0"), id);
    llvm.meta
        .options
        .insert("llvm".to_owned(), laft_core::OptionValue::Bool(true));
    let indexes = vec![
        index_of("file:///tmp/core", plain),
        index_of("file:///tmp/core", llvm),
    ];
    let fixed = |value: bool| laft_config::OptionValues {
        fixed: BTreeMap::from([(
            "mesa".parse().expect("a name"),
            BTreeMap::from([(
                "llvm".to_owned(),
                laft_config::FixedSetting {
                    value: laft_core::OptionValue::Bool(value),
                    origin: "/etc/laft/system.stav:1:1".to_owned(),
                },
            )]),
        )]),
        preferred: BTreeMap::new(),
    };
    let values: BTreeMap<Name, laft_config::OptionValues> = BTreeMap::from([
        ("cli".parse().expect("a name"), fixed(false)),
        ("desk".parse().expect("a name"), fixed(true)),
    ]);
    let snapshots = SnapshotMap::new();
    let run = Run {
        env: &env,
        sources: Sources::snapshots(&snapshots),
        indexes: &indexes,
        options: &build_options(),
        values: &values,
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let reference = PkgRef::new("mesa".parse().expect("a name"), None, Variant::default());
    let (cli_entry, _) = run
        .index_offers(
            &Need::View(reference.clone()),
            &view::ViewOptions {
                values: Run::context_values(&values, "cli"),
                ..Default::default()
            },
            &run.sources.admission_for(None),
        )
        .into_iter()
        .next()
        .expect("the cli view finds its candidate");
    assert_eq!(cli_entry.meta.version.as_str(), "1.0", "llvm=false");
    let (desk_entry, _) = run
        .index_offers(
            &Need::View(reference.clone()),
            &view::ViewOptions {
                values: Run::context_values(&values, "desk"),
                ..Default::default()
            },
            &run.sources.admission_for(None),
        )
        .into_iter()
        .next()
        .expect("the desk view finds its candidate");
    assert_eq!(desk_entry.meta.version.as_str(), "2.0", "llvm=true");
}

/// The option context of the views the builds are for reaches the
/// `laft-build` arguments, and `dep_options = defaults` passes none.
#[test]
fn the_builds_carry_the_option_context_of_their_views() {
    let fixed = |name: &str| name.parse().expect("a name");
    let values = BTreeMap::from([(
        fixed("system"),
        laft_config::OptionValues {
            fixed: BTreeMap::from([(
                fixed("gtk4"),
                BTreeMap::from([(
                    "x11".to_owned(),
                    laft_config::FixedSetting {
                        value: OptionValue::Bool(false),
                        origin: "/etc/laft/system.stav:14:5".to_owned(),
                    },
                )]),
            )]),
            preferred: BTreeMap::from([(
                fixed("mesa"),
                BTreeMap::from([("vulkan".to_owned(), OptionValue::Tag("amd".to_owned()))]),
            )]),
        },
    )]);
    for closure in [crate::resolve::SYSTEM, crate::resolve::INITRD] {
        let arguments = Run::context_arguments(laft_config::DepOptions::Context, &values, closure);
        assert_eq!(
            arguments,
            ["--option", "gtk4.x11=false", "--prefer", "mesa.vulkan=amd"],
            "build dependency options for {closure}"
        );
        let arguments = Run::context_arguments(laft_config::DepOptions::Defaults, &values, closure);
        assert_eq!(arguments, ["--dep-options", "defaults"]);
    }
}

#[test]
fn the_seed_runs_against_the_build_root() {
    let arguments = seed_arguments(
        Path::new("/laft/build"),
        &[Path::new("/tmp/one.lpkg"), Path::new("/tmp/two.lpkg")],
    );
    assert_eq!(
        arguments,
        [
            "--root".to_owned(),
            "/laft/build".to_owned(),
            "seed".to_owned(),
            "/tmp/one.lpkg".to_owned(),
            "/tmp/two.lpkg".to_owned(),
        ]
    );
}

#[test]
fn groups_build_after_the_groups_whose_packages_they_wait_for() {
    let key = |name| GroupKey {
        route_view: None,
        roots: vec![("core".parse().unwrap(), PathBuf::from(name))],
        values: BTreeMap::new(),
        dependencies: BTreeMap::new(),
    };
    let first = key("zlib");
    let second = key("mesa");
    let groups = BTreeMap::from([(first.clone(), vec![]), (second.clone(), vec![])]);
    let mut waiting = BTreeMap::new();
    waiting.insert(second.clone(), BTreeSet::from([first.clone()]));
    let ordered = order(&groups, &waiting).expect("an order exists");
    assert_eq!(ordered, vec![first.clone(), second.clone()]);
    let mut both = BTreeMap::new();
    both.insert(first.clone(), BTreeSet::from([second.clone()]));
    both.insert(second.clone(), BTreeSet::from([first.clone()]));
    assert!(order(&groups, &both).is_err());
}

#[test]
fn groups_of_one_snapshot_build_in_the_order_of_their_values() {
    let request = |name: &str, llvm: bool| Request {
        name: name.parse().expect("a name"),
        variant: Variant::default(),
        values: BTreeMap::from([("llvm".to_owned(), OptionValue::Bool(llvm))]),
        view: "system".to_owned(),
        reasons: Vec::new(),
    };
    let roots = vec![("core".parse().unwrap(), PathBuf::from("recipes"))];
    let key = |request: Request| GroupKey {
        route_view: None,
        roots: roots.clone(),
        values: request.values,
        dependencies: BTreeMap::new(),
    };
    let parent = key(request("zlib", false));
    let child = key(request("mesa", true));
    let groups = BTreeMap::from([(parent.clone(), vec![]), (child.clone(), vec![])]);
    let mut waiting = BTreeMap::new();
    waiting.insert(child.clone(), BTreeSet::from([parent.clone()]));
    let ordered = order(&groups, &waiting).expect("an order exists");
    assert_eq!(ordered, vec![parent, child]);
}

#[test]
fn a_cached_snapshot_is_used_only_when_its_hash_matches() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("snapshot.tar.zst");
    fs::write(&path, b"snapshot bytes").expect("writable");
    let source = SnapshotSource {
        repo: "core".parse().expect("a name"),
        snapshot: laft_index::RecipeSnapshot {
            file: "recipes/abc.tar.zst".to_owned(),
            size: 14,
            blake3: Blake3Hash::of(b"snapshot bytes"),
        },
        name: "mesa".parse().expect("a name"),
        origin: "mesa".parse().expect("a name"),
        version: "25.2".parse().expect("a version"),
        variant: Variant::default(),
        defaults: BTreeMap::new(),
    };
    assert!(verified(&path, &source.snapshot));
    fs::write(&path, b"other bytes___").expect("writable");
    assert!(!verified(&path, &source.snapshot));
}

#[test]
fn a_reason_is_one_line() {
    let requested = Reason::Requested {
        origin: "/etc/laft/system.stav:1:1".to_owned(),
        text: "mesa@25".to_owned(),
    };
    assert_eq!(reason_text(&requested), "mesa@25");
    let dependency = Reason::Dependency {
        by: "chromium".parse().expect("a name"),
        dep: "so:libGL.so.1".parse().expect("a dep"),
    };
    assert_eq!(
        reason_text(&dependency),
        "a dependency of chromium: so:libGL.so.1"
    );
}

#[test]
fn the_values_of_a_view_are_found_by_name() {
    let values = BTreeMap::from([(
        "system".parse::<Name>().expect("a name"),
        laft_config::OptionValues::default(),
    )]);
    assert!(view_values(&values, "system").is_some());
    assert!(view_values(&values, "desk").is_none());
}

/// The `laft-build` binary next to this test binary, copied from the
/// target directory, which the workspace tests build first.
fn laft_build_exe() -> PathBuf {
    static ONCE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        let exe = std::env::current_exe().expect("the test binary has a path");
        let sibling = exe
            .parent()
            .expect("the test binary has a directory")
            .join("laft-build");
        let built = match std::env::var("CARGO_TARGET_DIR") {
            Ok(custom) => Path::new(&custom).join("debug/laft-build"),
            Err(_) => Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(Path::parent)
                .expect("the workspace")
                .join("target/debug/laft-build"),
        };
        fs::copy(&built, &sibling).expect("laft-build copies next to the test binary");
        sibling
    })
    .clone()
}

/// A gzip-free recipe source: a zstd tarball of one file, with its
/// SHA-256 hash.
fn source_tarball(dir: &Path) -> (Vec<u8>, String) {
    let mut builder = tar::Builder::new(Vec::new());
    let text = b"hello\n";
    let mut header = tar::Header::new_gnu();
    header.set_size(text.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_cksum();
    builder
        .append_data(&mut header, "hello-1.0/hello.txt", &text[..])
        .expect("writable");
    let tar = builder.into_inner().expect("writable");
    let mut bytes = Vec::new();
    let mut writer = zstd::stream::write::Encoder::new(&mut bytes, 3).expect("an encoder");
    std::io::Write::write_all(&mut writer, &tar).expect("compressed");
    writer.finish().expect("finished");
    use sha2::{Digest, Sha256};
    let hex: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let mirror = dir.join("mirror/sha256");
    fs::create_dir_all(&mirror).expect("writable");
    fs::write(mirror.join(&hex), &bytes).expect("writable");
    (bytes, hex)
}

/// The recipe repository of `hello`, as a snapshot archive published at
/// `repo`, with `hex` as the hash of its source and `mirror` as its
/// mirror, and the `install` phase given. `variants` is the recipe's
/// `variants` set. Returns the archive bytes.
fn publish_recipes_with(
    dir: &Path,
    repo: &Path,
    mirror: &Path,
    hex: &str,
    variants: &str,
    install: &str,
) -> Vec<u8> {
    // The phase goes into a stav string, so its quotes and backslashes
    // are escaped.
    let install = install.replace('\\', "\\\\").replace('"', "\\\"");
    let recipe = format!(
        r#"package hello {{
  version = "1.0"
  summary = "Hello"
  license = [MIT]
  variants = [{variants}]
  deps = [greet]
  source main {{
    url = ["https://example.org/hello-1.0.tar.zst"]
    sha256 = "sha256:{hex}"
  }}
  build custom {{}}
  env = {{ LD_LIBRARY_PATH = "/usr/lib" }}
  phases {{
    install = "{install}"
  }}
}}
"#
    );
    let descriptor = format!(
        "recipe_repo core {{\n  source_mirrors = [\"file://{}\"]\n}}\n",
        mirror.display()
    );
    let bytes = archive_of(
        dir,
        &[
            ("recipes.stav", descriptor.as_bytes()),
            ("recipes/hello/package.stav", recipe.as_bytes()),
        ],
    );
    let file = repo.join(format!("recipes/{}.tar.zst", Blake3Hash::of(&bytes)));
    fs::create_dir_all(file.parent().expect("the file has a parent")).expect("writable");
    fs::write(&file, &bytes).expect("writable");
    bytes
}

/// The published package of `name` at 1.0, written into `pool` below
/// `repo`. Returns the index entry for it.
fn publish_empty(repo: &Path, name: &str, summary: &str) -> laft_index::IndexEntry {
    publish_pkg(repo, name, summary, &[])
}

/// As [`publish_empty`], with `files` in the payload. Each file carries the
/// mode to keep, so executable files such as the ELF interpreter stay
/// executable inside the build view.
fn publish_pkg(
    repo: &Path,
    name: &str,
    summary: &str,
    files: &[(&str, &[u8], u32)],
) -> laft_index::IndexEntry {
    let mut meta = meta_of(name, "1.0");
    meta.summary = summary.to_owned();
    publish_with_meta(repo, meta, files)
}

fn publish_with_meta(
    repo: &Path,
    mut meta: laft_pkg::Meta,
    files: &[(&str, &[u8], u32)],
) -> laft_index::IndexEntry {
    let payload = laft_test::tempdir();
    for (path, content, mode) in files {
        let full = payload.path().join(path);
        fs::create_dir_all(full.parent().expect("a file has a parent")).expect("writable");
        fs::write(&full, content).expect("writable");
        fs::set_permissions(&full, fs::Permissions::from_mode(*mode)).expect("chmod");
    }
    let entries = laft_pkg::scan(payload.path()).expect("the payload scans");
    meta.installed_size = files.iter().map(|(_, c, _)| c.len() as u64).sum();
    let meta_json = meta.to_json().expect("valid metadata");
    let manifest = laft_pkg::Manifest::new(meta.identity(), Blake3Hash::of(&meta_json), entries)
        .expect("valid manifest");
    let mut bytes = Vec::new();
    laft_pkg::write_package(
        &mut bytes,
        payload.path(),
        &meta,
        &manifest,
        laft_pkg::Compression::DEVELOPMENT,
    )
    .expect("the package writes");
    let id = manifest.store_id();
    let file = format!("pool/{id}.lpkg");
    fs::create_dir_all(repo.join("pool")).expect("writable");
    fs::write(repo.join(&file), &bytes).expect("writable");
    laft_index::IndexEntry {
        meta,
        id,
        file,
        size: bytes.len() as u64,
        blake3: Blake3Hash::of(&bytes),
    }
}

/// The files of the host's `/bin/sh` with the libraries it needs, as the
/// payload of the build view's `dash` package. Every file lands below
/// `usr/lib` or `usr/bin` and keeps the executable bit of its host file.
/// The recipe that runs in the view sets `LD_LIBRARY_PATH` to `/usr/lib`,
/// so the loader finds the libraries without `ld.so.cache`.
fn host_shell_files() -> Vec<(String, Vec<u8>, u32)> {
    const LIBRARY_DIRS: [&str; 6] = [
        "/lib64",
        "/usr/lib64",
        "/lib",
        "/usr/lib",
        "/lib/x86_64-linux-gnu",
        "/usr/lib/x86_64-linux-gnu",
    ];
    let mut files: BTreeMap<String, (Vec<u8>, u32)> = BTreeMap::new();
    let mut queue = Vec::new();
    let host = fs::canonicalize("/bin/sh").expect("the host has a shell");
    files.insert(
        "usr/bin/sh".to_owned(),
        (fs::read(&host).expect("the shell reads"), host_mode(&host)),
    );
    queue.push(host);
    let mut seen = BTreeSet::new();
    while let Some(file) = queue.pop() {
        let Some(elf) =
            laft_elf::inspect(&fs::read(&file).expect("the file reads")).expect("the ELF inspects")
        else {
            continue;
        };
        let found = elf.needed.iter().filter_map(|lib| {
            LIBRARY_DIRS
                .iter()
                .map(|dir| Path::new(dir).join(lib.as_str()))
                .find(|path| path.exists())
        });
        for dep in elf.interpreter.iter().map(PathBuf::from).chain(found) {
            if !seen.insert(dep.clone()) {
                continue;
            }
            let host = dep.to_str().expect("a UTF-8 library path");
            let host = host.strip_prefix('/').expect("an absolute library path");
            let under = host.strip_prefix("usr/").unwrap_or(host);
            let rel = match under.split_once('/') {
                Some(("lib" | "lib64", tail)) => format!("usr/lib/{tail}"),
                _ => format!("usr/{under}"),
            };
            files.insert(
                rel,
                (fs::read(&dep).expect("the library reads"), host_mode(&dep)),
            );
            queue.push(dep);
        }
    }
    files
        .into_iter()
        .map(|(path, (bytes, mode))| (path, bytes, mode))
        .collect()
}

/// The mode to keep for a copy of `file`: executable when the host file
/// has an execute bit, read-only otherwise.
fn host_mode(file: &Path) -> u32 {
    let mode = fs::metadata(file)
        .expect("the host file stats")
        .permissions()
        .mode();
    if mode & 0o111 != 0 { 0o555 } else { 0o444 }
}

/// The host's tools as the payload of the build view's `coreutils`
/// package, keeping the executable bits of the host files.
fn host_tool_files(tools: &[&str]) -> Vec<(String, Vec<u8>, u32)> {
    tools
        .iter()
        .map(|tool| {
            let host = Path::new("/usr/bin").join(tool);
            (
                format!("usr/bin/{tool}"),
                fs::read(&host).expect("the tool reads"),
                host_mode(&host),
            )
        })
        .collect()
}

/// Everything one round of a build test needs.
struct Round {
    env: Env,
    snapshots: SnapshotMap,
    indexes: Vec<RepoIndex>,
    request: Request,
    hello: Name,
    www: PathBuf,
}

/// The environment of a round test: a served recipe snapshot that builds
/// `hello`, a seeded build view, and the request for it. `None` when the
/// host cannot run the builds.
fn round_of(dir: &Path) -> Option<Round> {
    round_of_variants(dir, "dynamic", true)
}

/// As [`round_of`], but the store starts empty: the run must seed the
/// build view from the repositories itself.
fn unseeded_round_of(dir: &Path) -> Option<Round> {
    round_of_variants(dir, "dynamic", false)
}

/// As [`round_of`], with the recipe's `install` phase given.
fn round_of_phase(dir: &Path, install: &str) -> Option<Round> {
    round_of_variants_with(dir, "dynamic", true, install)
}

/// As [`round_of`], with the recipe's `variants` set given and `seed_view`
/// saying whether the build view is seeded before the run.
fn round_of_variants(dir: &Path, variants: &str, seed_view: bool) -> Option<Round> {
    round_of_variants_with(
        dir,
        variants,
        seed_view,
        "mkdir -p \"$DESTDIR/usr/share/hello\" && printf hello > \"$DESTDIR/usr/share/hello/hello.txt\"",
    )
}

/// As [`round_of_variants`], with the recipe's `install` phase given.
fn round_of_variants_with(
    dir: &Path,
    variants: &str,
    seed_view: bool,
    install: &str,
) -> Option<Round> {
    if !Path::new("/bin/sh").exists() {
        println!("skipping: the host has no /bin/sh");
        return None;
    }
    let probe = dir.join("probe");
    fs::create_dir_all(probe.join("build")).expect("writable");
    fs::create_dir_all(probe.join("out")).expect("writable");
    match laft_sandbox::Sandbox::new("/usr", probe.join("build"), probe.join("out"))
        .command("/usr/bin/true")
        .status()
    {
        Ok(status) if status.success() => {}
        other => {
            println!("skipping: the sandbox is unavailable: {other:?}");
            return None;
        }
    }
    laft_build_exe();
    let env = env_of(dir);
    let (_, hex) = source_tarball(dir);
    let www = dir.join("www");
    let url = format!("file://{}", www.display());
    let snapshot = publish_recipes_with(dir, &www, &dir.join("mirror"), &hex, variants, install);
    let greet = publish_empty(&www, "greet", "The greeting library");
    if !Path::new("/bin/sh").exists() {
        println!("skipping: the host has no /bin/sh");
        return None;
    }
    let dash_files = host_shell_files();
    let dash_refs: Vec<(&str, &[u8], u32)> = dash_files
        .iter()
        .map(|(path, bytes, mode)| (path.as_str(), bytes.as_slice(), *mode))
        .collect();
    let mut entries = vec![greet.clone()];
    entries.push(publish_pkg(
        &www,
        "dash",
        "The POSIX shell of the build view",
        &dash_refs,
    ));
    let tool_files = host_tool_files(&["mkdir", "printf"]);
    let tool_refs: Vec<(&str, &[u8], u32)> = tool_files
        .iter()
        .map(|(path, bytes, mode)| (path.as_str(), bytes.as_slice(), *mode))
        .collect();
    entries.push(publish_pkg(
        &www,
        "coreutils",
        "The tools of the build view",
        &tool_refs,
    ));
    for name in laft_build::view::BUILD_BASE {
        if *name != "dash" && *name != "coreutils" {
            entries.push(publish_empty(&www, name, "The build view of the tests"));
        }
    }
    let mut index = index_of(&url, greet.clone());
    index.accepted.index.packages = entries;
    index.accepted.index.recipes = Some(laft_index::RecipeSnapshot {
        file: format!("recipes/{}.tar.zst", Blake3Hash::of(&snapshot)),
        size: snapshot.len() as u64,
        blake3: Blake3Hash::of(&snapshot),
    });
    let mut indexes = vec![index];
    let root = laft_build::BuildRoot::new(env.path("/laft/build"));
    if seed_view {
        for entry in &indexes[0].accepted.index.packages {
            if entry.meta.name != greet.meta.name {
                laft_build::seed(&root, &www.join(&entry.file)).expect("the build view is seeded");
            }
        }
    }
    if variants.contains("static") {
        let tool = publish_empty(
            &www,
            laft_build::view::STATIC_TOOLCHAIN,
            "The static toolchain of the tests",
        );
        indexes[0].accepted.index.packages.push(tool.clone());
        laft_build::seed(&root, &www.join(tool.file)).expect("the toolchain is seeded");
    }
    let hello: Name = "hello".parse().expect("a name");
    let source = SnapshotSource {
        repo: "core".parse().expect("a name"),
        snapshot: laft_index::RecipeSnapshot {
            file: format!("recipes/{}.tar.zst", Blake3Hash::of(&snapshot)),
            size: snapshot.len() as u64,
            blake3: Blake3Hash::of(&snapshot),
        },
        name: hello.clone(),
        origin: hello.clone(),
        version: "1.0".parse().expect("a version"),
        variant: Variant::default(),
        defaults: BTreeMap::new(),
    };
    let snapshots = SnapshotMap::from_iter([((hello.clone(), Variant::default()), source)]);
    let request = Request {
        name: hello.clone(),
        variant: Variant::default(),
        values: BTreeMap::new(),
        view: "system".to_owned(),
        reasons: Vec::new(),
    };
    Some(Round {
        env,
        snapshots,
        indexes,
        request,
        hello,
        www,
    })
}

/// A build whose phase fails reports the exit status of the build and the
/// standard error of the phase, so that the cause is visible without
/// reading the logs.
#[test]
fn a_failed_build_reports_the_stderr_of_its_phase() {
    let dir = laft_test::tempdir();
    let Some(round) = round_of_phase(
        dir.path(),
        "printf 'the phase failed on purpose' >&2; exit 3",
    ) else {
        return;
    };
    let error = crate::builds::run(
        &round.env,
        std::slice::from_ref(&round.request),
        Sources::snapshots(&round.snapshots),
        &round.indexes,
        &build_options(),
        &BTreeMap::new(),
        &Publication::default(),
    )
    .expect_err("the build fails");
    let mut text = error.message.clone();
    text.push('\n');
    text.push_str(&error.context.join("\n"));
    assert!(text.contains("failed with"), "{text}");
    assert!(text.contains("the phase failed on purpose"), "{text}");
}

/// The unpacked snapshot tree becomes traversable and readable for the
/// build account, whose path to it crosses the root-private fetch cache.
#[test]
fn a_snapshot_tree_becomes_readable_by_the_build_account() {
    let dir = laft_test::tempdir();
    let cache = dir.path().join("cache");
    let recipes = cache.join("recipes");
    let snapshot = recipes.join("abc");
    let package = snapshot.join("recipes/hello");
    fs::create_dir_all(&package).expect("writable");
    fs::write(package.join("package.stav"), "package hello {}").expect("writable");
    for path in [&cache, &recipes, &snapshot] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod");
    }
    fs::set_permissions(
        package.join("package.stav"),
        fs::Permissions::from_mode(0o600),
    )
    .expect("chmod");
    crate::builds::readable_by_build_account(&snapshot).expect("the tree becomes readable");
    let mode = |path: &Path| {
        fs::metadata(path)
            .expect("the path exists")
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(&cache), 0o711, "the cache is traversable");
    assert_eq!(mode(&recipes), 0o711, "the recipe cache is traversable");
    assert_eq!(mode(&snapshot), 0o755, "the snapshot is readable");
    assert_eq!(
        mode(&package.join("package.stav")),
        0o644,
        "the recipe is readable"
    );
}

#[test]
fn a_round_seeds_builds_publishes_and_a_second_round_rests() {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        snapshots,
        indexes,
        request,
        hello,
        www: _,
    }) = round_of(dir.path())
    else {
        return;
    };
    let built = match run(
        &env,
        std::slice::from_ref(&request),
        Sources::snapshots(&snapshots),
        &indexes,
        &build_options(),
        &BTreeMap::new(),
        &Publication::default(),
    ) {
        Ok(built) => built,
        Err(failure) => {
            fn dump(dir: &Path, depth: usize) {
                if depth == 0 {
                    return;
                }
                if let Ok(entries) = fs::read_dir(dir) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.is_dir() {
                            dump(&path, depth - 1);
                        } else {
                            println!(
                                "--- {}: {}",
                                path.display(),
                                fs::read_to_string(&path).unwrap_or_default()
                            );
                        }
                    }
                }
            }
            dump(&env.path("/laft/build/logs"), 4);
            panic!("the first round failed to build: {failure:?}");
        }
    };
    assert_eq!(built.names, vec![hello.clone()], "the build is reported");
    assert!(built.bytes > 0, "the recipe snapshot was downloaded");

    let local = Local::of(env.root.path());
    let published = local
        .source()
        .expect("the local key works")
        .expect("a local index exists");
    let entries: Vec<&laft_index::IndexEntry> = published
        .accepted
        .index
        .packages
        .iter()
        .filter(|entry| entry.meta.name == hello)
        .collect();
    assert_eq!(entries.len(), 1, "hello is published once: {entries:?}");
    assert_eq!(entries[0].meta.version.as_str(), "1.0");
    assert!(
        env.root
            .path()
            .join("laft/local")
            .join(&entries[0].file)
            .is_file(),
        "the package file is in the local repository pool"
    );

    let again = run(
        &env,
        &[request],
        Sources::snapshots(&snapshots),
        &indexes,
        &build_options(),
        &BTreeMap::new(),
        &Publication::default(),
    )
    .expect("the second round succeeds");
    assert_eq!(again.bytes, 0, "nothing downloads twice");
    assert_eq!(again.names, vec![hello.clone()], "the build repeats");
    let once_more = local
        .source()
        .expect("the key works")
        .expect("a local index exists");
    assert_eq!(
        once_more.accepted.index.generation, published.accepted.index.generation,
        "the same build publishes nothing new"
    );
    let locals: Vec<&laft_index::IndexEntry> = once_more
        .accepted
        .index
        .packages
        .iter()
        .filter(|entry| entry.meta.name == hello)
        .collect();
    assert_eq!(locals.len(), 1, "no duplicate is published");
}

#[test]
fn a_run_seeds_the_build_view_of_its_build_from_the_repositories() {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        snapshots,
        indexes,
        request,
        hello,
        ..
    }) = unseeded_round_of(dir.path())
    else {
        return;
    };
    let root = laft_build::BuildRoot::new(env.path("/laft/build"));
    let start = laft_build::view::store_entries(&root.store()).expect("the store reads");
    assert!(start.is_empty(), "the store starts empty: {start:?}");

    let built = run(
        &env,
        std::slice::from_ref(&request),
        Sources::snapshots(&snapshots),
        &indexes,
        &build_options(),
        &BTreeMap::new(),
        &Publication::default(),
    )
    .expect("the run seeds the build view and builds");
    assert_eq!(built.names, vec![hello.clone()], "the build is reported");

    let entries = laft_build::view::store_entries(&root.store()).expect("the store reads");
    let names: BTreeSet<&str> = entries
        .iter()
        .map(|entry| entry.meta.name.as_str())
        .collect();
    for base in laft_build::view::BUILD_BASE {
        assert!(
            names.contains(*base),
            "{base} of the build view is not seeded"
        );
    }
    assert!(
        names.contains("greet"),
        "the build dependency is not seeded"
    );
    assert!(names.contains("hello"), "the built package is seeded");

    let again = run(
        &env,
        &[request],
        Sources::snapshots(&snapshots),
        &indexes,
        &build_options(),
        &BTreeMap::new(),
        &Publication::default(),
    )
    .expect("the second round succeeds");
    assert_eq!(again.bytes, 0, "nothing downloads twice");
}

#[test]
fn a_second_variant_of_a_package_builds_with_the_first() {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        snapshots,
        indexes,
        request,
        hello,
        www: _,
    }) = round_of_variants(dir.path(), "dynamic, static", true)
    else {
        return;
    };
    let dynamic = snapshots
        .get(&(hello.clone(), Variant::default()))
        .expect("the dynamic source")
        .clone();
    let mut static_source = dynamic.clone();
    static_source.variant = Variant::Static;
    let snapshots = SnapshotMap::from_iter([
        ((hello.clone(), Variant::default()), dynamic),
        ((hello.clone(), Variant::Static), static_source),
    ]);
    let static_request = Request {
        name: hello.clone(),
        variant: Variant::Static,
        values: BTreeMap::new(),
        view: "system".to_owned(),
        reasons: Vec::new(),
    };
    let built = match run(
        &env,
        &[request, static_request],
        Sources::snapshots(&snapshots),
        &indexes,
        &build_options(),
        &BTreeMap::new(),
        &Publication::default(),
    ) {
        Ok(built) => built,
        Err(failure) => {
            fn dump(dir: &Path, depth: usize) {
                if depth == 0 {
                    return;
                }
                if let Ok(entries) = fs::read_dir(dir) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.is_dir() {
                            dump(&path, depth - 1);
                        } else {
                            println!(
                                "--- {}: {}",
                                path.display(),
                                fs::read_to_string(&path).unwrap_or_default()
                            );
                        }
                    }
                }
            }
            dump(&env.path("/laft/build/logs"), 4);
            panic!("both variants build: {failure:?}");
        }
    };
    assert_eq!(built.names, vec![hello.clone()]);
    let local = Local::of(env.root.path())
        .source()
        .expect("the key works")
        .expect("a local index exists");
    let mut variants: Vec<Variant> = local
        .accepted
        .index
        .packages
        .iter()
        .filter(|entry| entry.meta.name == hello)
        .map(|entry| entry.meta.variant)
        .collect();
    variants.sort();
    assert_eq!(
        variants,
        vec![Variant::default(), Variant::Static],
        "both variants are published: {variants:?}"
    );
}

#[test]
fn a_split_only_request_builds_its_origin_with_the_requested_values() {
    split_build(false);
}

#[test]
fn a_merged_split_build_uses_the_routes_roots_and_hash_of_the_requested_values() {
    split_build(true);
}

fn split_build(overlaid: bool) {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        mut indexes,
        www,
        ..
    }) = round_of(dir.path())
    else {
        return;
    };
    let bytes = archive_of(
        dir.path(),
        &[
            ("recipes.stav", b"recipe_repo snapshot-label {}\n"),
            (
                "recipes/hello/options.stav",
                b"struct Options {\n  ## Enable the alternate output.\n  llvm: Bool = false\n}\n",
            ),
            (
                "recipes/hello/package.stav",
                br#"import "laft/options" as opt
package hello {
  version = "1.0"
  summary = if opt.llvm { "Selected" } else { "Default" }
  license = [MIT]
  empty = true
  build custom {}
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  subpackage extra { files = ["usr/share/hello/extra.txt"] }
  phases {
    install = """
      mkdir -p "$DESTDIR/usr/share/hello"
      printf main > "$DESTDIR/usr/share/hello/main.txt"
      printf extra > "$DESTDIR/usr/share/hello/extra.txt"
      """
  }
}
"#,
            ),
        ],
    );
    let snapshot = laft_index::RecipeSnapshot {
        file: format!("recipes/{}.tar.zst", Blake3Hash::of(&bytes)),
        size: bytes.len() as u64,
        blake3: Blake3Hash::of(&bytes),
    };
    fs::write(www.join(&snapshot.file), bytes).expect("the snapshot is published");
    let mut record = publish_empty(&www, "hello-extra", "The base repository's split");
    record.meta.origin = "hello".parse().expect("a name");
    let mut removed = publish_empty(&www, "hello-removed", "A former split of the base recipe");
    removed.meta.origin = "hello".parse().unwrap();
    let accepted = &mut indexes[0].accepted.index;
    accepted.recipes = Some(snapshot);
    accepted.packages.extend([record, removed]);
    accepted.options.insert(
        "hello".parse().expect("a name"),
        vec![laft_index::OptionDecl {
            name: "llvm".to_owned(),
            kind: laft_index::OptionType::Bool("bool".to_owned()),
            default: OptionValue::Bool(false),
            doc: String::new(),
        }],
    );
    let (buildables, mut routes) = crate::resolve::buildables(&indexes);
    let name: Name = "hello-extra".parse().expect("a name");
    let request = Request::of(&request_of(name.as_str(), true), "system");
    let local = Local::of(env.root.path());
    let core = &indexes[0].name;
    let owner = core.clone();
    let origin: Name = "hello".parse().unwrap();
    let overlay_name: Name = "custom".parse().unwrap();
    let stack = if overlaid {
        let source = &routes[&(name.clone(), Variant::Dynamic)];
        let base = snapshot_dir(&env, &source.snapshot.blake3);
        unpack_snapshot(&env, &indexes, core, &source.snapshot, "test snapshot").unwrap();
        let overlay = dir.path().join("overlay");
        let recipes = overlay.join("recipes/hello");
        fs::create_dir_all(&recipes).unwrap();
        fs::write(overlay.join("recipes.stav"), "recipe_repo other-label {}\n").unwrap();
        fs::write(
            recipes.join("package.stav"),
            br#"import "laft/options" as opt
package hello {
  summary = force(if opt.llvm { "Overlay selected" } else { "Overlay default" })
}
"#,
        )
        .unwrap();
        let opened = overlays::Overlay {
            name: overlay_name.clone(),
            path: overlay,
            extends: vec![owner.clone()],
            replace: BTreeSet::new(),
            names: BTreeSet::from([origin.clone()]),
        };
        let who = overlays::Contributors {
            owner: Some(owner.clone()),
            replaced: false,
            overlays: vec![overlay_name.clone()],
        };
        overlays::merge_all(
            &[opened],
            BTreeMap::from([(origin.clone(), who)]),
            &BTreeMap::from([(owner.clone(), base)]),
            &|_| BTreeMap::new(),
        )
        .unwrap()
    } else {
        BTreeMap::new()
    };
    if overlaid {
        let mut static_base = routes[&(name.clone(), Variant::Dynamic)].clone();
        static_base.variant = Variant::Static;
        routes.insert((name.clone(), Variant::Static), static_base);
        let sources = system_sources(&routes, &stack, &indexes);
        assert!(sources.get(None, &name, Variant::Static).is_none());
        let removed: Name = "hello-removed".parse().unwrap();
        assert!(routes.contains_key(&(removed.clone(), Variant::Dynamic)));
        assert!(sources.get(None, &removed, Variant::Dynamic).is_none());
        let unavailable = Request {
            variant: Variant::Static,
            ..request.clone()
        };
        let failure = run(
            &env,
            &[unavailable],
            sources,
            &indexes,
            &build_options(),
            &BTreeMap::new(),
            &Publication::default(),
        )
        .expect_err("the base route stays masked");
        assert!(
            failure
                .message
                .contains("the merged recipes do not build hello-extra:static"),
            "{failure:?}"
        );
        assert!(
            !failure
                .hints
                .iter()
                .any(|hint| hint.contains("add a repository"))
        );
    }
    let publication = Publication {
        repo_names: BTreeSet::from([owner.clone()]),
        masked_overlays: BTreeSet::new(),
    };
    for _ in 0..2 {
        let result = run(
            &env,
            std::slice::from_ref(&request),
            system_sources(&routes, &stack, &indexes),
            &indexes,
            &build_options(),
            &BTreeMap::new(),
            &publication,
        )
        .expect("the split is built and published");
        assert_eq!(result.names, std::slice::from_ref(&name));
        let index = local.index().expect("readable").expect("a local index");
        let split = index
            .packages
            .iter()
            .find(|e| e.meta.name == name)
            .expect("the split is published");
        assert_eq!(split.meta.origin.as_str(), "hello");
        assert_eq!(split.meta.options, request.values);
        assert_eq!(index.generation, 1);
        let info = Buildinfo::from_json(
            &fs::read(env.path(&format!("/laft/local/buildinfo/{}.json", split.id)))
                .expect("readable"),
        )
        .expect("buildinfo");
        let mut repos = vec![owner.clone()];
        if overlaid {
            repos.push(overlay_name.clone());
            let main = index
                .packages
                .iter()
                .find(|e| e.meta.name == origin)
                .unwrap();
            assert_eq!(main.meta.summary, "Overlay selected");
            let source = &stack[&origin];
            let initial = source.recipes[0].recipe_inputs;
            assert_ne!(
                info.recipe_inputs, initial,
                "provenance must record the requested values, not the system evaluation"
            );
            assert!(overlays::matches_artifact(source, &split.meta, &info));
            let local_index = [local.source().unwrap().unwrap()];
            let mut sources = system_sources(&routes, &stack, &local_index);
            let cold_root = BuildRoot::new(dir.path().join("cold"));
            sources
                .qualify(&local, &cold_root, &local_index, &publication.repo_names)
                .unwrap();
            assert!(
                sources.admission_for(None).allowed.contains(&split.id),
                "a qualified local index entry can be seeded into an empty store"
            );
            let mut other_values = split.meta.clone();
            other_values
                .options
                .insert("llvm".to_owned(), OptionValue::Bool(false));
            assert!(!overlays::matches_artifact(source, &other_values, &info));
        }
        assert_eq!(
            info.recipe_repos
                .iter()
                .map(|r| r.name.clone())
                .collect::<Vec<_>>(),
            repos
        );
    }
    let buildable = buildables
        .iter()
        .find(|b| b.name == name)
        .expect("a route for the split");
    assert_eq!(buildable.defaults["llvm"], OptionValue::Bool(false));
}

/// A published package of `name` at 1.0 that records `options`, written
/// into `pool` below `repo`. Returns the index entry for it.
fn publish_set(
    repo: &Path,
    name: &str,
    summary: &str,
    options: &[(&str, laft_core::OptionValue)],
) -> laft_index::IndexEntry {
    let payload = laft_test::tempdir();
    let mut meta = meta_of(name, "1.0");
    meta.summary = summary.to_owned();
    for (option, value) in options {
        meta.options.insert((*option).to_owned(), value.clone());
    }
    let entries = laft_pkg::scan(payload.path()).expect("the payload scans");
    let meta_json = meta.to_json().expect("valid metadata");
    let manifest = laft_pkg::Manifest::new(meta.identity(), Blake3Hash::of(&meta_json), entries)
        .expect("valid manifest");
    let mut bytes = Vec::new();
    laft_pkg::write_package(
        &mut bytes,
        payload.path(),
        &meta,
        &manifest,
        laft_pkg::Compression::DEVELOPMENT,
    )
    .expect("the package writes");
    let id = manifest.store_id();
    let file = format!("pool/{id}.lpkg");
    fs::create_dir_all(repo.join("pool")).expect("writable");
    fs::write(repo.join(&file), &bytes).expect("writable");
    laft_index::IndexEntry {
        meta,
        id,
        file,
        size: bytes.len() as u64,
        blake3: Blake3Hash::of(&bytes),
    }
}

/// The environment of a round whose two snapshots build `worker` and
/// `server`, each of which needs a published `greet` with the opposite
/// value of its `tool` option. Returns the environment, the snapshots,
/// the indexes and the two requests. `None` when the host cannot run the
/// builds.
fn opposite_rounds_of(dir: &Path) -> Option<(Env, SnapshotMap, Vec<RepoIndex>, Vec<Request>)> {
    if !Path::new("/bin/sh").exists() {
        println!("skipping: the host has no /bin/sh");
        return None;
    }
    let probe = dir.join("probe");
    fs::create_dir_all(probe.join("build")).expect("writable");
    fs::create_dir_all(probe.join("out")).expect("writable");
    match laft_sandbox::Sandbox::new("/usr", probe.join("build"), probe.join("out"))
        .command("/usr/bin/true")
        .status()
    {
        Ok(status) if status.success() => {}
        other => {
            println!("skipping: the sandbox is unavailable: {other:?}");
            return None;
        }
    }
    laft_build_exe();
    let env = env_of(dir);
    let (_, hex) = source_tarball(dir);
    let www = dir.join("www");
    let url = format!("file://{}", www.display());
    let mirror = dir.join("mirror");
    let descriptor = format!(
        "recipe_repo core {{\n  source_mirrors = [\"file://{}\"]\n}}\n",
        mirror.display()
    );
    let mut snapshots = SnapshotMap::new();
    let mut requests = Vec::new();
    let mut packages = Vec::new();
    for (name, constraint, summary) in [
        ("worker", "greet{tool}", "The package that needs the tool"),
        (
            "server",
            "greet{!tool}",
            "The package that refuses the tool",
        ),
    ] {
        let recipe = format!(
            r#"package {name} {{
  version = "1.0"
  summary = "{summary}"
  license = [MIT]
  build_deps = [{constraint}]
  source main {{
    url = ["https://example.org/hello-1.0.tar.zst"]
    sha256 = "sha256:{hex}"
  }}
  build custom {{}}
  env = {{ LD_LIBRARY_PATH = "/usr/lib" }}
  phases {{
    install = "mkdir -p \"$DESTDIR/usr/share/{name}\" && printf {name} > \"$DESTDIR/usr/share/{name}/{name}.txt\""
  }}
}}
"#
        );
        let bytes = archive_of(
            dir,
            &[
                ("recipes.stav", descriptor.as_bytes()),
                (
                    format!("recipes/{name}/package.stav").as_str(),
                    recipe.as_bytes(),
                ),
            ],
        );
        let file = www.join(format!("recipes/{}.tar.zst", Blake3Hash::of(&bytes)));
        fs::create_dir_all(file.parent().expect("the file has a parent")).expect("writable");
        fs::write(&file, &bytes).expect("writable");
        let parsed: Name = name.parse().expect("a name");
        snapshots.insert(
            (parsed.clone(), Variant::default()),
            SnapshotSource {
                repo: "core".parse().expect("a name"),
                snapshot: laft_index::RecipeSnapshot {
                    file: format!("recipes/{}.tar.zst", Blake3Hash::of(&bytes)),
                    size: bytes.len() as u64,
                    blake3: Blake3Hash::of(&bytes),
                },
                name: parsed.clone(),
                origin: parsed.clone(),
                version: "1.0".parse().expect("a version"),
                variant: Variant::default(),
                defaults: BTreeMap::new(),
            },
        );
        requests.push(Request {
            name: parsed,
            variant: Variant::default(),
            values: BTreeMap::new(),
            view: "system".to_owned(),
            reasons: Vec::new(),
        });
    }
    packages.push(publish_set(
        &www,
        "greet",
        "The greeting library with the tool",
        &[("tool", laft_core::OptionValue::TRUE)],
    ));
    packages.push(publish_set(
        &www,
        "greet",
        "The greeting library without the tool",
        &[("tool", laft_core::OptionValue::FALSE)],
    ));
    let dash_files = host_shell_files();
    let dash_refs: Vec<(&str, &[u8], u32)> = dash_files
        .iter()
        .map(|(path, bytes, mode)| (path.as_str(), bytes.as_slice(), *mode))
        .collect();
    packages.push(publish_pkg(
        &www,
        "dash",
        "The POSIX shell of the build view",
        &dash_refs,
    ));
    let tool_files = host_tool_files(&["mkdir", "printf"]);
    let tool_refs: Vec<(&str, &[u8], u32)> = tool_files
        .iter()
        .map(|(path, bytes, mode)| (path.as_str(), bytes.as_slice(), *mode))
        .collect();
    packages.push(publish_pkg(
        &www,
        "coreutils",
        "The tools of the build view",
        &tool_refs,
    ));
    for name in laft_build::view::BUILD_BASE {
        if *name != "dash" && *name != "coreutils" {
            packages.push(publish_empty(&www, name, "The build view of the tests"));
        }
    }
    let mut index = index_of(&url, packages[0].clone());
    index.accepted.index.packages = packages;
    let indexes = vec![index];
    let root = laft_build::BuildRoot::new(env.path("/laft/build"));
    for entry in &indexes[0].accepted.index.packages[2..] {
        laft_build::seed(&root, &www.join(&entry.file)).expect("the build view is seeded");
    }
    Some((env, snapshots, indexes, requests))
}

#[test]
fn a_second_option_set_of_a_published_dependency_is_seeded() {
    let dir = laft_test::tempdir();
    let Some((env, snapshots, indexes, requests)) = opposite_rounds_of(dir.path()) else {
        return;
    };
    if std::env::var("LAFT_KEEP").is_ok() {
        println!("KEEP {}", dir.path().display());
        std::mem::forget(dir);
    }
    let built = run(
        &env,
        &requests,
        Sources::snapshots(&snapshots),
        &indexes,
        &build_options(),
        &BTreeMap::new(),
        &Publication::default(),
    )
    .expect("both builds succeed");
    let mut names = built.names;
    names.sort();
    assert_eq!(
        names,
        vec![
            "server".parse().expect("a name"),
            "worker".parse().expect("a name")
        ],
        "both packages are built"
    );
}

/// The buildinfo of one package, as `laft-build` writes it next to it.
fn buildinfo_of(
    meta: &laft_pkg::Meta,
    id: laft_core::StoreId,
    file: &str,
) -> laft_build::Buildinfo {
    laft_build::Buildinfo {
        format: 3,
        package: laft_build::BuiltPackage {
            name: meta.name.clone(),
            version: meta.version.clone(),
            rev: meta.rev,
            variant: meta.variant,
        },
        build_key: Blake3Hash::of(b"key"),
        plan_hash: Blake3Hash::of(b"plan"),
        recipe_inputs: Some(Blake3Hash::of(b"recipe")),
        recipe_repos: Vec::new(),
        sources: Vec::new(),
        vendors: Vec::new(),
        patches: Vec::new(),
        toolchain_epoch: 1,
        abi_epoch: 0,
        build_view: Vec::new(),
        env: Default::default(),
        outputs: vec![laft_build::Output {
            name: meta.name.clone(),
            variant: meta.variant,
            id,
            file: file.to_owned(),
        }],
        abi: Default::default(),
        host: laft_build::BuildinfoHost {
            laft_build: "0.1.0".into(),
            kernel: "test".into(),
            jobs: 1,
            started: "2026-01-01T00:00:00Z".parse().expect("a timestamp"),
            finished: "2026-01-01T00:00:01Z".parse().expect("a timestamp"),
        },
        bootstrap: false,
    }
}

/// A checked package file and its sidecar in the build's output directory.
fn output_pair(out: &Path, entry: &laft_index::IndexEntry, repo: &Path) -> PackageFile {
    fs::create_dir_all(out).expect("writable");
    let filename = entry.meta.identity().file_name();
    let path = out.join(&filename);
    let buildinfo = out.join(format!("{filename}.buildinfo.json"));
    fs::copy(repo.join(&entry.file), &path).expect("the output is present");
    fs::write(
        &buildinfo,
        buildinfo_of(&entry.meta, entry.id, &filename).to_json(),
    )
    .expect("writable");
    PackageFile {
        path,
        buildinfo,
        built_now: true,
    }
}

#[test]
fn a_missing_requested_output_is_not_recovered_from_the_local_index() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let www = dir.path().join("www");
    let out = dir.path().join("out");
    let local = Local::of(env.root.path());
    let older = publish_empty(
        &www,
        "hello-extra",
        "An older output with the requested identity",
    );
    let older = output_pair(&out, &older, &www);
    local
        .add(&[older], &[], &Publication::default())
        .expect("the old output was published");
    let current = publish_empty(&www, "hello", "The only output of the current build");
    let current = output_pair(&out, &current, &www);
    let snapshots = SnapshotMap::new();
    let run = Run {
        env: &env,
        sources: Sources::snapshots(&snapshots),
        indexes: &[],
        options: &build_options(),
        values: &BTreeMap::new(),
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let request = |name: &str| Routed {
        origin: "hello".parse().expect("a name"),
        request: Request {
            name: name.parse().expect("a name"),
            variant: Variant::Dynamic,
            values: BTreeMap::new(),
            view: "system".to_owned(),
            reasons: Vec::new(),
        },
        merged: None,
    };
    let error = run
        .publish_outputs(&[current], &[request("hello"), request("hello-extra")])
        .expect_err("a previous local output cannot stand in for a missing current output");
    assert!(error.message.contains("hello-extra"), "{error:?}");
    let index = local
        .index()
        .expect("readable")
        .expect("the earlier index remains");
    assert_eq!(index.generation, 1, "none of the group was published");
    assert_eq!(index.packages.len(), 1);
}

#[test]
fn a_record_with_another_option_set_is_not_reused() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let www = dir.path().join("www");
    let root = BuildRoot::new(dir.path().join("build"));
    let entry = publish_empty(&www, "hello", "The output of an earlier build");
    let pair = output_pair(&root.out(), &entry, &www);
    let item = laft_build::Item::new(entry.meta.name.clone(), Variant::Dynamic);
    let filename = |path: &Path| {
        path.file_name()
            .expect("a filename")
            .to_str()
            .expect("UTF-8")
            .to_owned()
    };
    let stored = laft_build::Stored {
        record: laft_build::BuildRecord {
            item: item.clone(),
            key: Blake3Hash::of(b"key"),
            inputs: laft_build::KeyInputs {
                plan: Blake3Hash::of(b"plan"),
                sources: Vec::new(),
                patches: Vec::new(),
                links: Vec::new(),
                statics: Vec::new(),
                toolchain_epoch: 1,
                options: BTreeMap::new(),
                recipe_inputs: Some(Blake3Hash::of(b"recipe")),
            },
            outputs: [(entry.meta.name.clone(), entry.id)].into(),
            imports: BTreeMap::new(),
            peak_memory: 0,
            seconds: 1,
        },
        buildinfo: filename(&pair.buildinfo),
        files: vec![filename(&pair.path)],
    };
    root.db()
        .record(&stored)
        .expect("the earlier build is recorded");
    let mut request = Routed {
        origin: item.name.clone(),
        request: Request::of(&request_of("hello", true), "system"),
        merged: None,
    };
    let snapshots = SnapshotMap::new();
    let run = Run {
        env: &env,
        sources: Sources::snapshots(&snapshots),
        indexes: &[],
        options: &build_options(),
        values: &BTreeMap::new(),
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    assert!(run.recorded(&root, &request).expect("readable").is_none());
    request.request.values.clear();
    let pairs = run
        .recorded(&root, &request)
        .expect("readable")
        .expect("the matching record can be reused");
    run.publish_outputs(&pairs, std::slice::from_ref(&request))
        .expect("the recorded package is published");
    let missing = Routed {
        request: Request {
            name: "hello-extra".parse().expect("a name"),
            ..request.request
        },
        ..request
    };
    let error = run
        .publish_outputs(&pairs, &[missing])
        .expect_err("the valid record did not emit the split");
    assert!(error.message.contains("hello-extra"), "{error:?}");
}

/// An up to date round publishes only the recorded outputs of its
/// requests, never another file the output directory still holds.
#[test]
fn an_up_to_date_round_publishes_only_the_recorded_outputs() {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        snapshots,
        indexes,
        request,
        hello,
        www,
    }) = round_of(dir.path())
    else {
        return;
    };
    let options = build_options();
    let built = run(
        &env,
        std::slice::from_ref(&request),
        Sources::snapshots(&snapshots),
        &indexes,
        &options,
        &BTreeMap::new(),
        &Publication::default(),
    )
    .unwrap_or_else(|failure| panic!("the first round failed to build: {failure:?}"));
    assert_eq!(built.names, vec![hello.clone()]);
    let local = Local::of(env.root.path());
    let first = local
        .source()
        .expect("the local key works")
        .expect("a local index exists");
    let generation = first.accepted.index.generation;

    // A package that a build of another option set left in the output
    // directory, with the buildinfo that names it.
    let out = env.path("/laft/build/out");
    let stale = publish_pkg(&www, "stale", "A stale output", &[]);
    let stale_name = "stale-1.0-r1.x86_64-v3.lpkg";
    fs::copy(www.join(&stale.file), out.join(stale_name)).expect("the stale file is planted");
    let info = buildinfo_of(&stale.meta, stale.id, stale_name);
    fs::write(
        out.join(format!("{stale_name}.buildinfo.json")),
        info.to_json(),
    )
    .expect("writable");

    run(
        &env,
        &[request],
        Sources::snapshots(&snapshots),
        &indexes,
        &options,
        &BTreeMap::new(),
        &Publication::default(),
    )
    .expect("the second round succeeds");
    let second = local
        .source()
        .expect("the local key works")
        .expect("a local index exists");
    assert_eq!(
        second.accepted.index.generation, generation,
        "the stale output is not published"
    );
    assert!(
        second
            .accepted
            .index
            .packages
            .iter()
            .all(|entry| entry.meta.name == hello),
        "only hello is listed: {:?}",
        second
            .accepted
            .index
            .packages
            .iter()
            .map(|entry| entry.meta.name.to_string())
            .collect::<Vec<_>>()
    );
}

/// The builds run as the static `laft-build` account of the registry.
#[test]
fn the_build_account_is_the_static_laft_build_account() {
    assert_eq!(laft_core::system_uid("laft-build"), Some(BUILD_UID));
    assert_eq!(laft_core::system_gid("laft-build"), Some(BUILD_GID));
}

/// The build view of a dependency holds the option values of the view the
/// package is for under `dep_options = context`, and the snapshot's
/// defaults under `dep_options = defaults`.
#[test]
fn the_build_view_options_follow_the_dep_options_setting() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let id = laft_core::StoreId::from_manifest_hash(&laft_core::Blake3Hash::of(b"m"));
    let mut free = entry_of(meta_of("gtk4", "1.0"), id);
    free.meta
        .options
        .insert("x11".to_owned(), laft_core::OptionValue::Bool(false));
    let mut with_x11 = entry_of(meta_of("gtk4", "2.0"), id);
    with_x11
        .meta
        .options
        .insert("x11".to_owned(), laft_core::OptionValue::Bool(true));
    let indexes = vec![
        index_of("file:///tmp/core", free),
        index_of("file:///tmp/core", with_x11),
    ];
    let source = SnapshotSource {
        repo: "core".parse().expect("a name"),
        snapshot: laft_index::RecipeSnapshot {
            file: "recipes/x.tar.zst".to_owned(),
            size: 1,
            blake3: laft_core::Blake3Hash::of(b"x"),
        },
        name: "gtk4".parse().expect("a name"),
        origin: "gtk4".parse().expect("a name"),
        version: "3.0".parse().expect("a version"),
        variant: Variant::default(),
        defaults: BTreeMap::from([("x11".to_owned(), laft_core::OptionValue::Bool(true))]),
    };
    let snapshots = SnapshotMap::from_iter([(
        ("gtk4".parse().expect("a name"), Variant::default()),
        source,
    )]);
    let fixed = laft_config::OptionValues {
        fixed: BTreeMap::from([(
            "gtk4".parse().expect("a name"),
            BTreeMap::from([(
                "x11".to_owned(),
                laft_config::FixedSetting {
                    value: laft_core::OptionValue::Bool(false),
                    origin: "/etc/laft/system.stav:1:1".to_owned(),
                },
            )]),
        )]),
        preferred: BTreeMap::new(),
    };
    let values = BTreeMap::from([("system".parse().expect("a name"), fixed)]);
    let reference = PkgRef::new("gtk4".parse().expect("a name"), None, Variant::default());

    let mut context = build_options();
    context.dep_options = laft_config::DepOptions::Context;
    let run = Run {
        env: &env,
        sources: Sources::snapshots(&snapshots),
        indexes: &indexes,
        options: &context,
        values: &values,
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let source = &snapshots[&("gtk4".parse().expect("a name"), Variant::default())];
    let options = view::ViewOptions {
        values: run.group_context(&[Routed {
            request: Request {
                name: reference.name().clone(),
                variant: reference.variant(),
                values: BTreeMap::new(),
                view: "system".to_owned(),
                reasons: Vec::new(),
            },
            origin: source.origin.clone(),
            merged: None,
        }]),
        ..Default::default()
    };
    let need = Need::View(reference.clone());
    let requested = offer_values(
        Source::Snapshot(source),
        reference.name(),
        reference.variant(),
        &need,
        &options,
    )
    .unwrap();
    assert_eq!(
        requested.get("x11"),
        Some(&laft_core::OptionValue::Bool(false)),
        "the view's fixed value replaces the snapshot default"
    );
    let (entry, _) = run
        .index_offers(&need, &options, &run.sources.admission_for(None))
        .into_iter()
        .max_by_key(|(e, _)| (&e.meta.version, e.meta.rev))
        .expect("a candidate matches");
    assert_eq!(
        entry.meta.version.as_str(),
        "1.0",
        "the only build matching the view's fixed X11 off"
    );

    let mut defaults = build_options();
    defaults.dep_options = laft_config::DepOptions::Defaults;
    let run = Run {
        env: &env,
        sources: Sources::snapshots(&snapshots),
        indexes: &indexes,
        options: &defaults,
        values: &values,
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let options = view::ViewOptions {
        values: run.group_context(&[Routed {
            request: Request {
                name: reference.name().clone(),
                variant: reference.variant(),
                values: BTreeMap::new(),
                view: "system".to_owned(),
                reasons: Vec::new(),
            },
            origin: source.origin.clone(),
            merged: None,
        }]),
        ..Default::default()
    };
    let need = Need::View(reference.clone());
    let requested = offer_values(
        Source::Snapshot(source),
        reference.name(),
        reference.variant(),
        &need,
        &options,
    )
    .unwrap();
    assert_eq!(
        requested.get("x11"),
        Some(&laft_core::OptionValue::Bool(true)),
        "the snapshot default, though the view drops X11"
    );
    let (entry, _) = run
        .index_offers(&need, &options, &run.sources.admission_for(None))
        .into_iter()
        .max_by_key(|(e, _)| (&e.meta.version, e.meta.rev))
        .expect("a candidate matches");
    assert_eq!(
        entry.meta.version.as_str(),
        "2.0",
        "the newest published build, though the view drops X11"
    );
}

#[test]
fn the_origins_fixed_options_reject_a_published_split_with_other_values() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let mut meta = meta_of("mesa-extra", "1.0");
    let origin: Name = "mesa".parse().expect("a name");
    meta.origin = origin.clone();
    meta.options
        .insert("llvm".to_owned(), OptionValue::Bool(false));
    let id = laft_core::StoreId::from_manifest_hash(&Blake3Hash::of(b"split"));
    let source = SnapshotSource {
        name: meta.name.clone(),
        origin: origin.clone(),
        ..source_of(b"recipes")
    };
    let snapshots = [((source.name.clone(), source.variant), source)].into();
    let reference = PkgRef::new(meta.name.clone(), None, meta.variant);
    let indexes = vec![index_of("file:///tmp/core", entry_of(meta, id))];
    let values = [(
        "system".parse().expect("a name"),
        laft_config::OptionValues {
            fixed: [(
                origin,
                [(
                    "llvm".to_owned(),
                    laft_config::FixedSetting {
                        value: OptionValue::Bool(true),
                        origin: "test configuration".to_owned(),
                    },
                )]
                .into(),
            )]
            .into(),
            preferred: BTreeMap::new(),
        },
    )]
    .into();
    let run = Run {
        env: &env,
        sources: Sources::snapshots(&snapshots),
        indexes: &indexes,
        options: &build_options(),
        values: &values,
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let options = view::ViewOptions {
        values: Run::context_values(&values, "system"),
        ..Default::default()
    };
    let need = Need::View(reference.clone());
    assert!(
        run.index_offers(&need, &options, &run.sources.admission_for(None))
            .is_empty()
    );
    let source = run
        .sources
        .get(None, reference.name(), reference.variant())
        .unwrap();
    let requested = offer_values(
        source,
        reference.name(),
        reference.variant(),
        &need,
        &options,
    )
    .unwrap();
    assert_eq!(requested["llvm"], OptionValue::Bool(true));
}

#[test]
fn runner_admission_seeds_and_builds_with_the_eligible_package_even_on_retry() {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        snapshots,
        mut indexes,
        request,
        www,
        ..
    }) = unseeded_round_of(dir.path())
    else {
        return;
    };
    let good = indexes[0]
        .accepted
        .index
        .packages
        .iter()
        .find(|entry| entry.meta.name.as_str() == "dash")
        .unwrap()
        .clone();
    let mut local_index = index_of(&format!("file://{}", www.display()), good.clone());
    local_index.name = "local".parse().unwrap();
    local_index.implicit_local = true;
    indexes.push(local_index);
    let stale = publish_with_meta(&www, meta_of("dash", "2.0"), &[]);
    let root = ensure_build_root(&env).unwrap();
    root.store()
        .insert(&www.join(&stale.file), &stale.id, &root.tmp())
        .unwrap();

    let run_once = || {
        let mut sources = Sources::snapshots(&snapshots);
        sources.admission.owned.insert(good.meta.name.clone());
        sources.allowed.entry(None).or_default().insert(good.id);
        run(
            &env,
            std::slice::from_ref(&request),
            sources,
            &indexes,
            &build_options(),
            &BTreeMap::new(),
            &Publication::default(),
        )
        .expect("the parent seeds the admitted shell and the child uses it");
    };
    let sidecar = root.out().join("hello-1.0-r1.buildinfo.json");
    let checked = || {
        let info = Buildinfo::from_json(&fs::read(&sidecar).unwrap()).unwrap();
        let dash = info
            .build_view
            .iter()
            .find(|entry| entry.name.as_str() == "dash")
            .unwrap();
        assert_eq!(dash.id, good.id);
        info
    };
    run_once();
    let mut info = checked();
    let original_key = info.build_key;
    info.build_key = Blake3Hash::of(b"different record");
    fs::write(&sidecar, info.to_json()).unwrap();
    run_once();
    assert_eq!(checked().build_key, original_key);
}

#[test]
fn runner_admission_routes_a_masked_resident_to_its_merged_producer() {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        snapshots,
        mut indexes,
        request,
        www,
        ..
    }) = round_of(dir.path())
    else {
        return;
    };
    let name: Name = "dash".parse().unwrap();
    let stale = publish_empty(&www, "dash", "An old resident shell");
    let root = ensure_build_root(&env).unwrap();
    root.store()
        .insert(&www.join(&stale.file), &stale.id, &root.tmp())
        .unwrap();
    let published = indexes[0]
        .accepted
        .index
        .packages
        .iter_mut()
        .find(|entry| entry.meta.name == name)
        .unwrap();
    let base_id = published.id;
    assert_ne!(stale.id, base_id);
    published
        .meta
        .provides
        .push(Provide::Virtual("shell".parse().unwrap()));

    let overlay = dir.path().join("overlay");
    let recipes = overlay.join("recipes/dash");
    fs::create_dir_all(&recipes).unwrap();
    fs::write(overlay.join("recipes.stav"), "recipe_repo custom {}\n").unwrap();
    fs::write(
        recipes.join("package.stav"),
        "package dash {\n version = \"1.0\"\n summary = \"The merged shell\"\n license = [MIT]\n empty = true\n build custom {}\n}\n",
    )
    .unwrap();
    let overlay_name: Name = "custom".parse().unwrap();
    let merged = overlays::merge_all(
        &[overlays::Overlay {
            name: overlay_name.clone(),
            path: overlay.clone(),
            extends: Vec::new(),
            replace: BTreeSet::new(),
            names: BTreeSet::from([name.clone()]),
        }],
        BTreeMap::from([(
            name.clone(),
            overlays::Contributors {
                owner: None,
                replaced: false,
                overlays: vec![overlay_name.clone()],
            },
        )]),
        &BTreeMap::new(),
        &|_| BTreeMap::new(),
    )
    .unwrap();
    let mut run = Run {
        env: &env,
        sources: system_sources(&snapshots, &merged, &indexes),
        indexes: &indexes,
        options: &build_options(),
        values: &BTreeMap::new(),
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let source = run
        .sources
        .get(None, &request.name, request.variant)
        .unwrap();
    let key = run.group_key(source, &request);
    let requests = [run.route(source, request).unwrap()];
    let scan = run.scan(&key, &requests, &root).unwrap();
    assert!(scan.entries.iter().all(|e| e.meta.name != name));
    assert!(
        run.index_offers(
            &Need::Dep(Dep::Virtual("shell".parse().unwrap())),
            &view::ViewOptions::default(),
            &run.sources.admission_for(None),
        )
        .is_empty()
    );
    let GroupPlan { upstream, .. } = run.group_plan(&key, &requests, &root, true).unwrap();
    let [(upstream, dependency)] = upstream.as_slice() else {
        panic!("the masked published shell must not satisfy the reference");
    };
    assert_eq!(dependency.name, name);
    assert_eq!(upstream.roots, [(overlay_name, overlay)]);

    // Following a served repository named local does not make it the
    // local index. Even an allowed ID must not turn it into a seed source.
    let mut followed = index_of(
        &indexes[0].repo.url,
        indexes[0]
            .accepted
            .index
            .packages
            .iter()
            .find(|entry| entry.id == base_id)
            .unwrap()
            .clone(),
    );
    followed.name = "local".parse().unwrap();
    let indexes = [followed];
    run.indexes = &indexes;
    run.sources.allowed.entry(None).or_default().insert(base_id);
    assert!(
        run.index_offers(
            &Need::Dep(Dep::Virtual("shell".parse().unwrap())),
            &view::ViewOptions::default(),
            &run.sources.admission_for(None),
        )
        .is_empty()
    );
}

#[test]
fn a_later_group_uses_the_verified_split_from_the_merged_producer() {
    merged_split_dependency(false, false);
}

#[test]
fn a_dependent_uses_the_verified_split_from_a_producer_in_its_child() {
    merged_split_dependency(true, false);
}

#[test]
fn a_runner_scan_rejects_an_owned_split_that_violates_view_options() {
    merged_split_dependency(true, true);
}

fn merged_split_dependency(same_group: bool, reject_split: bool) {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        mut snapshots,
        mut indexes,
        request,
        www,
        ..
    }) = round_of(dir.path())
    else {
        return;
    };
    let consumer = br#"package hello {
  version = "1.0"
  summary = "The split consumer"
  license = [MIT]
  build_deps = [greet-extra]
  empty = true
  build custom {}
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = "test -f /usr/share/greet/extra.txt"
  }
}
"#;
    if !same_group {
        let bytes = archive_of(
            dir.path(),
            &[
                ("recipes.stav", b"recipe_repo snapshot {}\n"),
                ("recipes/hello/package.stav", consumer),
            ],
        );
        let hash = Blake3Hash::of(&bytes);
        let source = snapshots
            .get_mut(&(request.name.clone(), request.variant))
            .unwrap();
        source.snapshot = laft_index::RecipeSnapshot {
            file: format!("recipes/{hash}.tar.zst"),
            size: bytes.len() as u64,
            blake3: hash,
        };
        fs::write(www.join(&source.snapshot.file), bytes).unwrap();
        indexes[0].accepted.index.recipes = Some(source.snapshot.clone());
    }

    let stale = publish_empty(&www, "greet-extra", "The stale split");
    let root = ensure_build_root(&env).unwrap();
    root.store()
        .insert(&www.join(&stale.file), &stale.id, &root.tmp())
        .unwrap();
    indexes[0].accepted.index.packages.push(stale.clone());

    let overlay = dir.path().join("overlay");
    let recipes = overlay.join("recipes/greet");
    fs::create_dir_all(&recipes).unwrap();
    fs::write(overlay.join("recipes.stav"), "recipe_repo custom {}\n").unwrap();
    fs::write(
        recipes.join("package.stav"),
        br#"package greet {
  version = "1.0"
  summary = "The merged producer"
  license = [MIT]
  empty = true
  build custom {}
  subpackage extra { files = ["usr/share/greet/extra.txt"] }
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = "mkdir -p \"$DESTDIR/usr/share/greet\" && printf overlay > \"$DESTDIR/usr/share/greet/extra.txt\""
  }
}
"#,
    )
    .unwrap();
    let overlay_name: Name = "custom".parse().unwrap();
    let origin: Name = "greet".parse().unwrap();
    let mut names = BTreeSet::from([origin.clone()]);
    if same_group {
        let consumer_path = overlay.join("recipes/hello/package.stav");
        fs::create_dir_all(consumer_path.parent().unwrap()).unwrap();
        fs::write(consumer_path, consumer).unwrap();
        names.insert(request.name.clone());
    }
    let contributors = names
        .iter()
        .map(|name| {
            (
                name.clone(),
                overlays::Contributors {
                    owner: None,
                    replaced: false,
                    overlays: vec![overlay_name.clone()],
                },
            )
        })
        .collect();
    let merged = overlays::merge_all(
        &[overlays::Overlay {
            name: overlay_name,
            path: overlay,
            extends: Vec::new(),
            replace: BTreeSet::new(),
            names,
        }],
        contributors,
        &BTreeMap::new(),
        &|_| BTreeMap::new(),
    )
    .unwrap();
    let policy = Publication {
        repo_names: BTreeSet::from([indexes[0].name.clone()]),
        masked_overlays: BTreeSet::new(),
    };
    if reject_split {
        let values = BTreeMap::from([(
            request.view.parse().unwrap(),
            laft_config::OptionValues {
                fixed: BTreeMap::from([(
                    stale.meta.name.clone(),
                    BTreeMap::from([(
                        "feature".to_owned(),
                        laft_config::FixedSetting {
                            value: OptionValue::Bool(true),
                            origin: "system.stav".to_owned(),
                        },
                    )]),
                )]),
                ..Default::default()
            },
        )]);
        let result = run(
            &env,
            std::slice::from_ref(&request),
            system_sources(&snapshots, &merged, &indexes),
            &indexes,
            &build_options(),
            &values,
            &policy,
        );
        let Err(error) = result else {
            panic!("the split does not record the fixed option");
        };
        assert!(
            error
                .message
                .contains("greet-extra is neither published nor built"),
            "{error:?}"
        );
        return;
    }
    let sidecar = root.out().join("hello-1.0-r1.buildinfo.json");
    let mut expected_key = None;
    let mut retained_sidecar = None;
    for round in 0..if same_group { 2 } else { 3 } {
        if same_group && round == 1 {
            fs::remove_file(retained_sidecar.as_ref().unwrap()).unwrap();
            let mut stale_info = Buildinfo::from_json(&fs::read(&sidecar).unwrap()).unwrap();
            expected_key = Some(stale_info.build_key);
            stale_info.build_key = Blake3Hash::of(b"another recorded build");
            fs::write(&sidecar, stale_info.to_json()).unwrap();
        }
        if !same_group && round == 2 {
            let path = retained_sidecar.as_ref().unwrap();
            let mut info = Buildinfo::from_json(&fs::read(path).unwrap()).unwrap();
            info.recipe_inputs = Some(Blake3Hash::of(b"old recipe inputs"));
            fs::write(path, info.to_json()).unwrap();
        }
        let built = run(
            &env,
            std::slice::from_ref(&request),
            system_sources(&snapshots, &merged, &indexes),
            &indexes,
            &build_options(),
            &BTreeMap::new(),
            &policy,
        )
        .expect("the producer must be verified and admitted before the consumer builds");
        if !same_group && round == 1 {
            assert!(
                !built.names.contains(&stale.meta.name),
                "the verified retained split should satisfy the dependency without its producer"
            );
        }
        let index = Local::of(env.root.path()).index().unwrap().unwrap();
        let split = index
            .packages
            .iter()
            .find(|e| e.meta.name == stale.meta.name)
            .unwrap();
        assert_ne!(split.id, stale.id);
        retained_sidecar = Some(env.path(&format!("/laft/local/buildinfo/{}.json", split.id)));
        if !same_group && round == 2 {
            assert!(
                built.names.contains(&stale.meta.name),
                "stale inputs require the producer"
            );
        }
        let info = Buildinfo::from_json(&fs::read(&sidecar).unwrap()).unwrap();
        if let Some(key) = expected_key {
            assert_eq!(info.build_key, key, "the retry rebuilt the consumer");
        }
        let got = info
            .build_view
            .iter()
            .find(|e| e.name == split.meta.name)
            .unwrap();
        assert_eq!(got.id, split.id);
    }
}

mod runtime_closure {
    use super::*;

    #[test]
    fn a_resident_seed_orders_the_merged_producer_of_its_runtime_dependency() {
        owned_split(true, false);
    }

    #[test]
    fn an_indexed_seed_orders_the_merged_producer_of_its_runtime_dependency() {
        owned_split(false, false);
    }

    #[test]
    fn nested_named_runtime_dependencies_order_the_merged_producer() {
        owned_split(true, true);
    }

    #[test]
    fn a_snapshot_build_selects_the_published_runtime_version_and_revision_it_needs() {
        let dir = laft_test::tempdir();
        let Some(Round {
            env,
            snapshots,
            mut indexes,
            request,
            www,
            ..
        }) = round_with_consumer(dir.path())
        else {
            return;
        };
        let packages = &mut indexes[0].accepted.index.packages;
        let greet = greet_with_dependency(&www, "libinner-extra=1.0-r2");
        packages.push(greet.clone());
        let mut meta = meta_of("libinner-extra", "1.0");
        meta.origin = "libinner".parse().unwrap();
        meta.rev = 2;
        let selected = publish_with_meta(
            &www,
            meta.clone(),
            &[("usr/share/libinner/extra.txt", b"published", 0o444)],
        );
        meta.rev = 3;
        let higher_rev = publish_with_meta(&www, meta.clone(), &[]);
        meta.rev = 2;
        meta.version = "2.0".parse().unwrap();
        let higher_version = publish_with_meta(&www, meta, &[]);
        packages.extend([selected.clone(), higher_rev, higher_version]);

        run(
            &env,
            &[request],
            Sources::snapshots(&snapshots),
            &indexes,
            &build_options(),
            &BTreeMap::new(),
            &Publication::default(),
        )
        .expect("the snapshot builds with the published runtime package at 1.0-r2");
        let root = laft_build::BuildRoot::new(env.path("/laft/build"));
        assert_consumer_view(&root, &[&greet, &selected]);
    }

    fn owned_split(resident: bool, nested: bool) {
        let dir = laft_test::tempdir();
        let Some(Round {
            env,
            snapshots,
            mut indexes,
            request,
            www,
            ..
        }) = round_with_consumer(dir.path())
        else {
            return;
        };
        let root = ensure_build_root(&env).unwrap();
        let packages = &mut indexes[0].accepted.index.packages;
        let mut stale_meta = meta_of("libinner-extra", "1.0");
        stale_meta.origin = "libinner".parse().unwrap();
        stale_meta.summary = "The stale split".to_owned();
        let stale = publish_with_meta(&www, stale_meta, &[]);
        root.store()
            .insert(&www.join(&stale.file), &stale.id, &root.tmp())
            .unwrap();
        packages.push(stale.clone());

        let bridge = nested.then(|| {
            let mut meta = meta_of("libbridge", "1.0");
            meta.depends.push("libinner-extra".parse().unwrap());
            let entry = publish_with_meta(&www, meta, &[]);
            packages.push(entry.clone());
            entry
        });
        let greet = greet_with_dependency(
            &www,
            if nested {
                "libbridge"
            } else {
                "libinner-extra"
            },
        );
        if resident {
            laft_build::seed(&root, &www.join(&greet.file)).unwrap();
            packages.push(publish_with_meta(&www, meta_of("greet", "2.0"), &[]));
        } else {
            packages.push(greet.clone());
        }

        let overlay = dir.path().join("overlay");
        let recipes = overlay.join("recipes/libinner");
        fs::create_dir_all(&recipes).unwrap();
        fs::write(overlay.join("recipes.stav"), "recipe_repo custom {}\n").unwrap();
        fs::write(
            recipes.join("package.stav"),
            br#"package libinner {
  version = "1.0"
  summary = "The merged producer"
  license = [MIT]
  empty = true
  build custom {}
  subpackage extra { files = ["usr/share/libinner/extra.txt"] }
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = "mkdir -p \"$DESTDIR/usr/share/libinner\" && printf overlay > \"$DESTDIR/usr/share/libinner/extra.txt\""
  }
}
"#,
        )
        .unwrap();
        // The snapshot's core group sorts first without a dependency edge.
        let overlay_name: Name = "custom".parse().unwrap();
        let origin = stale.meta.origin.clone();
        let merged = overlays::merge_all(
            &[overlays::Overlay {
                name: overlay_name.clone(),
                path: overlay,
                extends: Vec::new(),
                replace: BTreeSet::new(),
                names: BTreeSet::from([origin.clone()]),
            }],
            BTreeMap::from([(
                origin,
                overlays::Contributors {
                    owner: None,
                    replaced: false,
                    overlays: vec![overlay_name],
                },
            )]),
            &BTreeMap::new(),
            &|_| BTreeMap::new(),
        )
        .unwrap();
        let policy = Publication {
            repo_names: BTreeSet::from([indexes[0].name.clone()]),
            masked_overlays: BTreeSet::new(),
        };
        run(
            &env,
            &[request],
            system_sources(&snapshots, &merged, &indexes),
            &indexes,
            &build_options(),
            &BTreeMap::new(),
            &policy,
        )
        .expect("the merged producer is built and admitted before the snapshot consumer");
        let index = Local::of(env.root.path()).index().unwrap().unwrap();
        let split = index
            .packages
            .iter()
            .find(|entry| entry.meta.name == stale.meta.name)
            .expect("the merged split is published");
        assert_eq!(split.meta.origin, stale.meta.origin);
        assert_ne!(split.id, stale.id);
        let mut expected = vec![&greet, split];
        expected.extend(bridge.as_ref());
        assert_consumer_view(&root, &expected);
    }

    fn round_with_consumer(dir: &Path) -> Option<Round> {
        let mut round = round_of(dir)?;
        let consumer = br#"package hello {
  version = "1.0"
  summary = "The split consumer"
  license = [MIT]
  build_deps = [greet]
  empty = true
  build custom {}
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = "test -f /usr/share/libinner/extra.txt"
  }
}
"#;
        let bytes = archive_of(
            dir,
            &[
                ("recipes.stav", b"recipe_repo core {}\n"),
                ("recipes/hello/package.stav", consumer),
            ],
        );
        let hash = Blake3Hash::of(&bytes);
        let snapshot = laft_index::RecipeSnapshot {
            file: format!("recipes/{hash}.tar.zst"),
            size: bytes.len() as u64,
            blake3: hash,
        };
        fs::write(round.www.join(&snapshot.file), bytes).unwrap();
        round
            .snapshots
            .get_mut(&(round.request.name.clone(), round.request.variant))
            .unwrap()
            .snapshot = snapshot.clone();
        let index = &mut round.indexes[0].accepted.index;
        index.recipes = Some(snapshot);
        index
            .packages
            .retain(|entry| entry.meta.name.as_str() != "greet");
        Some(round)
    }

    fn greet_with_dependency(www: &Path, dependency: &str) -> laft_index::IndexEntry {
        let mut meta = meta_of("greet", "1.0");
        meta.depends.push(dependency.parse().unwrap());
        publish_with_meta(www, meta, &[])
    }

    fn assert_consumer_view(root: &BuildRoot, expected: &[&laft_index::IndexEntry]) {
        let sidecar = root.out().join("hello-1.0-r1.buildinfo.json");
        let info = Buildinfo::from_json(&fs::read(sidecar).expect("the consumer has buildinfo"))
            .expect("the buildinfo parses");
        for entry in expected {
            let selected: Vec<_> = info
                .build_view
                .iter()
                .filter(|package| package.name == entry.meta.name)
                .map(|package| package.id)
                .collect();
            assert_eq!(
                selected,
                vec![entry.id],
                "{} in the build view",
                entry.meta.name
            );
        }
    }
}

struct SharedSnapshotRound {
    env: Env,
    repo: PathBuf,
    snapshots: SnapshotMap,
    indexes: [RepoIndex; 1],
    requests: [Request; 2],
    values: BTreeMap<Name, laft_config::OptionValues>,
    expected: [StoreId; 2],
}

fn shared_snapshot_round(dir: &Path) -> SharedSnapshotRound {
    let (_, hex) = source_tarball(dir);
    let descriptor = format!(
        "recipe_repo core {{\n  source_mirrors = [\"file://{}\"]\n}}\n",
        dir.join("mirror").display()
    );
    let recipe = |name: &str| {
        format!(
            r#"package {name} {{
  version = "1.0"
  summary = "The {name} package"
  license = [MIT]
  build_deps = [greet]
  source main {{
    url = ["https://example.org/hello-1.0.tar.zst"]
    sha256 = "sha256:{hex}"
  }}
  build custom {{}}
  env = {{ LD_LIBRARY_PATH = "/usr/lib" }}
  phases {{
    install = "mkdir -p \"$DESTDIR/usr/share/{name}\" && printf {name} > \"$DESTDIR/usr/share/{name}/{name}.txt\""
  }}
}}
"#
        )
    };
    let bytes = archive_of(
        dir,
        &[
            ("recipes.stav", descriptor.as_bytes()),
            ("recipes/worker/package.stav", recipe("worker").as_bytes()),
            ("recipes/server/package.stav", recipe("server").as_bytes()),
        ],
    );
    let url = publish_snapshot(dir, &bytes);
    let repo = dir.join("repo");
    let mut snapshots = SnapshotMap::new();
    let mut values = BTreeMap::new();
    let requests =
        [("worker", "cli", false), ("server", "desk", true)].map(|(name, view, tool)| {
            let name: Name = name.parse().expect("a consumer name");
            let mut source = source_of(&bytes);
            source.name = name.clone();
            source.origin = name.clone();
            snapshots.insert((name.clone(), Variant::default()), source);
            values.insert(
                view.parse().expect("a view name"),
                laft_config::OptionValues {
                    fixed: BTreeMap::from([(
                        "greet".parse().expect("a dependency name"),
                        BTreeMap::from([(
                            "tool".to_owned(),
                            laft_config::FixedSetting {
                                value: OptionValue::Bool(tool),
                                origin: format!("the {view} test view"),
                            },
                        )]),
                    )]),
                    preferred: BTreeMap::new(),
                },
            );
            Request {
                name,
                variant: Variant::default(),
                values: BTreeMap::new(),
                view: view.to_owned(),
                reasons: Vec::new(),
            }
        });
    let plain = publish_set(
        &repo,
        "greet",
        "The greeting library without the tool",
        &[("tool", OptionValue::FALSE)],
    );
    let with_tool = publish_set(
        &repo,
        "greet",
        "The greeting library with the tool",
        &[("tool", OptionValue::TRUE)],
    );
    let expected = [plain.id, with_tool.id];
    assert_ne!(expected[0], expected[1]);
    let mut index = index_of(&url, plain);
    index.accepted.index.packages.push(with_tool);
    index.accepted.index.recipes = Some(source_of(&bytes).snapshot);
    SharedSnapshotRound {
        env: env_of(dir),
        repo,
        snapshots,
        indexes: [index],
        requests,
        values,
        expected,
    }
}

#[test]
fn consumers_in_one_snapshot_keep_their_target_views_dependency_ids() {
    let dir = laft_test::tempdir();
    if !Path::new("/bin/sh").exists() {
        println!("skipping: the host has no /bin/sh");
        return;
    }
    let probe = dir.path().join("probe");
    fs::create_dir_all(probe.join("build")).expect("writable");
    fs::create_dir_all(probe.join("out")).expect("writable");
    match laft_sandbox::Sandbox::new("/usr", probe.join("build"), probe.join("out"))
        .command("/usr/bin/true")
        .status()
    {
        Ok(status) if status.success() => {}
        other => {
            println!("skipping: the sandbox is unavailable: {other:?}");
            return;
        }
    }
    laft_build_exe();
    let mut round = shared_snapshot_round(dir.path());
    let packages = &mut round.indexes[0].accepted.index.packages;
    let root = BuildRoot::new(round.env.path("/laft/build"));
    for &name in laft_build::view::BUILD_BASE {
        let files = match name {
            "dash" => host_shell_files(),
            "coreutils" => host_tool_files(&["mkdir", "printf"]),
            _ => Vec::new(),
        };
        let refs: Vec<_> = files
            .iter()
            .map(|(path, bytes, mode)| (path.as_str(), bytes.as_slice(), *mode))
            .collect();
        let entry = publish_pkg(&round.repo, name, "The build view of the tests", &refs);
        laft_build::seed(&root, &round.repo.join(&entry.file)).expect("the build base is seeded");
        packages.push(entry);
    }

    run(
        &round.env,
        &round.requests,
        Sources::snapshots(&round.snapshots),
        &round.indexes,
        &build_options(),
        &round.values,
        &Publication::default(),
    )
    .expect("both consumers build");

    for (request, expected) in round.requests.iter().zip(round.expected) {
        let sidecar = root
            .out()
            .join(format!("{}-1.0-r1.buildinfo.json", request.name));
        let bytes = fs::read(&sidecar)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", sidecar.display()));
        let info = Buildinfo::from_json(&bytes).expect("the consumer buildinfo parses");
        let selected: Vec<_> = info
            .build_view
            .iter()
            .filter(|package| package.name.as_str() == "greet")
            .map(|package| package.id)
            .collect();
        assert_eq!(
            selected,
            vec![expected],
            "greet in the build view of {} for {}",
            request.name,
            request.view
        );
    }
}

#[test]
fn requests_with_equivalent_dependency_options_build_together() {
    coalescing_views(laft_config::DepOptions::Context);
}

#[test]
fn defaults_groups_requests_without_considering_view_options() {
    coalescing_views(laft_config::DepOptions::Defaults);
}

fn coalescing_views(dep_options: laft_config::DepOptions) {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        snapshots,
        indexes,
        request,
        hello,
        ..
    }) = round_of(dir.path())
    else {
        return;
    };
    let fixed = |origin: &str, x11: bool| laft_config::OptionValues {
        fixed: BTreeMap::from([(
            "gtk4".parse().unwrap(),
            BTreeMap::from([(
                "x11".to_owned(),
                laft_config::FixedSetting {
                    value: OptionValue::Bool(x11),
                    origin: origin.to_owned(),
                },
            )]),
        )]),
        ..Default::default()
    };
    let mut named = fixed(
        "tools.stav:3:5",
        dep_options == laft_config::DepOptions::Defaults,
    );
    named
        .preferred
        .insert("mesa".parse().unwrap(), BTreeMap::new());
    let values = BTreeMap::from([
        (
            crate::resolve::SYSTEM.parse().unwrap(),
            fixed("system.stav:2:3", false),
        ),
        ("tools".parse().unwrap(), named),
    ]);
    let requests = [crate::resolve::SYSTEM, crate::resolve::INITRD, "tools"].map(|view| Request {
        view: view.to_owned(),
        ..request.clone()
    });
    let mut options = build_options();
    options.dep_options = dep_options;
    let built = run(
        &env,
        &requests,
        Sources::snapshots(&snapshots),
        &indexes,
        &options,
        &values,
        &Publication::default(),
    )
    .expect("all views can use the same build");
    assert_eq!(built.names, [hello]);
}

fn system_sources<'a>(
    snapshots: &'a SnapshotMap,
    merged: &'a overlays::Merged,
    indexes: &[RepoIndex],
) -> Sources<'a> {
    Sources::new(
        snapshots,
        overlays::ViewRoutes::system_only(merged, indexes).unwrap(),
    )
}

/// The recipe repository of a path overlay for `hello`, whose explicit
/// subpackages follow its `llvm` option: the default declares
/// `hello-extra`, `llvm = true` declares `hello-tools` instead.
fn conditional_overlay(dir: &Path) -> PathBuf {
    let overlay = dir.join("overlay");
    let recipes = overlay.join("recipes/hello");
    fs::create_dir_all(&recipes).expect("writable");
    fs::write(overlay.join("recipes.stav"), "recipe_repo custom {}\n").expect("writable");
    fs::write(
        recipes.join("options.stav"),
        b"struct Options {\n  ## Build the tools split instead of the extra split.\n  llvm: Bool = false\n}\n",
    )
    .expect("writable");
    fs::write(
        recipes.join("package.stav"),
        br#"import "laft/options" as opt
package hello {
  summary = force(if opt.llvm { "Tools selected" } else { "Extra selected" })
  subpackages = force(if opt.llvm {
    { tools = { files = ["usr/share/hello/tools.txt"] } }
  } else {
    { extra = { files = ["usr/share/hello/extra.txt"] } }
  })
}
"#,
    )
    .expect("writable");
    overlay
}

fn conditional_hello(dir: &Path, origin: &Name, owner: &Name) -> overlays::Merged {
    let overlay_name: Name = "custom".parse().expect("a name");
    let base = dir.join("base");
    let recipes = base.join("recipes/hello");
    fs::create_dir_all(&recipes).expect("writable");
    fs::write(base.join("recipes.stav"), "recipe_repo core {}\n").expect("writable");
    fs::write(
        recipes.join("package.stav"),
        br#"package hello {
  version = "1.0"
  summary = "The base recipe"
  license = [MIT]
  empty = true
  build custom {}
  split = []
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = "mkdir -p \"$DESTDIR/usr/share/hello\" && printf tools > \"$DESTDIR/usr/share/hello/tools.txt\""
  }
}
"#,
    )
    .expect("writable");
    overlays::merge_all(
        &[overlays::Overlay {
            name: overlay_name.clone(),
            path: conditional_overlay(dir),
            extends: vec![owner.clone()],
            replace: BTreeSet::new(),
            names: BTreeSet::from([origin.clone()]),
        }],
        BTreeMap::from([(
            origin.clone(),
            overlays::Contributors {
                owner: Some(owner.clone()),
                replaced: false,
                overlays: vec![overlay_name],
            },
        )]),
        &BTreeMap::from([(owner.clone(), base)]),
        &|_| BTreeMap::new(),
    )
    .expect("the configured evaluation evaluates")
}

/// The group admission of a routed request authorizes exactly the split
/// the routed recipe declares at the request values: the split the
/// configured evaluation declares but the routed recipe drops must not
/// stay authorized.
#[test]
fn producers_authorize_the_split_the_request_values_declare() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let origin: Name = "hello".parse().expect("a name");
    let tools: Name = "hello-tools".parse().expect("a name");
    let extra: Name = "hello-extra".parse().expect("a name");
    let configured = conditional_hello(dir.path(), &origin, &"core".parse().unwrap());
    let names = |values: &BTreeMap<String, OptionValue>| {
        let recipe = overlays::merged(&configured[&origin].roots, &origin, values)
            .expect("the merged recipe evaluates")
            .recipes
            .into_iter()
            .find(|recipe| recipe.variant == Variant::default())
            .expect("the merged recipe builds the dynamic variant");
        overlays::output_names(&recipe).expect("the split names parse")
    };
    assert_eq!(
        names(&BTreeMap::new()),
        BTreeSet::from([origin.clone(), extra.clone()]),
        "the configured evaluation declares the extra split"
    );
    let values = BTreeMap::from([("llvm".to_owned(), OptionValue::Bool(true))]);
    assert_eq!(
        names(&values),
        BTreeSet::from([origin.clone(), tools.clone()]),
        "the request values declare the tools split"
    );
    // Both names stay reserved for the owner, so the index of the
    // repository the overlay extends publishes both splits of `hello`.
    let entry = |name: &str, llvm: bool| {
        let mut meta = meta_of(name, "1.0");
        meta.origin = origin.clone();
        meta.options
            .insert("llvm".to_owned(), OptionValue::Bool(llvm));
        entry_of(
            meta,
            laft_core::StoreId::from_manifest_hash(&Blake3Hash::of(name.as_bytes())),
        )
    };
    let mut index = index_of("file:///tmp/none", entry("hello-extra", false));
    index
        .accepted
        .index
        .packages
        .push(entry("hello-tools", true));
    let indexes = vec![index];
    let snapshots = SnapshotMap::new();
    let mut run = Run {
        env: &env,
        sources: system_sources(&snapshots, &configured, &indexes),
        indexes: &indexes,
        options: &build_options(),
        values: &BTreeMap::new(),
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let source = run
        .sources
        .get(None, &origin, Variant::default())
        .expect("the merged route");
    let routed = run
        .route(
            source,
            Request {
                name: origin.clone(),
                variant: Variant::default(),
                values,
                view: "system".to_owned(),
                reasons: Vec::new(),
            },
        )
        .expect("the request routes at its own values");
    assert!(
        routed.merged.is_some(),
        "the routed recipe records its inputs"
    );
    let admission = run.group_admission(None, &[routed]);
    assert!(
        admission.owned.contains(&tools) && admission.owned.contains(&extra),
        "both names are reserved for the origin: {:?}",
        admission.owned
    );
    let producer = laft_build::Item::new(origin.clone(), Variant::default());
    assert!(
        admission.authorizes(&tools, &producer),
        "producers must authorize {tools}, which the routed recipe declares at the request values"
    );
    assert!(
        !admission.authorizes(&extra, &producer),
        "producers must not authorize {extra}, which the routed recipe no longer declares"
    );
}

#[test]
fn a_later_group_uses_the_published_id_of_a_split_declared_at_request_values() {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        mut snapshots,
        mut indexes,
        mut request,
        hello,
        www,
    }) = round_of(dir.path())
    else {
        return;
    };
    let mut meta = meta_of("hello-tools", "1.0");
    meta.origin = hello.clone();
    meta.summary = "The ordinary tools split".to_owned();
    let stale = publish_with_meta(&www, meta, &[]);
    let root = ensure_build_root(&env).unwrap();
    root.store()
        .insert(&www.join(&stale.file), &stale.id, &root.tmp())
        .unwrap();
    let tools = stale.meta.name.clone();
    indexes[0].accepted.index.packages.push(stale.clone());
    let configured = conditional_hello(dir.path(), &hello, &indexes[0].name);
    let worker: Name = "worker".parse().unwrap();
    let archive = archive_of(
        dir.path(),
        &[
            ("recipes.stav", b"recipe_repo core {}\n"),
            (
                "recipes/worker/package.stav",
                br#"package worker {
  version = "1.0"
  summary = "The tools consumer"
  license = [MIT]
  build_deps = [hello-tools]
  empty = true
  build custom {}
  split = []
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = "test -f /usr/share/hello/tools.txt"
  }
}
"#,
            ),
        ],
    );
    let hash = Blake3Hash::of(&archive);
    let mut source = snapshots[&(hello.clone(), request.variant)].clone();
    source.name = worker.clone();
    source.origin = worker.clone();
    source.snapshot = laft_index::RecipeSnapshot {
        file: format!("recipes/{hash}.tar.zst"),
        size: archive.len() as u64,
        blake3: hash,
    };
    fs::write(www.join(&source.snapshot.file), archive).unwrap();
    indexes[0].accepted.index.recipes = Some(source.snapshot.clone());
    snapshots.insert((worker.clone(), request.variant), source);
    let publication = Publication {
        repo_names: BTreeSet::from([indexes[0].name.clone()]),
        masked_overlays: BTreeSet::new(),
    };
    let mut run = Run {
        env: &env,
        sources: system_sources(&snapshots, &configured, &indexes),
        indexes: &indexes,
        options: &build_options(),
        values: &BTreeMap::new(),
        publication: &publication,
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    assert!(
        run.sources
            .overlays
            .system()
            .get(&tools, request.variant)
            .is_none()
    );
    let consumer = Request {
        name: worker,
        ..request.clone()
    };
    request
        .values
        .insert("llvm".to_owned(), OptionValue::Bool(true));
    let source = run
        .sources
        .get(None, &request.name, request.variant)
        .unwrap();
    let key = run.group_key(source, &request);
    let routed = run.route(source, request).unwrap();
    run.build(&key, &[routed], &root)
        .expect("the producer builds");
    let index = Local::of(env.root.path()).index().unwrap().unwrap();
    let split = index
        .packages
        .iter()
        .find(|entry| entry.meta.name == tools)
        .unwrap();
    assert_ne!(split.id, stale.id);
    assert!(
        run.sources.admission_for(None).admits(&tools, split.id),
        "the verified split must be admitted without a configured route"
    );
    assert!(!run.sources.admission_for(None).admits(&tools, stale.id));

    let source = run
        .sources
        .get(None, &consumer.name, consumer.variant)
        .unwrap();
    let key = run.group_key(source, &consumer);
    let requests = [run.route(source, consumer).unwrap()];
    let plan = run.group_plan(&key, &requests, &root, false).unwrap();
    assert!(plan.upstream.is_empty() && plan.imports.is_empty());
    run.build(&key, &requests, &root)
        .expect("the later group uses the admitted split");
    let sidecar = root.out().join("worker-1.0-r1.buildinfo.json");
    let info = Buildinfo::from_json(&fs::read(sidecar).unwrap()).unwrap();
    let ids: Vec<_> = info
        .build_view
        .iter()
        .filter(|entry| entry.name == tools)
        .map(|entry| entry.id)
        .collect();
    assert_eq!(ids, [split.id]);
}

#[test]
fn named_view_build_discovers_and_uses_its_verified_split_without_leaking_it() {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        mut snapshots,
        mut indexes,
        mut request,
        www,
        ..
    }) = round_of(dir.path())
    else {
        return;
    };
    let name = |text: &str| text.parse::<Name>().unwrap();
    let system = name(crate::resolve::SYSTEM);
    let tools = name("tools");
    let core = name("core");
    let custom = name("custom");
    let origin = name("greet");
    let extra = name("greet-extra");
    let enabled = BTreeMap::from([("extras".to_owned(), OptionValue::Bool(true))]);
    let disabled = BTreeMap::from([("extras".to_owned(), OptionValue::Bool(false))]);

    let consumer = br#"package hello {
  version = "1.0"
  summary = "The split consumer"
  license = [MIT]
  build_deps = [greet-extra]
  empty = true
  build custom {}
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = "test -f /usr/share/greet/extra.txt"
  }
}
"#;
    let bytes = archive_of(
        dir.path(),
        &[
            ("recipes.stav", b"recipe_repo core {}\n"),
            ("recipes/hello/package.stav", consumer),
        ],
    );
    let hash = Blake3Hash::of(&bytes);
    let snapshot = laft_index::RecipeSnapshot {
        file: format!("recipes/{hash}.tar.zst"),
        size: bytes.len() as u64,
        blake3: hash,
    };
    fs::write(www.join(&snapshot.file), bytes).unwrap();
    snapshots
        .get_mut(&(request.name.clone(), request.variant))
        .unwrap()
        .snapshot = snapshot.clone();
    indexes[0].accepted.index.recipes = Some(snapshot);
    indexes[0].accepted.index.options.insert(
        origin.clone(),
        vec![laft_index::OptionDecl {
            name: "extras".to_owned(),
            kind: laft_index::OptionType::Bool("bool".to_owned()),
            default: OptionValue::Bool(false),
            doc: "Include the extra output.".to_owned(),
        }],
    );

    let base = dir.path().join("base");
    let overlay = dir.path().join("custom");
    for (root, descriptor, recipe) in [
        (
            &base,
            "recipe_repo core {}\n",
            r#"package greet {
  version = "1.0"
  summary = "The greeting package"
  license = [MIT]
  empty = true
  build custom {}
  env = { LD_LIBRARY_PATH = "/usr/lib" }
}
"#,
        ),
        (
            &overlay,
            "recipe_repo custom { extends = [\"core\"] }\n",
            r#"import "laft/options" as opt

package greet {
  if opt.extras {
    subpackage extra { files = ["usr/share/greet/extra.txt"] }
  }
  phases {
    install = "mkdir -p \"$DESTDIR/usr/share/greet\" && printf overlay > \"$DESTDIR/usr/share/greet/extra.txt\""
  }
}
"#,
        ),
    ] {
        let recipes = root.join("recipes/greet");
        fs::create_dir_all(&recipes).unwrap();
        fs::write(root.join("recipes.stav"), descriptor).unwrap();
        fs::write(recipes.join("package.stav"), recipe).unwrap();
    }
    fs::write(
        base.join("recipes/greet/options.stav"),
        "struct Options {\n  ## Include the extra output.\n  extras: Bool = false\n}\n",
    )
    .unwrap();

    let config = dir.path().join("system.stav");
    fs::write(
        &config,
        r#"system {
  fs "/" { device = "UUID=1", fstype = ext4 }
  fs "/boot" { device = "UUID=2", fstype = vfat }
  package.greet.extras = default(false)
  view tools {
    inherit = none
    package.greet.extras = default(true)
  }
}
"#,
    )
    .unwrap();
    let discovery = laft_config::discover(
        dir.path(),
        &config,
        &|_| Ok(Vec::new()),
        laft_config::LoadOptions {
            allow_unsafe_permissions: true,
            ..Default::default()
        },
    )
    .unwrap();
    let declarations = crate::env::options_of(&indexes);
    let prepared = discovery.prepare(&declarations).unwrap();
    let values = prepared.view_options();
    assert_eq!(values[&system].preferred[&origin], disabled);
    assert_eq!(values[&tools].preferred[&origin], enabled);
    assert!(values[&system].fixed.is_empty());
    assert!(values[&tools].fixed.is_empty());

    let overlays = [overlays::Overlay {
        name: custom,
        path: overlay,
        extends: vec![core.clone()],
        replace: BTreeSet::new(),
        names: BTreeSet::from([origin.clone()]),
    }];
    let (contributors, ignored) =
        overlays::contributors(&overlays, &BTreeMap::from([(origin.clone(), core.clone())]));
    assert!(ignored.is_empty());
    let merged = overlays::merge_all(
        &overlays,
        contributors,
        &BTreeMap::from([(core.clone(), base)]),
        &|name| values[&system].preferred[name].clone(),
    )
    .unwrap();
    let merges = overlays::ViewMerges::of(merged, &values[&system], values).unwrap();
    let variant = request.variant;
    let named_routes = overlays::Routes::for_view(&merges.system, &merges.named()[&tools]).unwrap();
    let inputs = named_routes
        .get(&extra, variant)
        .unwrap()
        .recipe
        .recipe_inputs;
    assert!(inputs.is_some());

    let fallback = name("fallback");
    let publication = Publication {
        repo_names: BTreeSet::from([core, fallback.clone()]),
        ..Default::default()
    };
    let run_requests = |requests: &[Request], indexes: &[RepoIndex]| {
        run(
            &env,
            requests,
            Sources::new(
                &snapshots,
                overlays::ViewRoutes::of(&merges, indexes).unwrap(),
            ),
            indexes,
            &build_options(),
            values,
            &publication,
        )
    };

    request.view = tools.to_string();
    let built = run_requests(std::slice::from_ref(&request), &indexes)
        .expect("tools must discover and admit greet-extra before building hello");
    assert_eq!(built.names, [extra.clone(), request.name.clone()]);
    let local = Local::of(env.root.path());
    let local_index = local
        .index()
        .unwrap()
        .expect("the run published a local index");
    let split = local_index
        .packages
        .iter()
        .find(|entry| entry.meta.name == extra && entry.meta.variant == variant)
        .expect("the merged split was published");
    assert_eq!(split.meta.origin, origin);
    assert_eq!(split.meta.options, enabled);
    let producer = local
        .overlay_buildinfo(&split.meta, split.id, &publication.repo_names)
        .expect("the published sidecar verifies the exact split output");
    assert_eq!(producer.recipe_inputs, inputs);
    let root = ensure_build_root(&env).unwrap();
    let info =
        Buildinfo::from_json(&fs::read(root.out().join("hello-1.0-r1.buildinfo.json")).unwrap())
            .expect("the consumer wrote buildinfo");
    let selected: Vec<_> = info
        .build_view
        .iter()
        .filter(|package| package.name == extra)
        .map(|package| package.id)
        .collect();
    assert_eq!(selected, [split.id]);

    // The other index cannot contribute ownership through the system merge.
    let mut ordinary_meta = meta_of(extra.as_str(), "1.0");
    ordinary_meta.origin = origin;
    ordinary_meta.options = disabled;
    let ordinary = publish_with_meta(
        &www,
        ordinary_meta,
        &[("usr/share/greet/extra.txt", b"ordinary", 0o444)],
    );
    assert_ne!(ordinary.id, split.id);
    root.store()
        .insert(&www.join(&ordinary.file), &ordinary.id, &root.tmp())
        .unwrap();
    let ordinary_id = ordinary.id;
    let residents = view::store_entries(&root.store()).unwrap();
    for id in [split.id, ordinary_id] {
        assert!(residents.iter().any(|entry| entry.id == id));
    }
    let mut fallback_index = index_of(&indexes[0].repo.url, ordinary);
    fallback_index.accepted.index.repo = fallback.clone();
    fallback_index.name = fallback;
    indexes.push(fallback_index);
    assert!(
        !overlays::Routes::of(&merges.system, &indexes)
            .unwrap()
            .owns(&extra)
    );

    let mut explicit = Request {
        name: extra,
        variant,
        values: enabled,
        view: tools.to_string(),
        reasons: Vec::new(),
    };
    for view in [crate::resolve::SYSTEM, crate::resolve::INITRD] {
        request.view = view.to_owned();
        let error = run_requests(std::slice::from_ref(&request), &indexes)
            .expect_err("the view cannot discover, import or reuse the split");
        assert_eq!(
            error.message, "the merged recipes do not build greet-extra",
            "{view}"
        );

        explicit.view = view.to_owned();
        let error = run_requests(std::slice::from_ref(&explicit), &indexes)
            .expect_err("explicit option values cannot grant a route from another view");
        assert_eq!(
            error.message, "the merged recipes do not build greet-extra",
            "{view}"
        );
    }
    request.view = tools.to_string();
    let reused = run_requests(std::slice::from_ref(&request), &indexes)
        .expect("tools can reuse the retained split in its current route");
    assert_eq!(reused.names, [request.name.clone()]);

    explicit.view = tools.to_string();
    let built = run_requests(std::slice::from_ref(&explicit), &indexes)
        .expect("tools can explicitly request the split from its merged origin");
    assert_eq!(built.names, [explicit.name.clone()]);

    let mut options = build_options();
    options.dep_options = laft_config::DepOptions::Defaults;
    let mut runner = Run {
        env: &env,
        sources: Sources::new(
            &snapshots,
            overlays::ViewRoutes::of(&merges, &indexes).unwrap(),
        ),
        indexes: &indexes,
        options: &options,
        values,
        publication: &publication,
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let consumer_source = runner
        .sources
        .get(None, &request.name, request.variant)
        .unwrap();
    request.view = system.to_string();
    let system_key = runner.group_key(consumer_source, &request);
    let system_request = request.clone();
    request.view = tools.to_string();
    let tools_key = runner.group_key(consumer_source, &request);
    assert_ne!(
        tools_key, system_key,
        "defaults must not coalesce consumers with different routes"
    );
    assert_eq!(tools_key.dependencies, system_key.dependencies);

    let scope = runner.sources.overlays.scope(&explicit.view);
    let source = runner
        .sources
        .get(scope.as_ref(), &explicit.name, explicit.variant)
        .unwrap();
    let key = runner.group_key(source, &explicit);
    let routed = runner.route(source, explicit).unwrap();
    runner.build(&key, &[routed], &root).unwrap();

    let routed = runner.route(consumer_source, system_request).unwrap();
    let Err(error) = runner.group_plan(&system_key, &[routed], &root, false) else {
        panic!("the system must not see the split just admitted in tools");
    };
    assert_eq!(error.message, "the merged recipes do not build greet-extra");

    let routed = runner.route(consumer_source, request).unwrap();
    let plan = runner
        .group_plan(&tools_key, &[routed], &root, false)
        .unwrap();
    assert!(plan.upstream.is_empty() && plan.imports.is_empty());
}

mod published_split_context {
    use super::*;
    use laft_config::DepOptions;

    #[test]
    fn named_runtime_dependency_uses_the_origins_fixed_options() {
        check("greet-extra", DepOptions::Context);
    }

    #[test]
    fn runtime_capability_uses_the_origins_fixed_options() {
        check("virtual:greet-extension", DepOptions::Context);
    }

    #[test]
    fn defaults_ignore_the_named_views_fixed_options() {
        check("greet-extra", DepOptions::Defaults);
    }

    fn check(dependency: &str, dep_options: DepOptions) {
        let dir = laft_test::tempdir();
        let Some(Round {
            env,
            mut snapshots,
            mut indexes,
            mut request,
            www,
            ..
        }) = round_of(dir.path())
        else {
            return;
        };
        let consumer = br#"package hello {
  version = "1.0"
  summary = "The split consumer"
  license = [MIT]
  build_deps = [bridge]
  empty = true
  build custom {}
  env = { LD_LIBRARY_PATH = "/usr/lib" }
  phases {
    install = "test -f /usr/share/greet/extra.txt"
  }
}
"#;
        let bytes = archive_of(
            dir.path(),
            &[
                ("recipes.stav", b"recipe_repo core {}\n"),
                ("recipes/hello/package.stav", consumer),
            ],
        );
        let snapshot = source_of(&bytes).snapshot;
        fs::write(www.join(&snapshot.file), bytes).unwrap();
        snapshots
            .get_mut(&(request.name.clone(), request.variant))
            .unwrap()
            .snapshot = snapshot.clone();
        let index = &mut indexes[0].accepted.index;
        index.recipes = Some(snapshot);
        index
            .packages
            .retain(|entry| entry.meta.name.as_str() != "greet");

        let mut bridge_meta = meta_of("bridge", "1.0");
        bridge_meta.depends.push(dependency.parse().unwrap());
        let bridge = publish_with_meta(&www, bridge_meta, &[]);
        let origin: Name = "greet".parse().unwrap();
        let split = |version, tool| {
            let mut meta = meta_of("greet-extra", version);
            meta.origin = origin.clone();
            meta.options
                .insert("tool".to_owned(), OptionValue::Bool(tool));
            if dependency == "virtual:greet-extension" {
                meta.provides.push(dependency.parse().unwrap());
            }
            publish_with_meta(
                &www,
                meta,
                &[("usr/share/greet/extra.txt", b"extra", 0o444)],
            )
        };
        let correct = split("1.0", true);
        let wrong = split("2.0", false);
        assert_ne!(correct.id, wrong.id);
        assert!(wrong.meta.version > correct.meta.version);
        index.packages.extend([bridge.clone(), correct.clone()]);

        let root = ensure_build_root(&env).unwrap();
        laft_build::seed(&root, &www.join(&wrong.file)).unwrap();
        let residents = view::store_entries(&root.store()).unwrap();
        let resident_splits: Vec<_> = residents
            .iter()
            .filter(|entry| entry.meta.name == correct.meta.name)
            .map(|entry| (entry.id, &entry.meta))
            .collect();
        assert_eq!(resident_splits, [(wrong.id, &wrong.meta)]);

        let tools: Name = "tools".parse().unwrap();
        request.view = tools.to_string();
        let values = BTreeMap::from([(
            tools,
            laft_config::OptionValues {
                fixed: BTreeMap::from([(
                    origin,
                    BTreeMap::from([(
                        "tool".to_owned(),
                        laft_config::FixedSetting {
                            value: OptionValue::Bool(true),
                            origin: "the tools test view".to_owned(),
                        },
                    )]),
                )]),
                preferred: BTreeMap::new(),
            },
        )]);
        let expected = match dep_options {
            DepOptions::Context => &correct,
            DepOptions::Defaults => &wrong,
        };
        let built = run(
            &env,
            std::slice::from_ref(&request),
            Sources::snapshots(&snapshots),
            &indexes,
            &laft_config::Build {
                dep_options,
                ..build_options()
            },
            &values,
            &Publication::default(),
        )
        .expect("the consumer builds with either split payload");
        assert_eq!(built.names, [request.name]);

        let bytes = fs::read(root.out().join("hello-1.0-r1.buildinfo.json")).unwrap();
        let info = Buildinfo::from_json(&bytes).unwrap();
        for entry in [&bridge, expected] {
            let selected: Vec<_> = info
                .build_view
                .iter()
                .filter(|package| package.name == entry.meta.name)
                .map(|package| package.id)
                .collect();
            assert_eq!(
                selected,
                [entry.id],
                "{} in the child build view",
                entry.meta.name
            );
        }
    }
}

#[test]
fn index_offers_keep_distinct_origins_and_prefer_the_higher_priority_relisting() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let repo = |name: &str, origin: &str, priority| {
        let mut meta = meta_of("mesa-extra", "1.0");
        meta.origin = origin.parse().expect("an origin name");
        let id = laft_core::StoreId::from_manifest_hash(&Blake3Hash::of(name.as_bytes()));
        let mut index = index_of(&format!("file:///tmp/{name}"), entry_of(meta, id));
        index.name = name.parse().expect("a repository name");
        index.accepted.index.repo = index.name.clone();
        index.repo.priority = priority;
        index
    };
    let mut indexes = [
        repo("low", "mesa", 1),
        repo("high", "mesa", 9),
        repo("other", "mesa-alt", 9),
    ];
    let snapshots = SnapshotMap::new();
    let options = build_options();
    let need = Need::View(PkgRef::new(
        "mesa-extra".parse().expect("an output name"),
        None,
        Variant::default(),
    ));
    for reversed in [false, true] {
        if reversed {
            indexes.reverse();
        }
        let run = Run {
            env: &env,
            sources: Sources::snapshots(&snapshots),
            indexes: &indexes,
            options: &options,
            values: &BTreeMap::new(),
            publication: &Publication::default(),
            built: Built::default(),
            seeded: BTreeSet::new(),
        };
        let mut offers: Vec<_> = run
            .index_offers(
                &need,
                &view::ViewOptions::default(),
                &run.sources.admission_for(None),
            )
            .into_iter()
            .map(|(entry, index)| (entry.meta.origin.as_str(), index.name.as_str()))
            .collect();
        offers.sort_unstable();
        assert_eq!(
            offers,
            [("mesa", "high"), ("mesa-alt", "other")],
            "reversed: {reversed}"
        );
    }
}

#[test]
fn a_snapshot_build_view_uses_only_declared_options_for_an_upstream_build() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let mesa_bytes = archive_of(
        dir.path(),
        &[
            ("recipes.stav", b"recipe_repo core {}\n"),
            (
                "recipes/mesa/options.stav",
                b"struct Options {\n  ## X11 support.\n  x11: Bool = true\n}\n",
            ),
            (
                "recipes/mesa/package.stav",
                br#"import "laft/options" as opt
package mesa {
  version = "1.0"
  summary = "The graphics library"
  license = [MIT]
  empty = true
  build custom {}
}
"#,
            ),
        ],
    );
    let app_bytes = archive_of(
        dir.path(),
        &[
            ("recipes.stav", b"recipe_repo apps {}\n"),
            (
                "recipes/app/package.stav",
                br#"package app {
  version = "1.0"
  summary = "The graphics consumer"
  license = [MIT]
  build_deps = [bridge]
  empty = true
  build custom {}
}
"#,
            ),
        ],
    );
    let mut mesa = source_of(&mesa_bytes);
    mesa.defaults.insert("x11".to_owned(), OptionValue::TRUE);
    let mut app = source_of(&app_bytes);
    app.repo = "apps".parse().unwrap();
    app.name = "app".parse().unwrap();
    app.origin = app.name.clone();

    let id = |name: &str| StoreId::from_manifest_hash(&Blake3Hash::of(name.as_bytes()));
    let mut bridge = meta_of("bridge", "1.0");
    bridge.depends.push("mesa{legacy,!x11}".parse().unwrap());
    let bridge_id = id("bridge");
    let mut base = view::BUILD_BASE
        .iter()
        .map(|name| entry_of(meta_of(name, "1.0"), id(name)));
    let mut core = index_of(
        &publish_snapshot(&dir.path().join("core"), &mesa_bytes),
        base.next().expect("the build view has base packages"),
    );
    core.accepted.index.recipes = Some(mesa.snapshot.clone());
    core.accepted.index.packages.extend(base);
    let mut apps = index_of(
        &publish_snapshot(&dir.path().join("apps"), &app_bytes),
        entry_of(bridge, bridge_id),
    );
    apps.name = app.repo.clone();
    apps.accepted.index.repo = app.repo.clone();
    apps.accepted.index.recipes = Some(app.snapshot.clone());

    let request = Request {
        name: app.name.clone(),
        variant: Variant::Dynamic,
        values: BTreeMap::new(),
        view: "system".to_owned(),
        reasons: Vec::new(),
    };
    let mesa_name = mesa.name.clone();
    let snapshots = SnapshotMap::from([
        ((mesa.name.clone(), Variant::Dynamic), mesa),
        ((app.name.clone(), Variant::Dynamic), app),
    ]);
    let indexes = [core, apps];
    let values = BTreeMap::from([(
        "system".parse().unwrap(),
        laft_config::OptionValues {
            preferred: BTreeMap::from([(
                mesa_name.clone(),
                BTreeMap::from([("llvm".to_owned(), OptionValue::TRUE)]),
            )]),
            ..Default::default()
        },
    )]);
    let mut run = Run {
        env: &env,
        sources: Sources::snapshots(&snapshots),
        indexes: &indexes,
        options: &build_options(),
        values: &values,
        publication: &Publication::default(),
        built: Built::default(),
        seeded: BTreeSet::new(),
    };
    let root = BuildRoot::new(dir.path().join("build"));
    let source = run
        .sources
        .get(None, &request.name, request.variant)
        .unwrap();
    let key = run.group_key(source, &request);
    let routed = run.route(source, request).unwrap();
    let plan = run
        .group_plan(&key, &[routed], &root, true)
        .expect("a transitive constraint on an undeclared option does not invalidate the recipe");
    assert!(plan.imports.contains_key(&bridge_id));
    let [(_, upstream)] = plan.upstream.as_slice() else {
        panic!("the consumer should need exactly one upstream build");
    };
    assert_eq!(upstream.name, mesa_name);
    assert_eq!(upstream.variant, Variant::Dynamic);
    assert_eq!(
        upstream.values,
        BTreeMap::from([("x11".to_owned(), OptionValue::FALSE)])
    );
}

#[test]
fn a_snapshot_build_view_keeps_a_split_outputs_origin_fix() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let mesa_bytes = archive_of(
        dir.path(),
        &[
            ("recipes.stav", b"recipe_repo core {}\n"),
            (
                "recipes/mesa/options.stav",
                b"struct Options {\n  ## X11 support.\n  x11: Bool = false\n}\n",
            ),
            (
                "recipes/mesa/package.stav",
                br#"import "laft/options" as opt
package mesa {
  version = "1.0"
  summary = if opt.x11 { "Graphics with X11" } else { "Graphics without X11" }
  license = [MIT]
  empty = true
  build custom {}
  subpackage extra { files = ["usr/share/mesa/extra.txt"] }
  phases {
    install = """
      mkdir -p "$DESTDIR/usr/share/mesa"
      printf extra > "$DESTDIR/usr/share/mesa/extra.txt"
      """
  }
}
"#,
            ),
        ],
    );
    let app_bytes = archive_of(
        dir.path(),
        &[
            ("recipes.stav", b"recipe_repo apps {}\n"),
            (
                "recipes/app/package.stav",
                br#"package app {
  version = "1.0"
  summary = "The graphics consumer"
  license = [MIT]
  build_deps = [bridge]
  empty = true
  build custom {}
}
"#,
            ),
        ],
    );
    let x11 = |value| BTreeMap::from([("x11".to_owned(), value)]);
    let mut mesa_extra = source_of(&mesa_bytes);
    mesa_extra.name = "mesa-extra".parse().unwrap();
    mesa_extra.defaults = x11(OptionValue::FALSE);
    let mesa_name = mesa_extra.origin.clone();
    let extra_name = mesa_extra.name.clone();
    let mut app = source_of(&app_bytes);
    app.repo = "apps".parse().unwrap();
    app.name = "app".parse().unwrap();
    app.origin = app.name.clone();

    let id = |name: &str| StoreId::from_manifest_hash(&Blake3Hash::of(name.as_bytes()));
    let mut base = view::BUILD_BASE
        .iter()
        .map(|name| entry_of(meta_of(name, "1.0"), id(name)));
    let mut core = index_of(
        &publish_snapshot(&dir.path().join("core"), &mesa_bytes),
        base.next().expect("the build view has base packages"),
    );
    core.accepted.index.recipes = Some(mesa_extra.snapshot.clone());
    core.accepted.index.packages.extend(base);
    let apps_dir = dir.path().join("apps");
    let mut bridge = meta_of("bridge", "1.0");
    bridge.depends.push("mesa-extra".parse().unwrap());
    let bridge = publish_with_meta(&apps_dir.join("repo"), bridge, &[]);
    let bridge_id = bridge.id;
    let mut apps = index_of(&publish_snapshot(&apps_dir, &app_bytes), bridge);
    apps.name = app.repo.clone();
    apps.accepted.index.repo = app.repo.clone();
    apps.accepted.index.recipes = Some(app.snapshot.clone());

    let request = Request {
        name: app.name.clone(),
        variant: Variant::Dynamic,
        values: BTreeMap::new(),
        view: "system".to_owned(),
        reasons: Vec::new(),
    };
    let snapshots = SnapshotMap::from([
        ((extra_name.clone(), Variant::Dynamic), mesa_extra),
        ((app.name.clone(), Variant::Dynamic), app),
    ]);
    let indexes = [core, apps];
    let root = BuildRoot::new(dir.path().join("build"));
    for (origin_fixed, expected) in [(false, OptionValue::TRUE), (true, OptionValue::FALSE)] {
        let mut context = laft_config::OptionValues {
            preferred: BTreeMap::from([(extra_name.clone(), x11(OptionValue::TRUE))]),
            ..Default::default()
        };
        if origin_fixed {
            context.fixed.insert(
                mesa_name.clone(),
                BTreeMap::from([(
                    "x11".to_owned(),
                    laft_config::FixedSetting {
                        value: OptionValue::FALSE,
                        origin: "the system test view".to_owned(),
                    },
                )]),
            );
        } else {
            context
                .preferred
                .insert(mesa_name.clone(), x11(OptionValue::FALSE));
        }
        let values = BTreeMap::from([("system".parse().unwrap(), context)]);
        let mut run = Run {
            env: &env,
            sources: Sources::snapshots(&snapshots),
            indexes: &indexes,
            options: &build_options(),
            values: &values,
            publication: &Publication::default(),
            built: Built::default(),
            seeded: BTreeSet::new(),
        };
        let source = run
            .sources
            .get(None, &request.name, request.variant)
            .unwrap();
        let key = run.group_key(source, &request);
        let routed = run.route(source, request.clone()).unwrap();
        let plan = run
            .group_plan(&key, &[routed], &root, true)
            .unwrap_or_else(|error| {
                panic!(
                    "the split must have an upstream plan (origin fixed: {origin_fixed}): {}",
                    error.message
                )
            });
        assert!(plan.imports.contains_key(&bridge_id));
        assert!(plan.in_group.is_empty());
        let [(upstream_key, upstream)] = plan.upstream.as_slice() else {
            panic!("the consumer should need exactly one upstream build");
        };
        assert_eq!(upstream.name, extra_name);
        assert_eq!(upstream.variant, Variant::Dynamic);
        assert_eq!(upstream.values, x11(expected));
        let source = run
            .sources
            .get(
                upstream_key.route_view.as_ref(),
                &upstream.name,
                upstream.variant,
            )
            .expect("the requested split has a snapshot route");
        assert_eq!(source.origin(), &mesa_name);
        assert_eq!(*upstream_key, run.group_key(source, upstream));
    }
}

#[test]
fn disabled_overlays_hide_stale_runner_artifacts_without_masking_ordinary_offers() {
    let dir = laft_test::tempdir();
    let env = env_of(dir.path());
    let local = Local::of(env.root.path());
    let local_repo = env.path("/laft/local");
    let ordinary_repo = dir.path().join("core");
    let stale = publish_empty(&local_repo, "greet-extra", "A retired overlay output");
    let shared = publish_empty(&local_repo, "greet-tools", "An output also listed by core");
    let fallback = publish_empty(&ordinary_repo, "greet-extra", "The ordinary output");
    assert_ne!(stale.id, fallback.id);
    fs::copy(
        local_repo.join(&shared.file),
        ordinary_repo.join(&shared.file),
    )
    .unwrap();

    // The implicit index normally outranks ordinary indexes. Model its
    // accepted entries directly so the fixture needs no signing key.
    let mut implicit = index_of(&format!("file://{}", local_repo.display()), stale.clone());
    implicit.name = "local".parse().unwrap();
    implicit.accepted.index.repo = implicit.name.clone();
    implicit.implicit_local = true;
    implicit.repo.priority = i64::MAX;
    implicit.accepted.index.packages.push(shared.clone());
    let mut ordinary = index_of(
        &format!("file://{}", ordinary_repo.display()),
        fallback.clone(),
    );
    ordinary.accepted.index.packages.push(shared.clone());
    let publication = Publication {
        repo_names: BTreeSet::from([ordinary.name.clone()]),
        ..Default::default()
    };
    let indexes = [implicit, ordinary];

    let warm = BuildRoot::new(dir.path().join("warm"));
    let cold = BuildRoot::new(dir.path().join("cold"));
    for entry in [&stale, &shared] {
        warm.store()
            .insert(&local_repo.join(&entry.file), &entry.id, &warm.tmp())
            .unwrap();
        let mut info = buildinfo_of(&entry.meta, entry.id, &entry.meta.identity().file_name());
        info.recipe_repos.push(laft_build::RepoState {
            name: "retired-overlay".parse().unwrap(),
            commit: None,
            dirty: true,
            overlay: None,
        });
        write_new(
            &local_repo.join(format!("buildinfo/{}.json", entry.id)),
            &info.to_json(),
        )
        .unwrap();
    }

    let snapshots = SnapshotMap::new();
    for (root, import) in [(&warm, false), (&cold, true)] {
        let mut sources = Sources::snapshots(&snapshots);
        sources
            .qualify(&local, root, &indexes, &publication.repo_names)
            .unwrap();
        let admission = sources.admission_for(None);
        assert!(admission.owned.is_empty());
        assert!(
            !admission.admits(&stale.meta.name, stale.id),
            "retired overlay evidence must hide the local-only ID even with no routes"
        );
        assert!(
            admission.admits(&shared.meta.name, shared.id),
            "the identical ordinary ID must remain usable as a resident"
        );

        let run = Run {
            env: &env,
            sources,
            indexes: &indexes,
            options: &build_options(),
            values: &BTreeMap::new(),
            publication: &publication,
            built: Built::default(),
            seeded: BTreeSet::new(),
        };
        for expected in [&fallback, &shared] {
            let need = Need::View(PkgRef::new(
                expected.meta.name.clone(),
                None,
                expected.meta.variant,
            ));
            let offers = run.index_offers(&need, &view::ViewOptions::default(), &admission);
            let [(entry, index)] = offers.as_slice() else {
                panic!("expected one ordinary offer for {}", expected.meta.name);
            };
            assert_eq!(entry.id, expected.id);
            assert!(
                !index.implicit_local,
                "stale implicit listing shadowed core"
            );
            if import {
                let path = env
                    .fetcher()
                    .download_package(&index.mirrors, entry, &mut |_| {})
                    .unwrap();
                laft_build::seed(root, &path).unwrap();
            }
        }
    }
    let imported: BTreeSet<_> = view::store_entries(&cold.store())
        .unwrap()
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(imported, BTreeSet::from([fallback.id, shared.id]));
}

#[test]
fn an_unchanged_merged_split_reuses_its_build_until_the_overlay_install_changes() {
    let dir = laft_test::tempdir();
    let Some(Round {
        env,
        snapshots,
        indexes,
        hello,
        ..
    }) = round_of(dir.path())
    else {
        return;
    };
    let owner = &indexes[0].name;
    let configured = conditional_hello(dir.path(), &hello, owner);
    let [(_, base), (overlay_name, overlay_path)] = configured[&hello].roots.as_slice() else {
        panic!("expected the base and overlay roots");
    };
    let overlay = overlays::Overlay {
        name: overlay_name.clone(),
        path: overlay_path.clone(),
        extends: vec![owner.clone()],
        replace: BTreeSet::new(),
        names: BTreeSet::from([hello.clone()]),
    };
    let request = Request::of(&request_of("hello-tools", true), "system");
    let recipe_path = overlay.path.join("recipes/hello/package.stav");
    let recipe = fs::read_to_string(&recipe_path).unwrap();
    let with_install = |payload: &str| {
        let body = recipe.trim_end().strip_suffix('}').unwrap();
        fs::write(
            &recipe_path,
            format!(
                r#"{body}  phases {{
    install = force("""
      mkdir -p "$DESTDIR/usr/share/hello"
      printf {payload} > "$DESTDIR/usr/share/hello/tools.txt"
      """)
  }}
}}
"#
            ),
        )
        .unwrap();
        overlays::merge_all(
            std::slice::from_ref(&overlay),
            BTreeMap::from([(hello.clone(), configured[&hello].contributors.clone())]),
            &BTreeMap::from([(owner.clone(), base.clone())]),
            &|_| request.values.clone(),
        )
        .expect("the overlay merges at the requested options")
    };
    let publication = Publication {
        repo_names: BTreeSet::from([owner.clone()]),
        ..Publication::default()
    };
    let run_merged = |merged: &overlays::Merged| {
        let result = run(
            &env,
            std::slice::from_ref(&request),
            system_sources(&snapshots, merged, &indexes),
            &indexes,
            &build_options(),
            &BTreeMap::new(),
            &publication,
        )
        .expect("the runner processes the merged request");
        assert_eq!(result.names, std::slice::from_ref(&request.name));
    };
    let local = Local::of(env.root.path());
    let index = || local.index().unwrap().expect("a local index");
    let published_split = |index: &laft_index::Index| {
        let splits: Vec<_> = index
            .packages
            .iter()
            .filter(|entry| entry.meta.name == request.name)
            .collect();
        let [entry] = splits.as_slice() else {
            panic!("expected exactly one published split, got {splits:?}");
        };
        assert_eq!(entry.meta.options, request.values);
        assert_eq!(entry.meta.origin, hello);
        (*entry).clone()
    };
    let local_repo = env.path("/laft/local");
    let sidecar = |id| local_repo.join(format!("buildinfo/{id}.json"));
    let check_payload = |entry: &laft_index::IndexEntry, bytes: &[u8], expected: &[u8]| {
        assert_eq!(Blake3Hash::of(bytes), entry.blake3);
        let package = laft_pkg::Reader::new(bytes).unwrap();
        assert_eq!(package.manifest().store_id(), entry.id);
        let unpacked = laft_test::tempdir();
        package.unpack(unpacked.path()).unwrap();
        assert_eq!(
            fs::read(unpacked.path().join("usr/share/hello/tools.txt")).unwrap(),
            expected
        );
    };
    let expected_inputs = |merged: &overlays::Merged| {
        merged[&hello]
            .recipes
            .iter()
            .find(|recipe| recipe.variant == request.variant)
            .unwrap()
            .recipe_inputs
            .expect("the merged recipe has input provenance")
    };

    let merged = with_install("first");
    run_merged(&merged);
    let original_index = index();
    let original = published_split(&original_index);
    let pool = local_repo.join(&original.file);
    let original_pool = fs::read(&pool).unwrap();
    check_payload(&original, &original_pool, b"first");
    let original_sidecar = fs::read(sidecar(original.id)).unwrap();
    let original_info = Buildinfo::from_json(&original_sidecar).unwrap();
    assert_eq!(original_info.recipe_inputs, Some(expected_inputs(&merged)));
    let out = BuildRoot::new(env.path("/laft/build"))
        .out()
        .join(original_info.file_name());
    assert_eq!(fs::read(&out).unwrap(), original_sidecar);

    // Rebuilding can reproduce the same package ID, but it replaces this buildinfo.
    let sentinel = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    File::options()
        .write(true)
        .open(&out)
        .unwrap()
        .set_modified(sentinel)
        .unwrap();
    let mtime = || fs::metadata(&out).unwrap().modified().unwrap();
    assert_eq!(mtime(), sentinel);
    run_merged(&merged);
    assert_eq!(mtime(), sentinel, "the identical request rebuilt the split");
    assert_eq!(fs::read(&out).unwrap(), original_sidecar);
    assert_eq!(fs::read(sidecar(original.id)).unwrap(), original_sidecar);
    assert_eq!(fs::read(&pool).unwrap(), original_pool);
    assert_eq!(index(), original_index);

    let changed = with_install("second");
    run_merged(&changed);
    assert_ne!(mtime(), sentinel, "the changed overlay did not rebuild");
    let new_index = index();
    assert_eq!(new_index.generation, original_index.generation + 1);
    let rebuilt = published_split(&new_index);
    assert_eq!(rebuilt.meta.identity(), original.meta.identity());
    assert_ne!(rebuilt.id, original.id);
    let new_sidecar = fs::read(sidecar(rebuilt.id)).unwrap();
    assert_eq!(fs::read(&out).unwrap(), new_sidecar);
    let new_info = Buildinfo::from_json(&new_sidecar).unwrap();
    assert_ne!(new_info.build_key, original_info.build_key);
    assert_ne!(new_info.recipe_inputs, original_info.recipe_inputs);
    assert_eq!(new_info.recipe_inputs, Some(expected_inputs(&changed)));
    check_payload(
        &rebuilt,
        &fs::read(local_repo.join(&rebuilt.file)).unwrap(),
        b"second",
    );
}
