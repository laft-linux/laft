//! The host side of recipes: the prelude, the std catalog, the symbol types
//! and the `laft/target` module.

use std::path::PathBuf;

use laft_core::{PkgRef, Variant};
use stav::{Host, HostModule, Loader, Source, SymbolType};

use crate::Target;
use crate::loader::{RepoLoader, Scope};

/// The schema of recipes and repository descriptors.
pub(crate) const PRELUDE: &str = include_str!("../stav/prelude/recipe.stav");

/// The name of the prelude in diagnostics.
pub(crate) const PRELUDE_NAME: &str = "<prelude>/recipe.stav";

/// The import path of the target module.
pub(crate) const TARGET_MODULE: &str = "laft/target";

/// The host interfaces of recipe repositories: the name under which each
/// is installed, and the root struct of the files it checks.
const INTERFACES: [(&str, &str); 3] = [
    ("laft/recipe", "Recipes"),
    ("laft/recipe-repo", "RecipeRepos"),
    ("laft/stage", "StageFile"),
];

/// Returns the host interfaces of recipes, repository descriptors and
/// stage files, each with the name under which it is installed. From
/// them, `stav check` and editors check those files without Laft. The
/// `laft/options` module is left out, because each package declares its
/// own options.
///
/// # Errors
///
/// Returns a [`stav::HostError`] when the std catalog cannot be written
/// into an interface.
///
/// # Examples
///
/// ```
/// let interfaces = laft_build::interfaces().expect("the interfaces are written");
/// assert!(interfaces.iter().any(|(name, _)| *name == "laft/recipe"));
/// ```
pub fn interfaces() -> Result<Vec<(&'static str, String)>, stav::HostError> {
    let host = host(Vec::new(), Scope::Descriptor);
    INTERFACES
        .iter()
        .map(|&(name, root)| {
            let text = host.interface(&stav::RootSpec::new(root, Vec::new(), Vec::new()))?;
            Ok((name, text))
        })
        .collect()
}

/// Returns the host for the repositories `roots`, reading what `scope`
/// allows. The `laft/target` module holds the values of the `dynamic`
/// target, and [`Target::values`] replaces them for one evaluation.
pub(crate) fn host(roots: Vec<PathBuf>, scope: Scope) -> Host {
    with_loader(RepoLoader::new(roots, scope))
}

/// Returns the host of [`host`] that reads its files through `loader`.
pub(crate) fn with_loader(loader: impl Loader + 'static) -> Host {
    let mut host = Host::new(loader);
    host.prelude.push(Source::new(PRELUDE_NAME, PRELUDE));
    host.symbols = vec![
        SymbolType {
            name: "Pkg".to_owned(),
            words: true,
            strings: true,
            constructor: "pkg".to_owned(),
            parse: parse_pkg,
            values: Vec::new(),
            complete: false,
            values_from: None,
        },
        SymbolType {
            name: "Spdx".to_owned(),
            words: false,
            strings: false,
            constructor: "spdx".to_owned(),
            parse: parse_spdx,
            values: Vec::new(),
            complete: false,
            values_from: None,
        },
    ];
    host.host_modules.push(HostModule {
        path: TARGET_MODULE.to_owned(),
        source: Target::new(Variant::Dynamic).module_source(),
    });
    host
}

/// Returns the canonical text of a package reference such as
/// `llvm@19:static`.
pub(crate) fn parse_pkg(text: &str) -> Result<String, String> {
    text.parse::<PkgRef>()
        .map(|r| r.to_string())
        .map_err(|e| format!("`{text}` is not a package reference: {e}"))
}

/// Returns a license identifier unchanged when it is written like an SPDX
/// license or exception identifier: letters, digits, `.` and `-`,
/// optionally followed by `+`.
pub(crate) fn parse_spdx(text: &str) -> Result<String, String> {
    let id = text.strip_suffix('+').unwrap_or(text);
    let valid = !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    if valid {
        Ok(text.to_owned())
    } else {
        Err(format!(
            "`{text}` is not a license identifier of letters, digits, `.` and `-`, optionally followed by `+`"
        ))
    }
}
