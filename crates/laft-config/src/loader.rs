//! Reading the configuration files and the std catalog.

use std::borrow::Cow;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};

use stav::{ImportRoot, LoadError, Loader, MAX_SOURCE_LEN, RelPath};

use crate::LoadOptions;
use crate::trust::Trust;

/// The directory below the configuration directory that holds secrets,
/// which the configuration never reads.
const SECRETS: &str = "secrets";

/// The modules of the std catalog, by name.
const STD: [(&str, &str); 2] = [
    ("desktop", include_str!("../stav/std/desktop.stav")),
    ("services", include_str!("../stav/std/services.stav")),
];

/// Replays the checked configuration inputs without reading the filesystem.
pub(crate) fn replay(checked: &stav::Checked) -> stav::MemoryLoader {
    let loader = checked
        .inputs()
        .fold(stav::MemoryLoader::new(), |loader, (path, text)| {
            loader.with_file(path, text)
        });
    STD.into_iter()
        .fold(loader, |loader, (name, text)| loader.with_std(name, text))
}

/// Serves the std catalog from the binary and every other file from the
/// configuration directory.
#[derive(Debug, Clone)]
pub(crate) struct DiskLoader {
    root: PathBuf,
    opened: Rc<Result<OpenedRoot, LoadError>>,
    pub(crate) trust: Trust,
}

#[derive(Debug)]
struct OpenedRoot {
    path: PathBuf,
    file: fs::File,
    secrets: Option<PathBuf>,
}

impl OpenedRoot {
    fn open(root: &Path) -> Result<Self, LoadError> {
        let path = fs::canonicalize(root).map_err(error)?;
        let file = openat2(
            rustix::fs::CWD,
            &path,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )
        .map(fs::File::from)
        .map_err(|e| error(e.into()))?;
        let secrets = canonical_secrets(&path)?;
        Ok(Self {
            path,
            file,
            secrets,
        })
    }
}

impl DiskLoader {
    /// Returns a loader for the configuration directory `root`.
    pub(crate) fn new(root: &Path) -> Self {
        Self::with_options(root, LoadOptions::default())
    }

    pub(crate) fn with_options(root: &Path, options: LoadOptions) -> Self {
        Self {
            root: root.to_path_buf(),
            opened: Rc::new(OpenedRoot::open(root)),
            trust: Trust::new(options),
        }
    }

    pub(crate) fn confined(&self, path: &Path) -> Result<PathBuf, LoadError> {
        let opened = self.opened.as_ref().as_ref().map_err(Clone::clone)?;
        let real = fs::canonicalize(path).map_err(error)?;
        let inside = real
            .strip_prefix(&opened.path)
            .map_err(|_| LoadError::OutsideRoot)?;
        let lexical_secret = path
            .strip_prefix(&self.root)
            .is_ok_and(|p| p.starts_with(SECRETS));
        let secrets = canonical_secrets(&opened.path)?;
        if lexical_secret
            || inside.starts_with(SECRETS)
            || opened.secrets.as_ref().is_some_and(|p| real.starts_with(p))
            || secrets.as_ref().is_some_and(|p| real.starts_with(p))
        {
            return Err(LoadError::Other(format!(
                "files in {SECRETS}/ are never read by the configuration"
            )));
        }
        Ok(real)
    }

    fn open_confined(&self, canonical: &Path) -> Result<fs::File, LoadError> {
        let opened = self.opened.as_ref().as_ref().map_err(Clone::clone)?;
        let relative = canonical
            .strip_prefix(&opened.path)
            .map_err(|_| LoadError::OutsideRoot)?;
        // Resolution is anchored to the original root. A replacement symlink
        // in any component must fail rather than change the checked boundary.
        let file = openat2(
            &opened.file,
            if relative.as_os_str().is_empty() {
                Path::new(".")
            } else {
                relative
            },
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
        )
        .map(fs::File::from)
        .map_err(|e| error(e.into()))?;
        if !file.metadata().map_err(error)?.is_file() {
            return Err(LoadError::NotAFile);
        }
        if !self
            .trust
            .check_file(canonical, &file, None)
            .map_err(error)?
        {
            return Err(LoadError::Other(
                "unsafe configuration permissions".to_owned(),
            ));
        }
        Ok(file)
    }
}

impl Loader for DiskLoader {
    fn std_module(&self, name: &str) -> Option<Cow<'static, str>> {
        STD.iter()
            .find(|(module, _)| *module == name)
            .map(|(_, text)| Cow::Borrowed(*text))
    }

    fn std_names(&self) -> Vec<String> {
        STD.iter().map(|(name, _)| (*name).to_owned()).collect()
    }

    /// Reads `rel` below `root`, which must be the configuration directory.
    /// Symbolic links are resolved, and the real path must stay inside the
    /// real configuration directory and outside its `secrets` directory.
    fn read(&self, root: &ImportRoot, rel: &RelPath) -> Result<String, LoadError> {
        if root.path() != self.root {
            return Err(LoadError::OutsideRoot);
        }
        let lexical = self.root.join(rel.to_path());
        let path = self.confined(&lexical)?;
        if !self.trust.check(&lexical, None).map_err(error)? {
            return Err(LoadError::Other(
                "unsafe configuration permissions".to_owned(),
            ));
        }
        let file = self.open_confined(&path)?;
        let mut bytes = Vec::new();
        file.take(MAX_SOURCE_LEN as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        if bytes.len() > MAX_SOURCE_LEN {
            return Err(LoadError::TooLarge);
        }
        String::from_utf8(bytes).map_err(|_| LoadError::Other("the file is not UTF-8 text".into()))
    }
}

fn canonical_secrets(root: &Path) -> Result<Option<PathBuf>, LoadError> {
    match fs::canonicalize(root.join(SECRETS)) {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(error(e)),
    }
}

fn error(e: io::Error) -> LoadError {
    match e.kind() {
        io::ErrorKind::NotFound => LoadError::NotFound,
        _ => LoadError::Other(e.to_string()),
    }
}

#[cfg(test)]
#[path = "loader_tests.rs"]
mod tests;
