use super::*;

fn state(path: &Path) -> Option<(Option<String>, bool)> {
    super::state(path, &mut None)
}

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
    let captured = capture(&repos.repos()[0], &mut false);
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
    write_index(path, bytes);
}

fn write_index(path: &Path, mut bytes: Vec<u8>) {
    use std::io::Write;
    use std::process::Stdio;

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
    fs::write(path.join(".git/index"), bytes).unwrap();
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

#[test]
fn inherited_environment_probe() {
    let Some(path) = std::env::var_os("LAFT_PROVENANCE_TEST_REPO") else {
        return;
    };
    let expected = std::env::var("LAFT_PROVENANCE_TEST_PARENT").unwrap();
    let dirty = std::env::var("LAFT_PROVENANCE_TEST_DIRTY").unwrap() == "true";
    assert_eq!(state(Path::new(&path)), Some((Some(expected), dirty)));
}

fn probe(path: &Path, parent: &str, dirty: bool, env: &[(&str, &std::ffi::OsStr)]) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "provenance::tests::inherited_environment_probe",
            "--nocapture",
        ])
        .env("LAFT_PROVENANCE_TEST_REPO", path)
        .env("LAFT_PROVENANCE_TEST_PARENT", parent)
        .env("LAFT_PROVENANCE_TEST_DIRTY", dirty.to_string())
        .envs(env.iter().copied())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn inherited_repository_and_config_overrides_cannot_redirect_capture_or_run_fsmonitor() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    for git_only in [false, true] {
        let dir = laft_test::tempdir();
        let path = dir.path().join("recipe");
        let other = dir.path().join("other");
        fs::create_dir_all(&path).unwrap();
        fs::create_dir_all(&other).unwrap();
        let parent = repository(&path);
        repository(&other);
        let marker = dir.path().join("executed");
        let monitor = dir.path().join("monitor");
        fs::write(
            &monitor,
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        )
        .unwrap();
        fs::set_permissions(&monitor, fs::Permissions::from_mode(0o755)).unwrap();
        let mut config = fs::OpenOptions::new()
            .append(true)
            .open(path.join(".git/config"))
            .unwrap();
        writeln!(
            config,
            "\n[core]\n\tfsmonitor = {}\n\tuntrackedCache = true",
            monitor.display()
        )
        .unwrap();
        let global = dir.path().join("global-config");
        fs::write(
            &global,
            format!("[core]\nfsmonitor = {}\n", monitor.display()),
        )
        .unwrap();
        if git_only {
            fs::remove_dir_all(path.join(".jj")).unwrap();
        } else {
            let mut config = fs::OpenOptions::new()
                .append(true)
                .open(path.join(".jj/repo/config.toml"))
                .unwrap();
            writeln!(
                config,
                "\n[core]\nfsmonitor = \"invalid\"\n[fsmonitor]\nbackend = \"invalid\""
            )
            .unwrap();
        }
        let git_dir = other.join(".git");
        let index = other.join(".git/index");
        let invalid = dir.path().join("invalid-config");
        fs::write(&invalid, "not valid config\n").unwrap();
        let env = [
            ("GIT_DIR", git_dir.as_os_str()),
            ("GIT_COMMON_DIR", git_dir.as_os_str()),
            ("GIT_WORK_TREE", other.as_os_str()),
            ("GIT_INDEX_FILE", index.as_os_str()),
            ("GIT_CONFIG", invalid.as_os_str()),
            ("GIT_CONFIG_SYSTEM", invalid.as_os_str()),
            ("GIT_CONFIG_GLOBAL", global.as_os_str()),
            ("GIT_CONFIG_NOSYSTEM", std::ffi::OsStr::new("0")),
            ("GIT_CONFIG_COUNT", std::ffi::OsStr::new("1")),
            ("GIT_CONFIG_KEY_0", std::ffi::OsStr::new("core.fsmonitor")),
            ("GIT_CONFIG_VALUE_0", monitor.as_os_str()),
            ("GIT_CONFIG_PARAMETERS", std::ffi::OsStr::new("invalid")),
            ("JJ_CONFIG", invalid.as_os_str()),
        ];
        probe(&path, &parent, false, &env);
        fs::write(path.join("tracked"), "dirty\n").unwrap();
        probe(&path, &parent, true, &env);
        assert!(!marker.exists(), "repository fsmonitor must never run");
    }
}

#[test]
fn harmless_stderr_from_successful_vcs_commands_does_not_make_provenance_dirty() {
    use std::os::unix::fs::PermissionsExt;

    let dir = laft_test::tempdir();
    let bin = dir.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    for program in ["jj", "git"] {
        let output = Command::new("sh")
            .args(["-c", &format!("command -v {program}")])
            .output()
            .unwrap();
        assert!(output.status.success());
        let executable = std::str::from_utf8(&output.stdout).unwrap().trim();
        let wrapper = bin.join(program);
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nprintf '%s\\n' 'harmless warning' >&2\nexec '{executable}' \"$@\"\n"
            ),
        )
        .unwrap();
        fs::set_permissions(wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let search = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let path = dir.path().join("repo");
    fs::create_dir_all(&path).unwrap();
    let parent = repository(&path);
    probe(&path, &parent, false, &[("PATH", &search)]);
    fs::remove_dir_all(path.join(".jj")).unwrap();
    probe(&path, &parent, false, &[("PATH", &search)]);
}

#[test]
fn inherited_literal_pathspecs_cannot_hide_assume_unchanged_index_entries() {
    let dir = laft_test::tempdir();
    let parent = repository(dir.path());
    fs::remove_dir_all(dir.path().join(".jj")).unwrap();
    hide_index_entry(dir.path(), false);
    fs::write(dir.path().join("tracked"), "hidden edit\n").unwrap();
    probe(
        dir.path(),
        &parent,
        true,
        &[("GIT_LITERAL_PATHSPECS", std::ffi::OsStr::new("1"))],
    );
}

#[test]
fn automatic_jj_signing_cannot_execute_repository_programs() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let dir = laft_test::tempdir();
    let path = dir.path().join("repo");
    fs::create_dir_all(&path).unwrap();
    let parent = repository(&path);
    let marker = dir.path().join("signed");
    let signer = dir.path().join("signer");
    fs::write(
        &signer,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&signer, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = fs::OpenOptions::new()
        .append(true)
        .open(path.join(".jj/repo/config.toml"))
        .unwrap();
    writeln!(
        config,
        "\n[signing]\nbehavior = \"force\"\nbackend = \"ssh\"\nkey = \"unused-test-key\"\n[signing.backends.ssh]\nprogram = {:?}",
        signer.to_str().unwrap()
    )
    .unwrap();
    fs::write(path.join("tracked"), "snapshot must not sign\n").unwrap();
    let captured = state(&path);
    assert!(!marker.exists(), "snapshotting must not execute a signer");
    assert_eq!(captured, Some((Some(parent), true)));
}

#[test]
fn git_filters_are_conservatively_dirty_without_executing_commands() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    for kind in ["clean", "process"] {
        let dir = laft_test::tempdir();
        let path = dir.path().join("repo");
        fs::create_dir_all(&path).unwrap();
        repository(&path);
        fs::write(path.join(".gitattributes"), "tracked filter=host-command\n").unwrap();
        jj(&path, &["commit", "-m", "attributes"]);
        let parent = jj(&path, &["log", "--no-graph", "-r", "@-", "-T", "commit_id"]);
        fs::remove_dir_all(path.join(".jj")).unwrap();
        let marker = dir.path().join("filtered");
        let filter = dir.path().join("filter");
        let action = if kind == "clean" { "cat" } else { "exit 1" };
        fs::write(
            &filter,
            format!("#!/bin/sh\ntouch '{}'\n{action}\n", marker.display()),
        )
        .unwrap();
        fs::set_permissions(&filter, fs::Permissions::from_mode(0o755)).unwrap();
        let mut config = fs::OpenOptions::new()
            .append(true)
            .open(path.join(".git/config"))
            .unwrap();
        writeln!(
            config,
            "\n[filter \"host-command\"]\n{kind} = {}",
            filter.display()
        )
        .unwrap();
        fs::write(path.join("tracked"), "changed input invokes a filter\n").unwrap();
        let captured = state(&path);
        assert!(!marker.exists(), "{kind} filter must not execute");
        assert_eq!(captured, Some((Some(parent), true)));
    }
}

#[test]
fn git_submodules_are_dirty_without_running_their_filters() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let dir = laft_test::tempdir();
    let path = dir.path().join("repo");
    fs::create_dir_all(&path).unwrap();
    let parent = repository(&path);
    fs::remove_dir_all(path.join(".jj")).unwrap();
    assert_eq!(state(&path), Some((Some(parent.clone()), false)));
    fs::remove_file(path.join("tracked")).unwrap();
    let submodule = path.join("tracked");
    fs::create_dir_all(&submodule).unwrap();
    repository(&submodule);
    fs::write(
        submodule.join(".gitattributes"),
        "tracked filter=host-command\n",
    )
    .unwrap();
    jj(&submodule, &["commit", "-m", "attributes"]);
    let subcommit = jj(
        &submodule,
        &["log", "--no-graph", "-r", "@-", "-T", "commit_id"],
    );
    fs::remove_dir_all(submodule.join(".jj")).unwrap();
    let marker = dir.path().join("filtered");
    let filter = dir.path().join("filter");
    fs::write(
        &filter,
        format!("#!/bin/sh\ntouch '{}'\ncat\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&filter, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = fs::OpenOptions::new()
        .append(true)
        .open(submodule.join(".git/config"))
        .unwrap();
    writeln!(
        config,
        "\n[filter \"host-command\"]\nclean = {}",
        filter.display()
    )
    .unwrap();
    fs::write(submodule.join("tracked"), "changed submodule input\n").unwrap();
    let mut index = fs::read(path.join(".git/index")).unwrap();
    assert_eq!(u32::from_be_bytes(index[8..12].try_into().unwrap()), 1);
    index.truncate(index.len() - 20);
    index[36..40].copy_from_slice(&0o160000_u32.to_be_bytes());
    for (byte, pair) in index[52..72]
        .iter_mut()
        .zip(subcommit.as_bytes().as_chunks::<2>().0)
    {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    }
    write_index(&path, index);
    let captured = state(&path);
    assert!(!marker.exists(), "submodule filters must not execute");
    assert_eq!(captured, Some((Some(parent), true)));
}

#[test]
fn recipe_capture_warning_probe() {
    let Some(path) = std::env::var_os("LAFT_PROVENANCE_WARNING_REPO") else {
        return;
    };
    let repos = Repos::open(&[Path::new(&path)]).unwrap();
    let recipe = repos
        .evaluate(&"hello".parse().unwrap())
        .unwrap()
        .recipes
        .remove(0);
    let capture = capture_recipe(&repos, &recipe);
    if let Ok(change) = std::env::var("LAFT_PROVENANCE_WARNING_CHANGE") {
        let path = Path::new(&path);
        match change.as_str() {
            "filter" => {
                use std::io::Write;
                let mut config = fs::OpenOptions::new()
                    .append(true)
                    .open(path.join(".git/config"))
                    .unwrap();
                writeln!(
                    config,
                    "\n[filter \"unused\"]\nclean = secret-filter-command"
                )
                .unwrap();
            }
            "submodule" => make_gitlink(path),
            "failure" => fs::write(path.join(".git/HEAD"), "invalid HEAD\n").unwrap(),
            _ => panic!("unknown change"),
        }
    }
    let captured = capture.finish();
    let dirty = std::env::var("LAFT_PROVENANCE_WARNING_DIRTY").unwrap() == "true";
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0].dirty, dirty);
}

fn warning_repository(path: &Path) {
    fs::create_dir_all(path.join("recipes/hello")).unwrap();
    fs::write(path.join("recipes.stav"), "recipe_repo core {}\n").unwrap();
    fs::write(
        path.join("recipes/hello/package.stav"),
        "package hello {\n version = \"1\"\n summary = \"Hello\"\n license = [MIT]\n empty = true\n build custom {}\n}\n",
    )
    .unwrap();
    repository(path);
    fs::remove_dir_all(path.join(".jj")).unwrap();
}

fn warning_probe(path: &Path, dirty: bool, env: &[(&str, &std::ffi::OsStr)]) -> String {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "provenance::tests::recipe_capture_warning_probe",
            "--nocapture",
        ])
        .env("LAFT_PROVENANCE_WARNING_REPO", path)
        .env("LAFT_PROVENANCE_WARNING_DIRTY", dirty.to_string())
        .envs(env.iter().copied())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn git_filter_warnings_name_the_repository_and_cause_once_per_recipe_capture() {
    use std::io::Write;

    for kind in ["clean", "process"] {
        let dir = laft_test::tempdir();
        warning_repository(dir.path());
        let mut config = fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join(".git/config"))
            .unwrap();
        writeln!(
            config,
            "\n[filter \"unused\"]\n{kind} = secret-filter-command"
        )
        .unwrap();
        let stderr = warning_probe(dir.path(), true, &[]);
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
        assert!(stderr.contains("warning:"), "{stderr}");
        assert!(stderr.contains("recipe repository core"), "{stderr}");
        assert!(stderr.contains("filter"), "{stderr}");
        assert!(!stderr.contains("secret-filter-command"), "{stderr}");
        assert!(!stderr.contains(&*dir.path().to_string_lossy()), "{stderr}");
    }
}

fn make_gitlink(path: &Path) {
    let (commit, _) = state(path).unwrap();
    let commit = commit.unwrap();
    let mut index = fs::read(path.join(".git/index")).unwrap();
    let name = index
        .windows(b"tracked\0".len())
        .position(|bytes| bytes == b"tracked\0")
        .unwrap();
    let start = name - 62;
    index.truncate(index.len() - 20);
    index[start + 24..start + 28].copy_from_slice(&0o160000_u32.to_be_bytes());
    for (byte, pair) in index[start + 40..start + 60]
        .iter_mut()
        .zip(commit.as_bytes().as_chunks::<2>().0)
    {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    }
    write_index(path, index);
    fs::remove_file(path.join("tracked")).unwrap();
    fs::create_dir(path.join("tracked")).unwrap();
}

fn assert_one_capture_warning(stderr: &str, cause: &str) {
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(stderr.contains("warning:"), "{stderr}");
    assert!(stderr.contains("recipe repository core"), "{stderr}");
    assert!(stderr.contains(cause), "{stderr}");
}

#[test]
fn git_submodule_warnings_name_the_repository_and_cause_once_per_recipe_capture() {
    let dir = laft_test::tempdir();
    warning_repository(dir.path());
    make_gitlink(dir.path());
    let stderr = warning_probe(dir.path(), true, &[]);
    assert_one_capture_warning(&stderr, "submodule (gitlink)");
}

#[test]
fn git_causes_first_seen_after_copying_still_warn_once() {
    for (change, cause) in [
        ("filter", "filter"),
        ("submodule", "submodule (gitlink)"),
        ("failure", "cannot verify Git provenance"),
    ] {
        let dir = laft_test::tempdir();
        warning_repository(dir.path());
        let stderr = warning_probe(
            dir.path(),
            true,
            &[(
                "LAFT_PROVENANCE_WARNING_CHANGE",
                std::ffi::OsStr::new(change),
            )],
        );
        assert_one_capture_warning(&stderr, cause);
    }
}

#[test]
fn ordinary_clean_and_tracked_dirty_git_repositories_do_not_warn() {
    let dir = laft_test::tempdir();
    warning_repository(dir.path());
    assert_eq!(warning_probe(dir.path(), false, &[]), "");
    fs::write(dir.path().join("tracked"), "changed\n").unwrap();
    assert_eq!(warning_probe(dir.path(), true, &[]), "");
}

#[test]
fn empty_clean_and_process_filters_and_smudge_only_filters_do_not_warn() {
    use std::io::Write;

    let dir = laft_test::tempdir();
    warning_repository(dir.path());
    let mut config = fs::OpenOptions::new()
        .append(true)
        .open(dir.path().join(".git/config"))
        .unwrap();
    writeln!(
        config,
        "\n[filter \"unused\"]\nclean =\nprocess =\nsmudge = unused-command"
    )
    .unwrap();
    assert_eq!(warning_probe(dir.path(), false, &[]), "");
}

#[test]
fn git_command_failures_warn_once_with_a_sanitized_verification_stage() {
    use std::os::unix::fs::PermissionsExt;

    let executable = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    assert!(executable.status.success());
    let executable = std::str::from_utf8(&executable.stdout).unwrap().trim();
    for (arguments, stage) in [
        ("rev-parse --show-toplevel", "repository discovery"),
        ("rev-parse --verify HEAD", "HEAD verification"),
        ("config --null --list", "configuration inspection"),
        ("ls-files --stage", "index inspection"),
        ("status --porcelain", "working-tree status inspection"),
        ("rev-parse --git-path MERGE_HEAD", "merge-state inspection"),
    ] {
        let dir = laft_test::tempdir();
        let path = dir.path().join("repo");
        warning_repository(&path);
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let wrapper = bin.join("git");
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\ncase \"$*\" in\n*'{arguments}'*) printf '%s\\n' 'fatal: dubious ownership secret-stderr-value' >&2; exit 128 ;;\nesac\nexec '{executable}' \"$@\"\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
        let search = std::env::join_paths(
            std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let stderr = warning_probe(&path, true, &[("PATH", &search)]);
        assert_one_capture_warning(&stderr, stage);
        assert!(stderr.contains("cannot verify Git provenance"), "{stderr}");
        assert!(!stderr.contains("secret-stderr-value"), "{stderr}");
        assert!(!stderr.contains(&*dir.path().to_string_lossy()), "{stderr}");
    }
}

#[test]
fn an_unavailable_git_executable_warns_once_without_environment_details() {
    let dir = laft_test::tempdir();
    let path = dir.path().join("repo");
    warning_repository(&path);
    let bin = dir.path().join("empty-bin");
    fs::create_dir(&bin).unwrap();
    let stderr = warning_probe(&path, true, &[("PATH", bin.as_os_str())]);
    assert_one_capture_warning(
        &stderr,
        "cannot verify Git provenance during repository discovery",
    );
    assert!(!stderr.contains("empty-bin"), "{stderr}");
    assert!(!stderr.contains(&*dir.path().to_string_lossy()), "{stderr}");
}
