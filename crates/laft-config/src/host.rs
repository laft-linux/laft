//! The host side of the system configuration: prelude, base part, std
//! catalog, the `Pkg` symbol type and implicit primary groups.

use std::path::Path;

use laft_core::PkgRef;
use stav::{Host, ImplicitRefs, Source, SymbolType, Value};

use crate::loader::DiskLoader;

/// The schema of the system configuration.
const PRELUDE: &str = include_str!("../stav/prelude/system.stav");

/// The part every system includes before its entry file.
const BASE: &str = include_str!("../stav/std/base.stav");

/// The name of the prelude in diagnostics.
pub(crate) const PRELUDE_NAME: &str = "<prelude>/system.stav";

/// The name of the base part in diagnostics.
pub(crate) const BASE_NAME: &str = "std/base.stav";

/// Returns the host of a system configuration in `root_dir`, with the
/// generated `PackageOptions` module `package_module` in front of the
/// prelude.
pub(crate) fn host(root_dir: &Path, package_module: &str) -> Host {
    let mut host = Host::new(DiskLoader::new(root_dir));
    host.prelude
        .push(Source::new(crate::options::MODULE_NAME, package_module));
    host.prelude.push(Source::new(PRELUDE_NAME, PRELUDE));
    finish(host)
}

/// Returns the host that the host interface of the system configuration
/// describes: the prelude without the package options, which come from the
/// repositories of one machine, and the std catalog.
pub(crate) fn interface_host() -> Host {
    let mut host = Host::new(DiskLoader::new(Path::new("/")));
    host.prelude.push(Source::new(PRELUDE_NAME, PRELUDE));
    finish(host)
}

/// Returns the host of a system configuration in `root_dir` whose
/// `package` fields accept any assignment, for reads that need the
/// repositories of a configuration whose option declarations may be
/// stale. No package options module is part of this prelude.
pub(crate) fn host_lenient(root_dir: &Path) -> Host {
    const SYSTEM: &str = "  package:       PackageOptions = PackageOptions {}\n";
    const VIEW: &str = "  package:      PackageOptions = PackageOptions {}\n";
    let lenient = PRELUDE
        .replace(
            SYSTEM,
            "  package:       Map<Str, Map<Str, OptValue>> = {}\n",
        )
        .replace(VIEW, "  package:      Map<Str, Map<Str, OptValue>> = {}\n");
    let mut host = Host::new(DiskLoader::new(root_dir));
    host.prelude.push(Source::new(PRELUDE_NAME, lenient));
    let mut host = finish(host);
    host.symbols.push(SymbolType {
        name: "OptValue".to_owned(),
        words: true,
        strings: true,
        constructor: "opt".to_owned(),
        parse: |text| Ok(text.to_owned()),
    });
    host
}

/// Completes `host` with the parts every configuration shares.
fn finish(mut host: Host) -> Host {
    host.implicit_parts.push(Source::new(BASE_NAME, BASE));
    host.symbols = vec![SymbolType {
        name: "Pkg".to_owned(),
        words: true,
        strings: false,
        constructor: "pkg".to_owned(),
        parse: parse_pkg,
    }];
    host.implicit_refs.push(ImplicitRefs {
        target: "Group".to_owned(),
        labels: implicit_groups,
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

/// Returns the names of the implicit primary groups of the root value
/// `root`: one for every user without an explicit `group` whose name no
/// declared group has.
pub(crate) fn implicit_groups(root: &Value) -> Vec<String> {
    let users = root.get("system").and_then(|s| s.get("users"));
    let entries = |field| match users.and_then(|u| u.get(field)) {
        Some(Value::Map(entries)) => entries.as_slice(),
        _ => &[],
    };
    let groups = entries("groups");
    entries("accounts")
        .iter()
        .filter(|(_, user)| matches!(user.get("group"), Some(Value::None) | None))
        .filter(|(name, _)| !groups.iter().any(|(group, _)| group == name))
        .map(|(name, _)| name.clone())
        .collect()
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
