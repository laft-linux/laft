//! Package files and buildinfo as `laft-repo` reads them.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use laft_core::{BUILDINFO_FORMAT, Blake3Hash, OverlayIdentity, StoreId};
use laft_index::IndexEntry;
use laft_pkg::{Manifest, Meta, Reader};
use serde::Deserialize;

use crate::error::{Error, Result, io};
use crate::fsx;
use crate::layout::pool_file;

/// A package file with its metadata and manifest, read without unpacking
/// the payload.
#[derive(Debug)]
pub(crate) struct Package {
    /// Where the file is.
    pub(crate) path: PathBuf,
    /// The metadata member.
    pub(crate) meta: Meta,
    /// The payload manifest.
    pub(crate) manifest: Manifest,
    /// The size of the file in bytes.
    pub(crate) size: u64,
    /// The BLAKE3 hash of the file.
    pub(crate) blake3: Blake3Hash,
}

impl Package {
    /// Reads the package file `path`. Its identity comes from the
    /// metadata and manifest inside, never from the file name.
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let (size, blake3) = fsx::hash_file(path)?;
        let file = File::open(path).map_err(io(path))?;
        let reader = Reader::new(BufReader::new(file))
            .map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
        Ok(Self {
            path: path.to_path_buf(),
            meta: reader.meta().clone(),
            manifest: reader.manifest().clone(),
            size,
            blake3,
        })
    }

    /// The store id, computed from the manifest.
    pub(crate) fn id(&self) -> StoreId {
        self.manifest.store_id()
    }

    /// The index entry of the package.
    pub(crate) fn entry(&self) -> IndexEntry {
        let id = self.id();
        IndexEntry {
            meta: self.meta.clone(),
            id,
            file: pool_file(id),
            size: self.size,
            blake3: self.blake3,
        }
    }
}

/// The fields of a buildinfo file that publishing depends on. The file
/// itself is copied into the repository byte for byte.
#[derive(Debug, Deserialize)]
pub(crate) struct Buildinfo {
    /// The buildinfo format version, from 1 to [`Buildinfo::FORMAT`].
    pub(crate) format: u32,
    /// What the recipe itself contributed to the build, which formats 3
    /// and 4 record and the older formats never do.
    #[serde(default)]
    pub(crate) recipe_inputs: Option<Blake3Hash>,
    /// The packages the build produced.
    pub(crate) outputs: Vec<Output>,
    /// The recipe repositories the build used.
    pub(crate) recipe_repos: Vec<RecipeRepo>,
    /// Whether the package came from a bootstrap build, which is never
    /// published to a normal channel. Only bootstrap builds record it.
    #[serde(default)]
    pub(crate) bootstrap: bool,
}

/// One package a build produced.
#[derive(Debug, Deserialize)]
pub(crate) struct Output {
    /// Its store id.
    pub(crate) id: StoreId,
}

/// A recipe repository a build used.
#[derive(Debug, Deserialize)]
pub(crate) struct RecipeRepo {
    /// The full base commit, or no commit when provenance is unknown.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub(crate) commit: Option<String>,
    /// Whether it had uncommitted changes.
    pub(crate) dirty: bool,
    /// Overlay content evidence. It does not count as clean commit evidence.
    #[serde(default, deserialize_with = "OverlayIdentity::deserialize_present")]
    pub(crate) overlay: Option<OverlayIdentity>,
}

impl Buildinfo {
    /// The newest buildinfo format version this tool reads.
    pub(crate) const FORMAT: u32 = BUILDINFO_FORMAT;

    /// The first format that records the recipe inputs.
    const WITH_RECIPE_INPUTS: u32 = 3;

    /// Parses buildinfo of format 1 to [`Buildinfo::FORMAT`] from `path`.
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).map_err(io(path))?;
        Self::from_json(&bytes).map_err(|error| Error::new(format!("{}: {error}", path.display())))
    }

    /// Parses supported buildinfo JSON, ignoring fields publishing does not use.
    pub(crate) fn from_json(bytes: &[u8]) -> Result<Self> {
        let info: Self = serde_json::from_slice(bytes)
            .map_err(|e| Error::new(format!("not a buildinfo file: {e}")))?;
        if !(1..=Self::FORMAT).contains(&info.format) {
            return Err(Error::new(format!(
                "buildinfo format {} is not supported, only formats 1 to {}",
                info.format,
                Self::FORMAT
            )));
        }
        if info.format == 1 && info.recipe_repos.iter().any(|repo| repo.commit.is_none()) {
            return Err(Error::new("format 1 repository commits must be strings"));
        }
        if (info.format >= Self::WITH_RECIPE_INPUTS) != info.recipe_inputs.is_some() {
            return Err(Error::new(
                "formats 3 and later record the recipe inputs, and older formats do not",
            ));
        }
        if (info.format == BUILDINFO_FORMAT)
            != info.recipe_repos.iter().any(|repo| repo.overlay.is_some())
        {
            return Err(Error::new(
                "format 4 records overlay content evidence, and older formats do not",
            ));
        }
        Ok(info)
    }

    /// Whether any contributing repository is dirty or lacks valid commit
    /// evidence. An empty repository list also has unknown provenance.
    pub(crate) fn dirty(&self) -> bool {
        self.recipe_repos.is_empty()
            || self.recipe_repos.iter().any(|repo| {
                repo.dirty
                    || !repo.commit.as_ref().is_some_and(|commit| {
                        matches!(commit.len(), 40 | 64)
                            && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
            })
    }
}

/// The package files and buildinfo of a set of build outputs.
#[derive(Debug, Default)]
pub(crate) struct Inputs {
    /// The packages, by store id.
    pub(crate) packages: BTreeMap<StoreId, Package>,
    /// Every incoming buildinfo file for each output id, in input order.
    pub(crate) buildinfo: BTreeMap<StoreId, Vec<PathBuf>>,
}

impl Inputs {
    /// Reads `paths`: package files, and directories of build outputs whose
    /// `*.lpkg` and `*.buildinfo.json` files are read.
    pub(crate) fn read(paths: &[PathBuf]) -> Result<Self> {
        let mut inputs = Self::default();
        for path in paths {
            if path.is_dir() {
                for name in fsx::list(path)? {
                    let file = path.join(&name);
                    if name.ends_with(".lpkg") {
                        inputs.add_package(&file)?;
                    } else if name.ends_with(".buildinfo.json") {
                        for output in Buildinfo::read(&file)?.outputs {
                            inputs
                                .buildinfo
                                .entry(output.id)
                                .or_default()
                                .push(file.clone());
                        }
                    }
                }
            } else {
                inputs.add_package(path)?;
            }
        }
        Ok(inputs)
    }

    fn add_package(&mut self, path: &Path) -> Result<()> {
        let package = Package::read(path)?;
        self.packages.insert(package.id(), package);
        Ok(())
    }
}

#[cfg(test)]
#[path = "package_tests.rs"]
mod tests;
