//! Permission checks for configuration sources and path literals.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use stav::{Diagnostic, FileDiagnostic, FileId, Span};

use crate::{LoadOptions, Report};

#[path = "acl.rs"]
mod acl;

const OWNERSHIP_HELP: &str = "configuration files must be owned by root (chown root:root)";
const HELP: &str = "configuration files must be writable only by root (chmod g-w, o-w)";

/// Permission findings shared with the loader while Stav checks sources.
#[derive(Debug, Clone)]
pub(crate) struct Trust {
    enabled: bool,
    options: LoadOptions,
    state: Rc<RefCell<State>>,
}

struct Finding {
    message: String,
    help: &'static str,
}

#[derive(Debug, Default)]
struct State {
    verified_dirs: BTreeMap<PathBuf, (u64, u64, i64, i64)>,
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

    /// Walks `root` and every file and directory below it, following
    /// symbolic links and walking a directory reached twice once. When
    /// permissions are enforced, `root`, the directories on the path to it
    /// and every entry below it are checked as [`Trust::check`] does.
    ///
    /// # Errors
    ///
    /// Returns an I/O error whose message starts with the path of the entry
    /// that failed: one that cannot be inspected, a directory that cannot be
    /// listed, or a symbolic link whose target does not exist.
    pub(crate) fn check_tree(&self, root: &Path, at: Option<(FileId, Span)>) -> io::Result<bool> {
        let mut trusted = self.check(root, at).map_err(named(root))?;
        let mut walked = BTreeSet::new();
        let mut pending = vec![fs::canonicalize(root).map_err(named(root))?];
        while let Some(dir) = pending.pop() {
            if !walked.insert(dir.clone()) {
                continue;
            }
            let mut children = fs::read_dir(&dir)
                .and_then(|entries| {
                    entries
                        .map(|entry| entry.map(|entry| entry.path()))
                        .collect::<io::Result<Vec<_>>>()
                })
                .map_err(named(&dir))?;
            children.sort();
            for child in children {
                let target = fs::metadata(&child).map_err(|e| {
                    if fs::symlink_metadata(&child).is_ok_and(|m| m.is_symlink()) {
                        io::Error::new(
                            e.kind(),
                            format!("{}: the symbolic link has no target", child.display()),
                        )
                    } else {
                        named(&child)(e)
                    }
                })?;
                trusted &= self.check(&child, at).map_err(named(&child))?;
                if target.is_dir() {
                    pending.push(fs::canonicalize(&child).map_err(named(&child))?);
                }
            }
        }
        Ok(trusted)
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
        let message = inspect_metadata(&path, &metadata, acl.as_deref(), self.options.numeric_ids)?;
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

    /// Reuses verified directory ACLs while the inode and change time match.
    ///
    /// Metadata is checked each time so ownership, mode, ACL and inode changes
    /// invalidate the cache.
    fn inspect(
        &self,
        path: &Path,
        at: Option<(FileId, Span)>,
        safe: &mut bool,
    ) -> io::Result<fs::Metadata> {
        let metadata = fs::symlink_metadata(path)?;
        let stamp = (
            metadata.dev(),
            metadata.ino(),
            metadata.ctime(),
            metadata.ctime_nsec(),
        );
        if metadata.is_dir() && self.state.borrow().verified_dirs.get(path) == Some(&stamp) {
            return Ok(metadata);
        }
        let acl = if metadata.is_symlink() {
            None
        } else {
            acl::read_path(path)?
        };
        if let Some(message) =
            inspect_metadata(path, &metadata, acl.as_deref(), self.options.numeric_ids)?
        {
            *safe = false;
            self.record(path, at, message);
        } else if metadata.is_dir() {
            self.state
                .borrow_mut()
                .verified_dirs
                .insert(path.to_path_buf(), stamp);
        }
        Ok(metadata)
    }

    fn record(&self, path: &Path, at: Option<(FileId, Span)>, finding: Finding) {
        let mut state = self.state.borrow_mut();
        if state.seen.insert(path.to_path_buf()) {
            let span = at.map_or(Span { start: 0, end: 0 }, |(_, span)| span);
            let diagnostic = if self.options.allow_unsafe_permissions {
                Diagnostic::warning("C1304", span, finding.message)
            } else {
                Diagnostic::error("C1304", span, finding.message)
            };
            state.findings.push(FileDiagnostic {
                file: at.map(|(file, _)| file),
                diagnostic: diagnostic.with_help(finding.help),
            });
        }
    }

    pub(crate) fn findings(&self) -> Vec<FileDiagnostic> {
        self.state.borrow().findings.clone()
    }

    /// Combines permission findings with the language diagnostics.
    ///
    /// A permission denial suppresses all unrelated errors and warnings until
    /// trust is restored. This keeps denied-read diagnostics from obscuring
    /// the actionable permission findings or repeating untrusted paths.
    pub(crate) fn report(&self, report: Report) -> Report {
        let findings = self.findings();
        let denied = findings
            .iter()
            .any(|item| item.diagnostic.severity == stav::Severity::Error);
        if denied {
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
    inspect_metadata(path, &metadata, acl.as_deref(), false)
        .map(|finding| finding.map(|finding| finding.message))
}

fn inspect_metadata(
    path: &Path,
    metadata: &fs::Metadata,
    acl: Option<&[u8]>,
    numeric_ids: bool,
) -> io::Result<Option<Finding>> {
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
    if metadata.uid() != 0
        && !metadata.is_symlink()
        && metadata.mode() & 0o200 == 0
        && writer.is_none()
    {
        return Ok(Some(Finding {
            message: format!(
                "{} is owned by user \"{}\"",
                path.display(),
                account_name("passwd", metadata.uid(), numeric_ids)
            ),
            help: OWNERSHIP_HELP,
        }));
    }
    let writer = if metadata.uid() != 0 {
        Some(acl::Writer::User(metadata.uid()))
    } else {
        writer
    };
    Ok(writer.map(|writer| {
        let reason = match writer {
            acl::Writer::User(id) => {
                format!("user \"{}\"", account_name("passwd", id, numeric_ids))
            }
            acl::Writer::Group(id) => {
                format!("group \"{}\"", account_name("group", id, numeric_ids))
            }
            acl::Writer::Other => "other users".to_owned(),
        };
        Finding {
            message: format!("{} is writable by {reason}", path.display()),
            help: HELP,
        }
    }))
}

/// Returns a function that puts `path` in front of the message of an I/O
/// error.
fn named(path: &Path) -> impl Fn(io::Error) -> io::Error + '_ {
    move |e| io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

fn account_name(database: &str, id: u32, numeric_ids: bool) -> String {
    if numeric_ids {
        return id.to_string();
    }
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
