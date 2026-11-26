//! Renewal of authenticated indexes while preserving their JSON members.
//!
//! Only the signing time, generation and expiry change. The document is
//! retained as JSON rather than rebuilt from the current typed schema, so
//! extensions and old withdrawn packages survive renewal unchanged.

use std::io::Write;

use laft_core::{Name, Timestamp, to_canonical_json};
use laft_index::{
    IndexComment, Keys, KeysComment, MAX_INDEX_SIZE, MAX_VALIDITY_SECS, PublicKey, Signature,
    next_generation,
};
use laft_pkg::Arch;
use serde::Serialize;
use serde_json::Value;

use crate::error::{Error, Result, io};
use crate::fsx;
use crate::generation::{self, Options};
use crate::layout::{KEYS, Repository, sig};
use crate::sign::Signer;

mod decoder;

use decoder::decode;

/// The indexes to renew and the keys that authenticate and sign them.
pub(crate) struct Request<'a> {
    /// The publisher's repository directory.
    pub(crate) repo: &'a Repository,
    /// The channel, including every published profile.
    pub(crate) channel: &'a Name,
    /// The architecture, or every architecture when absent.
    pub(crate) arch: Option<Arch>,
    /// Skip an index whose expiry is later than this many seconds from now.
    pub(crate) if_expires_within: Option<u64>,
    /// The key that signs new generations.
    pub(crate) signer: &'a Signer,
    /// The root key authenticating keys.json or a direct signature.
    pub(crate) root: Option<&'a PublicKey>,
    /// Signing time, validity and snapshot retention.
    pub(crate) options: Options,
}

/// The result for one index, including those left untouched by the window.
#[derive(Debug, Serialize)]
pub(crate) struct Outcome {
    /// The channel name.
    pub(crate) channel: Name,
    /// The architecture.
    pub(crate) arch: Arch,
    /// The profile, or null for a base index.
    pub(crate) profile: Option<Name>,
    /// Whether the index was resigned or skipped.
    pub(crate) action: &'static str,
    /// The generation read before renewal.
    pub(crate) previous_generation: u64,
    /// The generation left at the entry point.
    pub(crate) generation: u64,
    /// The expiry left at the entry point.
    pub(crate) expires: Timestamp,
    /// Cleanup failures after the signed entry point was published.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) warnings: Vec<String>,
}

/// An authenticated trust root and its optional online key list.
struct Trust<'a> {
    root: &'a PublicKey,
    keys: Option<Keys>,
}

impl<'a> Trust<'a> {
    fn read(request: &'a Request<'_>) -> Result<Self> {
        let root = request.root.unwrap_or_else(|| request.signer.public());
        let repo = request.repo;
        let Some(bytes) = fsx::read_optional(&repo.path(KEYS))? else {
            return Ok(Self { root, keys: None });
        };
        if request.root.is_none() {
            return Err(Error::new(
                "keys.json requires --root-key to authenticate the repository's online keys",
            ));
        }
        let keys = Keys::from_json(&bytes)?;
        let path = repo.path(&sig(KEYS));
        let signature = Signature::decode(&std::fs::read(&path).map_err(io(&path))?)?;
        let comment: KeysComment = signature.trusted_comment().parse()?;
        if comment != keys.comment() || !root.verifies(&bytes, &signature) {
            return Err(Error::new(format!(
                "{KEYS} does not verify with root key {}",
                root.id()
            )));
        }
        Ok(Self {
            root,
            keys: Some(keys),
        })
    }

    fn key(&self, id: laft_index::KeyId) -> Result<&PublicKey> {
        if self.keys.as_ref().is_some_and(|keys| keys.is_revoked(id)) {
            return Err(Error::new(format!("key {id} is revoked in {KEYS}")));
        }
        if self.root.id() == id {
            return Ok(self.root);
        }
        self.keys
            .as_ref()
            .and_then(|keys| keys.key(id))
            .map(|online| &online.public)
            .ok_or_else(|| Error::new(format!("key {id} is not a trusted repository key")))
    }

    fn check_time(&self, key: &PublicKey, timestamp: Timestamp) -> Result<()> {
        if self.key(key.id())? != key {
            return Err(Error::new(format!(
                "key {} does not match the trusted public key",
                key.id()
            )));
        }
        if key.id() != self.root.id()
            && let Some(online) = self.keys.as_ref().and_then(|keys| keys.key(key.id()))
            && !(online.not_before <= timestamp && timestamp <= online.not_after)
        {
            return Err(Error::new(format!(
                "key {} is valid from {} to {}, which does not contain the signing time {timestamp}",
                key.id(),
                online.not_before,
                online.not_after
            )));
        }
        Ok(())
    }
}

/// Authenticates every selected entry point before writing any changes,
/// then renews those inside the expiry window. Each index has its own
/// generation history. Expired indexes can be renewed without bypassing
/// signature verification.
///
/// # Errors
///
/// Fails without writing on an invalid signature, trust document, envelope,
/// signing time or validity. Publication I/O errors may leave earlier
/// indexes renewed, but every entry point is published after its snapshot.
/// Pruning failures after publication are printed immediately, even if a
/// later publication fails, and are also returned as outcome warnings.
pub(crate) fn run(request: &Request<'_>) -> Result<Vec<Outcome>> {
    let options = &request.options;
    if options.expires_in == 0 || options.expires_in > MAX_VALIDITY_SECS {
        return Err(Error::new("--expires-in must be above 0s and at most 30d"));
    }
    let channels: Vec<_> = request
        .repo
        .channels()?
        .into_iter()
        .filter(|channel| {
            channel.name == *request.channel && request.arch.is_none_or(|arch| arch == channel.arch)
        })
        .collect();
    if channels.is_empty() {
        return Err(Error::new(format!(
            "channel {} has no matching index",
            request.channel
        )));
    }
    let trust = Trust::read(request)?;
    let mut plans = Vec::new();
    let mut outcomes = Vec::new();
    let mut repository = None;
    for channel in channels {
        let path = request.repo.path(&channel.index());
        let bytes = std::fs::read(&path).map_err(io(&path))?;
        let signature_path = request.repo.path(&sig(&channel.index()));
        let signature =
            Signature::decode(&std::fs::read(&signature_path).map_err(io(&signature_path))?)?;
        let key = trust.key(signature.key_id())?;
        if !key.verifies(&bytes, &signature) {
            return Err(Error::new(format!(
                "{}: index signature does not verify",
                path.display()
            )));
        }
        let comment: IndexComment = signature.trusted_comment().parse()?;
        let (mut value, envelope) = decode(&bytes)?;
        let profile = envelope
            .profile
            .as_ref()
            .map(|profile| profile.name.clone());
        let expected = IndexComment {
            repo: envelope.repo.clone(),
            channel: channel.name.clone(),
            arch: channel.arch,
            generation: envelope.generation,
            profile: channel.profile.clone(),
        };
        if comment != expected
            || envelope.channel != channel.name
            || envelope.arch != channel.arch
            || profile != channel.profile
        {
            return Err(Error::new(format!(
                "{channel}: index identity does not match its path and signature"
            )));
        }
        if trust
            .keys
            .as_ref()
            .is_some_and(|keys| keys.repo != envelope.repo)
            || repository
                .as_ref()
                .is_some_and(|name| *name != envelope.repo)
        {
            return Err(Error::new(format!(
                "{channel}: repository name does not match the other signed documents"
            )));
        }
        repository = Some(envelope.repo.clone());
        trust.check_time(key, envelope.timestamp)?;
        let skipped = request.if_expires_within.is_some_and(|window| {
            envelope.expires.as_secs() > options.now.as_secs().saturating_add(window)
        });
        let mut outcome = Outcome {
            channel: channel.name.clone(),
            arch: channel.arch,
            profile,
            action: "skipped",
            previous_generation: envelope.generation,
            generation: envelope.generation,
            expires: envelope.expires,
            warnings: Vec::new(),
        };
        if !skipped {
            let last = request
                .repo
                .snapshots(&channel)?
                .last()
                .copied()
                .unwrap_or(envelope.generation)
                .max(envelope.generation);
            let generation = next_generation(options.now, Some(last))?;
            let expires = options
                .now
                .as_secs()
                .checked_add(options.expires_in)
                .ok_or_else(|| Error::new("index expiry overflows the signing time"))?;
            let expires = Timestamp::from_secs(expires);
            trust.check_time(request.signer.public(), options.now)?;
            value["generation"] = Value::from(generation);
            value["timestamp"] = Value::String(options.now.to_string());
            value["expires"] = Value::String(expires.to_string());
            let bytes = encode(&value)?;
            let comment = IndexComment {
                generation,
                ..expected
            };
            let signature = request.signer.sign(&bytes, &comment.to_string())?;
            plans.push((outcomes.len(), channel, generation, bytes, signature));
            outcome.action = "resigned";
            outcome.generation = generation;
            outcome.expires = expires;
        }
        outcomes.push(outcome);
    }
    for (position, channel, generation, bytes, signature) in plans {
        generation::write_encoded(request.repo, &channel, generation, &bytes, Some(&signature))?;
        if let Err(error) = generation::prune(request.repo, &channel, options.keep.max(1)) {
            let warning = format!("snapshot pruning failed: {error}");
            eprintln!("laft-repo: warning: {channel}: {warning}");
            outcomes[position].warnings.push(warning);
        }
    }
    Ok(outcomes)
}

/// Encodes the retained document as canonical JSON in a checksummed zstd frame.
fn encode(value: &Value) -> Result<Vec<u8>> {
    let json = to_canonical_json(value).map_err(|e| Error::new(format!("index: {e}")))?;
    if json.len() as u64 > MAX_INDEX_SIZE {
        return Err(Error::new(
            "index exceeds the 256 MiB decompressed size limit",
        ));
    }
    let invalid = |e| Error::new(format!("index compression: {e}"));
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 19).map_err(invalid)?;
    encoder.include_checksum(true).map_err(invalid)?;
    encoder.write_all(&json).map_err(invalid)?;
    encoder.finish().map_err(invalid)
}
