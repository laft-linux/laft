use super::*;

fn jj(path: &Path, args: &[&str]) -> String {
    let output = Command::new("jj")
        .current_dir(path)
        .args(["--no-pager", "--color=never"])
        .args(args)
        .output()
        .expect("jj is installed for repository tests");
    assert!(
        output.status.success(),
        "jj {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn repository(path: &Path) -> String {
    jj(path, &["git", "init", "--colocate"]);
    fs::write(
        path.join(".jj/repo/config.toml"),
        "[user]\nname = \"Build Test\"\nemail = \"build@example.test\"\n[snapshot]\nauto-track = \"all()\"\n",
    )
    .unwrap();
    fs::write(path.join("tracked"), "base\n").unwrap();
    jj(path, &["commit", "-m", "base"]);
    jj(path, &["log", "--no-graph", "-r", "@-", "-T", "commit_id"])
}

#[test]
fn an_empty_jj_working_copy_records_its_clean_parent() {
    let dir = laft_test::tempdir();
    let parent = repository(dir.path());
    assert_eq!(state(dir.path()), Some((Some(parent.clone()), false)));
    let nested = dir.path().join("nested/recipes");
    fs::create_dir_all(&nested).unwrap();
    assert_eq!(state(&nested), Some((Some(parent), false)));
}

#[test]
fn tracked_edits_additions_and_deletions_keep_the_jj_parent_and_are_dirty() {
    for change in ["edit", "add", "delete"] {
        let dir = laft_test::tempdir();
        let parent = repository(dir.path());
        match change {
            "edit" => fs::write(dir.path().join("tracked"), "changed\n").unwrap(),
            "add" => fs::write(dir.path().join("new"), "new\n").unwrap(),
            _ => fs::remove_file(dir.path().join("tracked")).unwrap(),
        }
        assert_eq!(state(dir.path()), Some((Some(parent), true)), "{change}");
    }
}

#[test]
fn disabled_automatic_tracking_does_not_hide_untracked_jj_files() {
    let dir = laft_test::tempdir();
    let parent = repository(dir.path());
    jj(
        dir.path(),
        &["config", "set", "--repo", "snapshot.auto-track", "none()"],
    );
    fs::write(dir.path().join("untracked"), "new\n").unwrap();
    assert_eq!(state(dir.path()), Some((Some(parent), true)));
    let tracked = jj(dir.path(), &["file", "list"]);
    assert!(!tracked.contains("untracked"));
}

#[test]
fn jj_merges_and_conflicts_are_never_clean() {
    let dir = laft_test::tempdir();
    repository(dir.path());
    fs::write(dir.path().join("tracked"), "left\n").unwrap();
    jj(dir.path(), &["commit", "-m", "left"]);
    let left = jj(
        dir.path(),
        &["log", "--no-graph", "-r", "@-", "-T", "commit_id"],
    );
    jj(dir.path(), &["new", "@--"]);
    fs::write(dir.path().join("tracked"), "right\n").unwrap();
    jj(dir.path(), &["commit", "-m", "right"]);
    jj(dir.path(), &["new", &left, "@-"]);
    assert_eq!(state(dir.path()), Some((None, true)));
    jj(dir.path(), &["new"]);
    let (parent, dirty) = state(dir.path()).unwrap();
    assert!(parent.is_some());
    assert!(
        dirty,
        "an empty working copy inheriting a conflict is dirty"
    );
}

#[test]
fn colocated_jj_takes_precedence_over_a_clean_git_head() {
    let dir = laft_test::tempdir();
    repository(dir.path());
    let parent = jj(
        dir.path(),
        &["log", "--no-graph", "-r", "@", "-T", "commit_id"],
    );
    jj(dir.path(), &["new"]);
    assert_eq!(state(dir.path()), Some((Some(parent), false)));
}

#[test]
fn broken_ancestor_jj_metadata_does_not_fall_back_to_colocated_git() {
    let dir = laft_test::tempdir();
    repository(dir.path());
    fs::remove_dir_all(dir.path().join(".jj")).unwrap();
    fs::write(dir.path().join(".jj"), "unreadable metadata").unwrap();
    let nested = dir.path().join("nested");
    fs::create_dir_all(&nested).unwrap();
    assert_eq!(state(&nested), None);
}

#[test]
fn missing_version_control_is_unknown_and_dirty() {
    let dir = laft_test::tempdir();
    fs::write(dir.path().join("recipes.stav"), "recipe_repo core {}\n").unwrap();
    let repos = crate::Repos::open(&[dir.path()]).unwrap();
    let captured = capture(&repos.repos()[0]);
    assert_eq!(captured.commit, None);
    assert!(captured.dirty);
}

#[test]
fn git_only_repositories_created_with_jj_use_the_clean_git_head() {
    let dir = laft_test::tempdir();
    let parent = repository(dir.path());
    fs::remove_dir_all(dir.path().join(".jj")).unwrap();
    assert_eq!(state(dir.path()), Some((Some(parent.clone()), false)));
    fs::write(dir.path().join("untracked"), "new\n").unwrap();
    assert_eq!(state(dir.path()), Some((Some(parent), true)));
}

#[test]
fn an_empty_conflict_free_jj_merge_is_still_dirty() {
    let dir = laft_test::tempdir();
    repository(dir.path());
    fs::write(dir.path().join("left"), "left\n").unwrap();
    jj(dir.path(), &["commit", "-m", "left"]);
    let left = jj(
        dir.path(),
        &["log", "--no-graph", "-r", "@-", "-T", "commit_id"],
    );
    jj(dir.path(), &["new", "@--"]);
    fs::write(dir.path().join("right"), "right\n").unwrap();
    jj(dir.path(), &["commit", "-m", "right"]);
    jj(dir.path(), &["new", &left, "@-"]);
    assert_eq!(
        jj(
            dir.path(),
            &["log", "--no-graph", "-r", "@", "-T", "empty ++ conflict"]
        ),
        "truefalse"
    );
    assert_eq!(state(dir.path()), Some((None, true)));
}

#[test]
fn successful_jj_discovery_never_falls_back_after_a_later_error() {
    let dir = laft_test::tempdir();
    repository(dir.path());
    fs::remove_file(dir.path().join(".jj/repo/store/type")).unwrap();
    assert!(run("jj", dir.path(), &["root"]).is_some());
    assert_eq!(state(dir.path()), None);
}

#[test]
fn ignored_jj_files_do_not_make_an_empty_working_copy_dirty() {
    let dir = laft_test::tempdir();
    repository(dir.path());
    fs::write(dir.path().join(".gitignore"), "ignored\n").unwrap();
    jj(dir.path(), &["commit", "-m", "ignore generated files"]);
    let parent = jj(
        dir.path(),
        &["log", "--no-graph", "-r", "@-", "-T", "commit_id"],
    );
    fs::write(dir.path().join("ignored"), "ignored\n").unwrap();
    assert_eq!(state(dir.path()), Some((Some(parent), false)));
}

fn hide_index_entry(path: &Path, skip_worktree: bool) {
    use std::io::Write;
    use std::process::Stdio;

    let index = path.join(".git/index");
    let original = fs::read(&index).unwrap();
    assert_eq!(&original[..4], b"DIRC");
    assert_eq!(u32::from_be_bytes(original[8..12].try_into().unwrap()), 1);
    let version: u32 = if skip_worktree { 3 } else { 2 };
    let mut bytes = original[..12].to_vec();
    bytes[4..8].copy_from_slice(&version.to_be_bytes());
    let mut entry = original[12..74].to_vec();
    let flags = u16::from_be_bytes(entry[60..62].try_into().unwrap());
    let flags = flags | if skip_worktree { 0x4000 } else { 0x8000 };
    entry[60..62].copy_from_slice(&flags.to_be_bytes());
    if skip_worktree {
        entry.extend_from_slice(&0x4000_u16.to_be_bytes());
    }
    entry.extend_from_slice(b"tracked\0");
    entry.resize(entry.len().next_multiple_of(8), 0);
    bytes.extend_from_slice(&entry);
    let mut checksum = Command::new("sha1sum")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("sha1sum is installed for raw index fixtures");
    checksum.stdin.take().unwrap().write_all(&bytes).unwrap();
    let output = checksum.wait_with_output().unwrap();
    assert!(output.status.success());
    let hash = std::str::from_utf8(&output.stdout).unwrap();
    for pair in hash.as_bytes()[..40].as_chunks::<2>().0 {
        bytes.push(u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap());
    }
    fs::write(index, bytes).unwrap();
}

#[test]
fn git_index_flags_that_can_hide_worktree_edits_are_always_dirty() {
    for skip_worktree in [false, true] {
        let dir = laft_test::tempdir();
        let parent = repository(dir.path());
        fs::remove_dir_all(dir.path().join(".jj")).unwrap();
        assert_eq!(state(dir.path()), Some((Some(parent.clone()), false)));
        hide_index_entry(dir.path(), skip_worktree);
        assert_eq!(state(dir.path()), Some((Some(parent.clone()), true)));
        let nested = dir.path().join("nested/recipes");
        fs::create_dir_all(&nested).unwrap();
        assert_eq!(state(&nested), Some((Some(parent.clone()), true)));
        fs::write(dir.path().join("tracked"), "hidden edit\n").unwrap();
        assert_eq!(state(dir.path()), Some((Some(parent), true)));
    }
}
