use std::cell::Cell;
use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{self, Command, Stdio};

use laft_store::Root;
use rustix::process::Signal;

use crate::esp::{check_esp, install_boot};

const MODE: &str = "LAFT_VM_ESP_WRITER";
const TEST: &str = "esp::tests::vm_esp_writer";
const ROOT: &str = "/mnt";
const ESP: &str = "/mnt/boot";
const DEVICE: &str = "/dev/vda1";
const MARKER: &str = "laft-vmtest: ESP writer paused at ";
const POINTS: &[&str] = &[
    "checked",
    "swept",
    "kernel",
    "initramfs",
    "loader",
    "trial",
    "index",
    "menu-temp",
    "menu-renamed",
    "menu-synced",
    "prune",
    "pruned",
];

thread_local! {
    static CUT_AT: Cell<Option<&'static str>> = const { Cell::new(None) };
}

pub(super) type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Stops the writer at the selected checkpoint until the supervisor kills it.
pub(in crate::esp) fn checkpoint(point: &str) {
    if CUT_AT.get() != Some(point) {
        return;
    }
    report(format_args!("{MARKER}{point} pid={}", process::id()))
        .expect("the supervisor receives the checkpoint marker");
    let _ = io::stdin().read_line(&mut String::new());
    panic!("supervisor released ESP writer at {point} without killing it");
}

pub(super) fn run() -> TestResult {
    let mode = match std::env::var(MODE) {
        Ok(mode) => mode,
        Err(std::env::VarError::NotPresent) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    match mode.as_str() {
        "set-default" => {
            require_mount(ROOT, "ext4", None)?;
            Root::new(ROOT).lock("vm-esp-writer")?.set_default(2)?;
            report(format_args!("laft-vmtest: staged generation 2 default"))?;
        }
        "complete" => {
            write_esp()?;
            report(format_args!("laft-vmtest: ESP writer completed"))?;
        }
        _ => {
            let child_point = mode.strip_prefix("child:");
            let requested = child_point.unwrap_or(&mode);
            let point = POINTS
                .iter()
                .copied()
                .find(|point| *point == requested)
                .unwrap_or_else(|| panic!("unknown {MODE} mode: {mode}"));
            if child_point.is_some() {
                CUT_AT.set(Some(point));
                let result = write_esp();
                CUT_AT.set(None);
                result?;
                panic!("ESP writer completed without reaching {point}");
            }
            kill_at(point)?;
        }
    }
    Ok(())
}

fn write_esp() -> TestResult {
    require_mount(ROOT, "ext4", None)?;
    require_mount(ESP, "vfat", Some(DEVICE))?;
    let device = fs::metadata(DEVICE)?;
    assert!(
        device.file_type().is_block_device(),
        "{DEVICE} is not a block device"
    );
    assert_eq!(
        fs::metadata(ESP)?.dev(),
        device.rdev(),
        "{ESP} is not on {DEVICE}"
    );
    let esp = Path::new(ESP);
    check_esp(esp)?;
    checkpoint("checked");
    let root = Root::new(ROOT);
    let _lock = root.lock("vm-esp-writer")?;
    install_boot(&root, esp)?;
    Ok(())
}

fn require_mount(path: &str, fstype: &str, source: Option<&str>) -> TestResult {
    let table = fs::read_to_string("/proc/self/mountinfo")?;
    let mut mounts = table
        .lines()
        .filter_map(|line| line.split_once(" - "))
        .filter(|(mount, _)| mount.split_whitespace().nth(4) == Some(path));
    let (mount, fs) = mounts
        .next()
        .unwrap_or_else(|| panic!("no mount at {path}"));
    assert!(mounts.next().is_none(), "stacked mounts at {path}");
    assert_eq!(
        mount.split_whitespace().nth(3),
        Some("/"),
        "mount root at {path}"
    );
    let mut fields = fs.split_whitespace();
    assert_eq!(fields.next(), Some(fstype), "filesystem at {path}");
    if let Some(source) = source {
        assert_eq!(fields.next(), Some(source), "mount source at {path}");
    }
    Ok(())
}

fn kill_at(point: &str) -> TestResult {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--ignored", "--exact", TEST, "--nocapture"])
        .env(MODE, format!("child:{point}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let pid = child.id();
    let _hold_stdin = child.stdin.take().expect("child stdin is piped");
    let stdout = child.stdout.take().expect("child stdout is piped");
    let marker = BufReader::new(stdout).lines().find(|line| match line {
        Ok(line) => line.starts_with(MARKER),
        Err(_) => true,
    });
    let killed = child.kill();
    let status = child.wait()?;
    let expected = format!("{MARKER}{point} pid={pid}");
    assert_eq!(
        marker.transpose()?.as_deref(),
        Some(expected.as_str()),
        "unexpected ESP writer checkpoint, child status: {status}"
    );
    killed?;
    assert_eq!(
        status.signal(),
        Some(Signal::KILL.as_raw()),
        "ESP writer child status: {status}"
    );
    report(format_args!("laft-vmtest: killed ESP writer at {point}"))?;
    Ok(())
}

fn report(message: fmt::Arguments<'_>) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    // Libtest can print the test name without ending the line.
    writeln!(stdout, "\n{message}")?;
    stdout.flush()
}
