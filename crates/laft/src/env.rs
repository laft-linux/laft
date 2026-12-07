//! What every command works with: the root, the configuration, the lock,
//! the repository indexes and the generations.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use laft_config::{Discovery, IndexOptions, LoadOptions, Loaded, PkgError, Repo, SystemConfig};
use laft_core::{Blake3Hash, Name, PkgRef, Timestamp};
use laft_fetch::{Config as FetchConfig, Fetcher, Mirrors, Source, SyncRequest};
use laft_index::{AcceptedIndex, Index, IndexRecord, IndexState, MAX_INDEX_SIZE, Records};
use laft_pkg::Arch;
use laft_store::{Error as StoreError, Lock, Root};
use serde_json::json;

use crate::cli::Global;
use crate::failure::{Failure, exit};
use crate::overlays::{self, Overlay, Selection};
use crate::ui::{self, Ui};

/// How old an index may be before a command that writes syncs it again.
const STALE: Duration = Duration::from_secs(3600);

/// The architecture this build of Laft runs on.
pub(crate) const ARCH: Arch = Arch::X86_64V3;

/// The command's environment.
#[derive(Debug, Clone)]
pub(crate) struct Env {
    /// How to talk to the user.
    pub(crate) ui: Ui,
    /// The root of the system the command works on.
    pub(crate) root: Root,
    /// The supplied root prefix, before resolving symlinks, for recorded paths.
    pub(crate) lexical_root: PathBuf,
    /// Whether `--root` was given, so that nothing is activated live.
    pub(crate) offline_root: bool,
    /// The configuration entry file.
    pub(crate) config: PathBuf,
    /// The configuration trust policy for this invocation.
    pub(crate) load_options: LoadOptions,
    /// Whether the network must not be used.
    pub(crate) offline: bool,
    /// Whether a busy lock fails instead of being waited for.
    pub(crate) no_wait: bool,
}

/// When repository indexes are synced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SyncMode {
    /// Only the cached indexes are used.
    Cached,
    /// Indexes older than an hour are synced.
    IfStale,
    /// Every index is synced.
    Always,
}

/// The cached index a state record pins, when its file still matches.
fn cached_index(path: &Path, record: &IndexRecord) -> Option<Index> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_INDEX_SIZE + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_INDEX_SIZE {
        return None;
    }
    let Some(hash) = &record.blake3 else {
        return None;
    };
    if Blake3Hash::of(&bytes) != *hash {
        return None;
    }
    Index::decode(&bytes).ok()
}

/// The option declarations and profile values of the synced indexes, as
/// the resolver ranks repositories: the highest priority wins, and the
/// first name breaks a tie.
pub(crate) fn options_of(indexes: &[RepoIndex]) -> IndexOptions {
    let mut ranked: Vec<&RepoIndex> = indexes.iter().collect();
    ranked.sort_by(|a, b| {
        b.repo
            .priority
            .cmp(&a.repo.priority)
            .then(a.name.cmp(&b.name))
    });
    let mut out = IndexOptions::default();
    for repo in ranked {
        for (name, decls) in &repo.accepted.index.options {
            out.options
                .entry(name.clone())
                .or_insert_with(|| decls.clone());
        }
        if let Some(profile) = &repo.accepted.index.profile {
            for (name, values) in &profile.values {
                out.profile
                    .entry(name.clone())
                    .or_insert_with(|| values.clone());
            }
        }
    }
    out
}

/// The accepted index of one enabled repository.
#[derive(Debug)]
pub(crate) struct RepoIndex {
    /// Whether this comes from the system's implicit local index, not a configured repository.
    pub(crate) implicit_local: bool,
    /// The repository name.
    pub(crate) name: Name,
    /// Its configuration.
    pub(crate) repo: Repo,
    /// The accepted index.
    pub(crate) accepted: AcceptedIndex,
    /// The URLs to download packages from, best first.
    pub(crate) mirrors: Mirrors,
    /// When the index was last synced, if known.
    pub(crate) synced: Option<SystemTime>,
}

impl Env {
    /// The environment of `global`.
    pub(crate) fn new(global: &Global) -> Self {
        let ui = Ui::new(global);
        let root_dir = global.root.clone().unwrap_or_else(|| PathBuf::from("/"));
        let config = global
            .config
            .clone()
            .or_else(|| {
                std::env::var_os("LAFT_CONFIG")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
            .unwrap_or_else(|| root_dir.join("etc/laft/system.stav"));
        let config = std::path::absolute(&config).unwrap_or(config);
        let lexical_root = std::path::absolute(&root_dir).unwrap_or_else(|_| root_dir.clone());
        let root_dir = fs::canonicalize(&root_dir).unwrap_or(root_dir);
        let numeric_ids = root_dir != Path::new("/");
        Self {
            ui,
            root: Root::new(root_dir),
            lexical_root,
            offline_root: global.root.is_some(),
            config,
            load_options: LoadOptions {
                numeric_ids,
                ..LoadOptions::default()
            },
            offline: global.offline,
            no_wait: global.no_wait,
        }
    }

    /// The path of `path`, absolute on the system, below the root.
    pub(crate) fn path(&self, path: &str) -> PathBuf {
        self.root.path().join(path.trim_start_matches('/'))
    }

    /// Whether this process may write to the system: as root, or below a
    /// root given with `--root`.
    pub(crate) fn can_write(&self) -> bool {
        self.offline_root || rustix::process::geteuid().is_root()
    }

    /// Fails unless this process may write to the system.
    pub(crate) fn require_write(&self, command: &str) -> Result<(), Failure> {
        if self.can_write() {
            Ok(())
        } else {
            Err(Failure::needs_root(command))
        }
    }

    /// Takes the transaction lock for `command`, waiting for it unless
    /// `--no-wait` was given, and finishes interrupted transactions.
    pub(crate) fn lock(&self, command: &str) -> Result<Lock, Failure> {
        self.require_write(command)?;
        let lock = match self.root.try_lock(command) {
            Ok(lock) => lock,
            Err(StoreError::Busy(holder)) => {
                let who = holder.map_or_else(
                    || "another process".to_owned(),
                    |h| {
                        format!(
                            "pid {} (laft {}, started {} ago)",
                            h.pid,
                            h.command,
                            ui::age(h.started, Timestamp::now())
                        )
                    },
                );
                if self.no_wait {
                    return Err(Failure::new(
                        exit::BUSY,
                        format!("the lock is held by {who}"),
                    ));
                }
                self.ui.note(format!("waiting for lock held by {who}"));
                self.root.lock(command)?
            }
            Err(e) => return Err(e.into()),
        };
        let recovered = laft_activate::recover(&lock, &self.esp(None))?;
        for recovery in recovered {
            self.ui.note(recovery.to_string());
        }
        crate::live::resume(self, &lock)?;
        Ok(lock)
    }

    /// The directory holding the configuration.
    pub(crate) fn config_dir(&self) -> PathBuf {
        let dir = self.config.parent().unwrap_or(Path::new("/"));
        dir.to_path_buf()
    }

    /// The EFI system partition below the root: `boot.esp` of `config`
    /// when the command loaded the configuration, otherwise as the
    /// configuration of the default generation recorded it, and `/boot`
    /// when no generation records one.
    pub(crate) fn esp(&self, config: Option<&SystemConfig>) -> PathBuf {
        let esp = match config {
            Some(config) => config.boot.boot.esp.clone(),
            None => recorded_esp(&self.root).unwrap_or_else(|| "/boot".to_owned()),
        };
        self.path(&esp)
    }

    /// Loads the configuration, resolving package references with
    /// `packages`, and prints its warnings.
    pub(crate) fn load(
        &self,
        packages: &dyn Fn(&PkgRef) -> Result<(), PkgError>,
    ) -> Result<Loaded, Failure> {
        Ok(self.load_cached(packages)?.0)
    }

    /// Loads and validates configuration using only cached indexes, and
    /// returns those same indexes to the caller.
    pub(crate) fn load_cached(
        &self,
        packages: &dyn Fn(&PkgRef) -> Result<(), PkgError>,
    ) -> Result<(Loaded, Vec<RepoIndex>), Failure> {
        let discovery = self.discover()?;
        let indexes = self.indexes(discovery.repos(), SyncMode::Cached, None)?;
        let overlays = overlays::open_enabled(self, &discovery, SyncMode::Cached, None)?;
        let mut selection = Selection::of(&overlays, &indexes)?;
        let options = config_options(self, &discovery, &indexes, &overlays, &mut selection, None)?;
        let mut loaded = discovery.load(packages, &options)?;
        self.rebase_loaded(&mut loaded);
        crate::report::emit(&self.ui, &loaded.warnings);
        Ok((loaded, indexes))
    }

    /// Type checks and evaluates the captured configuration without package
    /// resolution or system-value validation. Reads only cached indexes.
    pub(crate) fn evaluate_config(
        &self,
        entry: Option<&Path>,
    ) -> Result<laft_config::Evaluation, Failure> {
        let discovery = self.discover_at(entry.unwrap_or(&self.config))?;
        let indexes = self.indexes(discovery.repos(), SyncMode::Cached, None)?;
        let opened = overlays::open_enabled(self, &discovery, SyncMode::Cached, None)?;
        let mut selection = Selection::of(&opened, &indexes)?;
        let options = config_options(self, &discovery, &indexes, &opened, &mut selection, None)?;
        Ok(discovery.evaluate(&options)?)
    }

    /// Finds configured repositories and overlays before checking package options.
    pub(crate) fn discover(&self) -> Result<Discovery, Failure> {
        let name = self.config.file_name().and_then(|n| n.to_str());
        if name != Some("system.stav") {
            return Err(Failure::new(
                exit::USAGE,
                format!(
                    "{}: the configuration entry file must be named system.stav",
                    self.config.display()
                ),
            ));
        }
        if !self.config.exists() {
            return Err(Failure::new(
                exit::CONFIG,
                format!("{} does not exist", self.config.display()),
            ));
        }
        self.discover_at(&self.config)
    }

    /// Discovers from an explicitly chosen entry file and its directory.
    pub(crate) fn discover_at(&self, entry: &Path) -> Result<Discovery, Failure> {
        let dir = entry.parent().unwrap_or(Path::new("/"));
        laft_config::discover(dir, entry, &recipe_extends, self.load_options)
            .map_err(Failure::config)
    }

    fn rebase_loaded(&self, loaded: &mut Loaded) {
        let root = fs::canonicalize(self.root.path()).unwrap_or_else(|_| self.root.path().into());
        as_seen_from(&root, &self.lexical_root, loaded);
    }

    /// Discovers repositories and overlays, gets their indexes, and validates
    /// the captured configuration against indexed and merged recipe outputs.
    /// Returns the system and named-view evaluations to the caller.
    pub(crate) fn load_with_indexes(
        &self,
        mode: SyncMode,
        lock: Option<&Lock>,
    ) -> Result<(Loaded, Vec<RepoIndex>, overlays::ViewMerges), Failure> {
        self.load_with_staged_overlays(mode, lock, None)
    }

    /// Loads configuration against the overlay capture retained by apply.
    pub(crate) fn load_with_staged_overlays(
        &self,
        mode: SyncMode,
        lock: Option<&Lock>,
        stage: Option<&mut overlays::Stage>,
    ) -> Result<(Loaded, Vec<RepoIndex>, overlays::ViewMerges), Failure> {
        let started = std::time::Instant::now();
        let discovery = self.discover()?;
        let indexes = self.indexes(discovery.repos(), mode, lock)?;
        let overlays = overlays::open_enabled_with_stage(self, &discovery, mode, lock, stage)?;
        let mut selection = Selection::of(&overlays, &indexes)?;
        let options = config_options(self, &discovery, &indexes, &overlays, &mut selection, lock)?;
        let prepared = discovery.prepare(&options)?;
        let merged = if overlays.is_empty() {
            overlays::ViewMerges::default()
        } else {
            let system = crate::resolve::SYSTEM.parse::<Name>().expect("a view name");
            let options = prepared.view_options();
            let system_options = &options[&system];
            let merged =
                overlays::evaluate(self, system_options, &indexes, &overlays, selection, lock)?;
            overlays::ViewMerges::of(merged, system_options, options)?
        };
        let outputs = merged.output_catalog()?;
        let mut loaded = prepared.finish(&|pkg| known(&indexes, &outputs, pkg))?;
        self.rebase_loaded(&mut loaded);
        crate::report::emit(&self.ui, &loaded.warnings);
        let files = loaded.files.len();
        self.ui.phase(
            "evaluating",
            format!(
                "{}  {files} file{}  {}",
                self.config.display(),
                if files == 1 { "" } else { "s" },
                ui::duration(started.elapsed())
            ),
        );
        self.ui.event(
            json!({"event": "phase", "phase": "evaluate", "status": "done",
            "ms": started.elapsed().as_millis() as u64}),
        );
        Ok((loaded, indexes, merged))
    }

    /// The index state records.
    pub(crate) fn index_state(&self) -> IndexState {
        IndexState::new(self.path("/laft/state/index"))
    }

    /// The fetcher, with its cache below the root.
    pub(crate) fn fetcher(&self) -> Fetcher {
        let mut config = FetchConfig::new(self.path("/laft/cache"));
        config.offline = self.offline;
        Fetcher::new(config)
    }

    /// The records of the accepted indexes of URL overlays.
    pub(crate) fn overlay_state(&self) -> IndexState {
        IndexState::of(self.path("/laft/state/index"), Records::Overlays)
    }

    /// The fetcher of the indexes of URL overlays, which caches them below
    /// `/laft/cache/overlay`, apart from the indexes of the repositories.
    fn overlay_fetcher(&self) -> Fetcher {
        let mut config = FetchConfig::new(self.path("/laft/cache/overlay"));
        config.offline = self.offline;
        Fetcher::new(config)
    }

    /// The declarations available to schema inspection, which does not load
    /// a configuration. Configuration evaluation uses discovered repositories
    /// instead of scanning the cache.
    pub(crate) fn cached_options(&self) -> IndexOptions {
        let mut out = IndexOptions::default();
        let state = self.index_state();
        let cache = self.path("/laft/cache/index");
        let Ok(repos) = fs::read_dir(&cache) else {
            return out;
        };
        let mut names: Vec<String> = repos
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        names.sort();
        for name in names {
            let Ok(name) = name.parse::<Name>() else {
                continue;
            };
            let Ok(records) = state.index_records(&name) else {
                continue;
            };
            let mut records: Vec<&IndexRecord> = records
                .iter()
                .filter(|record| record.arch == ARCH && record.blake3.is_some())
                .collect();
            records.sort_by(|a, b| (&a.channel, &a.profile).cmp(&(&b.channel, &b.profile)));
            for record in records {
                let mut path = cache
                    .join(name.as_str())
                    .join("channels")
                    .join(record.channel.as_str())
                    .join(ARCH.as_str());
                if let Some(profile) = &record.profile {
                    path = path.join("profiles").join(profile.as_str());
                }
                let path = path.join("index.json.zst");
                let Some(index) = cached_index(&path, record) else {
                    continue;
                };
                for (pkg, decls) in &index.options {
                    out.options.insert(pkg.clone(), decls.clone());
                }
                if let Some(profile) = &index.profile {
                    for (pkg, values) in &profile.values {
                        out.profile.insert(pkg.clone(), values.clone());
                    }
                }
            }
        }
        out
    }

    /// The accepted index of every enabled repository of `repos`, synced
    /// as `mode` says. Syncing needs `lock`. Without it, only the cache is
    /// read.
    pub(crate) fn indexes(
        &self,
        repos: &BTreeMap<Name, Repo>,
        mode: SyncMode,
        lock: Option<&Lock>,
    ) -> Result<Vec<RepoIndex>, Failure> {
        let mut out = self.indexes_of(repos, mode, lock, &|_| true)?;
        if let Some(local) = crate::local::Local::of(self.root.path()).source()? {
            out.push(local);
        }
        Ok(out)
    }

    /// As [`Self::indexes`], for the repositories `wanted` selects.
    pub(crate) fn indexes_of(
        &self,
        repos: &BTreeMap<Name, Repo>,
        mode: SyncMode,
        lock: Option<&Lock>,
        wanted: &dyn Fn(&Name) -> bool,
    ) -> Result<Vec<RepoIndex>, Failure> {
        let repo_sync = "run `laft repo sync` as root";
        let sync = (self.fetcher(), self.index_state());
        self.synced(repos, mode, lock, wanted, &sync, ("repo", repo_sync))
    }

    /// The indexes of the repositories of the URL overlays `overlays`, by
    /// overlay name, synced as `mode` says under `lock`. Their records and
    /// cached indexes are kept apart from those of the `repo` blocks.
    pub(crate) fn overlay_indexes(
        &self,
        overlays: &BTreeMap<Name, Repo>,
        mode: SyncMode,
        lock: Option<&Lock>,
    ) -> Result<Vec<RepoIndex>, Failure> {
        let refresh = "run `laft repo sync` as root";
        let sync = (self.overlay_fetcher(), self.overlay_state());
        self.synced(overlays, mode, lock, &|_| true, &sync, ("overlay", refresh))
    }

    /// Syncs the enabled repositories of `repos` that `wanted` selects
    /// with the fetcher and against the records of `sync`. `kind` names
    /// them in messages, with the hint for one that was never synced.
    fn synced(
        &self,
        repos: &BTreeMap<Name, Repo>,
        mode: SyncMode,
        lock: Option<&Lock>,
        wanted: &dyn Fn(&Name) -> bool,
        sync: &(Fetcher, IndexState),
        kind: (&str, &str),
    ) -> Result<Vec<RepoIndex>, Failure> {
        let (kind, hint) = kind;
        let (fetcher, state) = sync;
        let mut out = Vec::new();
        let now = Timestamp::now();
        for (name, repo) in repos.iter().filter(|(n, r)| r.enable && wanted(n)) {
            let mirrors = Mirrors::new(&repo.url, &repo.mirrors, repo.allow_http)?;
            let trust = laft_index::Repo {
                name: name.clone(),
                channel: repo.channel.clone(),
                profile: repo.profile.clone(),
                arch: ARCH,
                key: repo.key.clone(),
                keys: repo.keys.clone(),
            };
            let request = SyncRequest {
                repo: &trust,
                mirrors: &mirrors,
                state,
                now,
                allow_expired: false,
            };
            let cached = fetcher.cached(&request);
            let stale = cached.as_ref().map_or(true, |c| {
                SystemTime::now()
                    .duration_since(c.synced)
                    .is_ok_and(|age| age > STALE)
            });
            let sync = match mode {
                SyncMode::Cached => false,
                SyncMode::IfStale => stale,
                SyncMode::Always => true,
            };
            let index = match (sync, lock, cached) {
                (true, Some(_), _) => {
                    let synced = fetcher.sync(&request, &mut |_| {})?;
                    let (mirrors, note) = match &synced.source {
                        Source::Mirror { base, .. } => (mirrors.preferring(base), None),
                        Source::Cache { failure } => (mirrors.clone(), Some(failure.to_string())),
                    };
                    if let Some(note) = note {
                        self.ui.warn(format!(
                            "{kind} {name}: using the cached index, the sync failed: {note}"
                        ));
                    }
                    let generation = synced.index.record.generation;
                    self.ui.phase(
                        "syncing",
                        format!(
                            "{name}  generation {generation} ({} old)",
                            ui::age(synced.index.index.timestamp, now)
                        ),
                    );
                    RepoIndex {
                        implicit_local: false,
                        name: name.clone(),
                        repo: repo.clone(),
                        accepted: synced.index,
                        mirrors,
                        synced: Some(SystemTime::now()),
                    }
                }
                (_, _, Ok(cached)) => {
                    if sync {
                        self.ui.warn(format!(
                            "{kind} {name}: the cached index is used, because syncing needs root"
                        ));
                    }
                    RepoIndex {
                        implicit_local: false,
                        name: name.clone(),
                        repo: repo.clone(),
                        accepted: cached.index,
                        mirrors,
                        synced: Some(cached.synced),
                    }
                }
                (_, _, Err(error)) => {
                    if !matches!(error.kind(), laft_fetch::ErrorKind::NotFound) {
                        return Err(Failure::from(error).hint(hint));
                    }
                    let profile = match &repo.profile {
                        Some(profile) => format!(" profile {profile}"),
                        None => String::new(),
                    };
                    return Err(Failure::new(
                        exit::CONFIG,
                        format!(
                            "{kind} {name} channel {}/{ARCH}{profile}: no index has been synced yet",
                            repo.channel
                        ),
                    )
                    .code("C1710")
                    .hint(hint));
                }
            };
            out.push(index);
        }
        Ok(out)
    }

    /// The active system generation: the target of `run/laft/system`, or
    /// the default generation when nothing runs, as below `--root`.
    pub(crate) fn active(&self) -> Result<Option<u64>, Failure> {
        if !self.offline_root
            && let Some(number) = link_number(&self.path("/run/laft/system"))?
        {
            return Ok(Some(number));
        }
        Ok(self.root.default_generation()?)
    }

    /// The booted generation, the target of `run/laft/booted`.
    pub(crate) fn booted(&self) -> Result<Option<u64>, Failure> {
        link_number(&self.path("/run/laft/booted"))
    }

    /// Whether this command runs on a live system that it activates in
    /// place, rather than below `--root`.
    pub(crate) fn live(&self) -> bool {
        !self.offline_root && self.path("/run/laft/system").symlink_metadata().is_ok()
    }

    /// The generation `number`, or a failure that names it.
    pub(crate) fn generation(&self, number: u64) -> Result<laft_store::Generation, Failure> {
        self.root.generation(number).map_err(|e| {
            Failure::general(format!(
                "generation {number} does not exist or is incomplete"
            ))
            .context(e.to_string())
        })
    }
}

/// The `boot.esp` that the configuration of the default generation, or of
/// the newest one when there is no default, records.
fn recorded_esp(root: &Root) -> Option<String> {
    let number = match root.default_generation().ok()? {
        Some(number) => number,
        None => *root.generations().ok()?.last()?,
    };
    let path = root
        .path()
        .join("laft/gens")
        .join(number.to_string())
        .join("config.json");
    let config: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    config["boot"]["esp"].as_str().map(str::to_owned)
}

/// Collects indexed declarations and declarations for added or replaced recipes.
/// Records the verified replacement declarations in `selection`.
///
/// # Errors
///
/// Fails if a needed snapshot is unavailable, a replacement lacks a base recipe,
/// or an added or replaced recipe's declarations cannot be read.
pub(crate) fn config_options(
    env: &Env,
    discovery: &Discovery,
    indexes: &[RepoIndex],
    overlays: &[Overlay],
    selection: &mut Selection,
    lock: Option<&Lock>,
) -> Result<IndexOptions, Failure> {
    let mut options = options_of(indexes);
    overlays::added_options(discovery, overlays, indexes, &mut options)?;
    overlays::replacement_options(env, indexes, overlays, selection, lock, &mut options)?;
    Ok(options)
}

/// Checks that the name appears in an index or among the evaluated overlay outputs.
/// With no indexes, package references are left unchecked.
fn known(indexes: &[RepoIndex], outputs: &BTreeSet<Name>, pkg: &PkgRef) -> Result<(), PkgError> {
    let name = pkg.name();
    if indexes.is_empty() || outputs.contains(name) {
        return Ok(());
    }
    let listed = indexes.iter().any(|r| {
        r.accepted
            .index
            .packages
            .iter()
            .any(|e| &e.meta.name == name)
            || r.accepted.index.yanked.iter().any(|y| &y.name == name)
    });
    if listed {
        return Ok(());
    }
    let close = indexes
        .iter()
        .flat_map(|r| {
            r.accepted
                .index
                .packages
                .iter()
                .map(|e| e.meta.name.as_str())
        })
        .chain(outputs.iter().map(Name::as_str))
        .filter(|candidate| similar(candidate, name.as_str()))
        .min();
    Err(PkgError {
        message: format!("no package `{name}` in the index"),
        help: close.map(|c| format!("did you mean `{c}`?")),
    })
}

/// Whether two names differ by at most one edit.
fn similar(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            let next = (row[j + 1] + 1).min(row[j] + 1).min(prev + cost);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()] <= 1
}

/// The repositories that the recipe repository at `path` extends, or why
/// it is not a recipe repository.
fn recipe_extends(path: &Path) -> Result<Vec<Name>, String> {
    laft_build::RecipeRepo::open(path)
        .map(|repo| repo.extends)
        .map_err(|e| e.to_string().trim_end().to_owned())
}

/// Names the configuration files of `loaded`, and the places of its
/// package requests, as the system mounted at `root` sees them, so that a
/// generation built below `--root /mnt` records `/etc/laft/system.stav`
/// rather than `/mnt/etc/laft/system.stav`.
fn as_seen_from(root: &Path, lexical_root: &Path, loaded: &mut Loaded) {
    let inside = |text: &mut String| {
        if let Some(rest) = seen_from(lexical_root, text).or_else(|| seen_from(root, text)) {
            *text = rest;
        }
    };
    loaded.files.iter_mut().for_each(|f| inside(&mut f.path));
    let config = &mut loaded.config;
    let views = config
        .views
        .values_mut()
        .flat_map(|v| v.packages.iter_mut());
    for request in config.packages.iter_mut().chain(views) {
        inside(&mut request.origin);
    }
    for view in loaded.options.values_mut() {
        for settings in view.fixed.values_mut() {
            for setting in settings.values_mut() {
                inside(&mut setting.origin);
            }
        }
    }
}

/// The path `path`, or a location that starts with one, as the system
/// mounted at `root` sees it, or `None` when it is not below `root` or the
/// root is `/`.
fn seen_from(root: &Path, path: &str) -> Option<String> {
    let root = root.to_string_lossy();
    if root == "/" {
        return None;
    }
    path.strip_prefix(root.as_ref())
        .filter(|rest| rest.starts_with('/'))
        .map(str::to_owned)
}

/// The number at the end of the target of the symlink `link`, such as
/// `mounts/42`, or `None` when it does not exist.
pub(crate) fn link_number(link: &Path) -> Result<Option<u64>, Failure> {
    match fs::read_link(link) {
        Ok(target) => target
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.parse().ok())
            .map(Some)
            .ok_or_else(|| {
                Failure::general(format!(
                    "{} does not name a generation: {}",
                    link.display(),
                    target.display()
                ))
            }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Failure::general(format!("{}: {e}", link.display()))),
    }
}

#[cfg(test)]
#[path = "env_tests.rs"]
mod tests;
