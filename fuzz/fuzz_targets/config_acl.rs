//! Exercises effective-writer detection for Linux POSIX access ACL bytes.

#![no_main]

#[path = "../../crates/laft-config/src/acl.rs"]
mod acl;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some(prefix) = data.get(..4) else {
        return;
    };
    let gid = u32::from_le_bytes(prefix.try_into().expect("the prefix has four bytes"));
    let _ = acl::writer(&data[4..], gid);
});
