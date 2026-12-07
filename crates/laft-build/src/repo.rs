//! Recipe repositories and the evaluation of the packages they define.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use laft_core::{Name, OptionValue, OverlayIdentity, Variant};
use laft_index::OptionDecl;
use stav::{
    AttrPath, Checked, Diagnostic, FileDiagnostic, ImportRoot, Limits, RootSpec, Span, Value,
};

use crate::convert::{self, Cx};
use crate::host;
use crate::loader::{COMMON, DESCRIPTOR, RECIPE_FILE, RECIPES, Scope};
use crate::options::{self, OPTIONS_MODULE};
use crate::{Error, Problem, Recipe, Report, Target, schema};

/// One option value of a `publish` block or a profile: the Bool literal of
/// a `Bool` option, or the tag of its type as a string.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(untagged)]
pub enum OptionText {
    /// The option is on or off.
    Bool(bool),
    /// The option takes the tag, written as a string.
    Tag(String),
}

/// A profile: the option values of every recipe it changes, under the
/// recipe name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// The option values, under the recipe name.
    pub package: BTreeMap<Name, BTreeMap<String, OptionText>>,
}

/// A recipe repository: a directory with a `recipes.stav` descriptor and a
/// `recipes/<name>/package.stav` file per package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeRepo {
    /// The supplied name, or the label of the `recipe_repo` block.
    pub name: Name,
    /// The directory, with symbolic links resolved.
    pub path: PathBuf,
    /// The architectures it builds for. A package builds for an
    /// architecture only when every repository that contributes to it
    /// lists it.
    pub arch: BTreeSet<String>,
    /// The repositories it overlays, all earlier in the list.
    pub extends: Vec<Name>,
    /// The recipes this repository declares as replacements.
    pub replace: BTreeSet<Name>,
    /// Incrementing it rebuilds every package the repository contributes
    /// to.
    pub toolchain_epoch: u32,
    /// Content addressed source mirrors, tried after a source's own URLs.
    pub source_mirrors: Vec<String>,
    /// The extra option sets the repository publishes, under the name of
    /// each set, which is its identity in checks and records.
    pub publish: BTreeMap<String, PublishSet>,
    /// The profiles the repository declares, under the profile name.
    pub profiles: BTreeMap<String, Profile>,
}

impl RecipeRepo {
    /// Opens the descriptor of the recipe repository at `path` on its own,
    /// without the repositories it extends and without its recipes.
    ///
    /// # Errors
    ///
    /// Returns the [`Report`] of a descriptor that is missing or does not
    /// evaluate, or the problem `R004` for a directory that cannot be
    /// opened or a descriptor without exactly one valid `recipe_repo`
    /// block.
    pub fn open(path: &Path) -> Result<Self, Error> {
        let real = fs::canonicalize(path).map_err(|e| {
            Error::Problems(vec![Problem::new(
                "R004",
                format!("recipe repository {} cannot be opened: {e}", path.display()),
            )])
        })?;
        descriptor(&real)
    }
}

/// One extra option set a repository publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishSet {
    /// The name of the set, the label of its `publish` block.
    pub name: String,
    /// The recipe the set builds.
    pub recipe: Name,
    /// The option values of the set. An option left out keeps its
    /// declared default.
    pub options: BTreeMap<String, OptionText>,
}

/// An ordered set of recipe repositories, lowest priority first, and the
/// packages they define.
///
/// Normally the recipes of a package merge in repository order as one Stav
/// root. When a repository declares a replacement, only the last repository
/// with a recipe for the package is used.
///
/// ```
/// use laft_build::Repos;
///
/// let dir = laft_test::tempdir();
/// let repo = dir.path().join("core");
/// std::fs::create_dir_all(repo.join("recipes/hello"))?;
/// std::fs::write(repo.join("recipes.stav"), "recipe_repo core {}\n")?;
/// std::fs::write(
///     repo.join("recipes/hello/package.stav"),
///     "package hello {\n  version = \"1\"\n  summary = \"Say hello\"\n  license = [MIT]\n  \
///      empty = true\n  build custom {}\n}\n",
/// )?;
///
/// let repos = Repos::open(&[repo]).expect("the repository is valid");
/// let hello = "hello".parse()?;
/// let evaluation = repos.evaluate(&hello).expect("the recipe is valid");
/// assert_eq!(evaluation.recipes[0].meta.summary, "Say hello");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct Repos {
    repos: Vec<RecipeRepo>,
    named: BTreeSet<Name>,
    overlay_identities: BTreeMap<Name, Option<OverlayIdentity>>,
    packages: BTreeMap<Name, Vec<usize>>,
    dependency_options: Arc<BTreeMap<Name, Vec<OptionDecl>>>,
}

/// The recipes of one package, one per variant it builds, and the warnings
/// found while evaluating them.
#[derive(Debug, Clone)]
pub struct Evaluation {
    /// The recipes, `dynamic` before `static`. A package that does not
    /// build for this architecture has none.
    pub recipes: Vec<Recipe>,
    /// Recipe selection and language warnings. This report holds no errors.
    pub warnings: Report,
}

/// The option declarations of one package, as the index of a repository
/// records them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageOptions {
    /// The declarations, sorted by option name.
    pub declarations: Vec<OptionDecl>,
}

impl Repos {
    /// Opens the repositories at `paths`, lowest priority first.
    ///
    /// Each descriptor is evaluated, and every directory below `recipes/`
    /// that holds a `package.stav` names a package.
    ///
    /// # Errors
    ///
    /// Returns the [`Report`] of a descriptor that does not evaluate, or
    /// the problems `R004` (a missing or invalid descriptor, a repository
    /// name used twice, or `extends` naming a repository that is not
    /// earlier in the list), `R003` (a recipe directory whose name is
    /// not a package name), `R023` (a replacement without its own recipe
    /// file or a recipe in an earlier repository it extends) and `R024`
    /// (a shared recipe name in unrelated repositories when one is standalone).
    pub fn open(paths: &[impl AsRef<Path>]) -> Result<Self, Error> {
        Self::open_ordered(paths.iter().map(|path| (path.as_ref(), None)))
    }

    /// Opens recipe repositories in merge order, with optional explicit names.
    /// A named root uses the supplied name and order instead of its descriptor
    /// name and `extends` for ordering. The caller chooses how each named root
    /// combines with earlier roots. A bare root must extend only earlier
    /// roots. A bare standalone root cannot reuse an earlier recipe name,
    /// and a bare overlay cannot merge into a bare standalone root that it
    /// does not extend, directly or indirectly. A named root can be
    /// inventoried without its bases. When reading a recipe or its options,
    /// a replacement must match a recipe in an earlier root whose supplied
    /// name is in the replacing root's `extends`.
    ///
    /// # Errors
    ///
    /// Returns the same descriptor and repository errors as [`Repos::open`].
    pub fn open_ordered<'a>(
        roots: impl IntoIterator<Item = (&'a Path, Option<&'a Name>)>,
    ) -> Result<Self, Error> {
        let mut repos: Vec<RecipeRepo> = Vec::new();
        let mut named = BTreeSet::new();
        let mut problems = Vec::new();
        for (path, name) in roots {
            let mut repo = RecipeRepo::open(path)?;
            if let Some(name) = name {
                repo.name = name.clone();
                named.insert(name.clone());
            } else {
                for base in &repo.extends {
                    if !repos.iter().any(|r| r.name == *base) {
                        problems.push(Problem::new(
                            "R004",
                            format!(
                                "recipe repository {} extends {base}, which is not listed before it",
                                repo.name
                            ),
                        ));
                    }
                }
            }
            repos.push(repo);
        }
        Self::collect(repos, named, problems)
    }

    /// Opens `repos` in merge order under their supplied names. As in
    /// [`Repos::open_ordered`], replacement membership is checked when a
    /// recipe or its options are read, not during inventory.
    ///
    /// # Errors
    ///
    /// As [`Repos::open`], except that standalone collisions are not checked
    /// and missing earlier bases are allowed when inventorying.
    pub fn open_as(repos: &[(Name, PathBuf)]) -> Result<Self, Error> {
        Self::open_ordered(
            repos
                .iter()
                .map(|(name, path)| (path.as_path(), Some(name))),
        )
    }

    /// Attaches a trusted runner's content evidence for explicitly named overlay roots.
    /// This overrides VCS inspection for those roots. The runner must verify the
    /// identities and protect the recipe trees it attaches them to. A `None`
    /// entry reports that an overlay could not be captured and leaves it dirty
    /// with no commit or content identity.
    ///
    /// # Errors
    ///
    /// Returns `R004` if a name is not an explicitly named root.
    pub fn with_overlay_identities(
        mut self,
        identities: BTreeMap<Name, Option<OverlayIdentity>>,
    ) -> Result<Self, Error> {
        if let Some(name) = identities.keys().find(|name| !self.named.contains(*name)) {
            return Err(Error::Problems(vec![Problem::new(
                "R004",
                format!("overlay evidence for {name} needs an explicitly named recipe root"),
            )]));
        }
        self.overlay_identities = identities;
        Ok(self)
    }

    pub(crate) fn overlay_identity(&self, name: &Name) -> Option<&Option<OverlayIdentity>> {
        self.overlay_identities.get(name)
    }

    /// Supplies verified option declarations for replaced dependency targets.
    /// The caller must obtain each entry from the winning recipe in the
    /// target's own repository stack. An empty entry declares no options.
    /// These entries override declarations used for dependency checks and
    /// build views, not the local checks when evaluating a recipe or reading
    /// its options with [`Repos::options`].
    pub fn with_dependency_options(
        mut self,
        declarations: Arc<BTreeMap<Name, Vec<OptionDecl>>>,
    ) -> Self {
        self.dependency_options = declarations;
        self
    }

    /// The supplied declarations for a replaced dependency target, if any.
    pub(crate) fn dependency_options(&self, name: &Name) -> Option<&[OptionDecl]> {
        self.dependency_options.get(name).map(Vec::as_slice)
    }

    pub(crate) fn reopen(&self) -> Result<Self, Error> {
        Self::open_ordered(
            self.repos
                .iter()
                .map(|repo| (repo.path.as_path(), self.named.get(&repo.name))),
        )
        .map(|repos| repos.with_dependency_options(Arc::clone(&self.dependency_options)))
    }

    /// The repositories `opened`, with the problems already found, after
    /// recording every name used twice and indexing their recipes.
    fn collect(
        opened: Vec<RecipeRepo>,
        named: BTreeSet<Name>,
        mut problems: Vec<Problem>,
    ) -> Result<Self, Error> {
        let mut repos: Vec<RecipeRepo> = Vec::new();
        let mut packages: BTreeMap<Name, Vec<usize>> = BTreeMap::new();
        for repo in opened {
            if repos.iter().any(|r| r.name == repo.name) {
                problems.push(Problem::new(
                    "R004",
                    format!("recipe repository {} is listed twice", repo.name),
                ));
            }
            let index = repos.len();
            let local = recipe_dirs(&repo.path, &mut problems);
            for name in &repo.replace {
                if local.binary_search(name).is_err() {
                    problems.push(Problem::new(
                        "R023",
                        format!(
                            "recipe repository {} replaces {name} but has no {RECIPES}/{name}/{RECIPE_FILE}",
                            repo.name
                        ),
                    ));
                } else if !named.contains(&repo.name) {
                    let earlier = packages.get(name).into_iter().flatten().map(|&i| &repos[i]);
                    problems.extend(replacement_base_problem(&repo, name, earlier));
                }
            }
            let mut bases = None;
            for name in local {
                if !named.contains(&repo.name)
                    && let Some(earlier) = packages
                        .get(&name)
                        .into_iter()
                        .flatten()
                        .map(|&i| &repos[i])
                        .filter(|earlier| earlier.name != repo.name)
                        .find(|earlier| {
                            repo.extends.is_empty()
                                || (earlier.extends.is_empty()
                                    && !named.contains(&earlier.name)
                                    && !bases
                                        .get_or_insert_with(|| extended_repos(&repo, &repos))
                                        .contains(&earlier.name))
                        })
                {
                    problems.push(Problem::new(
                        "R024",
                        format!(
                            "{} and {} both define {name}, but at least one is a standalone recipe repository and they are unrelated. To use both, rename {name} in {} or extend {} and list {name} in replace",
                            earlier.name, repo.name, repo.name, earlier.name
                        ),
                    ));
                }
                packages.entry(name).or_default().push(index);
            }
            repos.push(repo);
        }
        if problems.is_empty() {
            Ok(Self {
                repos,
                named,
                overlay_identities: BTreeMap::new(),
                packages,
                dependency_options: Arc::default(),
            })
        } else {
            Err(Error::Problems(problems))
        }
    }

    /// The repositories, lowest priority first.
    pub fn repos(&self) -> &[RecipeRepo] {
        &self.repos
    }

    /// The option declarations of the package `name`, merged from its
    /// `options.stav` files, or read only from the winning repository for
    /// a replacement. Returns `None` when no selected file exists.
    ///
    /// # Errors
    ///
    /// Returns `R023` for an invalid replacement, or `R071` and `R072`
    /// for an options file that breaks a rule of the option grammar.
    pub fn options(&self, name: &Name) -> Result<Option<PackageOptions>, Error> {
        self.package_options(name).map_err(Error::Problems)
    }

    fn package_options(&self, name: &Name) -> Result<Option<PackageOptions>, Vec<Problem>> {
        let roots = self.option_roots(name).map_err(|problem| vec![problem])?;
        Ok(read_options(&roots, name)?.map(|decls| PackageOptions {
            declarations: decls.to_index(),
        }))
    }

    /// The option declarations by package name, as an index records them.
    /// Includes entries supplied by [`Repos::with_dependency_options`] even
    /// when empty or when the target has no recipe in these repositories.
    /// Other packages are included only when they have an options file.
    ///
    /// # Errors
    ///
    /// Returns the problems described by [`Repos::options`] for packages
    /// without supplied declarations.
    pub fn option_declarations(&self) -> Result<BTreeMap<Name, Vec<OptionDecl>>, Error> {
        let mut out = (*self.dependency_options).clone();
        let mut problems = Vec::new();
        for name in self.packages.keys() {
            if self.dependency_options.contains_key(name) {
                continue;
            }
            match self.package_options(name) {
                Ok(Some(options)) => {
                    out.insert(name.clone(), options.declarations);
                }
                Ok(None) => {}
                Err(found) => problems.extend(found),
            }
        }
        if problems.is_empty() {
            Ok(out)
        } else {
            Err(Error::Problems(problems))
        }
    }

    /// The names of every package, in order.
    pub fn packages(&self) -> impl Iterator<Item = &Name> {
        self.packages.keys()
    }

    /// The repositories that have a recipe for the package `name`, lowest
    /// priority first, including recipes ignored in favor of a replacement.
    pub fn repos_with(&self, name: &Name) -> impl Iterator<Item = &RecipeRepo> {
        self.packages
            .get(name)
            .into_iter()
            .flatten()
            .map(|&index| &self.repos[index])
    }

    /// The single effective repository for a replacement, or `None` if
    /// the recipes merge. Validate named roots here because they can be
    /// collected with only the bases needed for a particular origin.
    pub(crate) fn replacement(&self, name: &Name) -> Result<Option<&RecipeRepo>, Problem> {
        let Some(indices) = self.packages.get(name) else {
            return Ok(None);
        };
        let mut replaced = false;
        for (pos, &index) in indices.iter().enumerate() {
            let repo = &self.repos[index];
            if repo.replace.contains(name) {
                if self.named.contains(&repo.name) {
                    let earlier = indices[..pos].iter().map(|&i| &self.repos[i]);
                    if let Some(problem) = replacement_base_problem(repo, name, earlier) {
                        return Err(problem);
                    }
                }
                replaced = true;
            }
        }
        Ok(indices.last().filter(|_| replaced).map(|&i| &self.repos[i]))
    }

    /// The roots to consult for a package's options. An ordinary package
    /// can get options from a repository without a `package.stav` for it.
    pub(crate) fn option_roots(&self, name: &Name) -> Result<Vec<&RecipeRepo>, Problem> {
        Ok(self.option_roots_for(self.replacement(name)?))
    }

    fn option_roots_for<'a>(&'a self, replacement: Option<&'a RecipeRepo>) -> Vec<&'a RecipeRepo> {
        replacement.map_or_else(|| self.repos.iter().collect(), |winner| vec![winner])
    }

    fn replacement_warning(&self, name: &Name, winner: &RecipeRepo) -> Option<FileDiagnostic> {
        let ignored = self
            .repos_with(name)
            .filter(|repo| repo.name != winner.name && !repo.extends.is_empty())
            .map(|repo| repo.name.as_str())
            .collect::<Vec<_>>();
        if ignored.is_empty() {
            return None;
        }
        Some(FileDiagnostic {
            file: None,
            diagnostic: Diagnostic::warning(
                "BW116",
                Span { start: 0, end: 0 },
                format!(
                    "using the complete recipe for {name} from {} and ignoring overlays {}",
                    winner.name,
                    ignored.join(", ")
                ),
            ),
        })
    }

    /// The host path of the file at the sandbox path `path`, which is below
    /// `/build/recipes/<repo>/` or `/build/common/<repo>/`.
    pub fn host_path(&self, path: &str) -> Option<PathBuf> {
        let (dir, rest) = if let Some(rest) = path.strip_prefix("/build/recipes/") {
            (RECIPES, rest)
        } else {
            ("common", path.strip_prefix("/build/common/")?)
        };
        let (repo, rest) = rest.split_once('/')?;
        let repo = self.repos.iter().find(|r| r.name.as_str() == repo)?;
        let rel = Path::new(rest);
        let safe = rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
        safe.then(|| repo.path.join(dir).join(rel))
    }

    /// Evaluates the package `name` for every variant it builds, with
    /// every option at its default.
    ///
    /// The recipe and its overlays are checked once, then evaluated with
    /// the `dynamic` target first, which decides the variants. Every other
    /// variant is evaluated with its own values of the `laft/target`
    /// module and converted.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Problems`] for a package no repository defines, an
    /// invalid replacement or invalid option declarations. Returns a [`Report`]
    /// when the recipe does not type check or evaluate, or when it breaks
    /// one of the recipe rules of the crate documentation.
    pub fn evaluate(&self, name: &Name) -> Result<Evaluation, Error> {
        self.evaluate_with(name, &BTreeMap::new())
    }

    /// [`Repos::evaluate`] with the option values `set`, which must name
    /// only options the package declares, and for a sum type option only
    /// tags it declares.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Problems`] with `R073` for a set the package does
    /// not declare, and otherwise what [`Repos::evaluate`] returns.
    pub fn evaluate_with(
        &self,
        name: &Name,
        set: &BTreeMap<String, OptionValue>,
    ) -> Result<Evaluation, Error> {
        let Some(indices) = self.packages.get(name) else {
            return Err(Error::Problems(vec![Problem::new(
                "R001",
                format!("no recipe repository defines package {name}"),
            )]));
        };
        let replacement = self
            .replacement(name)
            .map_err(|problem| Error::Problems(vec![problem]))?;
        let repos: Vec<_> = replacement.map_or_else(
            || indices.iter().map(|&i| &self.repos[i]).collect(),
            |winner| vec![winner],
        );
        let option_roots = self.option_roots_for(replacement);
        let declared = read_options(&option_roots, name).map_err(Error::Problems)?;
        let bad = match &declared {
            Some(decls) => decls.problems(&format!("the build of {name}"), set),
            None if set.is_empty() => Vec::new(),
            None => vec![format!(
                "the build of {name} sets an option, which the package declares none of"
            )],
        };
        if !bad.is_empty() {
            return Err(Error::Problems(
                bad.into_iter().map(|m| Problem::new("R073", m)).collect(),
            ));
        }
        let roots: Vec<PathBuf> = repos.iter().map(|r| r.path.clone()).collect();
        let mut host = host::host(roots.clone(), Scope::Package(name.to_string()));
        if let Some(decls) = &declared {
            host.host_modules.push(decls.module());
        }
        let spec = RootSpec::new(
            "Recipes",
            roots
                .iter()
                .map(|r| r.join(RECIPES).join(name.as_str()).join(RECIPE_FILE))
                .collect(),
            roots.iter().map(ImportRoot::new).collect(),
        );
        let warning = replacement.and_then(|winner| self.replacement_warning(name, winner));
        let report_error = |report: Report| {
            if let Some(warning) = &warning {
                Error::Report(report.with_items(report.iter().cloned().chain([warning.clone()])))
            } else {
                Error::Report(report)
            }
        };
        let checked = stav::check(&host, &spec).map_err(|e| report_error(own_codes(&e)))?;
        let evaluate = |variant| {
            evaluate_variant(
                &checked,
                name,
                &repos,
                self,
                variant,
                declared.as_ref(),
                set,
            )
            .map_err(report_error)
        };
        let first = evaluate(Variant::Dynamic)?;
        let mut recipes = Vec::new();
        let builds = convert::builds_for_arch(&repos, first.arch.as_deref());
        for variant in first.variants.iter().copied().collect::<BTreeSet<_>>() {
            if !builds {
                break;
            }
            let recipe = if variant == Variant::Dynamic {
                first.recipe.clone()
            } else {
                evaluate(variant)?.recipe
            };
            recipes.push(recipe);
        }
        let warnings = checked.diagnostics(checked.warnings().iter().cloned().chain(warning));
        Ok(Evaluation { recipes, warnings })
    }
}

fn extended_repos<'a>(repo: &'a RecipeRepo, earlier: &'a [RecipeRepo]) -> BTreeSet<&'a Name> {
    let mut seen = BTreeSet::new();
    let mut pending: Vec<_> = repo.extends.iter().collect();
    while let Some(name) = pending.pop() {
        if seen.insert(name)
            && let Some(base) = earlier.iter().find(|base| base.name == *name)
        {
            pending.extend(&base.extends);
        }
    }
    seen
}

fn replacement_base_problem<'a>(
    repo: &RecipeRepo,
    name: &Name,
    earlier: impl IntoIterator<Item = &'a RecipeRepo>,
) -> Option<Problem> {
    (!earlier.into_iter().any(|base| repo.extends.contains(&base.name))).then(|| {
        Problem::new(
            "R023",
            format!(
                "recipe repository {} replaces {name} but no earlier repository it extends has a recipe for {name}",
                repo.name
            ),
        )
    })
}

fn read_options(
    roots: &[&RecipeRepo],
    name: &Name,
) -> Result<Option<options::Declarations>, Vec<Problem>> {
    let (declared, found) = options::declarations(roots, name);
    if found.is_empty() {
        Ok(declared)
    } else {
        Err(found
            .into_iter()
            .map(|f| Problem::new(f.diagnostic.code, f.diagnostic.message))
            .collect())
    }
}

/// Evaluates the checked recipe of `name` for `variant`, checks it against
/// the recipe rules and converts it. `repos` are the effective recipe
/// repositories and `all` is the full stack used for dependency checks.
/// `declared_options` and `set` are the declarations and chosen values.
fn evaluate_variant(
    checked: &Checked,
    name: &Name,
    repos: &[&RecipeRepo],
    all: &Repos,
    variant: Variant,
    declared_options: Option<&options::Declarations>,
    set: &BTreeMap<String, OptionValue>,
) -> Result<OneVariant, Report> {
    let target = Target::new(variant);
    let mut values = target.values();
    if let Some(decls) = declared_options {
        decls.apply(&mut values, set);
    }
    // The errors of any step are reported with the warnings of the check.
    let failed = |errors: Vec<FileDiagnostic>| {
        checked.diagnostics(errors.into_iter().chain(checked.warnings().iter().cloned()))
    };
    let evaluated = checked
        .eval_with(&Limits::default(), &values)
        .map_err(|e| failed(e.iter().cloned().collect()))?;
    let mut found = Vec::new();
    let declared = match evaluated.value_at(&AttrPath::new(["packages"])) {
        Ok(Value::Map(entries)) => entries.iter().map(|(k, _)| k.clone()).collect(),
        _ => Vec::new(),
    };
    for other in declared.iter().filter(|k| *k != name.as_str()) {
        let span = evaluated
            .spans(&AttrPath::new(["packages", other.as_str()]))
            .first()
            .copied();
        found.push(FileDiagnostic {
            file: span.map(|s| s.file),
            diagnostic: Diagnostic::error(
                "R001",
                span.map_or(Span { start: 0, end: 0 }, |s| s.span),
                format!(
                    "{RECIPES}/{name}/{RECIPE_FILE} declares package \"{other}\", expected \"{name}\""
                ),
            ),
        });
    }
    if !declared.iter().any(|k| k == name.as_str()) {
        found.push(FileDiagnostic {
            file: None,
            diagnostic: Diagnostic::error(
                "R001",
                Span { start: 0, end: 0 },
                format!("{RECIPES}/{name}/{RECIPE_FILE} declares no package \"{name}\""),
            ),
        });
    }
    if !found.is_empty() {
        return Err(failed(found));
    }
    let package: schema::Package = evaluated
        .get(&AttrPath::new(["packages", name.as_str()]))
        .map_err(|e| failed(e.iter().cloned().collect()))?;
    let variants = package.variants.clone();
    let arch = package.arch.clone();
    let mut cx = Cx {
        evaluated: &evaluated,
        name,
        target,
        repos,
        all_repos: all,
        found: Vec::new(),
    };
    let recipe = convert::convert(&mut cx, package);
    match recipe {
        Some(mut recipe) if cx.found.is_empty() => {
            if let Some(decls) = declared_options {
                recipe.option_values = decls.resolve(set);
            }
            Ok(OneVariant {
                recipe,
                variants,
                arch,
            })
        }
        _ => Err(failed(cx.found)),
    }
}

/// Reports the codes Stav reports for what a recipe does with its own
/// files and modules as the codes of the recipe rules: an import of a
/// module no host serves as `R070`, and a path or import that leaves the
/// recipe repositories, which Stav reports as `E0702`, as `R002`.
pub(crate) fn own_codes(report: &Report) -> Report {
    report.with_items(report.iter().map(|item| {
        match item.diagnostic.code {
        "E0701" if quoted(&item.diagnostic.message) == Some(OPTIONS_MODULE) => FileDiagnostic {
            file: item.file,
            diagnostic: Diagnostic::error(
                "R070",
                item.diagnostic.span,
                format!("the file imports {OPTIONS_MODULE}, which its package declares no options for"),
            )
            .with_help(format!(
                "declare the options in {RECIPES}/<name>/options.stav, or drop the import"
            )),
        },
        "E0702" => FileDiagnostic {
            file: item.file,
            diagnostic: Diagnostic::error(
                "R002",
                item.diagnostic.span,
                quoted(&item.diagnostic.message).map_or_else(
                    || "the path leaves the recipe repository".to_owned(),
                    |path| format!("the path `{path}` leaves the recipe repository"),
                ),
            )
            .with_help(format!(
                "a recipe reads files only from {RECIPES}/<name>/ and {COMMON}/ of its repository"
            )),
        },
        _ => item.clone(),
    }
    }))
}

/// The first text between backticks in `message`, which is how Stav
/// names the path it reports.
fn quoted(message: &str) -> Option<&str> {
    let (_, rest) = message.split_once('`')?;
    rest.split_once('`').map(|(path, _)| path)
}

/// A recipe evaluated for one variant, with what decides the others.
struct OneVariant {
    recipe: Recipe,
    variants: Vec<Variant>,
    arch: Option<Vec<String>>,
}

/// Evaluates the descriptor of the repository at `path`.
fn descriptor(path: &Path) -> Result<RecipeRepo, Error> {
    let host = host::host(vec![path.to_path_buf()], Scope::Descriptor);
    let spec = RootSpec::new(
        "RecipeRepos",
        vec![path.join(DESCRIPTOR)],
        vec![ImportRoot::new(path)],
    );
    let checked = stav::check(&host, &spec).map_err(|e| Error::Report(own_codes(&e)))?;
    let evaluated = checked.eval(&Limits::default()).map_err(|e| {
        Error::Report(checked.diagnostics(e.iter().chain(checked.warnings().iter()).cloned()))
    })?;
    let repos: BTreeMap<String, schema::RecipeRepo> = evaluated
        .get(&AttrPath::new(["repos"]))
        .map_err(Error::Report)?;
    let problem = |message: String| Error::Problems(vec![Problem::new("R004", message)]);
    let mut repos = repos.into_iter();
    let (Some((name, repo)), None) = (repos.next(), repos.next()) else {
        return Err(problem(format!(
            "{} does not declare exactly one recipe_repo block",
            path.join(DESCRIPTOR).display()
        )));
    };
    let name: Name = name
        .parse()
        .map_err(|e| problem(format!("recipe repository name {name} is invalid: {e}")))?;
    let extends = repo
        .extends
        .iter()
        .map(|e| {
            e.parse()
                .map_err(|err| problem(format!("{name} extends {e}, which is invalid: {err}")))
        })
        .collect::<Result<_, _>>()?;
    let replace = repo
        .replace
        .iter()
        .map(|recipe| {
            recipe.parse().map_err(|err| {
                problem(format!(
                    "{name} replaces {recipe}, which is not a recipe name: {err}"
                ))
            })
        })
        .collect::<Result<_, _>>()?;
    let publish = publish_sets(
        &name,
        evaluated
            .get(&AttrPath::new(["publish"]))
            .map_err(Error::Report)?,
    )?;
    let profiles = profiles(
        &name,
        evaluated
            .get(&AttrPath::new(["profiles"]))
            .map_err(Error::Report)?,
    )?;
    Ok(RecipeRepo {
        name,
        path: path.to_path_buf(),
        arch: repo.arch.into_iter().collect(),
        extends,
        replace,
        toolchain_epoch: repo.toolchain_epoch,
        source_mirrors: repo.source_mirrors,
        publish,
        profiles,
    })
}

/// The extra option sets of a descriptor, under the name of each set,
/// with every recipe name checked.
fn publish_sets(
    repo: &Name,
    sets: BTreeMap<String, schema::PublishSet>,
) -> Result<BTreeMap<String, PublishSet>, Error> {
    let problem = |message: String| Error::Problems(vec![Problem::new("R004", message)]);
    let mut out = BTreeMap::new();
    for (name, set) in sets {
        let recipe: Name = set.recipe.parse().map_err(|e| {
            problem(format!(
                "{repo} publishes the set {name} for {}, which is invalid: {e}",
                set.recipe
            ))
        })?;
        out.insert(
            name.clone(),
            PublishSet {
                name,
                recipe,
                options: set.options,
            },
        );
    }
    Ok(out)
}

/// The profiles of a descriptor, with every profile and recipe name
/// checked.
fn profiles(
    repo: &Name,
    raw: BTreeMap<String, schema::Profile>,
) -> Result<BTreeMap<String, Profile>, Error> {
    let problem = |message: String| Error::Problems(vec![Problem::new("R004", message)]);
    let mut out = BTreeMap::new();
    for (name, profile) in raw {
        let mut package = BTreeMap::new();
        for (recipe, set) in profile.package {
            let recipe: Name = recipe.parse().map_err(|e| {
                problem(format!(
                    "{repo} declares the profile {name} for {recipe}, which is invalid: {e}"
                ))
            })?;
            package.insert(recipe, set.options);
        }
        out.insert(name, Profile { package });
    }
    Ok(out)
}

/// Returns the names of the recipe directories of the repository `path`.
fn recipe_dirs(path: &Path, problems: &mut Vec<Problem>) -> Vec<Name> {
    let Ok(entries) = fs::read_dir(path.join(RECIPES)) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        if !entry.path().join(RECIPE_FILE).is_file() {
            continue;
        }
        let dir = entry.file_name();
        let dir = dir.to_string_lossy();
        match dir.parse::<Name>() {
            Ok(name) => names.push(name),
            Err(e) => problems.push(Problem::new(
                "R003",
                format!("{RECIPES}/{dir} is not named after a package: {e}"),
            )),
        }
    }
    names.sort();
    names
}
