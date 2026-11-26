//! Permission checks for configuration sources and path literals.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use stav::{Diagnostic, FileDiagnostic, FileId, Span};

use crate::{LoadOptions, Report};

#[path = "acl.rs"]
mod acl;

const HELP: &str = "configuration files must be writable only by root (chmod g-w, o-w)";

/// Permission findings shared with the loader while Stav checks sources.
#[derive(Debug, Clone)]
pub(crate) struct Trust {
    enabled: bool,
    options: LoadOptions,
    state: Rc<RefCell<State>>,
}

#[derive(Debug, Default)]
struct State {
    seen: BTreeSet<PathBuf>,
    findings: Vec<FileDiagnostic>,
}

impl Trust {
    pub(crate) fn new(options: LoadOptions) -> Self {
        Self {
            enabled: rustix::process::geteuid().is_root(),
            options,
            state: Rc::default(),
        }
    }

    /// Checks the lexical chain and every symlink target before a read.
    pub(crate) fn check(&self, path: &Path, at: Option<(FileId, Span)>) -> io::Result<bool> {
        if !self.enabled {
            return Ok(true);
        }
        let path = std::path::absolute(path)?;
        let mut links = 0;
        let mut safe = true;
        self.walk(&path, at, &mut links, &mut safe)?;
        Ok(safe || self.options.allow_unsafe_permissions)
    }

    /// Checks the opened inode's ownership, mode and effective access ACL.
    ///
    /// `path` labels findings only. The caller must check the path chain too.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if descriptor metadata or its ACL cannot be read,
    /// or if the ACL is malformed.
    pub(crate) fn check_file(
        &self,
        path: &Path,
        file: &fs::File,
        at: Option<(FileId, Span)>,
    ) -> io::Result<bool> {
        if !self.enabled {
            return Ok(true);
        }
        let path = std::path::absolute(path)?;
        let metadata = file.metadata()?;
        let acl = acl::read_file(file)?;
        let message = inspect_metadata(&path, &metadata, acl.as_deref())?;
        let safe = message.is_none();
        if let Some(message) = message {
            self.record(&path, at, message);
        }
        Ok(safe || self.options.allow_unsafe_permissions)
    }

    fn walk(
        &self,
        path: &Path,
        at: Option<(FileId, Span)>,
        links: &mut usize,
        safe: &mut bool,
    ) -> io::Result<PathBuf> {
        let mut current = PathBuf::from("/");
        self.inspect(&current, at, safe)?;
        for component in path.components() {
            match component {
                Component::RootDir | Component::CurDir => continue,
                Component::ParentDir => {
                    current.pop();
                }
                Component::Normal(name) => current.push(name),
                Component::Prefix(_) => unreachable!("Linux paths have no prefix components"),
            }
            let metadata = self.inspect(&current, at, safe)?;
            if metadata.is_symlink() {
                *links += 1;
                if *links > 40 {
                    return Err(io::Error::from(rustix::io::Errno::LOOP));
                }
                let target = fs::read_link(&current)?;
                let target = if target.is_absolute() {
                    target
                } else {
                    current.parent().unwrap_or(Path::new("/")).join(target)
                };
                current = self.walk(&target, at, links, safe)?;
            }
        }
        Ok(current)
    }

    fn inspect(
        &self,
        path: &Path,
        at: Option<(FileId, Span)>,
        safe: &mut bool,
    ) -> io::Result<fs::Metadata> {
        let metadata = fs::symlink_metadata(path)?;
        let acl = if metadata.is_symlink() {
            None
        } else {
            acl::read_path(path)?
        };
        if let Some(message) = inspect_metadata(path, &metadata, acl.as_deref())? {
            *safe = false;
            self.record(path, at, message);
        }
        Ok(metadata)
    }

    fn record(&self, path: &Path, at: Option<(FileId, Span)>, message: String) {
        let mut state = self.state.borrow_mut();
        if state.seen.insert(path.to_path_buf()) {
            let span = at.map_or(Span { start: 0, end: 0 }, |(_, span)| span);
            let diagnostic = if self.options.allow_unsafe_permissions {
                Diagnostic::warning("C1304", span, message)
            } else {
                Diagnostic::error("C1304", span, message)
            };
            state.findings.push(FileDiagnostic {
                file: at.map(|(file, _)| file),
                diagnostic: diagnostic.with_help(HELP),
            });
        }
    }

    pub(crate) fn findings(&self) -> Vec<FileDiagnostic> {
        self.state.borrow().findings.clone()
    }

    pub(crate) fn report(&self, report: Report) -> Report {
        let findings = self.findings();
        let denied = findings
            .iter()
            .any(|item| item.diagnostic.severity == stav::Severity::Error);
        if denied {
            // Stav reports the denied read too, but that diagnostic hides the
            // actionable permission error and can include untrusted paths twice.
            report.with_items(findings)
        } else {
            report.with_items(report.iter().cloned().chain(findings))
        }
    }
}

#[cfg(test)]
fn inspect_path(path: &Path) -> io::Result<Option<String>> {
    let metadata = fs::symlink_metadata(path)?;
    let acl = if metadata.is_symlink() {
        None
    } else {
        acl::read_path(path)?
    };
    inspect_metadata(path, &metadata, acl.as_deref())
}

fn inspect_metadata(
    path: &Path,
    metadata: &fs::Metadata,
    acl: Option<&[u8]>,
) -> io::Result<Option<String>> {
    let writer = if metadata.is_symlink() {
        None
    } else if let Some(bytes) = acl {
        acl::writer(bytes, metadata.gid())?
    } else if metadata.mode() & 0o002 != 0 {
        Some(acl::Writer::Other)
    } else if metadata.mode() & 0o020 != 0 && metadata.gid() != 0 {
        Some(acl::Writer::Group(metadata.gid()))
    } else {
        None
    };
    let writer = if metadata.uid() != 0 {
        Some(acl::Writer::User(metadata.uid()))
    } else {
        writer
    };
    Ok(writer.map(|writer| {
        let reason = match writer {
            acl::Writer::User(id) => format!("user \"{}\"", account_name("passwd", id)),
            acl::Writer::Group(id) => format!("group \"{}\"", account_name("group", id)),
            acl::Writer::Other => "other users".to_owned(),
        };
        format!("{} is writable by {reason}", path.display())
    }))
}

fn account_name(database: &str, id: u32) -> String {
    fs::read_to_string(Path::new("/etc").join(database))
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let mut fields = line.split(':');
                let name = fields.next()?;
                fields.next()?;
                (fields.next()?.parse::<u32>().ok()? == id).then(|| name.to_owned())
            })
        })
        .unwrap_or_else(|| id.to_string())
}

#[cfg(test)]
#[path = "trust_tests.rs"]
mod tests;
