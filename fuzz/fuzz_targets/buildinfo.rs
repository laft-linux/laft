//! Exercises build and publication readers across supported buildinfo formats.

#![no_main]

#[path = "../../crates/laft-repo/src/error.rs"]
mod error;
#[path = "../../crates/laft-repo/src/fsx.rs"]
mod fsx;
#[path = "../../crates/laft-repo/src/layout.rs"]
mod layout;
#[path = "../../crates/laft-repo/src/package.rs"]
mod package;

use laft_build::{BUILDINFO_FORMAT, Buildinfo};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = package::Buildinfo::from_json(data);
    let Ok(info) = Buildinfo::from_json(data) else {
        return;
    };
    let published = package::Buildinfo::from_json(data)
        .expect("publication accepts every supported complete buildinfo");
    assert_eq!(published.format, info.format);
    assert_eq!(published.bootstrap, info.bootstrap);
    assert_eq!(published.outputs.len(), info.outputs.len());
    for (published, built) in published.outputs.iter().zip(&info.outputs) {
        assert_eq!(published.id, built.id);
    }
    assert_eq!(published.recipe_inputs, info.recipe_inputs);
    assert_eq!(published.recipe_repos.len(), info.recipe_repos.len());
    for (published, built) in published.recipe_repos.iter().zip(&info.recipe_repos) {
        assert_eq!(published.overlay, built.overlay);
    }
    let dirty = info.recipe_repos.is_empty()
        || info.recipe_repos.iter().any(|repo| {
            repo.dirty
                || !repo.commit.as_ref().is_some_and(|commit| {
                    matches!(commit.len(), 40 | 64)
                        && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
        });
    assert_eq!(published.dirty(), dirty);
    let json = info.to_json();
    let mut upgraded = info;
    upgraded.format = if upgraded
        .recipe_repos
        .iter()
        .any(|repo| repo.overlay.is_some())
    {
        BUILDINFO_FORMAT
    } else if upgraded.recipe_inputs.is_some() {
        3
    } else {
        2
    };
    let roundtrip = Buildinfo::from_json(&json).expect("serialized buildinfo parses");
    assert_eq!(roundtrip, upgraded);
    let published_roundtrip =
        package::Buildinfo::from_json(&json).expect("publication accepts serialized buildinfo");
    assert_eq!(published_roundtrip.format, upgraded.format);
    assert_eq!(published_roundtrip.dirty(), dirty);
});
