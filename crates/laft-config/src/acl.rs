//! Linux POSIX access ACL decoding and effective write permissions.

use std::fs::File;
use std::io;
use std::path::Path;

const ATTRIBUTE: &str = "system.posix_acl_access";
// Linux limits each extended attribute value to 64 KiB. Reading directly into
// bounded buffers avoids a size query racing with an ACL replacement.
const MAX_SIZE: usize = 65_536;
const OWNER: u16 = 0x01;
const USER: u16 = 0x02;
const GROUP: u16 = 0x04;
const NAMED_GROUP: u16 = 0x08;
const MASK: u16 = 0x10;
const OTHER: u16 = 0x20;

/// An identity with effective non-root write access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Writer {
    /// A named non-root user.
    User(u32),
    /// A non-root owning or named group.
    Group(u32),
    /// Users outside the owner and group classes.
    Other,
}

/// Reads an access ACL without following the final symlink.
pub(super) fn read_path(path: &Path) -> io::Result<Option<Vec<u8>>> {
    read(|buffer| rustix::fs::lgetxattr(path, ATTRIBUTE, buffer))
}

/// Reads the access ACL of the opened inode rather than its pathname.
pub(super) fn read_file(file: &File) -> io::Result<Option<Vec<u8>>> {
    read(|buffer| rustix::fs::fgetxattr(file, ATTRIBUTE, buffer))
}

fn read(
    mut get: impl FnMut(&mut [u8]) -> rustix::io::Result<usize>,
) -> io::Result<Option<Vec<u8>>> {
    let mut buffer = [0; 256];
    match get(&mut buffer) {
        Ok(length) => return Ok(Some(buffer[..length].to_vec())),
        Err(rustix::io::Errno::RANGE) => {}
        Err(rustix::io::Errno::NODATA | rustix::io::Errno::OPNOTSUPP) => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let mut bytes = vec![0; MAX_SIZE];
    match get(&mut bytes) {
        Ok(length) => {
            bytes.truncate(length);
            Ok(Some(bytes))
        }
        Err(rustix::io::Errno::NODATA | rustix::io::Errno::OPNOTSUPP) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Validates a Linux POSIX access ACL and finds an effective non-root writer.
///
/// The owning group uses `gid`. Named users and all group entries are limited
/// by the ACL mask. Malformed ACLs fail closed with `InvalidData`.
pub(super) fn writer(bytes: &[u8], gid: u32) -> io::Result<Option<Writer>> {
    if bytes.len() > MAX_SIZE || bytes.get(..4) != Some(&2_u32.to_le_bytes()) {
        return Err(invalid());
    }
    let (entries, remainder) = bytes[4..].as_chunks::<8>();
    if !remainder.is_empty() {
        return Err(invalid());
    }
    let mut seen = 0;
    let mut previous_tag = 0;
    let mut previous_id = None;
    let mut masked_writer = None;
    let mut other_writes = false;
    let mut mask = 7;
    for entry in entries {
        let tag = u16::from_le_bytes([entry[0], entry[1]]);
        let permissions = u16::from_le_bytes([entry[2], entry[3]]);
        let id = u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]);
        if permissions & !7 != 0 || tag < previous_tag {
            return Err(invalid());
        }
        let named = matches!(tag, USER | NAMED_GROUP);
        if named {
            if id == u32::MAX
                || (tag == previous_tag && previous_id.is_some_and(|previous| id <= previous))
            {
                return Err(invalid());
            }
        } else if id != u32::MAX || seen & tag != 0 {
            return Err(invalid());
        }
        let writes = permissions & 2 != 0;
        let candidate = match tag {
            OWNER => None,
            USER if id != 0 && writes => Some(Writer::User(id)),
            GROUP if gid != 0 && writes => Some(Writer::Group(gid)),
            NAMED_GROUP if id != 0 && writes => Some(Writer::Group(id)),
            USER | GROUP | NAMED_GROUP => None,
            MASK => {
                mask = permissions;
                None
            }
            OTHER => {
                other_writes = writes;
                None
            }
            _ => return Err(invalid()),
        };
        masked_writer = masked_writer.or(candidate);
        seen |= tag;
        previous_tag = tag;
        previous_id = Some(id);
    }
    if seen & (OWNER | GROUP | OTHER) != OWNER | GROUP | OTHER
        || (seen & (USER | NAMED_GROUP) != 0 && seen & MASK == 0)
    {
        return Err(invalid());
    }
    Ok(if other_writes {
        Some(Writer::Other)
    } else if mask & 2 != 0 {
        masked_writer
    } else {
        None
    })
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid POSIX access ACL")
}

#[cfg(test)]
#[path = "acl_tests.rs"]
mod tests;
