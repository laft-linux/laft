//! Converting the evaluated configuration into plain values, and finding
//! the source of each part of it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use laft_activate::{BootConfig, EtcConfig, Fs, Group};
use laft_core::{Name, PkgRef, Variant, is_valid_name};
use laft_index::PublicKey;
use laft_resolve::Request;
use laft_store::GcPolicy;
use laft_svc::ServiceConfig;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use stav::{
    AttrPath, Checked, Diagnostic, Evaluated, FileDiagnostic, FileId, SourceSpan, Span, Value,
};

use crate::{Gc, Overlay, OverlaySource, Repo, View, host};

/// The evaluated configuration, with the means to point diagnostics at its
/// sources.
pub(crate) struct Cx<'a> {
    checked: &'a Checked,
    evaluated: &'a Evaluated,
    /// The place that wrote each `Pkg` value, by its path in the value. An
    /// element of a list or set has its index as the last key.
    pkgs: BTreeMap<Vec<String>, SourceSpan>,
    /// The prelude and the base part, which diagnostics point into only
    /// when nothing else contributed.
    host_files: Vec<FileId>,
    /// The base part alone.
    base_files: Vec<FileId>,
}

impl<'a> Cx<'a> {
    /// Returns the context of `evaluated`, the evaluation of `checked`.
    pub(crate) fn new(checked: &'a Checked, evaluated: &'a Evaluated) -> Self {
        let pkgs = evaluated
            .symbol_paths("Pkg")
            .map(|(_, path, span)| (path.keys().to_vec(), span))
            .collect();
        let host_files = checked
            .files()
            .filter(|&(_, name)| {
                name == host::PRELUDE_NAME
                    || name == host::BASE_NAME
                    || name == crate::options::MODULE_NAME
            })
            .map(|(file, _)| file)
            .collect();
        let base_files = checked
            .files()
            .filter(|&(_, name)| name == host::BASE_NAME)
            .map(|(file, _)| file)
            .collect();
        Self {
            checked,
            evaluated,
            pkgs,
            host_files,
            base_files,
        }
    }

    /// Returns the value at `path`.
    pub(crate) fn value(&self, path: &[&str]) -> Option<&'a Value> {
        self.evaluated
            .value()
            .at(&AttrPath::new(path.iter().copied()))
    }

    /// Converts the value at `path`, or records why it does not convert.
    pub(crate) fn get<T: DeserializeOwned>(
        &self,
        path: &[&str],
        found: &mut Vec<FileDiagnostic>,
    ) -> Option<T> {
        self.evaluated
            .get(&AttrPath::new(path.iter().copied()))
            .map_err(|e| found.extend(e.iter().cloned()))
            .ok()
    }

    /// Returns where the attribute at `path` was written: its first
    /// contribution outside the prelude and the base part, or else its
    /// first contribution, or else that of the nearest enclosing attribute.
    pub(crate) fn span(&self, path: &[&str]) -> Option<SourceSpan> {
        (0..=path.len()).rev().find_map(|n| {
            let spans = self
                .evaluated
                .spans(&AttrPath::new(path[..n].iter().copied()));
            let own = spans.iter().find(|s| !self.host_files.contains(&s.file));
            own.or(spans.first()).copied()
        })
    }

    /// Returns where a contribution outside the prelude and the base part
    /// wrote the attribute at `path`, if one did.
    pub(crate) fn own_span(&self, path: &[&str]) -> Option<SourceSpan> {
        self.evaluated
            .spans(&AttrPath::new(path.iter().copied()))
            .into_iter()
            .find(|s| !self.host_files.contains(&s.file))
    }

    /// Whether the base part sets the attribute at `path`.
    pub(crate) fn base_sets(&self, path: &[&str]) -> bool {
        self.evaluated
            .spans(&AttrPath::new(path.iter().copied()))
            .iter()
            .any(|s| self.base_files.contains(&s.file))
    }

    /// Returns where the last element of the list or set at `path` whose
    /// text is `text` was written, or else where the list was.
    pub(crate) fn element_span(&self, path: &[&str], text: &str) -> Option<SourceSpan> {
        let items = match self.value(path) {
            Some(Value::List(items) | Value::Set(items)) => items.as_slice(),
            _ => &[],
        };
        let found = items.iter().rposition(|item| match item {
            Value::Str(s) | Value::Ref(s) => s == text,
            Value::Symbol { text: t, .. } => t == text,
            _ => false,
        });
        let Some(index) = found else {
            return self.span(path);
        };
        let index = index.to_string();
        let mut at = path.to_vec();
        at.push(&index);
        self.span(&at)
    }

    /// Returns an error about the element `text` of the list or set at
    /// `path`.
    pub(crate) fn element_error(
        &self,
        code: &'static str,
        path: &[&str],
        text: &str,
        message: impl Into<String>,
    ) -> FileDiagnostic {
        error_at(code, self.element_span(path, text), message)
    }

    /// Returns every `Pkg` value with the place that wrote it.
    pub(crate) fn symbols(&self) -> impl Iterator<Item = (&'a str, SourceSpan)> {
        self.evaluated.symbols("Pkg")
    }

    /// Returns where the `Pkg` value at `path` was written.
    pub(crate) fn pkg_span(&self, path: &[&str]) -> Option<SourceSpan> {
        let key: Vec<String> = path.iter().map(|&k| k.to_owned()).collect();
        self.pkgs.get(&key).copied()
    }

    /// Returns an error about the attribute at `path`.
    pub(crate) fn error(
        &self,
        code: &'static str,
        path: &[&str],
        message: impl Into<String>,
    ) -> FileDiagnostic {
        error_at(code, self.span(path), message)
    }

    /// Returns the place `span` names as `file:line:column`. A start inside
    /// a character names that character.
    pub(crate) fn location(&self, span: SourceSpan) -> String {
        let name = self
            .checked
            .files()
            .find(|&(file, _)| file == span.file)
            .map_or("<unknown>", |(_, name)| name);
        let text = self.checked.source(span.file).unwrap_or_default();
        let start = (0..=span.span.start.min(text.len()))
            .rev()
            .find(|&i| text.is_char_boundary(i))
            .unwrap_or(0);
        let before = text.get(..start).unwrap_or_default();
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or(before).chars().count() + 1;
        format!("{name}:{line}:{column}")
    }
}

/// Returns an error with `code` at `span`, or without a place when `span`
/// is `None`.
pub(crate) fn error_at(
    code: &'static str,
    span: Option<SourceSpan>,
    message: impl Into<String>,
) -> FileDiagnostic {
    FileDiagnostic {
        file: span.map(|s| s.file),
        diagnostic: Diagnostic::error(
            code,
            span.map_or(Span { start: 0, end: 0 }, |s| s.span),
            message,
        ),
    }
}

/// Returns `d` with the suggested fix `help`.
pub(crate) fn helped(mut d: FileDiagnostic, help: impl Into<String>) -> FileDiagnostic {
    d.diagnostic.help = Some(help.into());
    d
}

/// Returns the entries of the map at `path`, or none.
pub(crate) fn entries<'a>(cx: &Cx<'a>, path: &[&str]) -> &'a [(String, Value)] {
    match cx.value(path) {
        Some(Value::Map(entries)) => entries,
        _ => &[],
    }
}

/// Returns the `Pkg` values of the set at `path` with their paths.
fn pkg_values<'a>(cx: &Cx<'a>, path: &[&str]) -> Vec<(Vec<String>, &'a str)> {
    let items = match cx.value(path) {
        Some(Value::Set(items) | Value::List(items)) => items.as_slice(),
        _ => &[],
    };
    items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| match item {
            Value::Symbol { text, .. } => {
                let mut key: Vec<String> = path.iter().map(|&k| k.to_owned()).collect();
                key.push(i.to_string());
                Some((key, text.as_str()))
            }
            _ => None,
        })
        .collect()
}

/// Returns the package requests of the set of `Pkg` at `path`, each with
/// the place that wrote it as its origin.
pub(crate) fn requests(cx: &Cx<'_>, path: &[&str]) -> Vec<Request> {
    pkg_values(cx, path)
        .into_iter()
        .filter_map(|(key, text)| {
            let pkg = text.parse::<PkgRef>().ok()?;
            let key: Vec<&str> = key.iter().map(String::as_str).collect();
            let origin = cx
                .pkg_span(&key)
                .map_or_else(|| key.join("."), |span| cx.location(span));
            Some(Request { pkg, origin })
        })
        .collect()
}

/// Returns the package name of `text` when it names a package without a
/// version or variant.
fn bare_name(text: &str) -> Option<Name> {
    let pkg = text.parse::<PkgRef>().ok()?;
    (pkg.prefix().is_none() && pkg.variant() == Variant::default()).then(|| pkg.name().clone())
}

/// Returns the alternatives choices of the map at `path`, after recording
/// every group that is not a name and every member that is not a bare
/// package name (`C0902`).
pub(crate) fn alternatives(
    cx: &Cx<'_>,
    path: &[&str],
    found: &mut Vec<FileDiagnostic>,
) -> BTreeMap<Name, Name> {
    let mut out = BTreeMap::new();
    for (group, member) in entries(cx, path) {
        let mut at = path.to_vec();
        at.push(group);
        let Ok(name) = group.parse::<Name>() else {
            found.push(cx.error(
                "C0902",
                &at,
                format!("alternatives group `{group}` is not a valid name"),
            ));
            continue;
        };
        let Value::Symbol { text, .. } = member else {
            continue;
        };
        match bare_name(text) {
            Some(member) => {
                out.insert(name, member);
            }
            None => {
                let span = cx.pkg_span(&at).or_else(|| cx.span(&at));
                found.push(helped(error_at(
                        "C0902",
                        span,
                        format!("the choice for alternatives group `{group}` is `{text}`, not a bare package name"),
                    ),
                    "an alternatives choice names a package without `@version` or `:variant`"),
                );
            }
        }
    }
    out
}

/// Converts the identity, accounts, files, kernel modules and sysctls, and
/// adds every implicit primary group to the declared groups.
pub(crate) fn etc(cx: &Cx<'_>, found: &mut Vec<FileDiagnostic>) -> Option<EtcConfig> {
    let mut etc: EtcConfig = cx.get(&["system"], found)?;
    for (name, user) in &etc.users.accounts {
        if user.group.is_none() && !etc.users.groups.contains_key(name) {
            let group = Group {
                system: user.system,
                ..Group::default()
            };
            etc.users.groups.insert(name.clone(), group);
        }
    }
    Some(etc)
}

/// Converts the init system, services and gettys, after recording every
/// service package that is not a bare package name (`C1209`).
pub(crate) fn services(cx: &Cx<'_>, found: &mut Vec<FileDiagnostic>) -> Option<ServiceConfig> {
    let mut valid = true;
    for (service, _) in entries(cx, &["system", "services"]) {
        for (key, text) in pkg_values(cx, &["system", "services", service, "packages"]) {
            if bare_name(text).is_none() {
                valid = false;
                let key: Vec<&str> = key.iter().map(String::as_str).collect();
                found.push(helped(
                    error_at(
                        "C1209",
                        cx.pkg_span(&key),
                        format!("service {service}: package `{text}` is not a bare package name"),
                    ),
                    "a service names its packages without `@version` or `:variant`",
                ));
            }
        }
    }
    if !valid {
        return None;
    }
    cx.get(&["system"], found)
}

/// The fields of a filesystem other than its type.
#[derive(Deserialize)]
struct FsFields {
    device: Option<String>,
    options: Vec<String>,
    fsck: Option<bool>,
}

/// Converts the boot settings, filesystems and LUKS devices.
pub(crate) fn boot(cx: &Cx<'_>, found: &mut Vec<FileDiagnostic>) -> Option<BootConfig> {
    let boot = cx.get(&["system", "boot"], found);
    let luks = cx.get(&["system", "luks"], found);
    let mut fs = BTreeMap::new();
    for (mountpoint, value) in entries(cx, &["system", "fs"]) {
        let fields: FsFields = cx.get(&["system", "fs", mountpoint], found)?;
        let fstype = match value.get("fstype") {
            Some(Value::Variant {
                name, fields: None, ..
            }) => name.clone(),
            Some(variant @ Value::Variant { .. }) => match variant.get("name") {
                Some(Value::Str(name)) => name.clone(),
                _ => continue,
            },
            _ => continue,
        };
        let entry = Fs {
            device: fields.device,
            fstype,
            options: fields.options,
            fsck: fields.fsck,
        };
        fs.insert(mountpoint.clone(), entry);
    }
    Some(BootConfig {
        boot: boot?,
        fs,
        luks: luks?,
    })
}

/// The fields of the retention policy.
#[derive(Deserialize)]
struct GcFields {
    keep_generations: u64,
    keep_days: u64,
    auto: bool,
    keep_downloads: bool,
}

/// Converts the retention policy.
pub(crate) fn gc(cx: &Cx<'_>, found: &mut Vec<FileDiagnostic>) -> Option<Gc> {
    let gc: GcFields = cx.get(&["system", "gc"], found)?;
    Some(Gc {
        policy: GcPolicy {
            keep_generations: gc.keep_generations,
            keep_days: gc.keep_days,
        },
        auto: gc.auto,
        keep_downloads: gc.keep_downloads,
    })
}

/// The fields of the local build settings.
#[derive(Deserialize)]
struct BuildFields {
    missing: crate::Missing,
    dep_options: crate::DepOptions,
    jobs: u16,
    workers: u16,
}

/// Converts the local build settings.
pub(crate) fn build(cx: &Cx<'_>, found: &mut Vec<FileDiagnostic>) -> Option<crate::Build> {
    let build: BuildFields = cx.get(&["system", "build"], found)?;
    Some(crate::Build {
        missing: build.missing,
        dep_options: build.dep_options,
        jobs: build.jobs,
        workers: build.workers,
    })
}

/// The fields of a view other than its packages and alternatives.
#[derive(Deserialize)]
struct ViewFields {
    inherit: Option<String>,
    users: BTreeSet<String>,
    groups: BTreeSet<String>,
}

/// Pairs each declared view label with its parsed name, if valid and not reserved.
pub(crate) fn view_names(evaluated: &Evaluated) -> impl Iterator<Item = (&str, Option<Name>)> {
    let entries = match evaluated.value().at(&AttrPath::new(["system", "views"])) {
        Some(Value::Map(entries)) => entries.as_slice(),
        _ => &[],
    };
    entries.iter().map(|(label, _)| {
        let name = label
            .parse::<Name>()
            .ok()
            .filter(|n| !matches!(n.as_str(), "system" | "initrd"));
        (label.as_str(), name)
    })
}

/// Converts the views, after recording every view name that is not a
/// package name or is `system` or `initrd`, which name the system view and
/// the packages of the initramfs (`C0903`), and every invalid alternatives
/// choice.
pub(crate) fn views(cx: &Cx<'_>, found: &mut Vec<FileDiagnostic>) -> BTreeMap<Name, View> {
    let mut out = BTreeMap::new();
    for (label, name) in view_names(cx.evaluated) {
        let path = ["system", "views", label];
        let Some(name) = name else {
            found.push(cx.error(
                "C0903",
                &path,
                format!(
                    "`{label}` cannot name a view: it must be a package name other than `system` and `initrd`"
                ),
            ));
            continue;
        };
        let Some(fields) = cx.get::<ViewFields>(&path, found) else {
            continue;
        };
        let view = View {
            inherit: fields.inherit.is_some(),
            packages: requests(cx, &["system", "views", label, "packages"]),
            alternatives: alternatives(cx, &["system", "views", label, "alternatives"], found),
            users: fields.users,
            groups: fields.groups,
        };
        out.insert(name, view);
    }
    out
}

/// The fields of a repository as written.
#[derive(Deserialize)]
struct RepoFields {
    url: String,
    mirrors: Vec<String>,
    key: String,
    keys: Vec<String>,
    channel: String,
    profile: Option<String>,
    priority: i64,
    enable: bool,
    allow_http: bool,
}

/// Converts the repositories, after recording every repository name that
/// is not a package name (`C0803`), every URL with a scheme the client does
/// not accept (`C0801`) and every key that is not a minisign public key
/// (`C0802`).
pub(crate) fn repos(cx: &Cx<'_>, found: &mut Vec<FileDiagnostic>) -> BTreeMap<Name, Repo> {
    let mut out = BTreeMap::new();
    for (label, _) in entries(cx, &["system", "repos"]) {
        let path = ["system", "repos", label];
        let Some(fields) = cx.get::<RepoFields>(&path, found) else {
            continue;
        };
        let errors = found.len();
        let name = label.parse::<Name>().map_err(|_| {
            found.push(cx.error(
                "C0803",
                &path,
                format!("`{label}` cannot name a repository: it must be a package name"),
            ));
        });
        let urls = std::iter::once(("url", &fields.url))
            .chain(fields.mirrors.iter().map(|m| ("mirrors", m)));
        for (field, url) in urls {
            let at = ["system", "repos", label, field];
            if url.starts_with("http://") && !fields.allow_http {
                found.push(helped(
                    cx.error("C0801", &at, format!("repo {label}: `{url}` uses http:// without allow_http")),
                    "use https://, or set `allow_http = true` for a repository on a trusted network"),
                );
            } else if !["https://", "http://", "file://"]
                .iter()
                .any(|s| url.starts_with(s))
            {
                found.push(cx.error(
                    "C0801",
                    &at,
                    format!("repo {label}: `{url}` has an unsupported scheme, expected https://, http:// or file://"),
                ));
            }
        }
        let mut key = |field: &str, text: &str| {
            text.parse::<PublicKey>()
                .map_err(|e| {
                    found.push(cx.error(
                        "C0802",
                        &["system", "repos", label, field],
                        format!("repo {label}: {e}"),
                    ));
                })
                .ok()
        };
        let main = key("key", &fields.key);
        let keys: Vec<Option<PublicKey>> = fields.keys.iter().map(|k| key("keys", k)).collect();
        let profile = fields.profile.as_ref().map(|text| text.parse::<Name>());
        if let Some(Err(e)) = &profile {
            found.push(cx.error(
                "C0804",
                &["system", "repos", label, "profile"],
                format!("repo {label}: {e}"),
            ));
        }
        if let Some(Ok(name)) = &profile
            && !is_valid_name(name.as_str())
        {
            found.push(cx.error(
                "C0804",
                &["system", "repos", label, "profile"],
                format!(
                    "repo {label}: the profile {name} is not written like an option name, \
                     which the index of the profile requires"
                ),
            ));
        }
        if found.len() != errors {
            continue;
        }
        let (Ok(name), Some(main), Ok(channel), profile) = (
            name,
            main,
            fields.channel.parse::<Name>(),
            profile.map(Result::unwrap),
        ) else {
            continue;
        };
        let repo = Repo {
            url: fields.url,
            mirrors: fields.mirrors,
            key: main,
            keys: keys.into_iter().flatten().collect(),
            channel,
            profile,
            priority: fields.priority,
            enable: fields.enable,
            allow_http: fields.allow_http,
        };
        out.insert(name, repo);
    }
    out
}

/// The fields of an overlay as written.
#[derive(Deserialize)]
struct OverlayFields {
    path: Option<PathBuf>,
    url: Option<String>,
    key: Option<String>,
    order: i64,
    enable: bool,
}

/// Converts the overlays, after recording every overlay name that is not
/// a package name or is also the name of a repository (`C1706`), every
/// overlay that does not set exactly one
/// of `path` and `url`, or sets only one of `url` and `key` (`C1701`),
/// every URL that is not `https://` or `file://` (`C1704`) and every key
/// that is not a minisign public key (`C1705`).
pub(crate) fn overlays(cx: &Cx<'_>, found: &mut Vec<FileDiagnostic>) -> BTreeMap<Name, Overlay> {
    let mut out = BTreeMap::new();
    for (name, _) in entries(cx, &["system", "overlays"]) {
        let path = ["system", "overlays", name];
        let Some(fields) = cx.get::<OverlayFields>(&path, found) else {
            continue;
        };
        let mut label = name.parse::<Name>().map_err(|_| {
            found.push(cx.error(
                "C1706",
                &path,
                format!("`{name}` cannot name an overlay: it must be a package name"),
            ));
        });
        if cx.value(&["system", "repos", name]).is_some() {
            found.push(helped(
                cx.error(
                    "C1706",
                    &path,
                    format!("`{name}` cannot name an overlay: a repository has that name"),
                ),
                "rename the overlay, because builds record overlays and repositories by name",
            ));
            label = Err(());
        }
        let source = match (fields.path, fields.url, fields.key) {
            (Some(dir), None, None) => OverlaySource::Path(dir),
            (Some(_), None, Some(_)) => {
                found.push(helped(
                    cx.error(
                        "C1701",
                        &["system", "overlays", name, "key"],
                        format!("overlay {name}: key is set without url"),
                    ),
                    "remove key, which only a published overlay needs",
                ));
                continue;
            }
            (None, Some(url), Some(key)) => {
                let errors = found.len();
                if !["https://", "file://"].iter().any(|s| url.starts_with(s)) {
                    found.push(helped(
                        cx.error(
                            "C1704",
                            &["system", "overlays", name, "url"],
                            format!("overlay {name}: `{url}` is not an https:// or file:// URL"),
                        ),
                        "publish the overlay over https://, or use file:// for a local copy",
                    ));
                }
                let key = key.parse::<PublicKey>().map_err(|e| {
                    found.push(cx.error(
                        "C1705",
                        &["system", "overlays", name, "key"],
                        format!("overlay {name}: {e}"),
                    ));
                });
                match key {
                    Ok(key) if found.len() == errors => OverlaySource::Url { url, key },
                    _ => continue,
                }
            }
            (None, Some(_), None) => {
                found.push(helped(
                    cx.error(
                        "C1701",
                        &["system", "overlays", name, "url"],
                        format!("overlay {name}: url is set without key"),
                    ),
                    "set key to the root public key of the repository",
                ));
                continue;
            }
            (Some(_), Some(_), _) => {
                found.push(helped(
                    cx.error(
                        "C1701",
                        &path,
                        format!("overlay {name}: both path and url are set"),
                    ),
                    "keep path for a recipe repository on this machine, or url for a published one",
                ));
                continue;
            }
            (None, None, _) => {
                found.push(helped(
                    cx.error(
                        "C1701",
                        &path,
                        format!("overlay {name}: neither path nor url is set"),
                    ),
                    "set path to a recipe repository on this machine, or url and key for a published one",
                ));
                continue;
            }
        };
        let Ok(label) = label else {
            continue;
        };
        let overlay = Overlay {
            source,
            order: fields.order,
            enable: fields.enable,
        };
        out.insert(label, overlay);
    }
    out
}

#[cfg(test)]
#[path = "convert_tests.rs"]
mod tests;
