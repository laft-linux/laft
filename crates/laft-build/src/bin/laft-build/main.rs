//! `laft-build`, which turns recipes into Laft packages.
//!
//! ```text
//! laft-build --recipes ~/src/laft-recipes plan
//! laft-build --recipes ~/src/laft-recipes build zlib --shell-on-failure
//! laft-build --recipes ~/src/laft-recipes check-repro zlib
//! laft-build --recipes ~/src/laft-recipes check-repro
//! laft-build --recipes ~/src/laft-recipes bootstrap --target / zlib bzip2
//! laft-build --recipes ~/src/stage0 bootstrap --target / --install ~/sys \
//!     --path ~/sys/tools/bin binutils-pass1 gcc-pass1
//! laft-build --recipes ~/src/laft-recipes bootstrap --target / --unpack / glibc
//! laft-build seed ~/bootstrap/out/*.lpkg
//! ```
//!
//! Everything lives in the build root: the build-side store, the source
//! cache, the build database, the output directory with package files and
//! buildinfo, working trees and logs. Builds take their dependencies from
//! the build-side store, which every successful build adds its packages
//! to, and run every phase in a sandbox without network. Seeds, packages
//! that another build root made, stand in there until builds make their
//! own.
//!
//! With `--json`, results go to standard output as JSON and progress to
//! standard error.
//!
//! Every command that writes to the build root holds its lock for the whole
//! run, so a second such run on the same build root fails at once. `compare`,
//! `eval`, `plan`, `lint` and dry runs only read and take no lock.
//!
//! The exit status is 0 on success, 1 when a build fails, 2 for a usage or
//! evaluation error, 3 when the machine lacks something builds need, such
//! as unprivileged user namespaces or free disk space, and 4 when another
//! run holds the lock of the build root.

#![forbid(unsafe_code)]

mod cli;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use clap::Parser;
use laft_build::view::StoreAdmission;
use laft_build::{
    BuildError, BuildRoot, Builder, Buildinfo, Cutoff, Db, DepOptions, Event, Item, LOCK_ENV, Mode,
    OptionContext, Outcome, Recipe, Repos, RootLock, SourceCache, Stage, StageEvent, StageOptions,
    ViewOptions, check_repro, record_repro, run_stage,
};
use laft_core::{Name, OptionValue, PkgRef, Variant};
use laft_fetch::{Config, Fetcher};
use laft_index::OptionDecl;
use laft_resolve::FixedValue;
use serde_json::{Value, json};

use crate::cli::{BuildOptions, Cli, Command, Planning};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// The free space a build root needs before a build starts.
const MIN_FREE_BYTES: u64 = 10 << 30;

/// Why a command failed, which decides the exit status.
enum Failure {
    /// A usage or evaluation error.
    Usage(String),
    /// A build failed.
    Build(BuildError),
    /// The machine lacks something builds need.
    Environment(String),
    /// Another run holds the lock of the build root.
    Busy(BuildError),
}

impl Failure {
    fn code(&self) -> u8 {
        match self {
            Self::Build(e) if e.is_environment() => 3,
            Self::Build(_) => 1,
            Self::Usage(_) => 2,
            Self::Environment(_) => 3,
            Self::Busy(_) => 4,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(m) | Self::Environment(m) => f.write_str(m),
            Self::Build(e) if e.refuses_namespaces() => write!(
                f,
                "{e}\nbuilds need unprivileged user namespaces: enable them with \
                 `sysctl kernel.unprivileged_userns_clone=1`, or lift the restriction \
                 that a security module places on them"
            ),
            Self::Build(e) | Self::Busy(e) => write!(f, "{e}"),
        }
    }
}

impl From<BuildError> for Failure {
    fn from(error: BuildError) -> Self {
        Self::Build(error)
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("laft-build: {failure}");
            ExitCode::from(failure.code())
        }
    }
}

/// Writes a line to standard output, ignoring a closed pipe.
fn say(text: impl fmt::Display) {
    let _ = writeln!(io::stdout().lock(), "{text}");
}

/// Everything the commands share.
struct Context {
    root: BuildRoot,
    repos: Repos,
    cache: SourceCache,
    json: bool,
    /// The option values `--set` gave, by package name.
    set: BTreeMap<Name, BTreeMap<String, OptionValue>>,
    /// The fixed option values `--option` gave, by package name.
    option: BTreeMap<Name, BTreeMap<String, OptionValue>>,
    /// The option values `--prefer` gave, by package name.
    prefer: BTreeMap<Name, BTreeMap<String, OptionValue>>,
    /// The `--dep-options` choice.
    dep_options: DepOptions,
}

fn run(cli: Cli) -> Result<(), Failure> {
    let root = BuildRoot::new(build_root(cli.root)?);
    let json = cli.json;
    if matches!(cli.command, Command::Build { .. } | Command::Stage { .. }) {
        laft_sandbox::catch_termination();
    }
    let lock = match writer(&cli.command) {
        Some(command) => Some(lock(&root, command)?),
        None => None,
    };
    match cli.command {
        Command::Gc { sources_older_than } => return gc(&root, sources_older_than),
        Command::Seed { files } => return seed(&root, &files, json),
        Command::Compare { first, second } => return compare(&first, &second, json),
        Command::Interface { name, install } => return interface(name.as_deref(), install),
        Command::Stage {
            file,
            target,
            min_free_gib,
            dry_run,
            rebuild,
            options,
        } => {
            if !cli.recipes.is_empty() {
                return Err(Failure::Usage(
                    "stage takes its recipe repository from the stage file, not from --recipes"
                        .into(),
                ));
            }
            let run = StageArgs {
                min_free_gib,
                dry_run,
                rebuild,
                set: sets("--set", &cli.set)?,
                option: sets("--option", &cli.option)?,
                prefer: sets("--prefer", &cli.prefer)?,
            };
            let token = lock.as_ref().map(|l| l.token().to_owned());
            return stage(&root, &file, target, &run, &options, token, json);
        }
        _ => {}
    }
    let roots = if cli.recipes.is_empty() {
        std::env::var("LAFT_RECIPES")
            .unwrap_or_default()
            .split(':')
            .filter(|p| !p.is_empty())
            .map(|p| (PathBuf::from(p), None))
            .collect()
    } else {
        cli.recipes
            .into_iter()
            .map(recipe_root)
            .collect::<Result<Vec<_>, _>>()?
    };
    if roots.is_empty() {
        return Err(Failure::Usage(
            "no recipe repository: pass --recipes [NAME=]DIR or set LAFT_RECIPES".into(),
        ));
    }
    let identities = match &cli.command {
        Command::Build { planning, .. } => overlay_identities(&planning.overlay_identities)?,
        Command::Plan { planning, .. } if !planning.overlay_identities.is_empty() => {
            return Err(Failure::Usage("--overlay-identity requires build".into()));
        }
        _ => BTreeMap::new(),
    };
    let mut repos = Repos::open_ordered(
        roots
            .iter()
            .map(|(path, name)| (path.as_path(), name.as_ref())),
    )
    .and_then(|repos| repos.with_overlay_identities(identities))
    .map_err(|e| Failure::Usage(e.to_string()))?;
    if let Command::Build { planning, .. } | Command::Plan { planning, .. } = &cli.command
        && let Some(path) = &planning.dependency_options
    {
        repos = repos.with_dependency_options(Arc::new(dependency_options(path)?));
    }
    let set = sets("--set", &cli.set)?;
    check_packages(&repos, &set)?;
    let option = sets("--option", &cli.option)?;
    let prefer = sets("--prefer", &cli.prefer)?;
    let cache = SourceCache::new(root.sources(), Fetcher::new(Config::new(root.cache())));
    let cx = Context {
        root,
        repos,
        cache,
        json: cli.json,
        set,
        option,
        prefer,
        dep_options: match cli.dep_options {
            cli::DepOptionsArg::Context => DepOptions::Context,
            cli::DepOptionsArg::Defaults => DepOptions::Defaults,
        },
    };
    match cli.command {
        Command::Eval { package } => eval(&cx, &package),
        Command::Plan { packages, planning } => plan(&cx, &packages, &planning),
        Command::Build {
            packages,
            planning,
            options,
            keep_work,
            shell_on_failure,
        } => build(
            &cx,
            &packages,
            &planning,
            &options,
            keep_work,
            shell_on_failure,
        ),
        Command::Fetch { packages, mirrors } => fetch(&cx, &packages, mirrors),
        Command::Shell {
            package,
            after,
            options,
        } => shell(&cx, &package, after.as_deref(), &options),
        Command::CheckRepro { packages } => repro(&cx, &packages),
        Command::Lint { packages } => lint(&cx, &packages),
        Command::Bootstrap {
            target,
            install,
            unpack,
            search,
            dry_run,
            options,
            packages,
        } => bootstrap(
            &cx,
            &target,
            Target::new(install, unpack)?,
            search,
            dry_run,
            &options,
            &packages,
        ),
        Command::Gc { .. }
        | Command::Seed { .. }
        | Command::Stage { .. }
        | Command::Compare { .. }
        | Command::Interface { .. } => Ok(()),
    }
}

/// The name of `command` when it writes to the build root, which makes it
/// take the lock.
fn writer(command: &Command) -> Option<&'static str> {
    match command {
        Command::Eval { .. }
        | Command::Plan { .. }
        | Command::Lint { .. }
        | Command::Compare { .. }
        | Command::Interface { .. } => None,
        Command::Stage { dry_run: true, .. } | Command::Bootstrap { dry_run: true, .. } => None,
        Command::Build { .. } => Some("build"),
        Command::Fetch { .. } => Some("fetch"),
        Command::Shell { .. } => Some("shell"),
        Command::CheckRepro { .. } => Some("check-repro"),
        Command::Bootstrap { .. } => Some("bootstrap"),
        Command::Stage { .. } => Some("stage"),
        Command::Seed { .. } => Some("seed"),
        Command::Gc { .. } => Some("gc"),
    }
}

/// Takes the lock of `root` for `command`, sharing it when [`LOCK_ENV`]
/// holds the token of the run that started this one.
fn lock(root: &BuildRoot, command: &str) -> Result<RootLock, Failure> {
    let inherited = std::env::var(LOCK_ENV).ok();
    root.lock(command, inherited.as_deref())
        .map_err(|e| match e.code() {
            Some("B032") => Failure::Busy(e),
            _ => Failure::Build(e),
        })
}

/// The build root: the flag, `$LAFT_BUILD_ROOT`, or `laft-build` in the
/// user's data directory, made absolute against the working directory.
fn build_root(flag: Option<PathBuf>) -> Result<PathBuf, Failure> {
    if let Some(path) = flag {
        return absolute(&path);
    }
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let path = if let Some(path) = var("LAFT_BUILD_ROOT") {
        PathBuf::from(path)
    } else if let Some(data) = var("XDG_DATA_HOME") {
        PathBuf::from(data).join("laft-build")
    } else if let Some(home) = var("HOME") {
        PathBuf::from(home).join(".local/share/laft-build")
    } else {
        return Err(Failure::Usage("no build root: pass --root DIR".into()));
    };
    absolute(&path)
}

/// The fixed and preferred option values the `--set`, `--option` and
/// `--prefer` arguments give, as the views a build resolves with them:
/// every `--set` and `--option` value is fixed, so that the views hold
/// the features the user asked for, and every `--prefer` value steers
/// the choice only.
fn option_values(
    set: &BTreeMap<Name, BTreeMap<String, OptionValue>>,
    option: &BTreeMap<Name, BTreeMap<String, OptionValue>>,
    prefer: &BTreeMap<Name, BTreeMap<String, OptionValue>>,
) -> OptionContext {
    let mut out = OptionContext::new();
    let mut fixed = |package: &Name, values: &BTreeMap<String, OptionValue>, origin: &str| {
        let entry = out.entry(package.clone()).or_default();
        for (opt, value) in values {
            entry.fixed.insert(
                opt.clone(),
                FixedValue {
                    value: value.clone(),
                    origin: origin.to_owned(),
                },
            );
        }
    };
    for (package, values) in set {
        fixed(package, values, "--set");
    }
    for (package, values) in option {
        fixed(package, values, "--option");
    }
    for (package, values) in prefer {
        out.entry(package.clone())
            .or_default()
            .preferred
            .extend(values.clone());
    }
    out
}

/// The option values the `--set` and `--prefer` arguments give, by
/// package name. The name may contain dots, so the split takes the last
/// one; option names cannot.
fn sets(
    flag: &str,
    texts: &[String],
) -> Result<BTreeMap<Name, BTreeMap<String, OptionValue>>, Failure> {
    let mut out: BTreeMap<Name, BTreeMap<String, OptionValue>> = BTreeMap::new();
    for text in texts {
        let bad = |reason: String| Failure::Usage(format!("{flag} {text}: {reason}"));
        let Some((left, value)) = text.split_once('=') else {
            return Err(bad("expected PKG.OPTION=VALUE".into()));
        };
        let Some((package, option)) = left.rsplit_once('.') else {
            return Err(bad("expected PKG.OPTION=VALUE".into()));
        };
        let package: Name = package
            .parse()
            .map_err(|e| bad(format!("the package is not a name: {e}")))?;
        let value: OptionValue = value
            .parse()
            .map_err(|e| bad(format!("the value is not a bool or a tag: {e}")))?;
        out.entry(package)
            .or_default()
            .insert(option.to_owned(), value);
    }
    Ok(out)
}

/// Refuses a `--set` or `--prefer` package that no repository defines,
/// which would otherwise silently change nothing.
fn check_packages(
    repos: &Repos,
    values: &BTreeMap<Name, BTreeMap<String, OptionValue>>,
) -> Result<(), Failure> {
    for package in values.keys() {
        if !repos.packages().any(|known| known == package) {
            return Err(Failure::Usage(format!(
                "no recipe repository defines package {package}",
            )));
        }
    }
    Ok(())
}

/// A leading package name followed by `=` names the recipe root.
fn recipe_root(path: PathBuf) -> Result<(PathBuf, Option<Name>), Failure> {
    let bytes = path.as_os_str().as_bytes();
    if let Some(at) = bytes.iter().position(|b| *b == b'=')
        && let Ok(text) = std::str::from_utf8(&bytes[..at])
        && let Ok(name) = text.parse()
    {
        let dir = &bytes[at + 1..];
        if dir.is_empty() {
            return Err(Failure::Usage(format!(
                "--recipes {name}= needs a directory"
            )));
        }
        return Ok((PathBuf::from(std::ffi::OsStr::from_bytes(dir)), Some(name)));
    }
    Ok((path, None))
}

/// The recipes `texts` name, each `<name>` for every variant it builds or
/// `<name>:<variant>` for one. Without any, every package's recipes.
fn recipes(cx: &Context, texts: &[String]) -> Result<Vec<Recipe>, Failure> {
    let wanted: Vec<(String, Option<PkgRef>)> = if texts.is_empty() {
        cx.repos.packages().map(|n| (n.to_string(), None)).collect()
    } else {
        texts
            .iter()
            .map(|t| {
                let r: PkgRef = t
                    .parse()
                    .map_err(|e| Failure::Usage(format!("{t} is not a package: {e}")))?;
                let name = r.name().to_string();
                Ok((name, t.contains(':').then_some(r)))
            })
            .collect::<Result<_, Failure>>()?
    };
    let mut out: Vec<Recipe> = Vec::new();
    let mut seen: BTreeSet<(String, Variant)> = BTreeSet::new();
    for (name, variant) in wanted {
        let parsed = name
            .parse()
            .map_err(|e| Failure::Usage(format!("{name}: {e}")))?;
        let values = cx.set.get(&parsed).cloned().unwrap_or_default();
        let evaluation = cx
            .repos
            .evaluate_with(&parsed, &values)
            .map_err(|e| Failure::Usage(e.to_string()))?;
        let mut found: Vec<Recipe> = evaluation
            .recipes
            .into_iter()
            .filter(|r| variant.as_ref().is_none_or(|v| v.variant() == r.variant))
            .collect();
        if found.is_empty() && variant.is_some() {
            return Err(Failure::Usage(format!(
                "{name} does not build the variant you asked for"
            )));
        }
        found.retain(|r| seen.insert((r.name.to_string(), r.variant)));
        out.append(&mut found);
    }
    Ok(out)
}

fn items(cx: &Context, texts: &[String]) -> Result<BTreeSet<Item>, Failure> {
    if texts.is_empty() {
        return Ok(BTreeSet::new());
    }
    Ok(recipes(cx, texts)?.iter().map(Item::of).collect())
}

fn builder<'a>(cx: &'a Context, mode: Mode, options: Option<&BuildOptions>) -> Builder<'a> {
    let mut builder = Builder::new(&cx.repos, &cx.cache, &cx.root, mode);
    builder.options.values = option_values(&cx.set, &cx.option, &cx.prefer);
    builder.dep_options = cx.dep_options;
    if let Some(options) = options {
        builder.check = !options.no_check;
        if let Some(jobs) = options.jobs {
            builder.jobs = jobs;
        }
        if let Some(workers) = options.workers {
            builder.workers = usize::try_from(workers).unwrap_or(usize::MAX);
        }
        builder.timeout = Duration::from_secs(options.timeout_hours * 3600);
        builder.mirrors = options.mirrors.clone();
    }
    builder
}

/// Fails with `B031` when the build root has less than 10 GiB free.
fn check_space(root: &Path) -> Result<(), Failure> {
    fs::create_dir_all(root)
        .map_err(|e| Failure::Environment(format!("{}: {e}", root.display())))?;
    let stat = rustix::fs::statvfs(root)
        .map_err(|e| Failure::Environment(format!("{}: {e}", root.display())))?;
    let free = stat.f_bavail.saturating_mul(stat.f_frsize);
    if free < MIN_FREE_BYTES {
        return Err(Failure::Environment(format!(
            "error[B031]: {} has {} MiB free, but builds need 10 GiB",
            root.display(),
            free >> 20
        )));
    }
    Ok(())
}

fn eval(cx: &Context, package: &str) -> Result<(), Failure> {
    let recipes = recipes(cx, &[package.to_owned()])?;
    if cx.json {
        let value = serde_json::to_value(&recipes).map_err(|e| Failure::Usage(e.to_string()))?;
        say(value);
        return Ok(());
    }
    for recipe in recipes {
        let label = if cx
            .repos
            .repos_with(&recipe.name)
            .any(|repo| repo.replace.contains(&recipe.name))
        {
            recipe
                .repos
                .last()
                .map(|repo| format!(" (replaced by {repo})"))
        } else {
            recipe
                .repos
                .first()
                .filter(|repo| {
                    cx.repos
                        .repos()
                        .first()
                        .is_some_and(|base| base.name != **repo)
                })
                .map(|repo| format!(" (added by {repo})"))
        };
        say(format_args!(
            "{} {}-r{}{label}\nplan hash: {}",
            Item::of(&recipe),
            recipe.version,
            recipe.rev,
            recipe.plan_hash(),
            label = label.as_deref().unwrap_or_default()
        ));
        say("\n## environment");
        for (key, value) in &recipe.env {
            say(format_args!("{key}={value}"));
        }
        for (name, script) in recipe.phases.iter() {
            if let Some(script) = script {
                say(format_args!("\n## {name}\n{}", script.trim_end()));
            }
        }
        say("");
    }
    Ok(())
}

fn overlay_identities(
    values: &[String],
) -> Result<BTreeMap<Name, Option<laft_core::OverlayIdentity>>, Failure> {
    let mut evidence = BTreeMap::new();
    for value in values {
        let invalid = || Failure::Usage("--overlay-identity needs NAME=JSON".into());
        let (name, identity) = value.split_once('=').ok_or_else(invalid)?;
        let name = name.parse::<Name>().map_err(|_| invalid())?;
        let identity = serde_json::from_str(identity).map_err(|_| invalid())?;
        if evidence.insert(name.clone(), identity).is_some() {
            return Err(Failure::Usage(format!(
                "duplicate overlay identity for {name}"
            )));
        }
    }
    Ok(evidence)
}

fn store_admission(planning: &Planning) -> Result<StoreAdmission, Failure> {
    let Some(path) = &planning.store_admission else {
        return Ok(StoreAdmission::default());
    };
    const LIMIT: u64 = 4 << 20;
    let failure = |error: &dyn fmt::Display| {
        Failure::Usage(format!("--store-admission {}: {error}", path.display()))
    };
    let bytes = laft_store::read_regular(path, LIMIT).map_err(|e| failure(&e))?;
    if bytes.len() as u64 > LIMIT {
        return Err(failure(&"the store admission record exceeds 4 MiB"));
    }
    StoreAdmission::from_json(&bytes).map_err(|e| failure(&e))
}

fn dependency_options(path: &Path) -> Result<BTreeMap<Name, Vec<OptionDecl>>, Failure> {
    const LIMIT: u64 = 4 << 20;
    let failure = |error: &dyn fmt::Display| {
        Failure::Usage(format!("--dependency-options {}: {error}", path.display()))
    };
    let bytes = laft_store::read_regular(path, LIMIT).map_err(|e| failure(&e))?;
    if bytes.len() as u64 > LIMIT {
        return Err(failure(&"the dependency options record exceeds 4 MiB"));
    }
    serde_json::from_slice(&bytes).map_err(|e| failure(&e))
}

fn plan(cx: &Context, packages: &[String], planning: &Planning) -> Result<(), Failure> {
    let admission = store_admission(planning)?;
    let recipes = recipes(cx, packages)?;
    let mut builder = builder(cx, Mode::Store, None);
    builder.admission = admission;
    let forced = if planning.rebuild {
        recipes.iter().map(Item::of).collect()
    } else {
        BTreeSet::new()
    };
    let use_published = items(cx, &planning.use_published)?;
    let (_, schedule) = builder
        .plan(recipes, &cx.root.db(), &forced, &use_published)
        .map_err(plan_failure)?;
    let planned = schedule.planned();
    if cx.json {
        let list: Vec<Value> = planned
            .iter()
            .map(|(item, triggers)| {
                json!({
                    "item": item.to_string(),
                    "triggers": triggers.iter().map(ToString::to_string).collect::<Vec<_>>(),
                })
            })
            .collect();
        say(json!({ "build": list }));
    } else if planned.is_empty() {
        say("up to date");
    } else {
        for (item, triggers) in planned {
            let triggers: Vec<String> = triggers.iter().map(ToString::to_string).collect();
            say(format_args!("{item}  {}", triggers.join(", ")));
        }
    }
    Ok(())
}

/// A problem found while planning is an error in the recipes, not a
/// failed build.
fn plan_failure(error: BuildError) -> Failure {
    match error {
        BuildError::Problem(problem) => Failure::Usage(problem.to_string()),
        other => other.into(),
    }
}

fn build(
    cx: &Context,
    packages: &[String],
    planning: &Planning,
    options: &BuildOptions,
    keep_work: bool,
    shell_on_failure: bool,
) -> Result<(), Failure> {
    let admission = store_admission(planning)?;
    check_space(cx.root.path())?;
    let recipes = recipes(cx, packages)?;
    let mut builder = builder(cx, Mode::Store, Some(options));
    builder.admission = admission;
    builder.keep_work = keep_work;
    builder.share_jobs()?;
    let forced = if planning.rebuild {
        recipes.iter().map(Item::of).collect()
    } else {
        BTreeSet::new()
    };
    let use_published = items(cx, &planning.use_published)?;
    let db = cx.root.db();
    let (graph, mut schedule) = builder
        .plan(recipes, &db, &forced, &use_published)
        .map_err(plan_failure)?;
    if schedule.planned().is_empty() {
        if cx.json {
            say(json!({ "built": [] }));
        } else {
            say("up to date");
        }
        return Ok(());
    }
    let report = std::sync::Mutex::new(Vec::new());
    let result = builder.run(&graph, &mut schedule, &db, &|event| match event {
        Event::Start { item, triggers } => {
            let triggers: Vec<String> = triggers.iter().map(ToString::to_string).collect();
            eprintln!("building {item} ({})", triggers.join(", "));
        }
        Event::Waiting { needed, available } => {
            eprintln!(
                "waiting for memory: {} MiB available, {} MiB needed",
                available >> 20,
                needed >> 20
            );
        }
        Event::Done {
            item,
            outcome,
            cutoff,
        } => {
            for warning in &outcome.warnings {
                eprintln!("{item}: {warning}");
            }
            let changes = match cutoff {
                Cutoff::Unchanged => "outputs unchanged".to_owned(),
                Cutoff::Changed(dirtied) if dirtied.is_empty() => "outputs changed".to_owned(),
                Cutoff::Changed(dirtied) => {
                    let dirtied: Vec<String> = dirtied
                        .iter()
                        .map(|d| format!("{} ({}: {})", d.item, d.trigger, d.reason))
                        .collect();
                    format!("outputs changed, now stale: {}", dirtied.join(", "))
                }
            };
            eprintln!("built {item}: {changes}");
            report
                .lock()
                .expect("the report cannot be poisoned")
                .push(json!({
                    "item": item.to_string(),
                    "packages": outcome.stored.files,
                    "buildinfo": outcome.stored.buildinfo,
                    "unchanged": matches!(cutoff, Cutoff::Unchanged),
                }));
            if !cx.json {
                for file in &outcome.stored.files {
                    say(cx.root.out().join(file).display());
                }
            }
        }
    });
    if let Err(failed) = result {
        if shell_on_failure
            && let Some(item) = &failed.item
            && let Some(recipe) = graph.recipe(item)
        {
            eprintln!("laft-build: {}", failed.error);
            let key = builder
                .key_inputs(recipe)
                .ok()
                .map(|inputs| inputs.build_key())
                .filter(|key| builder.work_dir(key).is_dir());
            if let Some(key) = key {
                eprintln!("opening a shell in the sandbox of {item}; exit it to continue");
                let exec = builder.executor(recipe, &key);
                let shell = exec.interactive(&builder.environment(recipe, &exec));
                if let Err(shell) = shell {
                    eprintln!("laft-build: cannot open the shell: {shell}");
                }
            } else {
                eprintln!(
                    "laft-build: {item} failed before its working tree existed, so no shell opens"
                );
            }
        }
        return Err((*failed.error).into());
    }
    let report = report.into_inner().expect("the report cannot be poisoned");
    if cx.json {
        say(json!({ "built": report }));
    }
    Ok(())
}

fn fetch(cx: &Context, packages: &[String], mirrors: Vec<String>) -> Result<(), Failure> {
    let mut builder = builder(cx, Mode::Store, None);
    builder.mirrors = mirrors;
    let mut files = Vec::new();
    for recipe in recipes(cx, packages)? {
        for path in builder.fetch(&recipe)? {
            files.push(path.display().to_string());
        }
    }
    if cx.json {
        say(json!({ "sources": files }));
    } else {
        files.iter().for_each(say);
    }
    Ok(())
}

fn shell(
    cx: &Context,
    package: &str,
    after: Option<&str>,
    options: &BuildOptions,
) -> Result<(), Failure> {
    let recipe = one(recipes(cx, &[package.to_owned()])?, package)?;
    let builder = builder(cx, Mode::Store, Some(options));
    let key = builder.key_inputs(&recipe)?.build_key();
    let session = builder.session(&recipe, &key, None)?;
    if let Some(after) = after {
        builder.phases(&session, &recipe, Some(after))?;
    }
    eprintln!("working tree: {}", session.dir().display());
    session.exec().interactive(session.env())?;
    Ok(())
}

fn one(mut recipes: Vec<Recipe>, package: &str) -> Result<Recipe, Failure> {
    match recipes.len() {
        0 => Err(Failure::Usage(format!(
            "{package} builds nothing on this architecture"
        ))),
        1 => Ok(recipes.remove(0)),
        _ => Err(Failure::Usage(format!(
            "{package} builds several variants: name one, for example {package}:static"
        ))),
    }
}

fn repro(cx: &Context, packages: &[String]) -> Result<(), Failure> {
    check_space(cx.root.path())?;
    let db = cx.root.db();
    let base = cx.root.path().join("repro");
    let (mut same, mut differ, mut failed) = (0, Vec::new(), Vec::new());
    let mut results = Vec::new();
    for recipe in recipes(cx, packages)? {
        let item = Item::of(&recipe);
        let Some(previous) = db.latest(&item)? else {
            if !packages.is_empty() {
                let error = format!("error[B060]: {item} has no successful build to check");
                say(format_args!("{error}"));
                results.push(json!({ "item": item.to_string(), "error": error }));
                failed.push(item.to_string());
            }
            continue;
        };
        let buildinfo = fs::read(cx.root.out().join(&previous.buildinfo))
            .ok()
            .and_then(|b| Buildinfo::from_json(&b).ok());
        let jobs = buildinfo.as_ref().map_or(2, |b| b.host.jobs);
        let mut second = builder(cx, Mode::Store, None);
        second.pinned_view = buildinfo.map(|b| b.build_view.iter().map(|p| p.id).collect());
        second.work = base.join("work");
        second.out = base.join("out");
        second.logs = base.join("logs");
        second.jobs = (jobs / 2).max(1);
        second.check = false;
        second.add_to_store = false;
        eprintln!("checking {item}");
        let report = match check_repro(&second, &recipe, &previous, &cx.root.out()) {
            Ok(report) => report,
            Err(error) => {
                say(format_args!("{item}: rebuild failed: {error}"));
                results.push(json!({ "item": item.to_string(), "error": error.to_string() }));
                failed.push(item.to_string());
                continue;
            }
        };
        record_repro(&db, &item, &report)?;
        if report.reproducible {
            same += 1;
            say(format_args!("{item}: reproducible"));
        } else {
            differ.push(item.to_string());
            say(format_args!("{item}: not reproducible"));
            for file in &report.differing_packages {
                say(format_args!("  {file} differs"));
            }
            for file in &report.differing_files {
                say(format_args!(
                    "  {} {}: {} / {}",
                    file.package,
                    file.path,
                    file.first.as_deref().unwrap_or("missing"),
                    file.second.as_deref().unwrap_or("missing")
                ));
            }
        }
        let value = serde_json::to_value(&report).map_err(|e| Failure::Usage(e.to_string()))?;
        results.push(json!({ "item": item.to_string(), "report": value }));
    }
    let checked = same + differ.len() + failed.len();
    if cx.json {
        say(json!({ "repro": results }));
    } else {
        say(format_args!("{same} of {checked} reproducible"));
    }
    if differ.is_empty() && failed.is_empty() {
        return Ok(());
    }
    let mut parts = Vec::new();
    if !differ.is_empty() {
        parts.push(format!("not reproducible: {}", differ.join(", ")));
    }
    if !failed.is_empty() {
        parts.push(format!("not checked: {}", failed.join(", ")));
    }
    Err(Failure::Build(BuildError::problem(
        "B061",
        parts.join("\n"),
    )))
}

fn lint(cx: &Context, packages: &[String]) -> Result<(), Failure> {
    let names: Vec<String> = if packages.is_empty() {
        cx.repos.packages().map(ToString::to_string).collect()
    } else {
        packages.to_vec()
    };
    let mut failed = false;
    let mut results = Vec::new();
    for name in names {
        let parsed = name
            .parse()
            .map_err(|e| Failure::Usage(format!("{name}: {e}")))?;
        let (ok, text) = match cx.repos.evaluate(&parsed) {
            Ok(evaluation) => (true, evaluation.warnings.to_string()),
            Err(e) => (false, e.to_string()),
        };
        failed |= !ok;
        if !cx.json && !text.trim().is_empty() {
            eprintln!("{name}:\n{}", text.trim_end());
        }
        results.push(json!({ "package": name, "ok": ok, "messages": text }));
    }
    if cx.json {
        say(json!({ "lint": results }));
    }
    if failed {
        return Err(Failure::Usage("some recipes have errors".into()));
    }
    Ok(())
}

/// Where `bootstrap` puts what it builds.
enum Target {
    /// Package files in the output directory.
    Packages,
    /// Installed straight into this directory, without packages.
    Install(PathBuf),
    /// Package files, unpacked into this directory too.
    Unpack(PathBuf),
}

impl Target {
    /// The target of the `--install` and `--unpack` flags, which never come
    /// together, with the directory made absolute.
    fn new(install: Option<PathBuf>, unpack: Option<PathBuf>) -> Result<Self, Failure> {
        Ok(match (install, unpack) {
            (Some(dir), _) => Self::Install(absolute(&dir)?),
            (None, Some(dir)) => Self::Unpack(absolute(&dir)?),
            (None, None) => Self::Packages,
        })
    }
}

fn bootstrap(
    cx: &Context,
    root: &Path,
    target: Target,
    search: Vec<PathBuf>,
    dry_run: bool,
    options: &BuildOptions,
    packages: &[String],
) -> Result<(), Failure> {
    if !dry_run {
        check_space(cx.root.path())?;
    }
    let search = search
        .iter()
        .map(|d| absolute(d))
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(dir) = search.iter().find(|d| d.to_string_lossy().contains(':')) {
        return Err(Failure::Usage(format!(
            "{} contains a colon, which PATH cannot hold",
            dir.display()
        )));
    }
    let mut builder = builder(cx, Mode::Bootstrap(absolute(root)?), Some(options));
    builder.check = false;
    builder.search = search;
    let db = cx.root.db();
    let mut report = Vec::new();
    for text in packages {
        for recipe in recipes(cx, std::slice::from_ref(text))? {
            let item = Item::of(&recipe);
            let inputs = builder.key_inputs(&recipe)?;
            let key = inputs.build_key();
            let state = match &target {
                Target::Install(dest) | Target::Unpack(dest)
                    if laft_build::installed(dest, &item)? == Some(key) =>
                {
                    "up to date"
                }
                Target::Packages if db.find(&key)?.is_some() => "up to date",
                Target::Install(_) if dry_run => "would install",
                Target::Unpack(_) if dry_run => "would build and unpack",
                Target::Packages if dry_run => "would build",
                Target::Install(dest) => {
                    eprintln!("installing {item} into {}", dest.display());
                    builder.install(&recipe, &inputs, dest)?;
                    "installed"
                }
                Target::Unpack(dest) => {
                    eprintln!("building {item} and unpacking it into {}", dest.display());
                    let outcome = builder.build_into(&recipe, &inputs, dest)?;
                    record(&db, &item, &outcome)?;
                    "built and unpacked"
                }
                Target::Packages => {
                    eprintln!("building {item} in bootstrap mode");
                    let outcome = builder.build(&recipe, &inputs, None)?;
                    record(&db, &item, &outcome)?;
                    "built"
                }
            };
            if !cx.json {
                say(format_args!("{item}: {state}"));
            }
            report.push(json!({ "item": item.to_string(), "state": state }));
        }
    }
    if cx.json {
        say(json!({ "bootstrap": report }));
    }
    Ok(())
}

/// Records `outcome` in `db` and reports its warnings.
fn record(db: &Db, item: &Item, outcome: &Outcome) -> Result<(), Failure> {
    db.record(&outcome.stored)?;
    for warning in &outcome.warnings {
        eprintln!("{item}: {warning}");
    }
    Ok(())
}

fn seed(root: &BuildRoot, files: &[PathBuf], json: bool) -> Result<(), Failure> {
    let mut report = Vec::new();
    for file in files {
        let entry = laft_build::seed(root, file)?;
        if !json {
            say(format_args!("{}: {entry}", file.display()));
        }
        report.push(json!({ "file": file.display().to_string(), "entry": entry }));
    }
    if json {
        say(json!({ "seeded": report }));
    }
    Ok(())
}

/// Prints the host interface `name`, or installs every interface into
/// the `stav/hosts` directory of the user's data directory.
fn interface(name: Option<&str>, install: bool) -> Result<(), Failure> {
    let interfaces = laft_build::interfaces().map_err(|e| Failure::Usage(e.to_string()))?;
    if install {
        let dir = hosts_dir()
            .ok_or_else(|| Failure::Usage("no data directory: set XDG_DATA_HOME or HOME".into()))?;
        for (name, text) in &interfaces {
            let path = dir.join(format!("{name}.stav"));
            write_atomically(&path, text).map_err(|e| {
                Failure::Environment(format!("cannot write {}: {e}", path.display()))
            })?;
            say(path.display());
        }
        return Ok(());
    }
    let name = name.unwrap_or_default();
    let (_, text) = interfaces.iter().find(|(n, _)| *n == name).ok_or_else(|| {
        let names: Vec<&str> = interfaces.iter().map(|(n, _)| *n).collect();
        Failure::Usage(format!(
            "no interface {name}: the interfaces are {}",
            names.join(", ")
        ))
    })?;
    let _ = io::stdout().lock().write_all(text.as_bytes());
    Ok(())
}

/// The directory into which the user installs host interfaces.
fn hosts_dir() -> Option<PathBuf> {
    let var = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let data = var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share")))?;
    Some(data.join("stav/hosts"))
}

/// Writes `text` to `path` through a temporary file beside it, so that a
/// reader sees the old file or the new one.
fn write_atomically(path: &Path, text: &str) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let temporary = dir.join(format!(
        ".{}.{}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path)
}

/// Prints the packages whose store ids differ between the roots, one line
/// each, and nothing for the packages the roots agree on. With `--json`,
/// the differences go to standard output as a JSON array.
fn compare(first: &Path, second: &Path, json: bool) -> Result<(), Failure> {
    let differences =
        laft_build::compare_roots(first, second).map_err(|e| Failure::Usage(e.to_string()))?;
    let mut report = Vec::new();
    for difference in differences {
        let identity = format!("{}.{}", difference.identity, difference.identity.arch);
        let (a, b) = (difference.first, difference.second);
        if json {
            report.push(json!({
                "package": identity,
                "first": a.map(|id| id.to_string()),
                "second": b.map(|id| id.to_string()),
            }));
            continue;
        }
        match (a, b) {
            (Some(a), Some(b)) => say(format_args!("{identity} differs: {a} {b}")),
            (Some(a), None) => say(format_args!("{identity} only in {}: {a}", first.display())),
            (None, Some(b)) => say(format_args!("{identity} only in {}: {b}", second.display())),
            (None, None) => {}
        }
    }
    if json {
        say(json!({ "compared": report }));
    }
    Ok(())
}

/// How `stage` runs, besides the options of builds.
struct StageArgs {
    min_free_gib: u64,
    dry_run: bool,
    rebuild: bool,
    /// The fixed option values `--set` gave, by package name.
    set: BTreeMap<Name, BTreeMap<String, OptionValue>>,
    /// The fixed option values `--option` gave, by package name.
    option: BTreeMap<Name, BTreeMap<String, OptionValue>>,
    /// The preferred option values `--prefer` gave, by package name.
    prefer: BTreeMap<Name, BTreeMap<String, OptionValue>>,
}

fn stage(
    build_root: &BuildRoot,
    file: &Path,
    root: Option<PathBuf>,
    run: &StageArgs,
    options: &BuildOptions,
    lock: Option<String>,
    json: bool,
) -> Result<(), Failure> {
    let dry_run = run.dry_run;
    let stage = Stage::load(file).map_err(|e| Failure::Usage(e.to_string()))?;
    if !dry_run {
        check_space(build_root.path())?;
    }
    let repos = Repos::open(&[&stage.recipes]).map_err(|e| Failure::Usage(e.to_string()))?;
    check_packages(&repos, &run.set)?;
    let cache = SourceCache::new(
        build_root.sources(),
        Fetcher::new(Config::new(build_root.cache())),
    );
    let laft_build = std::env::current_exe()
        .map_err(|e| Failure::Environment(format!("cannot find laft-build itself: {e}")))?;
    let options = StageOptions {
        root: root.as_deref().map(absolute).transpose()?,
        check: !options.no_check,
        jobs: options.jobs.unwrap_or_else(|| {
            std::thread::available_parallelism().map_or(1, |n| u32::try_from(n.get()).unwrap_or(1))
        }),
        workers: options
            .workers
            .map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX)),
        timeout: Duration::from_secs(options.timeout_hours * 3600),
        min_available: run.min_free_gib << 30,
        dry_run,
        rebuild: run.rebuild,
        laft_build,
        mirrors: options.mirrors.clone(),
        lock,
        options: ViewOptions {
            values: option_values(&run.set, &run.option, &run.prefer),
            declarations: BTreeMap::new(),
        },
    };
    let report = std::sync::Mutex::new(Vec::new());
    let result = run_stage(
        &stage,
        &repos,
        &cache,
        build_root,
        &options,
        &|event| match event {
            StageEvent::Start { step, what } => eprintln!("{step}: {what}: starting"),
            StageEvent::Waiting { available, needed } => eprintln!(
                "waiting for memory: {} MiB available, {} MiB needed",
                available >> 20,
                needed >> 20
            ),
            StageEvent::Finished {
                step,
                what,
                state,
                elapsed,
            } => {
                if !json {
                    say(format_args!(
                        "{step}: {what}: {} ({}s)",
                        state.as_str(),
                        elapsed.as_secs()
                    ));
                }
                report
                    .lock()
                    .expect("the report cannot be poisoned")
                    .push(json!({
                        "step": step,
                        "what": what,
                        "state": state.as_str(),
                        "seconds": elapsed.as_secs(),
                    }));
            }
        },
    );
    if json {
        say(json!({
            "stage": stage.name,
            "steps": report.into_inner().expect("the report cannot be poisoned"),
        }));
    }
    result.map_err(|e| match e.code() {
        Some("R060") => Failure::Usage(e.to_string()),
        _ => Failure::from(e),
    })
}

/// `path` made absolute against the working directory, because builds
/// run their phases in other directories.
fn absolute(path: &Path) -> Result<PathBuf, Failure> {
    std::path::absolute(path).map_err(|e| Failure::Usage(format!("{}: {e}", path.display())))
}

fn gc(root: &BuildRoot, sources_older_than: Option<u64>) -> Result<(), Failure> {
    let remove = |path: &Path| -> Result<(), Failure> {
        remove_tree(path).map_err(|e| Failure::Environment(format!("{}: {e}", path.display())))
    };
    for dir in ["work", "out", "logs"]
        .iter()
        .map(|d| root.path().join("repro").join(d))
        .chain([root.work(), root.tmp()])
    {
        remove(&dir)?;
    }
    let mut removed = 0;
    if let Some(days) = sources_older_than {
        let limit = SystemTime::now()
            .checked_sub(Duration::from_secs(days * 86_400))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let dir = root.sources().join("sha256");
        for item in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let used = item
                .metadata()
                .and_then(|m| m.accessed().or_else(|_| m.modified()))
                .unwrap_or(SystemTime::now());
            if used < limit {
                remove(&item.path())?;
                removed += 1;
            }
        }
    }
    say(format_args!(
        "removed working trees and reproducibility check outputs{}",
        if sources_older_than.is_some() {
            format!(" and {removed} sources")
        } else {
            String::new()
        }
    ));
    Ok(())
}

/// Removes a file or a tree whose directories may be read-only.
fn remove_tree(path: &Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    if !metadata.is_dir() {
        return fs::remove_file(path);
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    for item in fs::read_dir(path)? {
        remove_tree(&item?.path())?;
    }
    fs::remove_dir(path)
}
