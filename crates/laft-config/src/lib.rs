//! The Laft system configuration.
//!
//! A machine is described by `/etc/laft/system.stav` and the files it
//! imports or includes, written in Stav. This crate supplies everything the
//! language needs to check that description: the prelude with the `System`
//! schema, the base part that every system includes, the std catalog
//! (`std/services` and `std/desktop`), the symbol type `Pkg`, the
//! implicit primary groups and a loader confined to the configuration
//! directory. From the option declarations the enabled repositories
//! publish, it renders the `PackageOptions` module, so that
//! `package.<name>.<option>` is type checked like any other attribute.
//! [`load`] evaluates the configuration, validates it and
//! converts it into the plain values the rest of Laft works with.
//! [`evaluate`] only type checks and evaluates a file with the same prelude,
//! base part and catalog, for tools that print or inspect the value.
//!
//! # Validation
//!
//! Stav checks types, refinements, required fields and references. After
//! evaluation, [`load`] resolves every package reference with the caller's
//! resolver and applies the rules below. Every problem is reported as a
//! diagnostic with a code and the source it is about, in a [`Report`].
//!
//! | Code | Problem |
//! |---|---|
//! | `C0405` | invalid user or group name |
//! | `C0406` | both `password_hash` and `password_file` set |
//! | `C0407` | explicit id in a range reserved for the static accounts |
//! | `C0408` | changed id of `root` or a static account |
//! | `C0414` | two declared accounts with the same id |
//! | `C0415` | a regular user would take a system group as its primary group |
//! | `C0416` | immutable accounts do not declare the root user |
//! | `C0420` | `file` path not an absolute, normalized path below `/etc/` |
//! | `C0421` | `file` path reserved for Laft |
//! | `C0422` | enabled `file` without exactly one content field |
//! | `C0425` | a path both a file and the directory of another entry |
//! | `C0426` | structured content that its format cannot express |
//! | `C0427` | `env` key that is not a variable name |
//! | `C0431` | malformed sysctl key |
//! | `C0433` | kernel module both loaded and blacklisted |
//! | `C0434` | sysctl value not an integer, string or boolean |
//! | `C0450` | init backend not available in this version |
//! | `C0490` | a value that cannot be written into the file it belongs to |
//! | `C0491` | no free id left for an account |
//! | `C0492` | a reference to an account that is not declared |
//! | `C0801` | repository URL with an unsupported scheme, or `http://` without `allow_http` |
//! | `C0802` | repository key that is not a minisign public key |
//! | `C0803` | repository name that is not a package name |
//! | `C0804` | repository profile that is not a name |
//! | `C0901` | package reference that does not resolve |
//! | `C0902` | alternatives group that is not a name, or a member that is not a bare package name |
//! | `C0903` | view name that is not a package name, or `system` or `initrd` |
//! | `C0904` | view user or group that is not declared |
//! | `C0905` | package or option the generated module leaves out, because a name or a tag cannot be a Stav field or variant |
//! | `C1101` | no root filesystem |
//! | `C1102` | mountpoint not an absolute, normalized path |
//! | `C1103` | mountpoint managed by Laft |
//! | `C1104` | root filesystem type that the initramfs cannot mount |
//! | `C1105` | device of the root, `/laft`, the ESP or a LUKS block that the initramfs cannot resolve, or an invalid LUKS name |
//! | `C1106` | root filesystem mounted read-only |
//! | `C1107` | `boot.esp` without a `vfat` filesystem |
//! | `C1108` | `/dev/mapper/<name>` device without `luks <name>` |
//! | `C1109` | filesystem without a device |
//! | `C1110` | swap device that is not a path or a `UUID=`, `LABEL=`, `PARTUUID=` or `PARTLABEL=` tag |
//! | `C1201` | invalid or reserved service name |
//! | `C1202` | invalid or repeated getty terminal |
//! | `C1203` | service setting that does not fit its kind |
//! | `C1204` | command or path that is not absolute |
//! | `C1205` | dependency on a disabled service, or of an early service on a later one |
//! | `C1206` | dependency cycle between services |
//! | `C1207` | environment variable that cannot be passed to a program |
//! | `C1208` | directory shared by services with different owners or modes |
//! | `C1209` | service package that is not a bare package name |
//! | `C1210` | (warning) `early` set on a service outside the base part |
//! | `C1301` | privileged file outside `/usr/bin` and `/usr/lib` |
//! | `C1302` | privileged file that grants nothing |
//! | `C1303` | invalid capability text |
//! | `C1304` | configuration path not owned or writable only by root |
//! | `C1701` | overlay without exactly one of `path` and `url`, or with only one of `url` and `key` |
//! | `C1702` | overlay that extends a repository no enabled `repo` block declares |
//! | `C1703` | overlay path that does not exist, cannot be read, holds an unreadable entry or a symbolic link without a target, or is not a recipe repository |
//! | `C1704` | overlay URL that is not `https://` or `file://` |
//! | `C1705` | overlay key that is not a minisign public key |
//! | `C1706` | overlay name that is not a package name, or that a repository also has |

#![forbid(unsafe_code)]

mod convert;
mod discovery;
mod host;
mod loader;
mod options;
mod redact;
mod trust;
mod validate;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use laft_activate::{BootConfig, EtcConfig, Security};
use laft_core::{Blake3Hash, Name, OptionValue, PkgRef};
use laft_index::{OptionDecl, PublicKey};
use laft_resolve::Request;
use laft_store::{ConfigFile, GcPolicy};
use laft_svc::ServiceConfig;
use serde::Deserialize;

pub use discovery::{Discovery, Prepared, ReplayError, discover};
pub use redact::{SECRET_MARKER, redact_secrets, redact_secrets_checked, secret_paths};

/// Diagnostics about a configuration, with the names and texts of the
/// files they point at, ready for a front end to render.
pub type Report = stav::Diagnostics;

/// Per-run controls for loading a configuration.
///
/// Root processes enforce root ownership and safe write permissions by default.
/// Non-root processes neither enforce nor warn about these permissions.
#[derive(Debug, Clone, Copy, Default)]
pub struct LoadOptions {
    /// Downgrade unsafe ownership or write permissions to `C1304` warnings.
    /// Import confinement and the ban on reading `secrets/` still apply.
    pub allow_unsafe_permissions: bool,
    /// Use numeric user and group ids instead of the host account databases.
    /// Callers targeting a different system root should enable this.
    pub numeric_ids: bool,
}

/// Repositories discovered without the package option declarations.
#[derive(Debug)]
pub struct Repositories {
    /// The configured repositories, by name.
    pub repos: BTreeMap<Name, Repo>,
    /// Language, validation and permission warnings from discovery.
    pub warnings: Report,
}

/// The evaluated, validated system configuration as plain values.
#[derive(Debug, Clone)]
pub struct SystemConfig {
    /// Identity, locale, accounts, files in `/etc`, kernel modules and
    /// sysctls. Every implicit primary group is an entry of
    /// `etc.users.groups`.
    pub etc: EtcConfig,
    /// Locales that must be available in addition to `etc.locale`.
    pub extra_locales: BTreeSet<String>,
    /// Login session tracking.
    pub session: Session,
    /// The boot loader, kernel, initramfs, filesystems and LUKS devices.
    pub boot: BootConfig,
    /// Swap devices, by device.
    pub swap: BTreeMap<String, Swap>,
    /// The init system, the services and the gettys.
    pub services: ServiceConfig,
    /// The privileged files.
    pub security: Security,
    /// The package requests of the system view.
    pub packages: Vec<Request>,
    /// The chosen member of each alternatives group of the system view.
    pub alternatives: BTreeMap<Name, Name>,
    /// The views besides the system view, by name.
    pub views: BTreeMap<Name, View>,
    /// Retention of generations and automatic collection.
    pub gc: Gc,
    /// What local builds do.
    pub build: Build,
    /// The package repositories, by name.
    pub repos: BTreeMap<Name, Repo>,
    /// The recipe overlays, by name.
    pub overlays: BTreeMap<Name, Overlay>,
}

/// The option declarations and profile values the enabled repositories
/// publish, as their indexes record them.
///
/// A repository that publishes no option declarations and follows no
/// profile contributes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexOptions {
    /// The option declarations of every package that declares options,
    /// by package name. When several repositories declare options for
    /// one name, the caller keeps the declarations of the repository
    /// with the highest priority.
    pub options: BTreeMap<Name, Vec<OptionDecl>>,
    /// The values of the profiles the client follows, by package name
    /// and option name. They act as preferred values.
    pub profile: BTreeMap<Name, BTreeMap<String, OptionValue>>,
}

/// The option values one view of a generation resolves with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OptionValues {
    /// The values set at plain or forced priority, by package name and
    /// option name. Hard constraints for the resolver.
    pub fixed: BTreeMap<Name, BTreeMap<String, FixedSetting>>,
    /// The values set with `default(...)`, by a profile, or the declared
    /// default, by package name and option name. What the resolver
    /// prefers when the option is not fixed.
    pub preferred: BTreeMap<Name, BTreeMap<String, OptionValue>>,
}

/// One fixed option value, and where the configuration set it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixedSetting {
    /// The value.
    pub value: OptionValue,
    /// Where it was set, as `file:line:column`, for example
    /// `/etc/laft/system.stav:14:5`.
    pub origin: String,
}

/// A configuration that passed every check, and what was suspicious but
/// allowed.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The configuration.
    pub config: SystemConfig,
    /// The warnings of the language and of validation. It holds no errors.
    pub warnings: Report,
    /// The evaluated value of `system` as public canonical JSON, which a
    /// generation keeps as `config.json`. Schema-annotated secrets become
    /// [`SECRET_MARKER`], while absent secrets remain null. The configuration
    /// in `config` retains the raw values for private account records.
    pub value: Vec<u8>,
    /// Every file of the configuration directory that was read, with the
    /// hash of its content, sorted by path.
    pub files: Vec<ConfigFile>,
    /// The Stav source of the generated `PackageOptions` module, which a
    /// generation keeps so that later tools can explain the package
    /// options of the configuration.
    pub package_module: String,
    /// The option values each view resolves with, by view name, the
    /// system view included.
    pub options: BTreeMap<Name, OptionValues>,
}

/// A configuration file that was type checked and evaluated, but neither
/// validated nor converted.
#[derive(Debug)]
pub struct Evaluation {
    /// The checked program, which also describes its schema.
    pub checked: stav::Checked,
    /// The evaluated value.
    pub evaluated: stav::Evaluated,
    /// The warnings of the language. It holds no errors.
    pub warnings: Report,
}

/// Why a package reference does not resolve, as the caller's resolver
/// reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkgError {
    /// What is wrong, starting lowercase and without a final period, for
    /// example ``no package `htpo` in the index``.
    pub message: String,
    /// A suggested fix, for example ``did you mean `htop`?``.
    pub help: Option<String>,
}

/// Login session tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Session {
    /// Who creates and removes `/run/user/<uid>`.
    pub rundir: RundirOwner,
}

/// Who creates and removes `/run/user/<uid>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RundirOwner {
    /// The session tracker turnstile.
    Turnstile,
    /// The login manager elogind.
    Elogind,
}

/// A swap device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Swap {
    /// The swap priority, from -1 to 32767, or `None` for the kernel's
    /// choice.
    pub priority: Option<i32>,
}

/// Retention of generations and automatic collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gc {
    /// Which generations collection keeps.
    pub policy: GcPolicy,
    /// Whether collection runs after every successful apply.
    pub auto: bool,
    /// Whether downloaded package files are kept after unpacking.
    pub keep_downloads: bool,
}

/// What local builds do, as the configuration sets it. The local-build
/// wiring gives the commands their own flags; when such a flag is set to
/// a nonzero value it overrides `jobs` or `workers`, and a zero flag
/// keeps the configured value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Build {
    /// What happens when no repository publishes a package the resolver
    /// selected.
    pub missing: Missing,
    /// The option values build dependencies resolve with.
    pub dep_options: DepOptions,
    /// The job budget of local builds. Zero means one job per CPU.
    pub jobs: u16,
    /// The most local builds at the same time. Zero means automatic.
    pub workers: u16,
}

/// What happens when no repository publishes a package the resolver
/// selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Missing {
    /// The resolution fails, naming what would have to be built.
    Fail,
    /// The package is built on this machine.
    Build,
}

/// The option values build dependencies resolve with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DepOptions {
    /// Those of the view the package is built for.
    Context,
    /// The declared defaults, plus the constraints of the recipe.
    Defaults,
}

/// A view besides the system view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// Whether the view starts from the system's package requests and
    /// alternatives. Its own requests replace system requests of the same
    /// package name, and its alternatives override the system's per group.
    pub inherit: bool,
    /// The view's own package requests.
    pub packages: Vec<Request>,
    /// The view's own choices of alternatives, by group.
    pub alternatives: BTreeMap<Name, Name>,
    /// Users allowed to enter the view, in addition to root.
    pub users: BTreeSet<String>,
    /// Groups whose members may enter the view.
    pub groups: BTreeSet<String>,
}

/// A package repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// The primary base URL.
    pub url: String,
    /// More base URLs serving the same content, tried in order after `url`.
    pub mirrors: Vec<String>,
    /// The root key.
    pub key: PublicKey,
    /// More accepted root keys, used while a root key is replaced.
    pub keys: Vec<PublicKey>,
    /// The channel the client follows.
    pub channel: Name,
    /// The profile of the channel the client follows, below
    /// `channels/<channel>/<arch>/profiles/`. `None` follows the default
    /// index of the channel.
    pub profile: Option<Name>,
    /// Higher wins when several repositories offer a package.
    pub priority: i64,
    /// Whether the repository is used.
    pub enable: bool,
    /// Whether `http://` URLs are permitted.
    pub allow_http: bool,
}

/// A recipe overlay that the system builds packages from directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlay {
    /// Where its recipes come from.
    pub source: OverlaySource,
    /// Overlays apply in this order, lowest first, then by name.
    pub order: i64,
    /// Whether the overlay is used.
    pub enable: bool,
}

/// Where the recipes of an overlay come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlaySource {
    /// A recipe repository in the configuration directory.
    Path(PathBuf),
    /// A repository whose signed index carries a recipe snapshot.
    Url {
        /// The base URL.
        url: String,
        /// The root public key.
        key: PublicKey,
    },
}

/// Loads the system configuration whose entry file is
/// `<root_dir>/system.stav`.
///
/// The configuration is type checked and evaluated together with the
/// prelude, the base part and the std catalog. The package options of
/// `options` are part of the prelude, so that `package.<name>.<option>`
/// is type checked. Files can be imported or
/// included only from inside `root_dir`, and never from its `secrets/`
/// directory. Every package reference is passed to `packages`, which
/// resolves it against an index snapshot. `recipe_repo` reads the recipe
/// repository of every enabled path overlay that passed the permission
/// checks, or whose unsafe permissions the options allow, and returns the
/// names of the repositories it extends, or why the directory is not a
/// recipe repository. It is never called for an overlay that was
/// refused. Then the configuration is validated and converted. Every
/// reported problem points at the source it is about.
///
/// # Errors
///
/// Returns a [`Report`] with every error found, together with the
/// warnings, when the configuration does not load, type check or evaluate,
/// when a package reference does not resolve, or when it breaks a rule of
/// the crate documentation.
///
/// # Examples
///
/// ```
/// // Temporary directories need a permission override when this runs as root.
/// let dir = laft_test::tempdir();
/// std::fs::write(
///     dir.path().join("system.stav"),
///     "system {\n  hostname = \"forge\"\n  fs \"/\" { device = \"UUID=3f1c\", fstype = ext4 }\n  \
///      fs \"/boot\" { device = \"UUID=1A2B\", fstype = vfat }\n}\n",
/// )?;
/// let loaded = laft_config::load_with_options(
///     dir.path(),
///     &|_| Ok(()),
///     &|_| Ok(Vec::new()),
///     &laft_config::IndexOptions::default(),
///     laft_config::LoadOptions { allow_unsafe_permissions: true, ..Default::default() },
/// ).expect("the temporary configuration is valid with permission warnings allowed");
/// assert_eq!(loaded.config.etc.hostname, "forge");
/// assert!(loaded.config.services.services.contains_key("boot-complete"));
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn load(
    root_dir: &Path,
    packages: &dyn Fn(&PkgRef) -> Result<(), PkgError>,
    recipe_repo: &dyn Fn(&Path) -> Result<Vec<Name>, String>,
    options: &IndexOptions,
) -> Result<Loaded, Report> {
    load_with_options(
        root_dir,
        packages,
        recipe_repo,
        options,
        LoadOptions::default(),
    )
}

/// Loads and validates a configuration with explicit per-run permission controls.
///
/// # Errors
///
/// Returns diagnostics for loading, language, permission or validation failures,
/// together with any warnings. The override never disables import confinement.
pub fn load_with_options(
    root_dir: &Path,
    packages: &dyn Fn(&PkgRef) -> Result<(), PkgError>,
    recipe_repo: &dyn Fn(&Path) -> Result<Vec<Name>, String>,
    options: &IndexOptions,
    load_options: LoadOptions,
) -> Result<Loaded, Report> {
    let (package_module, notes) = options::render(options);
    let (
        Evaluation {
            checked,
            evaluated,
            warnings,
        },
        trust,
    ) = evaluate_host(
        root_dir,
        &root_dir.join("system.stav"),
        host::host(root_dir, &package_module),
        load_options,
    )?;
    let mut evaluation = Evaluation {
        checked,
        evaluated,
        warnings,
    };
    evaluation.warnings = evaluation.warnings.with_items(
        evaluation
            .warnings
            .iter()
            .cloned()
            .chain(option_notes(&notes)),
    );
    let cx = convert::Cx::new(&evaluation.checked, &evaluation.evaluated);
    let mut found = Vec::new();
    let overlays = convert::overlays(&cx, &mut found);
    validate::check_overlays(&cx, &overlays, recipe_repo, &trust, &mut found);
    assemble(
        root_dir,
        evaluation,
        packages,
        overlays,
        options,
        package_module,
        found,
    )
}

fn assemble(
    root_dir: &Path,
    evaluation: Evaluation,
    packages: &dyn Fn(&PkgRef) -> Result<(), PkgError>,
    overlays: BTreeMap<Name, Overlay>,
    options: &IndexOptions,
    package_module: String,
    mut found: Vec<stav::FileDiagnostic>,
) -> Result<Loaded, Report> {
    let Evaluation {
        checked,
        evaluated,
        warnings,
    } = evaluation;
    let cx = convert::Cx::new(&checked, &evaluated);
    found.extend(warnings.iter().cloned());
    let config = validate::validate(&cx, packages, overlays, &mut found);
    let report = evaluated.diagnostics(found);
    let files = checked
        .inputs()
        .filter(|(path, _)| path.starts_with(root_dir))
        .map(|(path, text)| ConfigFile {
            path: path.to_string_lossy().into_owned(),
            hash: Blake3Hash::of(text.as_bytes()),
        })
        .collect();
    match config {
        Some(config) if !report.has_errors() => {
            let options = options::values(&checked, &evaluated, options, &config.views);
            Ok(Loaded {
                config,
                warnings: report,
                value: system_json(&checked, &evaluated),
                files,
                package_module,
                options,
            })
        }
        _ => Err(report),
    }
}

/// One `C0905` warning per option the generated module leaves out.
fn option_notes(notes: &[String]) -> Vec<stav::FileDiagnostic> {
    notes
        .iter()
        .map(|note| stav::FileDiagnostic {
            file: None,
            diagnostic: stav::Diagnostic::warning(
                "C0905",
                stav::Span { start: 0, end: 0 },
                note.clone(),
            )
            .with_help("the recipe declares it; rename it there, so configurations can set it"),
        })
        .collect()
}

/// The canonical JSON of the evaluated `system` value.
///
/// # Panics
///
/// Panics when the evaluation has no `system` value, which the schema's
/// default for it rules out.
fn system_json(checked: &stav::Checked, evaluated: &stav::Evaluated) -> Vec<u8> {
    let mut value = evaluated
        .value_at(&stav::AttrPath::new(["system"]))
        .expect("a checked configuration has a system value, by its default")
        .clone();
    redact::redact_evaluated(&mut value, &checked.schema());
    value.to_canonical_json().into_bytes()
}

/// Discovers the repositories the configuration in `root_dir` declares,
/// without knowing their package option declarations.
///
/// # Errors
///
/// Returns a [`Report`] when discovery fails or a repository is invalid.
pub fn repos(root_dir: &Path) -> Result<BTreeMap<Name, Repo>, Report> {
    Ok(repos_with_options(root_dir, LoadOptions::default())?.repos)
}

/// Discovers repositories with explicit per-run permission controls and warnings.
///
/// Like [`repos`], this does not type check contributions to `package`.
/// The repositories and overlays must not depend on `package`.
///
/// # Errors
///
/// Returns diagnostics when loading, evaluation, permissions or repository
/// validation fail. Any warnings are retained alongside the errors.
pub fn repos_with_options(root_dir: &Path, options: LoadOptions) -> Result<Repositories, Report> {
    discovery::repositories(root_dir, options)
}

/// The schema of the system configuration: the types of the prelude,
/// with the package options the indexes declare, checked without any
/// configuration file, so that tools which describe the options need no
/// configuration.
///
/// # Errors
///
/// Returns a [`Report`] when the prelude or the base part does not type
/// check.
///
/// # Examples
///
/// ```
/// let schema =
///     laft_config::schema(&laft_config::IndexOptions::default()).expect("the prelude checks");
/// assert!(schema.structs.iter().any(|s| s.name == "System"));
/// ```
pub fn schema(options: &IndexOptions) -> Result<stav::SchemaIndex, Report> {
    let root = stav::RootSpec::new("Root", Vec::new(), Vec::new());
    let module = options::module(options);
    Ok(stav::check(&host::host(Path::new("/"), &module), &root)?.schema())
}

/// The name under which the host interface of the system configuration is
/// installed.
pub const INTERFACE: &str = "laft/system";

/// Returns the host interface of the system configuration, from which
/// `stav check` and editors check configuration files without Laft. The
/// `package` fields of `System` and `View` are opaque in it, because their
/// types come from the repositories of one machine.
///
/// # Errors
///
/// Returns a [`stav::HostError`] when the std catalog cannot be written
/// into an interface.
///
/// # Examples
///
/// ```
/// let interface = laft_config::interface().expect("the interface is written");
/// assert!(interface.contains("#! opaque System.package"));
/// ```
pub fn interface() -> Result<String, stav::HostError> {
    let mut root = stav::RootSpec::new("Root", Vec::new(), Vec::new());
    root.opaque = discovery::opaque_fields();
    host::interface_host().interface(&root)
}

/// Type checks and evaluates the file `entry` of the configuration
/// directory `root_dir`, with the prelude, the base part and the std
/// catalog, as [`load`] does, but resolves no package and applies no
/// system-value validation rules. The package options of `options` are part
/// of the prelude. Files can be imported or included only from inside
/// `root_dir`. Root processes enforce safe ownership and write permissions
/// for sources, path literals, symlinks and their ancestors before evaluation.
///
/// # Errors
///
/// Returns a [`Report`] with every error found, together with the
/// warnings, when the file does not load, type check or evaluate.
///
/// # Examples
///
/// ```
/// // Temporary directories need a permission override when this runs as root.
/// let dir = laft_test::tempdir();
/// std::fs::write(dir.path().join("part.stav"), "system { hostname = \"forge\" }\n")?;
/// let options = laft_config::IndexOptions::default();
/// let evaluation = laft_config::evaluate_with_options(
///     dir.path(),
///     &dir.path().join("part.stav"),
///     &options,
///     laft_config::LoadOptions { allow_unsafe_permissions: true, ..Default::default() },
/// ).expect("the temporary file evaluates with permission warnings allowed");
/// let hostname: String = evaluation
///     .evaluated
///     .get(&stav::AttrPath::new(["system", "hostname"]))
///     .expect("the hostname is a string");
/// assert_eq!(hostname, "forge");
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn evaluate(
    root_dir: &Path,
    entry: &Path,
    options: &IndexOptions,
) -> Result<Evaluation, Report> {
    evaluate_with_options(root_dir, entry, options, LoadOptions::default())
}

/// Checks and evaluates a file with explicit per-run permission controls.
///
/// Unlike [`load_with_options`], this does not validate the system value or
/// resolve packages. Every source and path literal receives the same checks.
///
/// # Errors
///
/// Returns diagnostics when loading, type checking, permissions or evaluation
/// fail, together with any warnings.
pub fn evaluate_with_options(
    root_dir: &Path,
    entry: &Path,
    options: &IndexOptions,
    load_options: LoadOptions,
) -> Result<Evaluation, Report> {
    let (module, notes) = options::render(options);
    let mut evaluation = evaluate_with(root_dir, entry, &module, load_options)?;
    if !notes.is_empty() {
        evaluation.warnings = evaluation.warnings.with_items(
            evaluation
                .warnings
                .iter()
                .cloned()
                .chain(option_notes(&notes)),
        );
    }
    Ok(evaluation)
}

/// As [`evaluate`], with the module of package options already rendered.
fn evaluate_with(
    root_dir: &Path,
    entry: &Path,
    package_module: &str,
    options: LoadOptions,
) -> Result<Evaluation, Report> {
    evaluate_host(
        root_dir,
        entry,
        host::host(root_dir, package_module),
        options,
    )
    .map(|(evaluation, _)| evaluation)
}

/// Checks and evaluates `entry` with `host`, and returns the permission
/// checks of the sources, so that later checks report each path once.
fn evaluate_host(
    root_dir: &Path,
    entry: &Path,
    mut host: stav::Host,
    options: LoadOptions,
) -> Result<(Evaluation, trust::Trust), Report> {
    let loader = loader::DiskLoader::with_options(root_dir, options);
    host.loader = Box::new(loader.clone());
    let root = config_root(root_dir, entry);
    let (checked, warnings) = check_sources(root_dir, &loader, &host, &root)?;
    let evaluated = checked
        .eval(&stav::Limits::default())
        .map_err(|errors| checked.diagnostics(errors.iter().chain(warnings.iter()).cloned()))?;
    Ok((
        Evaluation {
            checked,
            evaluated,
            warnings,
        },
        loader.trust,
    ))
}

fn config_root(root_dir: &Path, entry: &Path) -> stav::RootSpec {
    stav::RootSpec::new(
        "Root",
        vec![entry.to_path_buf()],
        vec![stav::ImportRoot::new(root_dir)],
    )
}

fn check_sources(
    root_dir: &Path,
    loader: &loader::DiskLoader,
    host: &stav::Host,
    root: &stav::RootSpec,
) -> Result<(stav::Checked, Report), Report> {
    let checked = stav::check(host, root).map_err(|report| loader.trust.report(report))?;
    let literals = path_literals(root_dir, &checked, loader);
    let report = loader
        .trust
        .report(checked.diagnostics(checked.warnings().iter().cloned().chain(literals)));
    if report.has_errors() {
        return Err(report);
    }
    Ok((checked, report))
}

/// Checks path expressions in every source, including unused declarations.
fn path_literals(
    root_dir: &Path,
    checked: &stav::Checked,
    loader: &loader::DiskLoader,
) -> Vec<stav::FileDiagnostic> {
    let mut found = Vec::new();
    for (file, name) in checked.files() {
        let Ok(relative) = Path::new(name).strip_prefix(root_dir) else {
            continue;
        };
        let Some(text) = checked.source(file) else {
            continue;
        };
        let parsed = stav::parse(text);
        let mut nodes = vec![parsed.tree.root()];
        while let Some(node) = nodes.pop() {
            nodes.extend(node.children());
            let Some(literal) = stav::ast::Literal::cast(node) else {
                continue;
            };
            if literal.kind() != Some(stav::ast::LiteralKind::Path) {
                continue;
            }
            let Some(token) = literal.token() else {
                continue;
            };
            let relative = relative
                .parent()
                .unwrap_or(Path::new(""))
                .join(token.text());
            let Some(relative) = stav::RelPath::new(&relative) else {
                found.push(stav::FileDiagnostic {
                    file: Some(file),
                    diagnostic: stav::Diagnostic::error(
                        "E0702",
                        token.span(),
                        format!("the path `{}` leaves its import root", token.text()),
                    ),
                });
                continue;
            };
            let path = root_dir.join(relative.to_path());
            let error = match loader.confined(&path) {
                Err(stav::LoadError::NotFound) => continue,
                Err(error) => Some(error),
                Ok(_) => loader
                    .trust
                    .check(&path, Some((file, token.span())))
                    .err()
                    .map(|error| stav::LoadError::Other(error.to_string())),
            };
            if let Some(error) = error {
                let (code, message) = match error {
                    stav::LoadError::OutsideRoot => (
                        "E0702",
                        format!("the path `{}` leaves its import root", token.text()),
                    ),
                    stav::LoadError::NotFound => continue,
                    stav::LoadError::NotAFile => (
                        "E0701",
                        format!(
                            "cannot check {}: the path is not a regular file",
                            path.display()
                        ),
                    ),
                    stav::LoadError::TooLarge => (
                        "E0701",
                        format!("cannot check {}: the file is too large", path.display()),
                    ),
                    stav::LoadError::Other(reason) => (
                        "E0701",
                        format!("cannot check {}: {reason}", path.display()),
                    ),
                };
                found.push(stav::FileDiagnostic {
                    file: Some(file),
                    diagnostic: stav::Diagnostic::error(code, token.span(), message),
                });
            }
        }
    }
    found
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
