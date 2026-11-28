//! `laft-repo index`: adds build outputs to a channel as a new generation.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use laft_core::{Name, OptionValue, StoreId, Timestamp};
use laft_index::{Defaults, Index, ProfileMember};
use laft_pkg::Arch;

use crate::check::{self, Report, label};
use crate::error::{Error, Result};
use crate::fsx;
use crate::generation::{self, Options};
use crate::layout::{Channel, Repository};
use crate::package::{Buildinfo, Inputs};
use crate::sign::Signer;
use crate::snapshot;

/// What `laft-repo index` works on.
pub(crate) struct Request<'a> {
    /// The repository directory.
    pub(crate) repo: &'a Repository,
    /// The channel to add to.
    pub(crate) channel: &'a Channel,
    /// The repository name, needed when the channel has no index yet.
    pub(crate) name: Option<&'a Name>,
    /// Package files and directories of build outputs.
    pub(crate) inputs: &'a [PathBuf],
    /// Alternatives defaults to set, by group.
    pub(crate) alternatives: &'a [(Name, Name)],
    /// Provider defaults to set, by capability.
    pub(crate) providers: &'a [(String, Name)],
    /// Indexes of base repositories for the dependency checks.
    pub(crate) bases: &'a [Index],
    /// The recipe repository the packages were built from, for the recipe
    /// snapshot of the index and the checks that read recipes.
    pub(crate) recipes: Option<&'a crate::recipes::Recipes>,
    /// The directory of the recipe repository, for the snapshot archive.
    pub(crate) recipes_dir: Option<&'a std::path::Path>,
    /// Whether packages from bootstrap builds are allowed.
    pub(crate) allow_bootstrap: bool,
    /// Whether dirty or unknown recipe provenance is allowed.
    pub(crate) allow_dirty: bool,
    /// The key to sign the new generation with, if any.
    pub(crate) signer: Option<&'a Signer>,
    /// Timing and snapshot options.
    pub(crate) options: Options,
}

/// The outcome of a command that writes a new generation after checking
/// it.
pub(crate) enum Outcome {
    /// The generation was written. The report may hold warnings.
    Written {
        /// The new index.
        index: Box<Index>,
        /// How many packages are new in it.
        added: usize,
        /// The check report.
        report: Report,
    },
    /// The checks found errors, and nothing was written.
    Refused(Report),
}

/// Adds the packages of `request.inputs` to the channel, sets the given
/// defaults, checks the result and writes it as a new generation.
///
/// Package files are copied into the pool by store id, and the buildinfo
/// of each output to `buildinfo/<id>.json`. Package files never change.
/// Clean incoming buildinfo atomically replaces dirty or legacy retained
/// evidence for the same output. Otherwise retained evidence is kept.
/// A package already in the channel is left as it is.
pub(crate) fn run(request: &Request<'_>) -> Result<Outcome> {
    let Request { repo, channel, .. } = *request;
    let previous = repo.read_index(channel)?;
    let name = match (request.name, &previous) {
        (Some(name), Some(previous)) if *name != previous.repo => {
            return Err(Error::new(format!(
                "channel {channel} belongs to repository {}, not {name}",
                previous.repo
            )));
        }
        (Some(name), _) => name.clone(),
        (None, Some(previous)) => previous.repo.clone(),
        (None, None) => {
            return Err(Error::new(format!(
                "channel {channel} has no index yet, so --name is required"
            )));
        }
    };
    let inputs = Inputs::read(request.inputs)?;
    let mut index = previous.clone().unwrap_or_else(|| empty(name, channel));
    if let Some(profile) = &channel.profile {
        let recipes = request.recipes.expect("a profile channel has recipes");
        index.profile = Some(member(&recipes.repos, profile)?);
    }
    if let Some(source) = request.recipes_dir {
        index.recipes = Some(snapshot::write(repo, source)?);
    } else {
        index.recipes = None;
    }
    if let Some(recipes) = request.recipes {
        let mut declared = HashSet::new();
        for name in &recipes.names {
            declared.insert(name.clone());
            match recipes.repos.options(name) {
                Ok(Some(options)) => {
                    index.options.insert(name.clone(), options.declarations);
                }
                Ok(None) => {
                    index.options.remove(name);
                }
                Err(e) => return Err(Error::new(e.to_string())),
            }
        }
        index.options.retain(|name, _| declared.contains(name));
    } else {
        index.options.clear();
    }
    let listed: HashSet<StoreId> = index.packages.iter().map(|e| e.id).collect();
    let yanked: HashSet<_> = index
        .yanked
        .iter()
        .filter(|y| generation::retained(y, request.options.now))
        .map(|y| (&y.name, &y.version, y.rev, y.variant, &y.options))
        .collect();
    let mut staged = BTreeMap::new();
    let mut added = 0;
    for (id, package) in &inputs.packages {
        let meta = &package.meta;
        if meta.arch != channel.arch && meta.arch != Arch::Any {
            return Err(Error::new(format!(
                "{}: {} is built for {}, not {}",
                package.path.display(),
                label(meta),
                meta.arch,
                channel.arch
            )));
        }
        if yanked.contains(&(
            &meta.name,
            &meta.version,
            meta.rev,
            meta.variant,
            &meta.options,
        )) {
            return Err(Error::new(format!(
                "{} was yanked from {channel}, so publish a new revision instead",
                label(meta)
            )));
        }
        if listed.contains(id) {
            continue;
        }
        if let Some(other) = index.packages.iter().find(|e| {
            let m = &e.meta;
            (&m.name, &m.version, m.rev, m.variant, m.arch, &m.options)
                == (
                    &meta.name,
                    &meta.version,
                    meta.rev,
                    meta.variant,
                    meta.arch,
                    &meta.options,
                )
        }) {
            return Err(Error::new(format!(
                "KR005 revision not bumped: {} is already listed with id {}, the new build has id {id}",
                label(meta),
                other.id
            )));
        }
        let entry = package.entry();
        let pool = repo.pool(*id);
        if fsx::size(&pool)?.is_some() {
            let (size, blake3) = fsx::hash_file(&pool)?;
            if (size, blake3) != (package.size, package.blake3) {
                return Err(Error::new(format!(
                    "{}: the pool already holds {id} with other bytes: \
                     {} is {} bytes with {blake3}, the new build is {} bytes with {}; \
                     remove {} and run again",
                    package.path.display(),
                    pool.display(),
                    size,
                    package.size,
                    package.blake3,
                    pool.display(),
                )));
            }
        } else {
            staged.insert(*id, package.path.clone());
        }
        index.packages.push(entry);
        added += 1;
    }
    for (group, member) in request.alternatives {
        index
            .defaults
            .alternatives
            .insert(group.clone(), member.clone());
    }
    for (provide, name) in request.providers {
        index
            .defaults
            .providers
            .insert(provide.clone(), name.clone());
    }
    let index = generation::prepare(repo, channel, index, &request.options)?;
    let others = repo.other_indexes(channel)?;
    let report = check::check(&check::Input {
        repo,
        index: &index,
        staged: &staged,
        staged_buildinfo: &inputs.buildinfo,
        published: previous.as_ref(),
        others: &others,
        bases: request.bases,
        recipes: request.recipes,
        allow_bootstrap: request.allow_bootstrap,
        allow_dirty: request.allow_dirty,
    });
    if report.errors > 0 {
        return Ok(Outcome::Refused(report));
    }
    if let Some(signer) = request.signer {
        generation::check_signer(repo, signer, &index)?;
    }
    for (id, path) in &staged {
        fsx::copy_atomic(path, &repo.pool(*id))?;
    }
    for entry in &index.packages {
        let target = repo.buildinfo(entry.id);
        let Some(paths) = inputs.buildinfo.get(&entry.id) else {
            continue;
        };
        let source = if fsx::size(&target)?.is_none() {
            paths.first()
        } else if Buildinfo::read(&target)?.dirty() {
            let mut clean = None;
            for path in paths {
                if !Buildinfo::read(path)?.dirty() {
                    clean = Some(path);
                    break;
                }
            }
            clean
        } else {
            None
        };
        if let Some(source) = source {
            fsx::copy_atomic(source, &target)?;
        }
    }
    generation::write(repo, channel, &index, request.signer, &request.options)?;
    Ok(Outcome::Written {
        index: Box::new(index),
        added,
        report,
    })
}

/// The `profile` member for the profile `name`: the values the highest
/// priority repository that declares the profile sets.
fn member(repos: &laft_build::Repos, name: &Name) -> Result<ProfileMember> {
    let profile = repos
        .repos()
        .last()
        .and_then(|repo| repo.profiles.get(name.as_str()))
        .ok_or_else(|| Error::new(format!("no recipe repository declares the profile {name}")))?;
    let values = profile
        .package
        .iter()
        .map(|(package, set)| {
            let set = set
                .iter()
                .map(|(option, value)| {
                    let value = match value {
                        laft_build::OptionText::Bool(value) => OptionValue::Bool(*value),
                        laft_build::OptionText::Tag(tag) => OptionValue::Tag(tag.clone()),
                    };
                    (option.clone(), value)
                })
                .collect();
            (package.clone(), set)
        })
        .collect();
    Ok(ProfileMember {
        name: name.to_string(),
        values,
    })
}

/// An index of `channel` without packages, to start a new channel from.
pub(crate) fn empty(repo: Name, channel: &Channel) -> Index {
    Index {
        format: Index::FORMAT,
        repo,
        channel: channel.name.clone(),
        arch: channel.arch,
        generation: 0,
        timestamp: Timestamp::from_secs(0),
        expires: Timestamp::from_secs(1),
        defaults: Defaults::default(),
        packages: Vec::new(),
        yanked: Vec::new(),
        options: BTreeMap::new(),
        recipes: None,
        profile: None,
    }
}
