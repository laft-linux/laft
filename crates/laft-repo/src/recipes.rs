//! The recipe repository an index is published from, opened for the
//! checks that read recipes.
//!
//! A repository whose `recipes.stav` extends other repositories is an
//! overlay. It is opened after the recipe snapshots of the repositories it
//! extends, each under the name of its index, so that its recipes merge
//! into theirs as clients merge them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use laft_build::{Repos, unpack_normalized_tarball};
use laft_core::{Blake3Hash, Name};
use laft_index::Index;

use crate::error::{Error, Result};

/// A recipe repository opened for an index, with the base snapshots it
/// merges into.
pub(crate) struct Recipes {
    /// The base snapshots first, then the published repository.
    pub(crate) repos: Repos,
    /// The names the published repository has a recipe for.
    pub(crate) names: BTreeSet<Name>,
    /// The directories the base snapshots are unpacked into, removed when
    /// this is dropped.
    _unpacked: Vec<tempfile::TempDir>,
}

impl Recipes {
    /// Opens the recipe repository `dir` under the label of its
    /// `recipe_repo` block, after the recipe snapshots of the repositories
    /// it extends. `bases` are the indexes passed with `--with-index`,
    /// each with the file it was read from. The snapshot of a base is the
    /// archive its index names, found below the nearest directory above
    /// the index file that holds it, as in a repository or a published
    /// copy of one, and checked against the size and hash the index
    /// records.
    ///
    /// # Errors
    ///
    /// Fails when the repository or a snapshot cannot be opened, when it
    /// extends a repository that no base index is for, when that index
    /// names no recipe snapshot or its archive is missing or differs, when
    /// a base snapshot extends other repositories itself, and when two
    /// bases have a recipe for one name the repository has.
    pub(crate) fn open(dir: &Path, bases: &[(Index, PathBuf)]) -> Result<Self> {
        let failure = |e: laft_build::Error| Error::new(format!("{}: {e}", dir.display()));
        let alone = laft_build::RecipeRepo::open(dir).map_err(failure)?;
        let names: BTreeSet<Name> = Repos::open_as(&[(alone.name.clone(), dir.to_path_buf())])
            .map_err(failure)?
            .packages()
            .cloned()
            .collect();
        let mut opened = Vec::new();
        let mut unpacked = Vec::new();
        for base in &alone.extends {
            let Some((index, file)) = bases.iter().find(|(index, _)| index.repo == *base) else {
                return Err(Error::new(format!(
                    "{}: recipe repository {} extends {base}, so pass the index of {base} with --with-index",
                    dir.display(),
                    alone.name
                )));
            };
            let tree = tempfile::tempdir()
                .map_err(|e| Error::new(format!("cannot unpack the recipes of {base}: {e}")))?;
            let snapshot = tree.path().join(base.as_str());
            unpack_normalized_tarball(&archive(index, file)?, &snapshot)
                .map_err(|e| Error::new(format!("the recipe snapshot of {base}: {e}")))?;
            let repo = laft_build::RecipeRepo::open(&snapshot).map_err(failure)?;
            if let Some(first) = repo.extends.first() {
                return Err(Error::new(format!(
                    "{}: the recipe snapshot of {base} extends {first}, so it holds the files of an overlay \
                     rather than complete recipes, and {} cannot merge into another overlay",
                    dir.display(),
                    alone.name
                )));
            }
            opened.push((base.clone(), snapshot));
            unpacked.push(tree);
        }
        opened.push((alone.name.clone(), dir.to_path_buf()));
        let repos = Repos::open_as(&opened).map_err(failure)?;
        for name in &names {
            let holders: Vec<&str> = repos
                .repos()
                .iter()
                .take(opened.len() - 1)
                .filter(|repo| {
                    repo.path
                        .join("recipes")
                        .join(name.as_str())
                        .join("package.stav")
                        .is_file()
                })
                .map(|repo| repo.name.as_str())
                .collect();
            if let [first, second, ..] = holders.as_slice() {
                return Err(Error::new(format!(
                    "{}: {first} and {second} both have a recipe for {name}, so it is unclear which one {} overlays",
                    dir.display(),
                    alone.name
                )));
            }
        }
        Ok(Self {
            repos,
            names,
            _unpacked: unpacked,
        })
    }
}

/// The recipe snapshot archive that `index`, read from `file`, names.
///
/// # Errors
///
/// Fails when the index names no snapshot, when no directory above
/// `file` holds its archive, or when the nearest one holds an archive of
/// another size or hash than the index records.
fn archive(index: &Index, file: &Path) -> Result<PathBuf> {
    let Some(snapshot) = &index.recipes else {
        return Err(Error::new(format!(
            "the index of {} in {} names no recipe snapshot, which an overlay of it needs",
            index.repo,
            file.display()
        )));
    };
    let mut differs = None;
    for path in file.ancestors().skip(1).map(|dir| dir.join(&snapshot.file)) {
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        let matches = metadata.len() == snapshot.size
            && std::fs::read(&path).is_ok_and(|bytes| Blake3Hash::of(&bytes) == snapshot.blake3);
        if matches {
            return Ok(path);
        }
        differs.get_or_insert(path);
    }
    Err(Error::new(match differs {
        Some(path) => format!(
            "the recipe snapshot {} of {} does not match the size and hash its index records",
            path.display(),
            index.repo
        ),
        None => format!(
            "the recipe snapshot {} of {} is not next to its index {}",
            snapshot.file,
            index.repo,
            file.display()
        ),
    }))
}
