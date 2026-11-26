//! Exercises the retained-JSON renewal decoder with arbitrary compressed bytes
//! and freshly compressed JSON, so mutations reach both framing and envelopes.

#![no_main]

#[path = "../../crates/laft-repo/src/resign/decoder.rs"]
mod decoder;
#[path = "../../crates/laft-repo/src/error.rs"]
mod error;

use laft_index::{Index, MAX_VALIDITY_SECS};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let compressed;
    let bytes = if mode & 1 == 0 {
        rest
    } else {
        compressed = zstd::stream::encode_all(rest, 1).expect("in-memory compression succeeds");
        &compressed
    };
    let Ok((value, envelope)) = decoder::decode(bytes) else {
        return;
    };
    assert_eq!(envelope.format, Index::FORMAT);
    assert!(envelope.generation <= 1 << 53);
    assert!(envelope.timestamp < envelope.expires);
    assert!(envelope.expires.as_secs() - envelope.timestamp.as_secs() <= MAX_VALIDITY_SECS);
    assert_eq!(value["repo"], envelope.repo.as_str());
    assert_eq!(value["channel"], envelope.channel.as_str());
    assert_eq!(value["arch"], envelope.arch.to_string());
    if let Some(profile) = envelope.profile {
        assert_eq!(value["profile"]["name"], profile.name.as_str());
    }
    if mode & 1 != 0 {
        let original: serde_json::Value =
            serde_json::from_slice(rest).expect("decoded JSON parses");
        assert_eq!(value, original);
    }
    let json =
        laft_core::to_canonical_json(&value).expect("retained JSON canonicalizes losslessly");
    let compressed =
        zstd::stream::encode_all(json.as_slice(), 1).expect("in-memory compression succeeds");
    let (roundtrip, _) = decoder::decode(&compressed).expect("serialized envelope decodes");
    assert_eq!(roundtrip, value);
});
