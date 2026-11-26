//! Retained-JSON decoding for renewal of authenticated indexes.

use std::io::Read;

use laft_core::{Name, Timestamp};
use laft_index::{Index, MAX_INDEX_SIZE, MAX_VALIDITY_SECS};
use laft_pkg::Arch;
use serde::Deserialize;
use serde_json::Value;

use crate::error::{Error, Result};

/// The signed envelope understood by this publisher. The rest of the
/// document is kept intact, including members unknown to this version.
#[derive(Deserialize)]
pub(super) struct Envelope {
    /// The index format version.
    pub(super) format: u32,
    /// The repository identity.
    pub(super) repo: Name,
    /// The channel identity.
    pub(super) channel: Name,
    /// The target architecture.
    pub(super) arch: Arch,
    /// The signed generation counter.
    pub(super) generation: u64,
    /// The signing time.
    pub(super) timestamp: Timestamp,
    /// The expiry time.
    pub(super) expires: Timestamp,
    /// The optional profile identity.
    #[serde(default)]
    pub(super) profile: Option<Profile>,
}

/// The profile identity without imposing a schema on its other members.
#[derive(Deserialize)]
pub(super) struct Profile {
    /// The profile name.
    pub(super) name: Name,
}

/// Decompresses with the same size and window bounds as client indexes,
/// then validates the fields that renewal relies on without discarding
/// any other member of the authenticated document.
pub(super) fn decode(bytes: &[u8]) -> Result<(Value, Envelope)> {
    let invalid = |e| Error::new(format!("index: {e}"));
    let mut decoder = zstd::stream::read::Decoder::with_buffer(bytes).map_err(invalid)?;
    decoder.window_log_max(27).map_err(invalid)?;
    let mut json = Vec::new();
    decoder
        .take(MAX_INDEX_SIZE + 1)
        .read_to_end(&mut json)
        .map_err(invalid)?;
    if json.len() as u64 > MAX_INDEX_SIZE {
        return Err(Error::new(
            "index exceeds the 256 MiB decompressed size limit",
        ));
    }
    let value: Value =
        serde_json::from_slice(&json).map_err(|e| Error::new(format!("index: {e}")))?;
    let envelope: Envelope =
        Envelope::deserialize(&value).map_err(|e| Error::new(format!("index: {e}")))?;
    if envelope.format != Index::FORMAT || envelope.generation > (1 << 53) {
        return Err(Error::new(
            "index has an unsupported format or invalid generation",
        ));
    }
    if envelope.expires <= envelope.timestamp
        || envelope.expires.as_secs() - envelope.timestamp.as_secs() > MAX_VALIDITY_SECS
    {
        return Err(Error::new(
            "index expiry must be later than its timestamp and at most 30 days after it",
        ));
    }
    Ok((value, envelope))
}
