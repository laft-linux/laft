//! `laft plan`, `laft apply`, `laft upgrade` and `laft view build`: from
//! the configuration to a new, activated generation.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use laft_activate::{Assembly, Host};
use laft_config::Loaded;
use laft_core::{Name, Variant};
use laft_resolve::Upgrade;
use laft_store::{
    GenerationInput, IndexRecord, Init, Lock, PackageInput, Plan as TxPlan, Transaction, ViewInput,
};
use serde_json::json;

use crate::activate::{self, Mode};
use crate::cli::{ApplyArgs, PlanArgs};
use crate::env::{Env, RepoIndex, SyncMode};
use crate::failure::{Failure, exit};
use crate::local::{Local, Publication};
use crate::overlays::{ViewMerges, ViewRoutes};
use crate::plan::{self, Plan};
use crate::resolve::{self, InstalledMetas, Resolved};
use crate::ui;

/// What an apply is asked to do.
#[derive(Debug, Clone)]
pub(crate) struct Request {
    /// The command, for messages and the journal: `apply`, `upgrade` or
    /// `view build`.
    pub(crate) command: &'static str,
    /// The options.
    pub(crate) args: ApplyArgs,
    /// Which packages may move to newer versions.
    pub(crate) upgrade: Upgrade,
    /// Views to assemble again even when nothing about them changed.
    pub(crate) rebuild: Rebuild,
}

/// Which views to rebuild even when unchanged.
#[derive(Debug, Clone)]
pub(crate) enum Rebuild {
    /// Keep unchanged views.
    None,
    /// Rebuild every view declared in the loaded configuration.
    All,
    /// Rebuild explicitly named views.
    Named(BTreeSet<Name>),
}

impl Rebuild {
    fn select(&self, loaded: &Loaded) -> BTreeSet<Name> {
        match self {
            Self::None => BTreeSet::new(),
            Self::All => loaded.config.views.keys().cloned().collect(),
            Self::Named(names) => names.clone(),
        }
    }
}

/// The upgrade mode of `--upgrade`.
fn upgrade_mode(all: bool) -> Upgrade {
    if all { Upgrade::All } else { Upgrade::None }
}

/// The plan of `env`'s configuration and the inputs it was computed from.
struct Planned<'i> {
    loaded: Loaded,
    services: laft_svc::ServiceSet,
    plan: Plan<'i>,
    resolved: Resolved<'i>,
    snapshots: resolve::SnapshotMap,
    routes: ViewRoutes<'i>,
    publication: Publication,
}

struct Planning<'i> {
    merged: &'i ViewMerges,
    installed: &'i InstalledMetas,
    upgrade: &'i Upgrade,
    rebuild: &'i BTreeSet<Name>,
    build_missing: bool,
}

fn view_access(loaded: &Loaded) -> BTreeMap<Name, (Vec<String>, Vec<String>)> {
    loaded
        .config
        .views
        .iter()
        .map(|(name, view)| {
            let users = view.users.iter().cloned().collect();
            let groups = view.groups.iter().cloned().collect();
            (name.clone(), (users, groups))
        })
        .collect()
}

/// Whether the resolution may select a package a recipe snapshot builds:
/// `--build-missing`, or `build.missing = build` in the configuration.
fn allow_builds(config: &laft_config::SystemConfig, flag: bool) -> bool {
    flag || config.build.missing == laft_config::Missing::Build
}

/// Resolves and plans. The resolutions borrow from `indexes` and
/// the installed metadata, and the routes borrow from the retained merges.
fn compute<'i>(
    env: &Env,
    loaded: Loaded,
    indexes: &'i [RepoIndex],
    planning: &Planning<'i>,
) -> Result<Planned<'i>, Failure> {
    let active = env.active()?.map(|n| env.generation(n)).transpose()?;
    if let Some(unknown) = planning
        .rebuild
        .iter()
        .find(|n| !loaded.config.views.contains_key(*n))
    {
        return Err(Failure::new(
            exit::USAGE,
            format!("view {unknown} is not declared in the configuration"),
        ));
    }
    let services = resolve::services(&loaded.config)?;
    let universe = resolve::universe(indexes);
    let host = host(env, &loaded.config);
    let (buildable, snapshots) = resolve::buildables(indexes);
    let routes = ViewRoutes::of(planning.merged, indexes)?;
    let repo_names = loaded.config.repos.keys().cloned().collect();
    let overlays = resolve::OverlayInputs::collect(
        &routes,
        indexes,
        planning.installed,
        &Local::of(env.root.path()),
        &repo_names,
    );
    let context = resolve::ViewContext {
        options: &loaded.options,
        buildable: &buildable,
        allow_builds: allow_builds(&loaded.config, planning.build_missing),
        overlays: &overlays,
    };
    let resolved = resolve::resolve(
        &universe,
        &loaded.config,
        &context,
        &services,
        planning.installed,
        planning.upgrade,
        &host,
    )?;
    let mut names = vec!["system".to_owned()];
    names.extend(resolved.views.keys().map(ToString::to_string));
    env.ui.phase("resolving", names.join(", "));
    for warning in resolved
        .system
        .warnings
        .iter()
        .chain(resolved.views.values().flat_map(|r| r.warnings.iter()))
    {
        let text = warning.to_string();
        let text = text
            .split_once("]: ")
            .map_or(text.as_str(), |(_, rest)| rest);
        env.ui.warn_code(warning.code(), text);
    }
    let mut plan = plan::plan(&plan::Inputs {
        root: &env.root,
        active: active.as_ref(),
        resolved: &resolved,
        indexes,
        snapshots: &snapshots,
        routes: &routes,
        overlays: &overlays,
        config: &loaded.value,
        services: &services,
        view_access: view_access(&loaded),
    })?;
    if let Some(active) = &active
        && !private_accounts_match(env, active.generation, &loaded.config.etc.users)?
    {
        plan.config_changed = true;
        plan.nothing_to_do = false;
    }
    for view in plan.views.iter_mut() {
        if planning.rebuild.iter().any(|n| n.as_str() == view.name) {
            view.keep = None;
            plan.nothing_to_do = false;
        }
    }
    let publication = Publication {
        repo_names,
        masked_overlays: overlays.into_masked_overlays(),
    };
    Ok(Planned {
        loaded,
        services,
        plan,
        resolved,
        snapshots,
        routes,
        publication,
    })
}

/// Compares password declarations against the private generation record.
/// Public configuration hashes deliberately cannot distinguish secret values.
/// An unreadable private record warns and preserves the public plan.
fn private_accounts_match(
    env: &Env,
    generation: u64,
    configured: &laft_activate::Users,
) -> Result<bool, Failure> {
    use laft_activate::{Declared, Password};

    let declared = match Declared::read(&crate::gens::gen_dir(env, generation)) {
        Ok(declared) => declared,
        Err(laft_activate::Error::Io { source, .. })
            if source.kind() == std::io::ErrorKind::PermissionDenied =>
        {
            let warning = "password-only changes cannot be detected without root: permission denied reading private account records";
            if env.ui.json {
                eprintln!("warning: {warning}");
            } else {
                env.ui.warn(warning);
            }
            return Ok(true);
        }
        Err(error) => return Err(error.into()),
    };
    Ok(configured.accounts.len() == declared.users.len()
        && configured.accounts.iter().all(|(name, user)| {
            let password = match (&user.password_hash, &user.password_file) {
                (Some(hash), _) => Password::Hash { hash: hash.clone() },
                (None, Some(path)) => Password::File { path: path.clone() },
                (None, None) => Password::Unset,
            };
            declared
                .users
                .get(name)
                .is_some_and(|user| user.password == password)
        }))
}

/// `laft plan`: prints what `laft apply` would do and writes nothing but
/// synced indexes.
pub(crate) fn plan_command(env: &Env, args: &PlanArgs) -> Result<u8, Failure> {
    plan_selected(env, args, &upgrade_mode(args.upgrade), &Rebuild::None)
}

/// Prints the plan of an apply that moves the packages `upgrade` selects
/// and assembles the views `rebuild` again.
fn plan_selected(
    env: &Env,
    args: &PlanArgs,
    upgrade: &Upgrade,
    rebuild: &Rebuild,
) -> Result<u8, Failure> {
    let mode = match (env.can_write(), args.refresh) {
        (false, _) => SyncMode::Cached,
        (true, true) => SyncMode::Always,
        (true, false) => SyncMode::IfStale,
    };
    let (loaded, indexes, merged) = {
        let lock = if mode == SyncMode::Cached {
            None
        } else {
            Some(env.lock("plan")?)
        };
        env.load_with_indexes(mode, lock.as_ref())?
    };
    if mode == SyncMode::Cached {
        for repo in &indexes {
            if let Some(synced) = repo.synced {
                let age = std::time::SystemTime::now()
                    .duration_since(synced)
                    .unwrap_or_default();
                env.ui.note(format!(
                    "using the cached index of {} from {} ago",
                    repo.name,
                    ui::duration(age)
                ));
            }
        }
    }
    let active = env.active()?.map(|n| env.generation(n)).transpose()?;
    let installed = InstalledMetas::of(&env.root, active.as_ref());
    let rebuild = rebuild.select(&loaded);
    let planned = compute(
        env,
        loaded,
        &indexes,
        &Planning {
            merged: &merged,
            installed: &installed,
            upgrade,
            rebuild: &rebuild,
            build_missing: args.build_missing,
        },
    )?;
    if env.ui.json {
        env.ui.doc(planned.plan.to_json());
    } else {
        env.ui.out(planned.plan.render(&env.ui).trim_end());
    }
    Ok(if args.exit_code && planned.plan.has_changes() {
        exit::CHANGES
    } else {
        0
    })
}

/// `laft apply` and the commands built on it.
pub(crate) fn apply(env: &Env, request: &Request) -> Result<u8, Failure> {
    let args = &request.args;
    if args.dry_run {
        return plan_selected(
            env,
            &PlanArgs {
                allow_unsafe_permissions: env.load_options.allow_unsafe_permissions,
                upgrade: args.upgrade,
                refresh: args.refresh,
                exit_code: false,
                build_missing: args.build_missing,
            },
            &request.upgrade,
            &request.rebuild,
        );
    }
    env.require_write(request.command)?;
    env.ui.start(request.command);
    let lock = env.lock(request.command)?;
    let schema =
        laft_config::schema(&laft_config::IndexOptions::default()).map_err(Failure::config)?;
    lock.redact_generation_configs(|value| {
        laft_config::redact_secrets_checked(value, &schema).map_err(laft_store::Error::Invalid)
    })?;
    let mode = if args.refresh {
        SyncMode::Always
    } else {
        SyncMode::IfStale
    };
    let mut stage = crate::overlays::Stage::default();
    let (loaded, mut indexes, merged) =
        env.load_with_staged_overlays(mode, Some(&lock), Some(&mut stage))?;
    let rebuild = request.rebuild.select(&loaded);
    let active = env.active()?.map(|n| env.generation(n)).transpose()?;
    let installed = InstalledMetas::of(&env.root, active.as_ref());
    let planning = Planning {
        merged: &merged,
        installed: &installed,
        upgrade: &request.upgrade,
        rebuild: &rebuild,
        build_missing: args.build_missing,
    };
    let mut planned = compute(env, loaded, &indexes, &planning)?;
    let plan = &planned.plan;
    let forced = args.force || !rebuild.is_empty();
    if plan.nothing_to_do && !forced {
        env.ui
            .event(json!({"event": "plan", "plan": plan.to_json()}));
        env.ui
            .event(json!({"event": "result", "generation": plan.previous,
            "active": true, "default": true, "nothing_to_do": true}));
        if !env.ui.json {
            env.ui.out("system is up to date");
        }
        return Ok(0);
    }
    if env.ui.json {
        env.ui
            .event(json!({"event": "plan", "plan": plan.to_json()}));
    } else if !env.ui.quiet {
        env.ui.out(plan.render(&env.ui).trim_end());
        env.ui.out("");
    }
    env.ui.confirm("proceed?")?;
    let mut rounds = 0;
    let mut done: BTreeSet<(Name, Variant, String)> = BTreeSet::new();
    while !crate::builds::requests_of(&planned.resolved).is_empty() {
        rounds += 1;
        if rounds > crate::builds::ROUNDS {
            let items = crate::builds::requests_of(&planned.resolved)
                .iter()
                .map(crate::builds::Request::item)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Failure::new(
                exit::FAILURE,
                format!("the builds do not settle, still missing {items}"),
            ));
        }
        let requests = crate::builds::requests_of(&planned.resolved);
        if let Some(again) = requests.iter().find(|request| {
            done.contains(&(request.name.clone(), request.variant, request.signature()))
        }) {
            return Err(Failure::new(
                exit::FAILURE,
                format!(
                    "{} was built, but the resolution asks for it again, \
                     which is an internal error",
                    again.item()
                ),
            ));
        }
        for request in &requests {
            done.insert((request.name.clone(), request.variant, request.signature()));
        }
        let config = &planned.loaded.config;
        let built = crate::builds::run(
            env,
            &requests,
            crate::builds::Sources::new(&planned.snapshots, planned.routes)
                .with_overlay_stage(&stage),
            &indexes,
            &config.build,
            &planned.loaded.options,
            &planned.publication,
        )?;
        env.ui.event(json!({
            "event": "built",
            "packages": built
                .names
                .iter()
                .map(|name| name.as_str())
                .collect::<Vec<_>>(),
            "bytes": built.bytes,
        }));
        let local = Local::of(env.root.path());
        let source = local.source()?.ok_or_else(|| {
            Failure::new(
                exit::FAILURE,
                "the local repository has no index after the builds",
            )
        })?;
        let Planned { loaded, .. } = planned;
        replace_index(&mut indexes, source);
        planned = compute(env, loaded, &indexes, &planning)?;
    }
    build_and_activate(env, &lock, request, &planned, &indexes)
}

/// Puts `source` into `indexes`, replacing an index of the same name and
/// kind. The implicit local index does not replace a configured repository.
pub(crate) fn replace_index(indexes: &mut Vec<RepoIndex>, source: RepoIndex) {
    if let Some(slot) = indexes
        .iter_mut()
        .find(|index| index.name == source.name && index.implicit_local == source.implicit_local)
    {
        *slot = source;
    } else {
        indexes.push(source);
    }
}

fn build_and_activate(
    env: &Env,
    lock: &Lock,
    request: &Request,
    planned: &Planned<'_>,
    indexes: &[RepoIndex],
) -> Result<u8, Failure> {
    let args = &request.args;
    let config = &planned.loaded.config;
    let plan = &planned.plan;
    let new_views: BTreeSet<Name> = planned
        .resolved
        .views
        .keys()
        .filter(|name| {
            plan.views
                .iter()
                .any(|v| v.name == name.as_str() && v.keep.is_none())
        })
        .cloned()
        .collect();
    let mut tx = Transaction::begin(
        lock,
        &TxPlan {
            command: request.command.to_owned(),
            previous: plan.previous,
            views: new_views.clone(),
        },
    )?;

    let fetcher = env.fetcher();
    let started = Instant::now();
    let total = plan.download_bytes;
    let mut done = 0;
    let mut files = Vec::new();
    for item in &plan.fetch {
        let mirrors = &indexes[item.repo].mirrors;
        let base = done;
        let path = fetcher.download_package(mirrors, item.entry, &mut |p| {
            env.ui.progress("fetching", base + p.done, total);
            env.ui.event(json!({"event": "progress", "phase": "fetch",
                "done_bytes": base + p.done, "total_bytes": total}));
        })?;
        done += item.entry.size;
        files.push((path, item.entry.id));
    }
    if !plan.fetch.is_empty() {
        env.ui.phase(
            "fetching",
            format!("{}  {}", ui::size(total), ui::duration(started.elapsed())),
        );
        env.ui
            .event(json!({"event": "phase", "phase": "fetch", "status": "done"}));
    }
    for (path, id) in &files {
        tx.add(path, id)?;
    }
    if !files.is_empty() {
        env.ui.phase(
            "storing",
            format!(
                "{} package{}",
                files.len(),
                if files.len() == 1 { "" } else { "s" }
            ),
        );
        env.ui
            .event(json!({"event": "phase", "phase": "store", "status": "done"}));
    }

    let started = Instant::now();
    let declared = laft_activate::declare(lock, &config.etc.users)?;
    let mut views = BTreeMap::new();
    for (name, resolution) in &planned.resolved.views {
        if !new_views.contains(name) {
            let keep = plan
                .views
                .iter()
                .find(|v| v.name == name.as_str())
                .and_then(|v| v.keep);
            if let Some(version) = keep {
                views.insert(name.clone(), version);
            }
            continue;
        }
        let view = &config.views[name];
        let ids = |names: &BTreeSet<String>, ids: &dyn Fn(&str) -> Option<u32>| {
            names
                .iter()
                .filter_map(|n| Some((n.clone(), ids(n)?)))
                .collect::<BTreeMap<_, _>>()
        };
        let input = ViewInput {
            name: name.clone(),
            packages: package_inputs(resolution),
            alternatives: resolution.alternatives.clone(),
            users: ids(&view.users, &|n| declared.users.get(n).map(|u| u.uid)),
            groups: ids(&view.groups, &|n| declared.groups.get(n).map(|g| g.gid)),
        };
        views.insert(name.clone(), tx.assemble_view(&input)?);
    }
    let init = config.services.init;
    let input = GenerationInput {
        packages: package_inputs(&planned.resolved.system),
        initrd_packages: package_inputs(&planned.resolved.initrd),
        carry_over: Vec::new(),
        alternatives: planned.resolved.system.alternatives.clone(),
        views,
        message: args.message.clone(),
        laft_version: env!("CARGO_PKG_VERSION").to_owned(),
        arch: crate::env::ARCH.as_str().to_owned(),
        init: Init {
            backend: init.as_str().to_owned(),
            exec: init
                .pid1()
                .unwrap_or_default()
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        },
        config: planned.loaded.value.clone(),
        config_files: planned.loaded.files.clone(),
        indexes: indexes
            .iter()
            .map(|r| IndexRecord {
                repo: r.name.to_string(),
                channel: r.repo.channel.to_string(),
                generation: r.accepted.record.generation,
            })
            .collect(),
        etc: Default::default(),
    };
    let host = host(env, config);
    let assembled = laft_activate::assemble(
        lock,
        &mut tx,
        &Assembly {
            generation: &input,
            etc: &config.etc,
            services: &planned.services,
            boot: &config.boot,
            security: &config.security,
            host: &host,
        },
    )?;
    for warning in &assembled.warnings {
        env.ui.warn(warning.to_string());
    }
    let number = assembled.generation;
    env.ui.phase(
        "assembling",
        format!("generation {number}  {}", ui::duration(started.elapsed())),
    );
    env.ui.event(
        json!({"event": "phase", "phase": "assemble", "status": "done", "generation": number}),
    );

    if args.diff && !env.ui.json {
        let old = plan
            .previous
            .map(|n| crate::gens::gen_dir(env, n).join("etc"));
        let new = crate::gens::gen_dir(env, number).join("etc");
        let diff = crate::diff::etc_trees(old.as_deref(), &new)
            .map_err(|e| Failure::general(format!("comparing /etc: {e}")))?;
        if !diff.is_empty() {
            env.ui.out(diff.trim_end());
        }
    }

    let esp = env.esp(Some(config));
    activate::install_boot(env, &esp)?;
    tx.boot_installed()?;
    env.ui.phase("boot", format!("entry {number} installed"));

    if args.build_only {
        tx.close()?;
        env.ui.event(
            json!({"event": "result", "generation": number, "active": false,
            "default": false, "nothing_to_do": false}),
        );
        env.ui.note(format!(
            "done        generation {number} is built. Use it with: laft switch {number}"
        ));
        return Ok(0);
    }
    let adopt: BTreeSet<String> = args.adopt.iter().cloned().collect();
    let mode = if args.boot { Mode::Boot } else { Mode::Switch };
    let activation = activate::activate_new(env, lock, tx, number, mode, &adopt)?;
    activate::install_boot(env, &esp)?;
    if config.gc.auto && !args.no_gc {
        activate::auto_gc(env, lock, &config.gc.policy, &esp);
    }
    activation.finish(env, number)
}

/// The machine the generation is assembled for, with the boot devices of
/// the system at the root. Below `--root`, the running kernel is not the
/// target's, so none of its modules are carried.
fn host(env: &Env, config: &laft_config::SystemConfig) -> Host {
    let mut host = Host::detect(&config.boot, env.root.path());
    if env.offline_root {
        host.kernel = None;
    }
    host
}

/// The store inputs of a resolution's packages.
fn package_inputs(resolution: &laft_resolve::Resolution<'_>) -> Vec<PackageInput> {
    resolution
        .packages
        .values()
        .map(|s| {
            let meta = s.candidate.meta;
            PackageInput {
                dir: s
                    .candidate
                    .id
                    .dir_name(&meta.name, &meta.version, meta.variant),
                reasons: resolve::reasons(&s.reasons),
            }
        })
        .collect()
}
