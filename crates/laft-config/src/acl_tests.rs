use std::collections::BTreeSet;
use std::io;

use super::{GROUP, MASK, NAMED_GROUP, OTHER, OWNER, USER, Writer, read, writer};

fn encode(entries: &[(u16, u16, u32)]) -> Vec<u8> {
    let mut bytes = 2_u32.to_le_bytes().to_vec();
    for &(tag, permissions, id) in entries {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(permissions.to_le_bytes());
        bytes.extend(id.to_le_bytes());
    }
    bytes
}

fn extended(user: u16, group: u16, named_group: u16, mask: u16, other: u16) -> Vec<u8> {
    encode(&[
        (OWNER, 6, u32::MAX),
        (USER, user, 12345),
        (GROUP, group, u32::MAX),
        (NAMED_GROUP, named_group, 54321),
        (MASK, mask, u32::MAX),
        (OTHER, other, u32::MAX),
    ])
}

#[test]
fn effective_writers_match_exhaustive_permission_and_identity_classes() {
    for packed in 0..8_u32.pow(5) {
        let user = (packed & 7) as u16;
        let group = ((packed >> 3) & 7) as u16;
        let named_group = ((packed >> 6) & 7) as u16;
        let mask = ((packed >> 9) & 7) as u16;
        let other = ((packed >> 12) & 7) as u16;
        for uid in [0, 12345] {
            for gid in [0, 54321] {
                for owning_gid in [0, 67890] {
                    let bytes = encode(&[
                        (OWNER, 6, u32::MAX),
                        (USER, user, uid),
                        (GROUP, group, u32::MAX),
                        (NAMED_GROUP, named_group, gid),
                        (MASK, mask, u32::MAX),
                        (OTHER, other, u32::MAX),
                    ]);
                    let expected = if other & 2 != 0 {
                        Some(Writer::Other)
                    } else if mask & 2 == 0 {
                        None
                    } else if uid != 0 && user & 2 != 0 {
                        Some(Writer::User(uid))
                    } else if owning_gid != 0 && group & 2 != 0 {
                        Some(Writer::Group(owning_gid))
                    } else if gid != 0 && named_group & 2 != 0 {
                        Some(Writer::Group(gid))
                    } else {
                        None
                    };
                    assert_eq!(writer(&bytes, owning_gid).expect("valid ACL"), expected);
                }
            }
        }
    }
}

#[test]
fn base_acl_preserves_root_group_write_and_checks_other_groups() {
    for owner in 0..8 {
        for group in 0..8 {
            for other in 0..8 {
                let bytes = encode(&[
                    (OWNER, owner, u32::MAX),
                    (GROUP, group, u32::MAX),
                    (OTHER, other, u32::MAX),
                ]);
                for gid in [0, 42] {
                    let expected = if other & 2 != 0 {
                        Some(Writer::Other)
                    } else if gid != 0 && group & 2 != 0 {
                        Some(Writer::Group(gid))
                    } else {
                        None
                    };
                    assert_eq!(writer(&bytes, gid).expect("base ACL"), expected);
                }
            }
        }
    }
}

#[test]
fn short_tag_sequences_match_the_complete_acl_grammar() {
    let mut valid = BTreeSet::new();
    for users in 0..=3 {
        for groups in 0..=3 {
            for mask in [false, true] {
                if !mask && users + groups != 0 {
                    continue;
                }
                let mut tags = vec![OWNER];
                tags.extend(std::iter::repeat_n(USER, users));
                tags.push(GROUP);
                tags.extend(std::iter::repeat_n(NAMED_GROUP, groups));
                if mask {
                    tags.push(MASK);
                }
                tags.push(OTHER);
                valid.insert(tags);
            }
        }
    }
    let alphabet = [OWNER, USER, GROUP, NAMED_GROUP, MASK, OTHER, 0x40];
    for length in 0..=6 {
        for mut number in 0..7_usize.pow(length) {
            let tags: Vec<_> = (0..length)
                .map(|_| {
                    let tag = alphabet[number % 7];
                    number /= 7;
                    tag
                })
                .collect();
            let entries: Vec<_> = tags
                .iter()
                .enumerate()
                .map(|(index, &tag)| {
                    let id = if matches!(tag, USER | NAMED_GROUP) {
                        index as u32
                    } else {
                        u32::MAX
                    };
                    (tag, 0, id)
                })
                .collect();
            assert_eq!(
                writer(&encode(&entries), 0).is_ok(),
                valid.contains(&tags),
                "{tags:?}"
            );
        }
    }
}

#[test]
fn malformed_headers_lengths_permissions_and_ids_fail_closed() {
    let bytes = extended(6, 6, 6, 6, 4);
    for length in 0..bytes.len() {
        assert!(writer(&bytes[..length], 0).is_err(), "length {length}");
    }
    for extra in 1..=8 {
        let mut invalid = bytes.clone();
        invalid.extend(std::iter::repeat_n(0, extra));
        assert!(writer(&invalid, 0).is_err());
    }
    for bit in 0..32 {
        let mut invalid = bytes.clone();
        invalid[..4].copy_from_slice(&(2_u32 ^ (1 << bit)).to_le_bytes());
        assert!(writer(&invalid, 0).is_err());
    }
    for entry in 0..6 {
        for permissions in 8..=u16::MAX {
            let mut invalid = bytes.clone();
            let start = 4 + entry * 8 + 2;
            invalid[start..start + 2].copy_from_slice(&permissions.to_le_bytes());
            assert!(writer(&invalid, 0).is_err());
        }
        let mut invalid = bytes.clone();
        let start = 4 + entry * 8 + 4;
        let id: u32 = if matches!(entry, 1 | 3) { u32::MAX } else { 0 };
        invalid[start..start + 4].copy_from_slice(&id.to_le_bytes());
        assert!(writer(&invalid, 0).is_err());
    }
    assert!(writer(&vec![0; super::MAX_SIZE + 1], 0).is_err());
}

#[test]
fn named_ids_must_be_strictly_increasing_within_each_class() {
    for tag in [USER, NAMED_GROUP] {
        for ids in [[7, 7], [8, 7], [u32::MAX, 7], [7, u32::MAX]] {
            let mut entries = vec![(OWNER, 6, u32::MAX)];
            if tag == NAMED_GROUP {
                entries.push((GROUP, 0, u32::MAX));
            }
            entries.extend(ids.map(|id| (tag, 6, id)));
            if tag == USER {
                entries.push((GROUP, 0, u32::MAX));
            }
            entries.extend([(MASK, 6, u32::MAX), (OTHER, 0, u32::MAX)]);
            assert!(writer(&encode(&entries), 0).is_err());
        }
    }
    let bytes = encode(&[
        (OWNER, 6, u32::MAX),
        (USER, 4, 0),
        (USER, 6, u32::MAX - 1),
        (GROUP, 0, u32::MAX),
        (MASK, 6, u32::MAX),
        (OTHER, 0, u32::MAX),
    ]);
    assert_eq!(
        writer(&bytes, 0).expect("ordered IDs"),
        Some(Writer::User(u32::MAX - 1))
    );
}

#[test]
fn bounded_arbitrary_bytes_and_every_single_byte_mutation_never_panic() {
    let original = extended(6, 6, 6, 6, 4);
    for index in 0..original.len() {
        for value in 0..=u8::MAX {
            let mut bytes = original.clone();
            bytes[index] = value;
            let _ = writer(&bytes, u32::MAX);
        }
    }
    let mut state = 0x9e37_79b9_u32;
    for length in 0..=super::MAX_SIZE {
        if length > 256 && length % 257 != 0 && length != super::MAX_SIZE {
            continue;
        }
        let bytes: Vec<_> = (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        let _ = writer(&bytes, state);
    }
}

#[test]
fn only_absent_or_unsupported_acl_reads_fall_back_to_mode_bits() {
    for error in [rustix::io::Errno::NODATA, rustix::io::Errno::OPNOTSUPP] {
        assert!(read(|_| Err(error)).expect("no ACL").is_none());
    }
    for error in [
        rustix::io::Errno::ACCESS,
        rustix::io::Errno::IO,
        rustix::io::Errno::RANGE,
        rustix::io::Errno::BADF,
    ] {
        assert_eq!(
            read(|_| Err(error))
                .expect_err("fail closed")
                .raw_os_error(),
            Some(error.raw_os_error())
        );
    }
    assert_eq!(
        read(|buffer| {
            assert_eq!(buffer.len(), super::MAX_SIZE);
            buffer[..3].copy_from_slice(&[1, 2, 3]);
            Ok(3)
        })
        .expect("read succeeds"),
        Some(vec![1, 2, 3])
    );
    assert_eq!(
        writer(&[], 0).expect_err("empty ACL").kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn maximum_sized_acl_checks_the_last_named_identity_and_final_entries() {
    let mut entries = vec![(OWNER, 6, u32::MAX), (GROUP, 0, u32::MAX)];
    let named_count = (super::MAX_SIZE - 4) / 8 - 4;
    for id in 0..named_count as u32 {
        entries.push((
            NAMED_GROUP,
            if id + 1 == named_count as u32 { 6 } else { 4 },
            id,
        ));
    }
    entries.extend([(MASK, 6, u32::MAX), (OTHER, 4, u32::MAX)]);
    let bytes = encode(&entries);
    assert_eq!(bytes.len(), super::MAX_SIZE - 4);
    assert_eq!(
        writer(&bytes, 0).expect("maximum-sized valid ACL"),
        Some(Writer::Group(named_count as u32 - 1))
    );
    let mut malformed = bytes;
    malformed.extend([0; 4]);
    assert_eq!(malformed.len(), super::MAX_SIZE);
    assert!(writer(&malformed, 0).is_err());
}
