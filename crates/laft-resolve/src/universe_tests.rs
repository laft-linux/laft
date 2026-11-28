use super::*;
use crate::test_support::{index, pkg, yank};

fn repo(index: &Index, priority: i64, local: bool) -> Repository<'_> {
    Repository {
        index,
        priority,
        local,
    }
}

fn owners<'a>(universe: &'a Universe<'_>, package: &str) -> Vec<&'a str> {
    universe
        .owners(package)
        .iter()
        .map(|repo| repo.as_str())
        .collect()
}

#[test]
fn the_highest_priority_that_lists_a_name_owns_it() {
    let core = index("core", vec![pkg("hello 1.0")]);
    let extra = index("extra", vec![pkg("hello 2.0")]);
    let universe = Universe::new(&[repo(&core, 0, false), repo(&extra, 5, false)]);
    assert_eq!(owners(&universe, "hello"), ["extra"]);
    assert!(owners(&universe, "missing").is_empty());
}

#[test]
fn a_tie_at_the_highest_priority_leaves_every_tied_repository_owning_it() {
    let core = index("core", vec![pkg("hello 1.0")]);
    let extra = index("extra", vec![pkg("hello 2.0")]);
    let universe = Universe::new(&[repo(&extra, 0, false), repo(&core, 0, false)]);
    assert_eq!(owners(&universe, "hello"), ["core", "extra"]);
}

#[test]
fn a_name_listed_only_as_withdrawn_is_owned_too() {
    let core = index("core", vec![pkg("hello 1.0")]);
    let mut extra = index("extra", vec![]);
    extra.yanked = vec![yank(&pkg("hello 2.0"), "broken")];
    let universe = Universe::new(&[repo(&core, 0, false), repo(&extra, 5, false)]);
    assert_eq!(owners(&universe, "hello"), ["extra"]);
}

#[test]
fn a_name_only_the_local_repository_lists_is_owned_by_it() {
    let core = index("core", vec![pkg("hello 1.0")]);
    let local = index("local", vec![pkg("tool 1.0"), pkg("hello 1.0")]);
    let universe = Universe::new(&[repo(&core, 0, false), repo(&local, 0, true)]);
    assert_eq!(owners(&universe, "tool"), ["local"]);
    assert_eq!(owners(&universe, "hello"), ["core"]);
}
