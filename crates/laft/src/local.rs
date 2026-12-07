//! The local repository: the packages this machine built, at
//! `/laft/local`, with the signing key `/laft/state/local.key`.
//!
//! The layout is the one of every repository: package files in
//! `pool/<id>.lpkg`, their buildinfo in `buildinfo/<id>.json`, and one
//! signed index generation per channel and architecture in
//! `channels/<channel>/<arch>/` with immutable snapshots. The key is
//! generated on the first local build and stays unencrypted, so that
//! builds never pause for a password.
//!
//! Packages are added only after they verify: the metadata and the
//! manifest are read with the streaming checks every package file gets,
//! and the store id is recomputed from the manifest. The step that adds
//! results runs as root; the builds themselves never do.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::BufReader;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process;

use laft_build::Buildinfo;
use laft_core::{Blake3Hash, Name, StoreId, Timestamp, Variant};
use laft_index::{Index, IndexEntry, PublicKey, Signature};
use laft_pkg::{Meta, Reader};
use laft_store::read_regular;
use minisign::{KeyPair, SecretKey, SecretKeyBox};

use crate::env::{ARCH, RepoIndex};
use crate::failure::{Failure, exit};

/// The name of the local repository, which its index declares and a
/// client that serves or follows it names.
const NAME: &str = "local";

/// The channel the local repository publishes. A served local repository
/// is followed like any other, so it publishes the channel a client
/// follows when the configuration names none.
const CHANNEL: &str = "current";

/// How many index generations of the local repository are kept.
const KEEP_SNAPSHOTS: usize = 5;

/// An index expiring within this many seconds is re-signed, so that no
/// client is served or synced an index whose validity has run out.
const REFRESH_WITHIN_SECS: u64 = 86_400;

/// The suffix of a signature file.
const SIG: &str = ".minisig";

/// The most bytes a package file may take when it is added.
const PACKAGE_MAX_BYTES: u64 = 4 << 30;

/// The most bytes a buildinfo file may take when it is added.
pub(crate) const BUILDINFO_MAX_BYTES: u64 = 4 << 20;

/// A package file with the buildinfo of the build that made it.
#[derive(Debug, Clone)]
pub(crate) struct PackageFile {
    /// The package file.
    pub(crate) path: PathBuf,
    /// The buildinfo file, which names the outputs of the build.
    pub(crate) buildinfo: PathBuf,
    /// Whether the current invocation reports a new build rather than a cache hit.
    pub(crate) built_now: bool,
}

/// A package the current build must have emitted before it can be published.
pub(crate) struct ExpectedOutput<'a> {
    /// The output package name, which may be a split package.
    pub(crate) name: &'a Name,
    /// The recipe that produces the output.
    pub(crate) origin: &'a Name,
    /// The requested build variant.
    pub(crate) variant: Variant,
    /// The exact option values requested for the build.
    pub(crate) values: &'a BTreeMap<String, laft_core::OptionValue>,
    /// The evaluated recipe inputs for a merged route, absent for a snapshot.
    pub(crate) overlay_inputs: Option<Blake3Hash>,
}

impl ExpectedOutput<'_> {
    fn built_by(&self, meta: &Meta) -> bool {
        meta.origin == *self.origin && meta.variant == self.variant && meta.options == *self.values
    }

    fn matches(&self, meta: &Meta) -> bool {
        meta.name == *self.name && self.built_by(meta)
    }
}

/// The result of a verified local publication batch.
#[derive(Debug, Default)]
pub(crate) struct Published {
    /// The number of new or replaced index entries.
    pub(crate) added: usize,
    /// Verified outputs of merged routes, including already listed entries.
    pub(crate) merged: Vec<MergedOutput>,
}

/// A verified output of an explicitly routed merged build.
#[derive(Debug)]
pub(crate) struct MergedOutput {
    /// The recipe that produced the package.
    pub(crate) origin: Name,
    /// The output package name.
    pub(crate) name: Name,
    /// The build variant.
    pub(crate) variant: Variant,
    /// The verified store ID.
    pub(crate) id: StoreId,
}

/// Configuration and ownership evidence for publishing local build results.
#[derive(Default)]
pub(crate) struct Publication {
    /// All configured repository names, including disabled repositories.
    pub(crate) repo_names: BTreeSet<Name>,
    /// Overlay artifacts excluded by current ownership for ordinary routes.
    pub(crate) masked_overlays: BTreeSet<StoreId>,
}

/// The recorded overlay contributors in merge order, excluding configured repositories.
pub(crate) fn overlay_names<'a>(
    info: &'a Buildinfo,
    repo_names: &'a BTreeSet<Name>,
) -> impl Iterator<Item = &'a Name> {
    info.recipe_repos
        .iter()
        .map(|repo| &repo.name)
        .filter(|name| !repo_names.contains(*name))
}

fn has_overlay_provenance(info: &Buildinfo, repo_names: &BTreeSet<Name>) -> bool {
    overlay_names(info, repo_names).next().is_some()
}

/// The local repository of a system root.
#[derive(Debug, Clone)]
pub(crate) struct Local {
    /// The repository directory.
    repo: PathBuf,
    /// The secret key file.
    key: PathBuf,
    /// The public key file.
    public: PathBuf,
}

impl Local {
    /// The local repository of the system at `root`.
    pub(crate) fn of(root: &Path) -> Self {
        Self {
            repo: root.join("laft/local"),
            key: root.join("laft/state/local.key"),
            public: root.join("laft/state/local.key.pub"),
        }
    }

    /// The public key of the repository, generated on the first call.
    /// The key file is created exclusively and never replaced, so two
    /// processes that generate at the same time agree on the key of the
    /// winner, and a key that cannot be read is never rotated.
    ///
    /// # Errors
    ///
    /// Fails when the key cannot be generated, read or written.
    pub(crate) fn public_key(&self) -> Result<PublicKey, Failure> {
        if let Some(listed) = self.read_public()? {
            return Ok(listed);
        }
        if let Some(secret) = self.read_secret()? {
            let (public, listed) = self.listed_of(&secret)?;
            self.write_public(&public)?;
            return Ok(listed);
        }
        let pair = KeyPair::generate_unencrypted_keypair()
            .map_err(|e| self.failed(format!("{}: {e}", self.key.display())))?;
        let (public, listed) = self.listed_of(&pair.sk)?;
        let comment = format!("laft local repository key {}", listed.id());
        let boxed = pair
            .sk
            .to_box(Some(&comment))
            .map_err(|e| self.failed(format!("{}: {e}", self.key.display())))?;
        if self.write_secret_exclusive(&boxed)? {
            self.write_public(&public)?;
            return Ok(listed);
        }
        // Another process generated the key first; use its key.
        let secret = self
            .read_secret()?
            .ok_or_else(|| self.failed("the local key does not exist yet"))?;
        let (public, listed) = self.listed_of(&secret)?;
        if self.read_public()?.is_none() {
            self.write_public(&public)?;
        }
        Ok(listed)
    }

    /// The public key that belongs to `secret`, as the index records it.
    fn listed_of(&self, secret: &SecretKey) -> Result<(minisign::PublicKey, PublicKey), Failure> {
        let public = public_of(secret)?;
        let listed: PublicKey = public
            .to_base64()
            .parse()
            .map_err(|e| self.failed(format!("{e}")))?;
        Ok((public, listed))
    }

    /// The signed index of the local repository, or `None` when nothing
    /// was built yet.
    ///
    /// # Errors
    ///
    /// Fails when the index exists but cannot be decoded.
    pub(crate) fn index(&self) -> Result<Option<Index>, Failure> {
        let bytes = match self.read_entry()? {
            Some(bytes) => bytes,
            None => return Ok(None),
        };
        Index::decode(&bytes)
            .map(Some)
            .map_err(|e| self.failed(format!("{}: {e}", self.entry().display())))
    }

    /// The local repository as a source of packages with the highest
    /// priority, when it has an index. Packages are read in place through
    /// a `file://` URL, so nothing is uploaded or copied to serve them.
    ///
    /// # Errors
    ///
    /// Fails when the index or the key cannot be used.
    pub(crate) fn source(&self) -> Result<Option<RepoIndex>, Failure> {
        let Some(bytes) = self.read_entry()? else {
            return Ok(None);
        };
        let index = Index::decode(&bytes)
            .map_err(|e| self.failed(format!("{}: {e}", self.entry().display())))?;
        let key = self.public_key()?;
        let url = format!("file://{}", self.repo.display());
        let mirrors = laft_fetch::Mirrors::new(&url, &Vec::<String>::new(), true)
            .map_err(|e| self.failed(format!("{url}: {e}")))?;
        let name = NAME.parse::<Name>().expect("a valid name");
        let record = laft_index::IndexRecord {
            channel: index.channel.clone(),
            profile: None,
            arch: ARCH,
            generation: index.generation,
            blake3: Some(laft_core::Blake3Hash::of(&bytes)),
            signer: key.id(),
        };
        let synced = fs::metadata(self.entry()).and_then(|m| m.modified()).ok();
        let repo = laft_config::Repo {
            url: url.clone(),
            mirrors: Vec::new(),
            key,
            keys: Vec::new(),
            channel: index.channel.clone(),
            profile: None,
            priority: i64::MAX,
            enable: true,
            allow_http: true,
        };
        Ok(Some(RepoIndex {
            implicit_local: true,
            name,
            repo,
            accepted: laft_index::AcceptedIndex {
                index,
                record,
                expired: false,
            },
            mirrors,
            synced,
        }))
    }

    /// The bytes of the entry point of the local index, or `None` when
    /// nothing was built yet.
    fn read_entry(&self) -> Result<Option<Vec<u8>>, Failure> {
        read_optional(&self.entry())
    }

    /// Verifies every package of `packages` and adds the new ones to the
    /// pool and to a new signed index generation. A package the index
    /// already lists with the same id keeps its pool file and index entry.
    /// A verified merged build can replace an earlier entry of the same
    /// identity. An ordinary build can only replace an excluded overlay
    /// artifact. Neither removes the previous pool file.
    /// The package file and its buildinfo are opened without following a
    /// symlink and are size-capped, the buildinfo must name the package's
    /// outputs, and the pool gets the bytes that were checked, with mode
    /// `0644`. Local builds may have dirty or unknown recipe provenance
    /// and may use bootstrap tools. Release-repository publication checks
    /// are intentionally not applied to this private repository.
    ///
    /// Every required output must match a verified file of this batch.
    /// Older index entries do not count. Returns the number of entries added
    /// or replaced, not counting buildinfo-only refreshes.
    ///
    /// # Errors
    ///
    /// Fails when a file is not a valid package, when its buildinfo does
    /// not name its outputs or match the merged route, when an identity has
    /// conflicting results or cannot be replaced, when a required output is
    /// missing, or when the index or the key cannot be used.
    pub(crate) fn add(
        &self,
        packages: &[PackageFile],
        expected: &[ExpectedOutput<'_>],
        publication: &Publication,
    ) -> Result<Published, Failure> {
        let mut index = self.index()?.unwrap_or_else(empty_index);
        let mut writes = Vec::new();
        let mut seen = BTreeSet::new();
        let mut missing: Vec<_> = expected.iter().collect();
        let mut published = Published::default();
        for package in packages {
            let bytes = read_regular(&package.path, PACKAGE_MAX_BYTES)
                .map_err(|e| self.failed(format!("{}: {e}", package.path.display())))?;
            let reader = self.package_reader(&package.path, &bytes)?;
            let meta = reader.meta().clone();
            let id = reader.manifest().store_id();
            let (info, info_bytes) = self.checked_buildinfo(&package.buildinfo, &meta, id)?;
            let is_overlay = has_overlay_provenance(&info, &publication.repo_names);
            let routed = expected.iter().find(|output| output.built_by(&meta));
            let merged = routed.and_then(|output| output.overlay_inputs);
            if let Some(inputs) = merged
                && (!is_overlay || info.recipe_inputs != Some(inputs))
            {
                return Err(self.failed(format!(
                    "{} does not describe the merged recipe of {}:{}",
                    package.buildinfo.display(),
                    meta.origin,
                    meta.variant
                )));
            }
            missing.retain(|output| !output.matches(&meta));
            let mut entry = IndexEntry {
                meta,
                id,
                file: format!("pool/{id}.lpkg"),
                size: bytes.len() as u64,
                blake3: Blake3Hash::of(&bytes),
            };
            let target = self.buildinfo_path(id);
            let previous = index
                .packages
                .iter()
                .position(|old| old.cmp_order(&entry).is_eq());
            let slot = previous.unwrap_or(index.packages.len());
            if !seen.insert(slot) {
                let first = index.packages[slot].id;
                if first != id {
                    return Err(self.failed(format!(
                        "the build returned conflicting store ids for {}: {first} and {id}",
                        entry.meta.identity()
                    )));
                }
                continue;
            }
            if merged.is_some() {
                published.merged.push(MergedOutput {
                    origin: entry.meta.origin.clone(),
                    name: entry.meta.name.clone(),
                    variant: entry.meta.variant,
                    id,
                });
            }
            if let Some(pos) = previous {
                let old = &index.packages[pos];
                let ordinary = routed.is_some() && !is_overlay && !info.recipe_repos.is_empty();
                let excluded = ordinary && publication.masked_overlays.contains(&old.id);
                let previous_info = if excluded || (merged.is_some() && old.id == id) {
                    self.checked_buildinfo(&self.buildinfo_path(old.id), &old.meta, old.id)
                        .ok()
                        .map(|(info, _)| info)
                } else {
                    None
                };
                let replace = merged.is_some()
                    || (excluded
                        && previous_info.as_ref().is_some_and(|info| {
                            has_overlay_provenance(info, &publication.repo_names)
                        }));
                if old.id == id {
                    if replace
                        && !previous_info
                            .as_ref()
                            .is_some_and(|old| same_recipe(old, &info, package.built_now))
                    {
                        writes.push((target, info_bytes));
                    }
                    continue;
                }
                if !replace {
                    return Err(self.failed(format!(
                        "{} {} is already listed as {}, but the new build has the id {id}; \
                         publish a new revision instead",
                        entry.meta.name, entry.meta.version, old.id
                    )));
                }
            }

            let pool = self.pool(id);
            // A retained generation can still reference the original encoding.
            match read_regular(&pool, PACKAGE_MAX_BYTES) {
                Ok(retained) => {
                    let reader = self.package_reader(&pool, &retained)?;
                    if reader.manifest().store_id() != id {
                        return Err(
                            self.failed(format!("{} does not have store id {id}", pool.display()))
                        );
                    }
                    entry.size = retained.len() as u64;
                    entry.blake3 = Blake3Hash::of(&retained);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => writes.push((pool, bytes)),
                Err(e) => return Err(self.failed(format!("{}: {e}", pool.display()))),
            }
            writes.push((target, info_bytes));
            if let Some(pos) = previous {
                index.packages[pos] = entry;
            } else {
                index.packages.push(entry);
            }
            published.added += 1;
        }
        if let Some(output) = missing.first() {
            let values = output
                .values
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>();
            let values = if values.is_empty() {
                "no options".to_owned()
            } else {
                values.join(", ")
            };
            return Err(self.failed(format!(
                "the build of {}:{} did not produce {} with {values}",
                output.origin, output.variant, output.name
            )));
        }
        if published.added != 0 {
            index.packages.sort_by(IndexEntry::cmp_order);
            index.generation += 1;
            index.timestamp = Timestamp::now();
            index.expires =
                Timestamp::from_secs(index.timestamp.as_secs() + laft_index::MAX_VALIDITY_SECS);
            index.validate().map_err(|e| self.failed(format!("{e}")))?;
        }
        for (path, bytes) in writes {
            write_file(&path, &bytes, 0o644)?;
        }
        if published.added != 0 {
            self.write(index)?;
        }
        Ok(published)
    }

    /// Re-signs the index with a fresh expiry when it expires within
    /// [`REFRESH_WITHIN_SECS`], and says whether it rewrote it. A client
    /// that is served or synced refuses an index whose validity has run
    /// out, so the index is renewed before that can happen.
    ///
    /// # Errors
    ///
    /// Fails when the index cannot be read, signed or written.
    pub(crate) fn refresh(&self) -> Result<bool, Failure> {
        let Some(bytes) = self.read_entry()? else {
            return Ok(false);
        };
        let mut index = Index::decode(&bytes)
            .map_err(|e| self.failed(format!("{}: {e}", self.entry().display())))?;
        let now = Timestamp::now().as_secs();
        if index.expires.as_secs() > now.saturating_add(REFRESH_WITHIN_SECS) {
            return Ok(false);
        }
        index.generation += 1;
        index.timestamp = Timestamp::now();
        index.expires = Timestamp::from_secs(now + laft_index::MAX_VALIDITY_SECS);
        self.write(index)?;
        Ok(true)
    }

    /// Reads retained overlay evidence from the published sidecar for `id`.
    /// The caller supplies metadata already verified for that ID. Missing or
    /// invalid evidence does not classify the artifact. This grants no
    /// permission to replace an index entry.
    pub(crate) fn overlay_buildinfo(
        &self,
        meta: &Meta,
        id: StoreId,
        repo_names: &BTreeSet<Name>,
    ) -> Option<Buildinfo> {
        let (info, _) = self
            .checked_buildinfo(&self.buildinfo_path(id), meta, id)
            .ok()?;
        has_overlay_provenance(&info, repo_names).then_some(info)
    }

    /// Reads the buildinfo at `path`, parses it, and checks that it names
    /// the package `meta` with the store id `id` among its outputs.
    /// Returns the verified sidecar and its exact bytes, for the published copy.
    fn checked_buildinfo(
        &self,
        path: &Path,
        meta: &Meta,
        id: StoreId,
    ) -> Result<(Buildinfo, Vec<u8>), Failure> {
        let bytes = read_regular(path, BUILDINFO_MAX_BYTES)
            .map_err(|e| self.failed(format!("{}: {e}", path.display())))?;
        let info = Buildinfo::from_json(&bytes)
            .map_err(|e| self.failed(format!("{}: {e}", path.display())))?;
        if info.package.name != meta.origin
            || info.package.version != meta.version
            || info.package.rev != meta.rev
            || info.package.variant != meta.variant
        {
            return Err(self.failed(format!(
                "{} does not describe the build of {} {}-r{}:{}",
                path.display(),
                meta.origin,
                meta.version,
                meta.rev,
                meta.variant
            )));
        }
        let named = info
            .outputs
            .iter()
            .any(|o| o.name == meta.name && o.variant == meta.variant && o.id == id);
        if !named {
            return Err(self.failed(format!(
                "{} does not name {} {} with the store id {id}",
                path.display(),
                meta.name,
                meta.version
            )));
        }
        Ok((info, bytes))
    }

    fn package_reader<'a>(
        &self,
        path: &Path,
        bytes: &'a [u8],
    ) -> Result<Reader<BufReader<&'a [u8]>>, Failure> {
        Reader::new(BufReader::new(bytes))
            .map_err(|e| self.failed(format!("{}: {e}", path.display())))
    }

    fn buildinfo_path(&self, id: StoreId) -> PathBuf {
        self.repo.join(format!("buildinfo/{id}.json"))
    }

    /// The path of the entry point of the local index.
    fn entry(&self) -> PathBuf {
        self.repo
            .join(format!("channels/{CHANNEL}/{}/index.json.zst", ARCH))
    }

    /// The path of the package file of `id`.
    fn pool(&self, id: laft_core::StoreId) -> PathBuf {
        self.repo.join(format!("pool/{id}.lpkg"))
    }

    /// The path of the snapshot of `generation`.
    fn snapshot(&self, generation: u64) -> PathBuf {
        self.repo.join(format!(
            "channels/{CHANNEL}/{}/snapshots/{generation}.json.zst",
            ARCH
        ))
    }

    /// Writes `index` as a new generation, signs it and prunes old
    /// snapshots. The key is generated when this is the first build.
    fn write(&self, index: Index) -> Result<(), Failure> {
        self.public_key()?;
        let bytes = index
            .encode()
            .map_err(|e| self.failed(format!("the local index cannot be encoded: {e}")))?;
        let secret = self
            .read_secret()?
            .ok_or_else(|| self.failed("the local key does not exist yet"))?;
        let public = public_of(&secret)?;
        let listed: PublicKey = public
            .to_base64()
            .parse()
            .map_err(|e| self.failed(format!("{e}")))?;
        let comment = index.comment().to_string();
        let signature = minisign::sign(
            Some(&public),
            &secret,
            bytes.as_slice(),
            Some(&comment),
            Some(&format!(
                "signature from laft local repository key {}",
                listed.id()
            )),
        )
        .map_err(|e| self.failed(format!("{}: {e}", self.key.display())))?
        .into_string()
        .into_bytes();
        let decoded = Signature::decode(&signature)
            .map_err(|e| self.failed(format!("the signature cannot be read: {e}")))?;
        if !listed.verifies(&bytes, &decoded) {
            return Err(self.failed("the signature of the local index does not verify"));
        }
        let entry = self.entry();
        let snapshot = self.snapshot(index.generation);
        write_new(&snapshot, &bytes)?;
        write_new(&signed(&snapshot), &signature)?;
        write_new(&entry, &bytes)?;
        write_new(&signed(&entry), &signature)?;
        self.prune()
    }

    /// Removes snapshots until [`KEEP_SNAPSHOTS`] remain.
    fn prune(&self) -> Result<(), Failure> {
        let dir = self
            .snapshot(0)
            .parent()
            .expect("the snapshot has a parent")
            .to_owned();
        let Ok(entries) = fs::read_dir(&dir) else {
            return Ok(());
        };
        let mut generations: Vec<u64> = entries
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().to_string_lossy().into_owned().parse().ok())
            .collect();
        generations.sort_unstable();
        let excess = generations.len().saturating_sub(KEEP_SNAPSHOTS);
        for old in &generations[..excess] {
            let snapshot = self.snapshot(*old);
            let _ = fs::remove_file(signed(&snapshot));
            let _ = fs::remove_file(&snapshot);
        }
        Ok(())
    }

    /// The unencrypted secret key of the repository, when it exists.
    /// Only a key that does not exist means absent; one that cannot be
    /// read fails.
    fn read_secret(&self) -> Result<Option<SecretKey>, Failure> {
        let text = match fs::read_to_string(&self.key) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(self.failed(format!("{}: {e}", self.key.display()))),
        };
        let boxed = SecretKeyBox::from_string(&text)
            .map_err(|e| self.failed(format!("{}: {e}", self.key.display())))?;
        SecretKey::from_unencrypted_box(boxed)
            .map(Some)
            .map_err(|e| self.failed(format!("{}: {e}", self.key.display())))
    }

    /// The public key listed in the `.pub` file, when it exists. Only a
    /// file that does not exist means absent; one that cannot be read
    /// fails.
    fn read_public(&self) -> Result<Option<PublicKey>, Failure> {
        let text = match fs::read_to_string(&self.public) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(self.failed(format!("{}: {e}", self.public.display()))),
        };
        let line = text
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("")
            .trim();
        line.parse()
            .map(Some)
            .map_err(|e| self.failed(format!("{}: {e}", self.public.display())))
    }

    /// Writes the public key box of `public` to the `.pub` file.
    fn write_public(&self, public: &minisign::PublicKey) -> Result<(), Failure> {
        let bytes = public
            .to_box()
            .map_err(|e| self.failed(format!("{}: {e}", self.public.display())))?
            .into_string()
            .into_bytes();
        write_new(&self.public, &bytes)?;
        Ok(())
    }

    /// Writes the secret key box to the key file, unless the file exists
    /// already, and says whether it wrote it. The key file appears
    /// complete or not at all, readable only by the owner from the first
    /// byte, and an existing key is never replaced.
    fn write_secret_exclusive(&self, boxed: &SecretKeyBox) -> Result<bool, Failure> {
        let bytes = boxed.to_bytes();
        if let Some(dir) = self.key.parent() {
            fs::create_dir_all(dir).map_err(|e| self.failed(format!("{}: {e}", dir.display())))?;
        }
        let name = self
            .key
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let tmp = self
            .key
            .with_file_name(format!(".{name}.{}.laft-tmp", process::id()));
        let write = || -> std::io::Result<bool> {
            {
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&tmp)?;
                std::io::Write::write_all(&mut file, &bytes)?;
                file.sync_all()?;
            }
            match fs::hard_link(&tmp, &self.key) {
                Ok(()) => Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                Err(e) => Err(e),
            }
        };
        let linked = write();
        let _ = fs::remove_file(&tmp);
        match linked {
            Ok(wrote) => Ok(wrote),
            Err(e) => Err(self.failed(format!("{}: {e}", self.key.display()))),
        }
    }

    /// A [`Failure`] about the local repository.
    fn failed(&self, message: impl Into<String>) -> Failure {
        Failure::new(exit::FAILURE, message.into())
    }
}

/// The minisign public key that belongs to `secret`.
fn public_of(secret: &SecretKey) -> Result<minisign::PublicKey, Failure> {
    minisign::PublicKey::from_secret_key(secret)
        .map_err(|e| Failure::new(exit::FAILURE, format!("the local key: {e}")))
}

/// The path of the signature file of `path`.
fn signed(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}{SIG}", path.display()))
}

fn same_recipe(a: &Buildinfo, b: &Buildinfo, built_now: bool) -> bool {
    a.recipe_inputs == b.recipe_inputs
        && a.recipe_repos.iter().zip(&b.recipe_repos).all(|(a, b)| {
            a.name == b.name
                && (!built_now
                    || (a.overlay == b.overlay && (a.overlay.is_none() || a.dirty == b.dirty)))
        })
        && a.recipe_repos.len() == b.recipe_repos.len()
}

/// The index of a repository that has nothing in it yet.
fn empty_index() -> Index {
    let name = NAME.parse::<Name>().expect("a valid name");
    let channel = CHANNEL.parse::<Name>().expect("a valid channel");
    Index {
        format: Index::FORMAT,
        repo: name,
        channel,
        arch: ARCH,
        generation: 0,
        timestamp: Timestamp::now(),
        expires: Timestamp::now(),
        defaults: Default::default(),
        packages: Vec::new(),
        yanked: Vec::new(),
        options: Default::default(),
        recipes: None,
        profile: None,
    }
}

/// Writes `bytes` to `path` with the mode `mode`, creating its parent
/// directories. The file appears complete or not at all: it is written to
/// a temporary file only this process owns, with mode `0600` until the
/// final mode is set, then renamed into place.
pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    write_file(path, bytes, 0o644)
}

fn write_file(path: &Path, bytes: &[u8], mode: u32) -> Result<(), Failure> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)
            .map_err(|e| Failure::new(exit::FAILURE, format!("{}: {e}", dir.display())))?;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.laft-tmp", process::id()));
    let write = || -> std::io::Result<()> {
        {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            std::io::Write::write_all(&mut file, bytes)?;
            file.set_permissions(fs::Permissions::from_mode(mode))?;
            file.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        Ok(())
    };
    write().map_err(|e| {
        let _ = fs::remove_file(&tmp);
        Failure::new(exit::FAILURE, format!("{}: {e}", path.display()))
    })
}

/// Reads `path`, or `None` when it does not exist.
fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, Failure> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Failure::new(
            exit::FAILURE,
            format!("{}: {e}", path.display()),
        )),
    }
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
