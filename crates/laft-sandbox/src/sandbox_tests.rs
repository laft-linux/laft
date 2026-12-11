use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use laft_test::TempDir;
use rustix::io::Errno;

use crate::error::Step;
use crate::test_support::sandbox_refused;
use crate::{Command, Error, FixedSandbox, MAX_OPEN_FILES, Network, RootSandbox, Sandbox};

use super::{IdMap, Layout, Setup};

/// A sandbox whose view is the host's `/usr`, bound read-only, so that real
/// programs run inside. Its `/build` and `/out` are temporary directories.
struct Fixture {
    dir: TempDir,
    sandbox: Sandbox,
}

impl Fixture {
    fn new() -> Self {
        let dir = laft_test::tempdir();
        std::fs::create_dir(dir.path().join("build")).unwrap();
        std::fs::create_dir(dir.path().join("out")).unwrap();
        let sandbox = Sandbox::new("/usr", dir.path().join("build"), dir.path().join("out"));
        Self { dir, sandbox }
    }

    fn build(&self) -> PathBuf {
        self.dir.path().join("build")
    }

    fn out(&self) -> PathBuf {
        self.dir.path().join("out")
    }

    fn shell(&self, script: &str) -> Command {
        self.sandbox.command("/usr/bin/sh").arg("-c").arg(script)
    }

    /// Runs `script` and returns its output, or `None` after printing why
    /// the test is skipped.
    fn run(&self, script: &str) -> Option<Output> {
        supported(self.shell(script).stdin(Stdio::null()).output())
    }
}

/// The value, or `None` after printing why this environment cannot run
/// sandboxes.
fn supported<T>(result: Result<T, Error>) -> Option<T> {
    let error = match result {
        Ok(value) => return Some(value),
        Err(error) => error,
    };
    if let Some(reason) = sandbox_refused(&error) {
        println!("skipping: {reason}");
        return None;
    }
    if error.step() == Step::Exec && errno(&error) == Some(Errno::NOENT) {
        println!("skipping: the host's /usr cannot run /usr/bin/sh as a view: {error}");
        return None;
    }
    panic!("{error}")
}

/// The expected error of a command that must fail, or `None` after printing
/// why this environment cannot run sandboxes.
fn failure<T: std::fmt::Debug>(result: Result<T, Error>) -> Option<Error> {
    let error = result.unwrap_err();
    if let Some(reason) = sandbox_refused(&error) {
        println!("skipping: {reason}");
        return None;
    }
    Some(error)
}

fn errno(error: &Error) -> Option<Errno> {
    error.io_error().and_then(Errno::from_io_error)
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

/// The value of the `/proc/<pid>/status` field `name`.
fn status_field<'a>(status: &'a str, name: &str) -> &'a str {
    status
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
        .unwrap_or_else(|| panic!("no {name} in {status}"))
        .trim()
}

/// The interface names listed in a `/proc/net/dev` table.
fn interfaces(table: &str) -> BTreeSet<String> {
    table
        .lines()
        .skip(2)
        .filter_map(|line| Some(line.split_once(':')?.0.trim().to_owned()))
        .collect()
}

#[test]
fn output_and_exit_status_come_through() {
    let fixture = Fixture::new();
    let Some(output) = fixture.run("echo out; echo err >&2; exit 7") else {
        return;
    };
    assert_eq!(stdout(&output), "out\n");
    assert_eq!(output.stderr, b"err\n");
    assert_eq!(output.status.code(), Some(7));
}

#[test]
fn output_streams_while_the_command_runs() {
    let fixture = Fixture::new();
    let command = fixture
        .shell("echo ready; read line; echo \"got $line\"")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let Some(mut child) = supported(command.spawn()) else {
        return;
    };
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert_eq!(lines.next().unwrap().unwrap(), "ready");
    child.stdin.take().unwrap().write_all(b"go\n").unwrap();
    assert_eq!(lines.next().unwrap().unwrap(), "got go");
    assert!(child.wait().unwrap().success());
}

#[test]
fn killing_the_child_ends_every_sandbox_process() {
    let fixture = Fixture::new();
    let command = fixture
        .shell("sleep 1000 & echo started; wait")
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    let Some(mut child) = supported(command.spawn()) else {
        return;
    };
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(line, "started\n");
    child.kill().unwrap();
    child.wait().unwrap();
    // The background `sleep` holds the pipe too, so end of file shows that
    // it died with the namespace.
    let (done, finished) = mpsc::channel();
    thread::spawn(move || done.send(stdout.read_to_end(&mut Vec::new()).is_ok()));
    assert_eq!(finished.recv_timeout(Duration::from_secs(20)), Ok(true));
}

#[test]
fn the_sandbox_dies_with_the_thread_that_spawned_it() {
    let fixture = Fixture::new();
    let command = fixture
        .shell("sleep 60")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Some(mut child) = thread::spawn(move || supported(command.spawn()))
        .join()
        .unwrap()
    else {
        return;
    };
    let (done, finished) = mpsc::channel();
    thread::spawn(move || done.send(child.wait().unwrap().signal()));
    assert_eq!(finished.recv_timeout(Duration::from_secs(20)), Ok(Some(9)));
}

#[test]
fn mapped_child_is_tied_to_its_mapper() {
    check_mapper(false);
}

#[test]
fn a_rejected_map_reaps_the_waiting_child() {
    check_mapper(true);
}

fn check_mapper(reject_map: bool) {
    use rustix::process::{Signal, WaitOptions, parent_process_death_signal, wait};

    let fixture = Fixture::new();
    let mut setup = Setup::new(&Layout::Build(fixture.sandbox), false).unwrap();
    setup.namespaces = rustix::thread::UnshareFlags::NEWUSER;
    let Some(IdMap::Own(uid, gid)) = &setup.id_maps else {
        panic!("the mapper fixture needs single-ID maps");
    };
    let (reader, writer) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).unwrap();
    let setup = &setup;
    let (status, message) = crate::test_support::in_child(move || {
        let uid = if reject_map {
            b"invalid\n"
        } else {
            uid.as_slice()
        };
        match setup.map_in_child(uid, gid, writer.as_fd()) {
            Ok(()) => {
                let signal = parent_process_death_signal();
                if !reject_map && signal == Ok(Some(Signal::KILL)) {
                    (0, String::new())
                } else {
                    (
                        255,
                        format!("unexpected mapped child, death signal: {signal:?}"),
                    )
                }
            }
            Err((Step::MapIds, Errno::INVAL)) if reject_map => {
                // This process owns only the fixture child. Reap it even on
                // a regression so the red test leaves no process behind.
                let result = wait(WaitOptions::empty());
                if matches!(result, Err(Errno::CHILD)) {
                    (0, String::new())
                } else {
                    (255, format!("the mapper left a child to reap: {result:?}"))
                }
            }
            Err((step, errno)) => {
                let _ = rustix::io::write(&writer, &[step as u8]);
                (errno.raw_os_error(), format!("{step:?}: {errno}"))
            }
        }
    });
    let mut step = [0];
    let reported = rustix::io::read(&reader, &mut step).unwrap();
    if let Some(code @ 1..255) = status
        && reported == 1
        && let Some(reason) = sandbox_refused(&Error::new(
            Step::from_code(step[0]),
            std::io::Error::from_raw_os_error(code),
        ))
    {
        println!("skipping: {reason}");
        return;
    }
    assert_eq!(status, Some(0), "{message}");
    assert_eq!(reported, 0, "the waiting child reported a second error");
}

#[test]
fn host_paths_are_invisible() {
    let fixture = Fixture::new();
    let host = fixture.dir.path().display();
    let manifest = env!("CARGO_MANIFEST_DIR");
    let script = format!(
        "echo /*; echo /dev/*; echo $PWD; for p in '{host}' '{manifest}' /home /etc/resolv.conf /var; do test -e \"$p\" && echo \"visible $p\"; done; true"
    );
    let Some(output) = fixture.run(&script) else {
        return;
    };
    assert_eq!(
        stdout(&output),
        "/bin /build /dev /etc /lib /lib64 /out /proc /sbin /tmp /usr\n\
         /dev/fd /dev/full /dev/null /dev/ptmx /dev/pts /dev/random /dev/shm /dev/stderr /dev/stdin /dev/stdout /dev/tty /dev/urandom /dev/zero\n\
         /build\n"
    );
}

#[test]
fn view_and_root_are_read_only() {
    let fixture = Fixture::new();
    let Some(output) = fixture.run(
        "mkdir /usr/laft-probe 2>&1; mkdir /laft-probe 2>&1; mkdir /dev/laft-probe 2>&1; cat /proc/self/mountinfo",
    ) else {
        return;
    };
    let text = stdout(&output);
    assert_eq!(text.matches("Read-only file system").count(), 3, "{text}");
    assert!(!Path::new("/usr/laft-probe").exists());
    let usr = text
        .lines()
        .find(|line| line.split(' ').nth(4) == Some("/usr"))
        .unwrap_or_else(|| panic!("no /usr mount in {text}"));
    let options: BTreeSet<&str> = usr.split(' ').nth(5).unwrap().split(',').collect();
    for option in ["ro", "nosuid", "nodev"] {
        assert!(options.contains(option), "{usr}");
    }
}

#[test]
fn build_out_and_tmp_are_writable() {
    let fixture = Fixture::new();
    let Some(output) = fixture
        .run("echo built > /out/result && echo work > scratch && echo temp > /tmp/t && cat /tmp/t")
    else {
        return;
    };
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), "temp\n");
    assert_eq!(
        std::fs::read_to_string(fixture.out().join("result")).unwrap(),
        "built\n"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.build().join("scratch")).unwrap(),
        "work\n"
    );
}

#[test]
fn proc_shows_only_the_sandbox_processes() {
    let fixture = Fixture::new();
    let Some(output) = fixture.run("echo $$; echo /proc/[0-9]*") else {
        return;
    };
    assert_eq!(stdout(&output), "1\n/proc/1\n");
}

#[test]
fn isolated_network_has_only_loopback_and_reaches_nothing_else() {
    let fixture = Fixture::new();
    let Some(output) = fixture.run("cat /proc/net/dev") else {
        return;
    };
    assert_eq!(
        interfaces(&stdout(&output)),
        BTreeSet::from(["lo".to_owned()])
    );

    if !Path::new("/usr/bin/bash").exists() {
        println!("skipping the connection attempt: the host has no /usr/bin/bash");
        return;
    }
    let output = fixture
        .sandbox
        .command("/usr/bin/bash")
        .arg("-c")
        .arg("echo > /dev/tcp/127.0.0.1/80; echo > /dev/tcp/192.0.2.1/80")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let errors = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        errors.matches("connect: Connection refused").count(),
        1,
        "the loopback interface is up: {errors}"
    );
    assert_eq!(
        errors.matches("connect: Network is unreachable").count(),
        1,
        "{errors}"
    );
}

#[test]
fn host_network_keeps_the_host_interfaces() {
    let fixture = Fixture::new();
    let sandbox = fixture.sandbox.clone().network(Network::Host);
    let command = sandbox
        .command("/usr/bin/cat")
        .arg("/proc/net/dev")
        .stdin(Stdio::null());
    let Some(output) = supported(command.output()) else {
        return;
    };
    let host = std::fs::read_to_string("/proc/self/net/dev").unwrap();
    assert_eq!(interfaces(&stdout(&output)), interfaces(&host));
}

#[test]
fn command_runs_as_root_without_capabilities_and_with_no_new_privs() {
    let fixture = Fixture::new();
    let Some(output) = fixture.run("cat /proc/self/status; cat /proc/sys/kernel/hostname") else {
        return;
    };
    let status = stdout(&output);
    for field in ["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"] {
        assert_eq!(status_field(&status, field), "0000000000000000", "{field}");
    }
    assert_eq!(status_field(&status, "NoNewPrivs"), "1");
    assert_eq!(status_field(&status, "Uid"), "0\t0\t0\t0");
    assert_eq!(status_field(&status, "Gid"), "0\t0\t0\t0");
    assert!(status.ends_with("laft-build\n"), "{status}");
}

#[test]
fn environment_is_clean() {
    let fixture = Fixture::new();
    let command = fixture
        .shell("env | sort")
        .env("LAFT_TEST", "1")
        .stdin(Stdio::null());
    let Some(output) = supported(command.output()) else {
        return;
    };
    let names: BTreeSet<&str> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_once('=').map(|(name, _)| name))
        .collect();
    // A shell adds `PWD` and may add `SHLVL` and `_` itself.
    let expected = BTreeSet::from(["LAFT_TEST", "PATH", "PWD"]);
    assert!(names.is_superset(&expected), "{names:?}");
    assert!(
        names
            .difference(&expected)
            .all(|name| ["SHLVL", "_", "OLDPWD"].contains(name)),
        "{names:?}"
    );
}

#[test]
fn missing_directories_are_reported_before_forking() {
    let fixture = Fixture::new();
    let missing = fixture.dir.path().join("missing");
    let error = Sandbox::new(&missing, fixture.build(), fixture.out())
        .command("/usr/bin/true")
        .status()
        .unwrap_err();
    assert_eq!(error.step(), Step::Resolve);
    assert!(error.to_string().contains("missing"), "{error}");
}

#[test]
fn missing_program_is_reported_as_an_exec_failure() {
    let fixture = Fixture::new();
    for program in ["/usr/bin/laft-no-such-program", "laft-no-such-program"] {
        let result = fixture.sandbox.command(program).status();
        let Some(error) = failure(result) else {
            return;
        };
        assert_eq!(error.step(), Step::Exec, "{program}: {error}");
        assert_eq!(errno(&error), Some(Errno::NOENT), "{program}");
    }
}

#[test]
fn program_without_a_slash_is_found_in_the_view() {
    let fixture = Fixture::new();
    let Ok(host) = std::fs::canonicalize("/usr/bin/sh") else {
        println!("skipping: the host has no /usr/bin/sh");
        return;
    };
    let command = fixture
        .sandbox
        .command("sh")
        .arg("-c")
        .arg("readlink /proc/$$/exe");
    let Some(output) = supported(command.output()) else {
        return;
    };
    assert_eq!(stdout(&output).trim_end(), host.to_str().unwrap());
}

#[test]
fn output_gives_the_command_a_null_stdin() {
    let fixture = Fixture::new();
    let Some(output) = supported(fixture.shell("stat -L -c %t:%T /proc/self/fd/0").output()) else {
        return;
    };
    assert_eq!(
        stdout(&output),
        "1:3
",
        "{output:?}"
    );
}

#[test]
fn spawn_mirrors_a_command_killed_by_a_signal() {
    let fixture = Fixture::new();
    let command = fixture
        .shell("echo started; exec sleep 1000")
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    let Some(mut child) = supported(command.spawn()) else {
        return;
    };
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line, "started\n");
    let waiter = child.id().to_string();
    let init = children_of(&waiter);
    assert_eq!(init.len(), 1, "{init:?}");
    // PID 1 of a namespace takes only SIGKILL and SIGSTOP from outside unless
    // it handles the signal.
    let pid = rustix::process::Pid::from_raw(init[0]).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
    let status = child.wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGKILL), "{status:?}");
}

/// The processes whose parent is `pid`, read from `/proc`.
fn children_of(pid: &str) -> Vec<i32> {
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            let child = name.parse().ok()?;
            let stat = std::fs::read_to_string(format!("/proc/{name}/stat")).ok()?;
            let parent = stat.rsplit_once(')')?.1.split_whitespace().nth(1)?;
            (parent == pid).then_some(child)
        })
        .collect()
}

#[test]
fn core_dumps_are_off_and_open_files_are_limited() {
    let fixture = Fixture::new();
    let Some(output) = fixture.run("cat /proc/self/limits") else {
        return;
    };
    let limits = stdout(&output);
    let limit = |name: &str| -> Vec<String> {
        let line = limits
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .unwrap_or_else(|| panic!("no {name} in {limits}"));
        line.split_whitespace().take(2).map(str::to_owned).collect()
    };
    assert_eq!(limit("Max core file size"), ["0", "0"]);
    let hard = rustix::process::getrlimit(rustix::process::Resource::Nofile).maximum;
    let open_files = hard.map_or(MAX_OPEN_FILES, |hard| hard.min(MAX_OPEN_FILES));
    assert_eq!(
        limit("Max open files"),
        [open_files.to_string(), open_files.to_string()]
    );
}

#[test]
fn host_network_binds_the_host_name_resolution_files() {
    let fixture = Fixture::new();
    let mut expected = String::new();
    let mut present = Vec::new();
    for name in ["hosts", "nsswitch.conf", "resolv.conf"] {
        if let Ok(contents) = std::fs::read_to_string(Path::new("/etc").join(name)) {
            expected.push_str(&format!("== {name}\n{contents}"));
            present.push(name);
        }
    }
    let mut listed: Vec<&str> = present
        .iter()
        .copied()
        .chain(["group", "passwd", "ssl"])
        .collect();
    listed.sort_unstable();
    for name in listed {
        expected.push_str(&format!("{name}\n"));
    }
    let host = fixture.sandbox.clone().network(Network::Host);
    let script = "for f in hosts nsswitch.conf resolv.conf; do test -e /etc/$f && { echo \"== $f\"; cat /etc/$f; }; done; ls -A /etc; touch /etc/laft-probe; cat /proc/self/mountinfo >&2";
    let command = host.command("/usr/bin/sh").arg("-c").arg(script);
    let Some(output) = supported(command.output()) else {
        return;
    };
    assert_eq!(stdout(&output), expected);
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(errors.contains("Read-only file system"), "{errors}");
    for name in present {
        let target = format!("/etc/{name}");
        let mount = errors
            .lines()
            .find(|line| line.split(' ').nth(4) == Some(target.as_str()))
            .unwrap_or_else(|| panic!("no {target} mount in {errors}"));
        let options: BTreeSet<&str> = mount.split(' ').nth(5).unwrap().split(',').collect();
        assert!(
            options.is_superset(&BTreeSet::from(["ro", "nosuid", "nodev", "noexec"])),
            "{mount}"
        );
    }

    let Some(output) = fixture.run("test -e /etc/resolv.conf && echo resolv.conf; test -e /etc/ssl && echo ssl; cat /etc/hosts")
    else {
        return;
    };
    assert_eq!(
        stdout(&output),
        "127.0.0.1 localhost\n::1 localhost\n",
        "an isolated sandbox has none of the host's files"
    );
}

#[test]
fn host_network_binds_the_host_ca_trust() {
    let fixture = Fixture::new();
    let Ok(bundle) = std::fs::read("/etc/ssl/certs/ca-certificates.crt") else {
        println!("skipping: the host has no CA bundle");
        return;
    };
    let host = fixture.sandbox.clone().network(Network::Host);
    let script = "cat /etc/ssl/certs/ca-certificates.crt && cat /proc/self/mountinfo >&2";
    let command = host.command("/usr/bin/sh").arg("-c").arg(script);
    let Some(output) = supported(command.output()) else {
        return;
    };
    assert_eq!(
        stdout(&output).as_bytes(),
        bundle,
        "the sandbox sees the host bundle"
    );
    assert!(output.status.success(), "{output:?}");
    let mounts = String::from_utf8(output.stderr).unwrap();
    assert!(
        !mounts
            .lines()
            .any(|line| line.split(' ').nth(4) == Some("/etc/ssl")),
        "the fetch sandbox must not mount the whole SSL directory"
    );
    let mount = mounts
        .lines()
        .find(|line| line.split(' ').nth(4) == Some("/etc/ssl/certs/ca-certificates.crt"))
        .unwrap_or_else(|| panic!("no individual CA bundle mount in {mounts}"));
    let options: BTreeSet<&str> = mount.split(' ').nth(5).unwrap().split(',').collect();
    assert!(
        options.is_superset(&BTreeSet::from(["ro", "nosuid", "nodev", "noexec"])),
        "{mount}"
    );
}

#[test]
fn ca_bundle_mounts_leave_other_ssl_files_outside() {
    let dir = laft_test::tempdir();
    let source = dir.path().join("source");
    let root = dir.path().join("sandbox");
    let bundle = "ssl/certs/ca-certificates.crt";
    std::fs::create_dir_all(source.join("ssl/certs")).unwrap();
    std::fs::create_dir_all(root.join("etc")).unwrap();
    std::fs::write(source.join(bundle), b"public fixture").unwrap();
    std::os::unix::fs::symlink("certs/ca-certificates.crt", source.join("ssl/cert.pem")).unwrap();
    for name in ["ssl/unrelated", "ssl/certs/unrelated"] {
        std::fs::write(source.join(name), b"not a certificate").unwrap();
    }
    let source = super::resolve(&source).unwrap();
    crate::test_support::in_user_namespace(|| {
        let fd = std::fs::File::open(&root)
            .map_err(|e| e.to_string())?
            .into();
        super::mount_host_etc(&fd, &source).map_err(|(step, e)| format!("{step:?}: {e}"))?;
        let etc = root.join("etc");
        for name in [bundle, "ssl/cert.pem"] {
            let path = etc.join(name);
            if std::fs::read(&path).map_err(|e| e.to_string())? != b"public fixture" {
                return Err(format!("{name} did not expose the expected bundle"));
            }
            match std::fs::OpenOptions::new().write(true).open(&path) {
                Err(e) if Errno::from_io_error(&e) == Some(Errno::ROFS) => {}
                result => return Err(format!("{name} was not read-only: {result:?}")),
            }
        }
        for name in ["ssl/unrelated", "ssl/certs/unrelated"] {
            if etc.join(name).try_exists().map_err(|e| e.to_string())? {
                return Err(format!("the sandbox exposed {name}"));
            }
        }
        Ok(())
    });
}

#[test]
fn setup_failure_names_the_step() {
    let fixture = Fixture::new();
    std::fs::remove_dir(fixture.out()).unwrap();
    std::fs::write(fixture.out(), "a file, not a directory").unwrap();
    let result = fixture.sandbox.command("/usr/bin/true").status();
    let Some(error) = failure(result) else {
        return;
    };
    assert_eq!(error.step(), Step::Attach, "{error}");
    assert!(
        error.to_string().starts_with("attaching a mount: "),
        "{error}"
    );
}

#[test]
fn a_command_opens_pseudo_terminals_of_its_own() {
    let fixture = Fixture::new();
    let Some(output) = fixture.run("exec 3<>/dev/ptmx && test -c /dev/pts/0 && echo opened") else {
        return;
    };
    assert_eq!(stdout(&output), "opened\n", "{output:?}");
}

#[test]
fn the_user_and_group_of_a_command_have_names() {
    let fixture = Fixture::new();
    let Some(output) =
        fixture.run("whoami; id -gn; touch /etc/laft-probe 2>/dev/null || echo read-only")
    else {
        return;
    };
    assert_eq!(stdout(&output), "root\nroot\nread-only\n", "{output:?}");
}

#[test]
fn localhost_names_the_loopback_interface() {
    let fixture = Fixture::new();
    let Some(output) = fixture.run("getent hosts localhost | head -n 1") else {
        return;
    };
    let text = stdout(&output);
    let words: Vec<&str> = text.split_whitespace().collect();
    assert!(
        matches!(words.as_slice(), ["127.0.0.1" | "::1", "localhost"]),
        "{output:?}"
    );
}

#[test]
fn signals_the_caller_ignores_have_their_default_disposition() {
    let fixture = Fixture::new();
    // SAFETY: installing `SIG_IGN` registers no handler code. Only a
    // terminal sends SIGINT to the test process, and it is restored below.
    unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
    let output = fixture.run("sed -n 's/^SigIgn:[[:space:]]*//p' /proc/self/status");
    // SAFETY: installing `SIG_DFL` registers no handler code.
    unsafe { libc::signal(libc::SIGINT, libc::SIG_DFL) };
    let Some(output) = output else {
        return;
    };
    assert_eq!(stdout(&output), "0000000000000000\n", "{output:?}");
}

#[test]
fn a_command_has_shared_memory_of_its_own() {
    let fixture = Fixture::new();
    let Some(output) = fixture.run("echo shared > /dev/shm/probe && cat /dev/shm/probe") else {
        return;
    };
    assert_eq!(stdout(&output), "shared\n", "{output:?}");
}

#[test]
fn a_command_leads_a_session_of_its_own_without_a_terminal() {
    let fixture = Fixture::new();
    let Some(output) = fixture.run(
        "read -r stat < /proc/self/stat; set -- ${stat#*) }; echo \"$4\"; \
         (exec 3< /dev/tty) 2>/dev/null && echo terminal || echo none",
    ) else {
        return;
    };
    assert_eq!(stdout(&output), "1\nnone\n", "{output:?}");
}

/// Whether this caller can map the check user, or `false` after printing
/// why it cannot.
fn check_user_supported() -> bool {
    match crate::check_user_available(&crate::check_user_env()) {
        Ok(()) => true,
        Err(reason) => {
            println!("skipping: {reason}");
            false
        }
    }
}

#[test]
fn a_command_runs_as_the_check_user_when_the_ids_are_mapped() {
    if !check_user_supported() {
        return;
    }
    let fixture = Fixture::new();
    let home = fixture.build().join("home");
    std::fs::create_dir(&home).unwrap();
    // The builder opens the work directories of a check user to everyone.
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o777)).unwrap();
    let script = "id -u; id -g; id -un; cat /proc/self/uid_map; cat /proc/self/gid_map; \
                  touch /build/home/probe && stat -c %a /build/home/probe";
    let Some(output) = supported(
        fixture
            .sandbox
            .command("/usr/bin/sh")
            .arg("-c")
            .arg(script)
            .check_user()
            .stdin(Stdio::null())
            .output(),
    ) else {
        return;
    };
    assert!(output.status.success(), "{output:?}");
    let env = crate::check_user_env();
    let (uid, gid) = (
        rustix::process::getuid().as_raw(),
        rustix::process::getgid().as_raw(),
    );
    // The kernel renders each field of a map line ten characters wide.
    let line = |inside: u32, outside: u32| format!("{inside:>10} {outside:>10} {:>10}\n", 1);
    let (uid_map, gid_map) = if env.root {
        (
            line(0, uid) + &line(100, 100),
            line(0, gid) + &line(100, 100),
        )
    } else {
        let parse =
            |content: &str| first_subordinate_of(content, env.user.as_deref().unwrap_or(""));
        (
            line(0, uid) + &line(100, parse(&env.subuid).expect("a subordinate uid")),
            line(0, gid) + &line(100, parse(&env.subgid).expect("a subordinate gid")),
        )
    };
    assert_eq!(
        stdout(&output),
        format!("100\n100\ncheck\n{uid_map}{gid_map}666\n"),
        "{output:?}"
    );
}

/// The start of the first subordinate id range of `user` in `content`.
fn first_subordinate_of(content: &str, user: &str) -> Option<u32> {
    content.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        let start = fields.next()?.parse().ok()?;
        fields.next()?;
        (name == user).then_some(start)
    })
}

/// A check user command of a sandbox that is not a build sandbox maps no
/// check user id: the layout has no check user, so the command needs
/// neither helpers nor subordinate ids, whatever the host provides.
#[test]
fn a_check_user_command_of_another_layout_maps_no_check_user_id() {
    let dir = laft_test::tempdir();
    std::fs::create_dir_all(dir.path().join("tree/usr")).unwrap();
    std::fs::create_dir(dir.path().join("etc")).unwrap();
    let fixed = FixedSandbox::new(dir.path().join("tree"), dir.path().join("etc"));
    let setup = Setup::new(&Layout::Fixed(fixed), true).expect("the fixed layout sets up");
    no_check_user_id(&setup.id_maps, "fixed");
    let root = RootSandbox::new(dir.path().join("root"));
    let setup = Setup::new(&Layout::Root(root), true).expect("the root layout sets up");
    no_check_user_id(&setup.id_maps, "root");
}

/// Asserts that the id maps of a setup name no second id: the caller's own
/// single line, or no map at all when the sandbox keeps the caller's ids.
fn no_check_user_id(id_maps: &Option<IdMap>, layout: &str) {
    match id_maps {
        None => {}
        Some(IdMap::Own(uid_map, gid_map)) => {
            assert_eq!(
                uid_map.iter().filter(|b| **b == b'\n').count(),
                1,
                "{layout}: {uid_map:?}"
            );
            assert_eq!(
                gid_map.iter().filter(|b| **b == b'\n').count(),
                1,
                "{layout}: {gid_map:?}"
            );
        }
        Some(IdMap::Helpers(..)) => {
            panic!("the {layout} layout maps no check user, but ids were mapped through helpers")
        }
    }
}

#[test]
fn the_pipe_of_a_jobserver_waits_at_build_jobserver() {
    let dir = laft_test::tempdir();
    std::fs::create_dir(dir.path().join("build")).unwrap();
    std::fs::create_dir(dir.path().join("out")).unwrap();
    let pipe = dir.path().join("jobserver");
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        &pipe,
        rustix::fs::Mode::from_raw_mode(0o666),
    )
    .unwrap();
    let flags = rustix::fs::OFlags::CLOEXEC | rustix::fs::OFlags::NONBLOCK;
    let _read = rustix::fs::open(
        &pipe,
        flags | rustix::fs::OFlags::RDONLY,
        rustix::fs::Mode::empty(),
    )
    .unwrap();
    let _write = rustix::fs::open(
        &pipe,
        flags | rustix::fs::OFlags::WRONLY,
        rustix::fs::Mode::empty(),
    )
    .unwrap();
    rustix::io::write(&_write, b"\n").unwrap();
    let sandbox =
        Sandbox::new("/usr", dir.path().join("build"), dir.path().join("out")).jobserver(&pipe);
    let Some(output) = supported(
        sandbox
            .command("/usr/bin/sh")
            .arg("-c")
            .arg("test -p /build/jobserver && read -r token < /build/jobserver && printf read-ok")
            .stdin(Stdio::null())
            .output(),
    ) else {
        return;
    };
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), "read-ok");
}
