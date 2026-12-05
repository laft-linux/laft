//! Find repositories before their package options can be typed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use laft_core::{Name, PkgRef};
use stav::{AttrPath, Checked, Evaluated, FieldName, HostValues, Limits, RootSpec};

use crate::convert::{self, Cx};
use crate::loader::{self, DiskLoader};
use crate::{
    Evaluation, IndexOptions, LoadOptions, Loaded, OptionValues, Overlay, PkgError, Repo, Report,
    Repositories, host, options, trust, validate,
};

const REPOS: [&str; 2] = ["system", "repos"];
const OVERLAYS: [&str; 2] = ["system", "overlays"];

/// Repository and overlay declarations, together with the sources that
/// produced them. Use those same sources to evaluate the full configuration.
#[derive(Debug)]
pub struct Discovery {
    root_dir: PathBuf,
    root: RootSpec,
    checked: Checked,
    selected: Evaluated,
    repos: BTreeMap<Name, Repo>,
    overlays: BTreeMap<Name, Overlay>,
    warnings: Report,
}

/// A typed evaluation of the discovered sources, ready for validation.
///
/// Use [`Self::view_options`] to build the package catalog before passing
/// its package reference checker to [`Self::finish`].
#[derive(Debug)]
pub struct Prepared<'a> {
    discovery: &'a Discovery,
    evaluation: Evaluation,
    view_options: BTreeMap<Name, OptionValues>,
    package_module: String,
}

impl Prepared<'_> {
    /// Returns the effective package options by view name, including the system
    /// view, with profile values and declared defaults applied. Invalid view
    /// labels are omitted and are reported by [`Self::finish`].
    pub fn view_options(&self) -> &BTreeMap<Name, OptionValues> {
        &self.view_options
    }

    /// Validates and converts the evaluated configuration, checking package
    /// references with `packages` without evaluating the sources again.
    ///
    /// # Errors
    ///
    /// Returns diagnostics for system-value validation or package reference errors.
    pub fn finish(
        self,
        packages: &dyn Fn(&PkgRef) -> Result<(), PkgError>,
    ) -> Result<Loaded, ReplayError> {
        Ok(crate::assemble(
            &self.discovery.root_dir,
            self.evaluation,
            packages,
            self.discovery.overlays.clone(),
            self.view_options,
            self.package_module,
            Vec::new(),
        )?)
    }
}

/// Why full evaluation or validation could not be completed after discovery.
#[derive(Debug)]
pub enum ReplayError {
    /// A syntax, type, evaluation or validation error in the configuration.
    Configuration(Report),
    /// The phases unexpectedly evaluated a repository or overlay differently.
    Diverged(String),
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Configuration(report) => report.fmt(f),
            Self::Diverged(path) => write!(f, "discovery and full evaluation disagree at `{path}`"),
        }
    }
}

impl std::error::Error for ReplayError {}

impl From<Report> for ReplayError {
    fn from(report: Report) -> Self {
        Self::Configuration(report)
    }
}

impl Discovery {
    /// The repositories declared by the configuration, including disabled ones.
    pub fn repos(&self) -> &BTreeMap<Name, Repo> {
        &self.repos
    }

    /// The overlays declared by the configuration, including disabled ones.
    pub fn overlays(&self) -> &BTreeMap<Name, Overlay> {
        &self.overlays
    }

    /// Discovery warnings for commands that do not need the full evaluation.
    pub fn warnings(&self) -> &Report {
        &self.warnings
    }

    /// Evaluates the same source texts with the now-known package options.
    /// No package resolution or system-value validation is performed.
    ///
    /// # Errors
    ///
    /// Returns diagnostics if the sources do not type check or evaluate, or
    /// an internal error if the repository or overlay values change.
    pub fn evaluate(&self, options: &IndexOptions) -> Result<Evaluation, ReplayError> {
        let (module, notes) = options::render(options);
        self.replay(&module, &notes)
    }

    /// Evaluates the discovered sources with the now-known package options.
    /// The result retains the evaluation and the effective options for each
    /// view so callers can build a catalog before validating package references.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::evaluate`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    ///
    /// use laft_config::{Discovery, IndexOptions, Loaded, OptionValues, PkgError, ReplayError};
    /// use laft_core::{Name, PkgRef};
    ///
    /// fn load_with_catalog<F>(
    ///     discovery: &Discovery,
    ///     options: &IndexOptions,
    ///     build_checker: impl FnOnce(&BTreeMap<Name, OptionValues>) -> F,
    /// ) -> Result<Loaded, ReplayError>
    /// where
    ///     F: Fn(&PkgRef) -> Result<(), PkgError>,
    /// {
    ///     let prepared = discovery.prepare(options)?;
    ///     let check_package = build_checker(prepared.view_options());
    ///     prepared.finish(&check_package)
    /// }
    /// ```
    pub fn prepare(&self, options: &IndexOptions) -> Result<Prepared<'_>, ReplayError> {
        let (package_module, notes) = options::render(options);
        let evaluation = self.replay(&package_module, &notes)?;
        let view_options = options::values(&evaluation, options);
        Ok(Prepared {
            discovery: self,
            evaluation,
            view_options,
            package_module,
        })
    }

    /// Evaluates and validates the configuration with the package declarations
    /// and validates its package references with `packages`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::evaluate`] or diagnostics for any
    /// system-value validation or package reference errors.
    pub fn load(
        &self,
        packages: &dyn Fn(&PkgRef) -> Result<(), PkgError>,
        options: &IndexOptions,
    ) -> Result<Loaded, ReplayError> {
        self.prepare(options)?.finish(packages)
    }

    fn replay(&self, module: &str, notes: &[String]) -> Result<Evaluation, ReplayError> {
        let host = host::system_host(loader::replay(&self.checked), Some(module));
        let checked = stav::check(&host, &self.root).map_err(|report| self.with_trust(report))?;
        let warnings = self.with_trust(
            checked.diagnostics(
                checked
                    .warnings()
                    .iter()
                    .cloned()
                    .chain(crate::option_notes(notes)),
            ),
        );
        let evaluated = checked
            .eval(&Limits::default())
            .map_err(|errors| checked.diagnostics(errors.iter().chain(warnings.iter()).cloned()))?;
        for keys in [REPOS, OVERLAYS] {
            let path = AttrPath::new(keys);
            let before = self
                .selected
                .value_at(&path)
                .ok()
                .map(stav::Value::to_canonical_json);
            let after = evaluated
                .value_at(&path)
                .ok()
                .map(stav::Value::to_canonical_json);
            if before != after {
                let parse =
                    |text: Option<String>| text.and_then(|text| serde_json::from_str(&text).ok());
                let mut location = path.to_string();
                if let (Some(before), Some(after)) = (parse(before), parse(after)) {
                    differing_path(&before, &after, &mut location);
                }
                return Err(ReplayError::Diverged(location));
            }
        }
        Ok(Evaluation {
            checked,
            evaluated,
            warnings,
        })
    }

    fn with_trust(&self, report: Report) -> Report {
        let files: BTreeMap<_, _> = report.files().map(|(id, name)| (name, id)).collect();
        let permissions = self
            .warnings
            .iter()
            .filter(|item| item.diagnostic.code == "C1304");
        report.with_items(
            report
                .iter()
                .cloned()
                .chain(permissions.cloned().map(|mut item| {
                    item.file = item
                        .file
                        .and_then(|id| self.warnings.file_name(id))
                        .and_then(|name| files.get(name).copied());
                    item
                })),
        )
    }
}

fn differing_path(before: &serde_json::Value, after: &serde_json::Value, path: &mut String) {
    use serde_json::Value::{Array, Object};
    match (before, after) {
        (Object(before), Object(after)) => {
            let keys: std::collections::BTreeSet<_> = before.keys().chain(after.keys()).collect();
            if let Some(key) = keys
                .into_iter()
                .find(|key| before.get(*key) != after.get(*key))
            {
                path.push('.');
                path.push_str(key);
                if let (Some(before), Some(after)) = (before.get(key), after.get(key)) {
                    differing_path(before, after, path);
                }
            }
        }
        (Array(before), Array(after)) => {
            if let Some(index) =
                (0..before.len().max(after.len())).find(|i| before.get(*i) != after.get(*i))
            {
                use std::fmt::Write as _;
                let _ = write!(path, "[{index}]");
                if let (Some(before), Some(after)) = (before.get(index), after.get(index)) {
                    differing_path(before, after, path);
                }
            }
        }
        _ => {}
    }
}

/// Finds the repositories and overlays declared in `entry` without generated
/// package option types. It checks enabled path overlays before `recipe_repo`
/// reads the names of the repositories they extend.
///
/// # Errors
///
/// Returns diagnostics for loading, checking or evaluating the selected
/// configuration, including a dependency on an opaque package option.
pub fn discover(
    root_dir: &Path,
    entry: &Path,
    recipe_repo: &dyn Fn(&Path) -> Result<Vec<Name>, String>,
    options: LoadOptions,
) -> Result<Discovery, Report> {
    let root = crate::config_root(root_dir, entry);
    let (evaluation, trust) = select(root_dir, root.clone(), options)?;
    let Evaluation {
        checked,
        evaluated,
        warnings,
    } = evaluation;
    let cx = Cx::new(&checked, &evaluated);
    let mut found: Vec<_> = warnings.iter().cloned().collect();
    let repos = convert::repos(&cx, &mut found);
    let overlays = convert::overlays(&cx, &mut found);
    validate::check_overlays(&cx, &overlays, recipe_repo, &trust, &mut found);
    let warnings = evaluated.diagnostics(found);
    if warnings.has_errors() {
        return Err(warnings);
    }
    Ok(Discovery {
        root_dir: root_dir.to_path_buf(),
        root,
        checked,
        selected: evaluated,
        repos,
        overlays,
        warnings,
    })
}

pub(crate) fn repositories(root_dir: &Path, options: LoadOptions) -> Result<Repositories, Report> {
    let root = crate::config_root(root_dir, &root_dir.join("system.stav"));
    let (evaluation, _) = select(root_dir, root, options)?;
    let cx = Cx::new(&evaluation.checked, &evaluation.evaluated);
    let mut found: Vec<_> = evaluation.warnings.iter().cloned().collect();
    let repos = convert::repos(&cx, &mut found);
    let warnings = evaluation.evaluated.diagnostics(found);
    if warnings.has_errors() {
        Err(warnings)
    } else {
        Ok(Repositories { repos, warnings })
    }
}

pub(crate) fn opaque_fields() -> Vec<FieldName> {
    vec![
        FieldName::new("System", "package"),
        FieldName::new("View", "package"),
    ]
}

fn select(
    root_dir: &Path,
    mut root: RootSpec,
    options: LoadOptions,
) -> Result<(Evaluation, trust::Trust), Report> {
    let loader = DiskLoader::with_options(root_dir, options);
    let host = host::system_host(loader.clone(), None);
    root.opaque = opaque_fields();
    let (checked, warnings) = crate::check_sources(root_dir, &loader, &host, &root)?;
    let evaluated = checked
        .eval_selected(
            &Limits::default(),
            &HostValues::new(),
            &[AttrPath::new(REPOS), AttrPath::new(OVERLAYS)],
        )
        .map_err(|errors| {
            let errors = errors.iter().cloned().map(|mut item| {
                if item.diagnostic.code == "E0619" {
                    item.diagnostic.code = "C1707";
                }
                item
            });
            checked.diagnostics(errors.chain(warnings.iter().cloned()))
        })?;
    Ok((
        Evaluation {
            checked,
            evaluated,
            warnings,
        },
        loader.trust,
    ))
}
