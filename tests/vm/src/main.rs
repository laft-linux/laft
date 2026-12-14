//! `laft-vmtest`: installs a minimal Laft system onto a disk image and
//! boots it under UEFI in QEMU, checking every stage on the serial
//! console.
//!
//! Run it with `tests/vm/run`, which builds the static Laft binaries
//! first. Everything it downloads, builds and boots lives in
//! `~/.cache/laft-vm`, and nothing needs root:
//!
//! 1. `laft-build` builds busybox, runit, the kernel, Limine, stand-ins
//!    for e2fsck, doas, newuidmap, getcap and linux-pam, a shared library
//!    that marks the process loading it and a program that maps a file of
//!    its package and runs for long, from the recipes in
//!    `tests/vm/recipes` in bootstrap mode, and the Laft binaries are
//!    packaged as `laft`.
//!    `laft-repo` publishes them all as a signed `file://` repository.
//! 2. A GPT disk image gets an empty FAT32 EFI system partition and an
//!    empty ext4 root, made with `sfdisk`, `mkfs.vfat`, `mkfs.ext4` and
//!    `dd`.
//! 3. An installer machine boots the kernel directly with an initramfs
//!    that mounts both filesystems and runs `laft hardware --write` and
//!    `laft install` against them, with the repository in the initramfs.
//! 4. The disk boots through the UEFI firmware and Limine into
//!    `laft-boot`, runit, the services and a getty on the serial console.
//!    The test logs in, checks the booted system and powers it off, then
//!    boots it a second time to check that the boot was recorded as good.
//! 5. A copy of the disk boots a third time. The test adds a service and
//!    changes the hostname in the configuration, runs `laft apply` and
//!    checks, without a reboot, that the service runs and the hostname
//!    changed.
//!
//! With `--self-built DIR`, the installed system is instead the base system
//! that the bootstrap of the recipe repository built, taken from the package
//! files in `DIR`, with the configuration in `system-self-built.stav`. Its
//! kernel boots the installer too, and only busybox for the installer comes
//! from `tests/vm/recipes`.
//!
//! Adding `--usable` installs network services and interactive tools from
//! the self-built directory and checks them with restricted networking and
//! local fixtures. Its internal `--fixture-relay` entry point forwards one
//! QEMU connection to a loopback fixture. See `tests/vm/README`.
//!
//! The console of each machine is saved next to the disk image.

#![forbid(unsafe_code)]

mod break_points;
mod cpio;
mod disk;
mod early_failure;
mod esp_interrupt;
mod fallback;
mod fsck;
mod installer;
mod keeps;
mod kernel_live;
mod offline;
mod options;
mod overlays;
mod packages;
mod panic;
mod power_cut;
mod privileges;
mod qemu;
mod reconcile;
mod records;
mod reset;
mod root_wait;
mod svc;
mod system;
mod usable;
mod views;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use crate::qemu::{Accel, Boot, Machine};
use crate::system::System;

/// The result of a step: an error message for the report.
pub(crate) type Result<T> = std::result::Result<T, String>;

/// An error with `message`.
pub(crate) fn fail(message: impl Into<String>) -> String {
    message.into()
}

/// The directories the test works with.
pub(crate) struct Paths {
    /// `tests/vm` in the workspace.
    source: PathBuf,
    /// The static release binaries of the workspace.
    bin: PathBuf,
    /// `~/.cache/laft-vm`, which keeps the build root between runs.
    cache: PathBuf,
    /// The files of this run.
    work: PathBuf,
}

impl Paths {
    fn new() -> Result<Self> {
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let workspace = source
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| fail("tests/vm is not inside a workspace"))?;
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map_or_else(|| workspace.join("target"), PathBuf::from);
        let home = std::env::var_os("HOME").ok_or_else(|| fail("HOME is not set"))?;
        let cache = PathBuf::from(home).join(".cache/laft-vm");
        let work = cache.join("work");
        fs::create_dir_all(&work).map_err(|e| fail(format!("{}: {e}", work.display())))?;
        Ok(Self {
            bin: target.join("x86_64-unknown-linux-musl/release"),
            source,
            cache,
            work,
        })
    }

    /// The published repository.
    fn www(&self) -> PathBuf {
        self.work.join("www")
    }

    /// The output directory of the build root of `tests/vm/recipes`.
    fn build_out(&self) -> PathBuf {
        self.cache.join("build-root/out")
    }
}

fn command_name(command: &Command) -> String {
    Path::new(command.get_program())
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Replaces the first `before` in `config` with `after`.
///
/// # Errors
///
/// Fails when `config` lacks `before`.
pub(crate) fn replace(config: &mut String, before: &str, after: &str) -> Result<()> {
    if !config.contains(before) {
        return Err(fail(format!("the configuration lacks {before}")));
    }
    *config = config.replacen(before, after, 1);
    Ok(())
}

/// Runs `command` and fails unless it exits successfully.
fn run(command: &mut Command) -> Result<()> {
    eprintln!("laft-vmtest: running {}", command_name(command));
    let status = command
        .status()
        .map_err(|e| fail(format!("{}: {e}", command_name(command))))?;
    if status.success() {
        Ok(())
    } else {
        Err(fail(format!(
            "{} failed with {status}",
            command_name(command)
        )))
    }
}

/// Runs `command` with `input` on its standard input and fails unless it
/// exits successfully.
fn run_with_input(command: &mut Command, input: &[u8]) -> Result<()> {
    eprintln!("laft-vmtest: running {}", command_name(command));
    let mut child = command
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| fail(format!("{}: {e}", command_name(command))))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input)
            .map_err(|e| fail(format!("{}: {e}", command_name(command))))?;
    }
    let status = child
        .wait()
        .map_err(|e| fail(format!("{}: {e}", command_name(command))))?;
    if status.success() {
        Ok(())
    } else {
        Err(fail(format!(
            "{} failed with {status}",
            command_name(command)
        )))
    }
}

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    if arguments.first().is_some_and(|a| a == "--fixture-relay") {
        return match arguments.as_slice() {
            [_, port] => match port
                .parse::<u16>()
                .map_err(|e| e.to_string())
                .and_then(usable::relay)
            {
                Ok(()) => ExitCode::SUCCESS,
                Err(message) => {
                    eprintln!("laft-vmtest: fixture relay failed: {message}");
                    ExitCode::FAILURE
                }
            },
            _ => {
                eprintln!("laft-vmtest: fixture relay requires exactly one port");
                ExitCode::FAILURE
            }
        };
    }
    let (keep, system, scenario, repeat) = match options(arguments) {
        Ok(options) => options,
        Err(message) => {
            eprintln!(
                "laft-vmtest: {message}\nusage: laft-vmtest [--keep] [--self-built DIR [--usable]] \
                 [--scenario NAME | --options | --overlays] [--repeat N]"
            );
            return ExitCode::FAILURE;
        }
    };
    let (runs, power_cuts) = if scenario == Scenario::PowerCut {
        (1, repeat)
    } else {
        (repeat, 0)
    };
    for run in 1..=runs {
        if runs > 1 {
            eprintln!("laft-vmtest: run {run}/{runs}");
        }
        if let Err(message) = test(keep && run == runs, &system, scenario, power_cuts) {
            eprintln!("laft-vmtest: FAILED: {message}");
            return ExitCode::FAILURE;
        }
    }
    eprintln!("laft-vmtest: passed");
    ExitCode::SUCCESS
}

/// The scenario that `--scenario` selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scenario {
    Baseline,
    Options,
    Overlays,
    Reset,
    Fallback,
    FallbackReboot,
    BootGood,
    PowerCut,
    PostSwitchReset,
    EspInterrupt,
    KernelLive,
    KernelLiveReboot,
    RootWait,
    BreakPoints,
    Fsck,
    Panic,
    Privileges,
    Views,
    Records,
    Keeps,
    Reconcile,
    EarlyFailure,
    Svc,
}

fn options(arguments: Vec<String>) -> Result<(bool, System, Scenario, u32)> {
    let mut keep = false;
    let mut usable = false;
    let mut scenario = None;
    let mut directory = None;
    let mut repeat = None;
    let mut args = arguments.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--keep" => keep = true,
            "--scenario" if scenario.is_none() => {
                scenario = Some(match args.next().as_deref() {
                    Some("baseline") => Scenario::Baseline,
                    Some("options") => Scenario::Options,
                    Some("overlays") => Scenario::Overlays,
                    Some("reset") => Scenario::Reset,
                    Some("fallback") => Scenario::Fallback,
                    Some("fallback-reboot") => Scenario::FallbackReboot,
                    Some("boot-good") => Scenario::BootGood,
                    Some("power-cut") => Scenario::PowerCut,
                    Some("post-switch-reset") => Scenario::PostSwitchReset,
                    Some("esp-interrupt") => Scenario::EspInterrupt,
                    Some("kernel-live") => Scenario::KernelLive,
                    Some("kernel-live-reboot") => Scenario::KernelLiveReboot,
                    Some("root-wait") => Scenario::RootWait,
                    Some("break-points") => Scenario::BreakPoints,
                    Some("fsck") => Scenario::Fsck,
                    Some("panic") => Scenario::Panic,
                    Some("privileges") => Scenario::Privileges,
                    Some("views") => Scenario::Views,
                    Some("records") => Scenario::Records,
                    Some("keeps") => Scenario::Keeps,
                    Some("reconcile") => Scenario::Reconcile,
                    Some("early-failure") => Scenario::EarlyFailure,
                    Some("svc") => Scenario::Svc,
                    _ => {
                        return Err(fail(
                            "--scenario requires baseline, options, overlays, reset, fallback, fallback-reboot, boot-good, power-cut, post-switch-reset, esp-interrupt, kernel-live, kernel-live-reboot, root-wait, break-points, fsck, panic, privileges, views, records, keeps, reconcile, early-failure or svc",
                        ));
                    }
                });
            }
            "--repeat" if repeat.is_none() => {
                repeat = Some(
                    args.next()
                        .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
                        .and_then(|n| n.parse::<u32>().ok())
                        .filter(|&n| n > 0)
                        .ok_or_else(|| fail("--repeat requires a positive decimal count"))?,
                );
            }
            "--usable" => usable = true,
            "--options" if scenario.is_none() => scenario = Some(Scenario::Options),
            "--overlays" if scenario.is_none() => scenario = Some(Scenario::Overlays),
            "--overlays" => return Err(fail("--overlays runs alone")),
            "--scenario" | "--options" if scenario == Some(Scenario::Overlays) => {
                return Err(fail("--overlays runs alone"));
            }
            "--scenario" | "--options" => return Err(fail("select only one scenario")),
            "--self-built" if directory.is_none() => {
                let dir = args
                    .next()
                    .filter(|a| !a.starts_with('-'))
                    .ok_or_else(|| fail("--self-built requires a directory"))?;
                directory = Some(PathBuf::from(dir));
            }
            _ => return Err(fail("unknown or repeated argument")),
        }
    }
    let scenario = scenario.unwrap_or(Scenario::Baseline);
    if directory.is_some() || usable {
        match scenario {
            Scenario::Options => return Err(fail("--options runs alone")),
            Scenario::Overlays => return Err(fail("--overlays runs alone")),
            Scenario::Reset => return Err(fail("the reset scenario runs alone")),
            Scenario::Fallback | Scenario::FallbackReboot => {
                return Err(fail("the fallback scenarios run alone"));
            }
            Scenario::BootGood => return Err(fail("the boot-good scenario runs alone")),
            Scenario::PowerCut => return Err(fail("the power-cut scenario runs alone")),
            Scenario::PostSwitchReset => {
                return Err(fail("the post-switch-reset scenario runs alone"));
            }
            Scenario::EspInterrupt => return Err(fail("the esp-interrupt scenario runs alone")),
            Scenario::KernelLive => return Err(fail("the kernel-live scenario runs alone")),
            Scenario::KernelLiveReboot => {
                return Err(fail("the kernel-live-reboot scenario runs alone"));
            }
            Scenario::RootWait => return Err(fail("the root-wait scenario runs alone")),
            Scenario::BreakPoints => {
                return Err(fail("the break-points scenario runs alone"));
            }
            Scenario::Fsck => return Err(fail("the fsck scenario runs alone")),
            Scenario::Panic => return Err(fail("the panic scenario runs alone")),
            Scenario::Privileges => {
                return Err(fail("the privileges scenario runs alone"));
            }
            Scenario::Views => return Err(fail("the views scenario runs alone")),
            Scenario::Records => return Err(fail("the records scenario runs alone")),
            Scenario::Keeps => return Err(fail("the keeps scenario runs alone")),
            Scenario::Reconcile => return Err(fail("the reconcile scenario runs alone")),
            Scenario::EarlyFailure => return Err(fail("the early-failure scenario runs alone")),
            Scenario::Svc => return Err(fail("the svc scenario runs alone")),
            Scenario::Baseline => {}
        }
    }
    let system = match (directory, usable) {
        (Some(dir), true) => System::Usable(dir),
        (Some(dir), false) => System::SelfBuilt(dir),
        (None, false) => System::Minimal,
        (None, true) => return Err(fail("--usable requires --self-built DIR")),
    };
    let repeat = repeat.unwrap_or(if scenario == Scenario::PowerCut {
        10
    } else {
        1
    });
    Ok((keep, system, scenario, repeat))
}

fn test(keep: bool, system: &System, scenario: Scenario, power_cuts: u32) -> Result<()> {
    let paths = Paths::new()?;
    let accel = Accel::detect();
    if accel == Accel::Tcg {
        eprintln!("laft-vmtest: /dev/kvm is not usable, so the machines are emulated");
    }
    let next_kernel = matches!(
        scenario,
        Scenario::FallbackReboot
            | Scenario::EspInterrupt
            | Scenario::KernelLive
            | Scenario::KernelLiveReboot
    );
    let key = packages::build(&paths, system, next_kernel)?;
    let disk = paths.work.join("disk.img");
    disk::create(&disk)?;
    let fixture = if matches!(system, System::Usable(_)) {
        Some(usable::Fixture::new(&paths)?)
    } else {
        None
    };
    let installer = install(
        &paths,
        accel,
        &key,
        &disk,
        system,
        fixture.as_ref(),
        scenario,
    )?;
    if !matches!(
        scenario,
        Scenario::Reset | Scenario::EspInterrupt | Scenario::BreakPoints | Scenario::Panic
    ) {
        let _ = fs::remove_file(&installer.initrd);
    }
    let vars = paths.work.join("vars.fd");
    let _ = fs::remove_file(&vars);
    qemu::prepare_vars(&vars)?;
    first_boot(&paths, accel, &disk, &vars, system, fixture.as_ref())?;
    second_boot(&paths, accel, &disk, &vars, fixture.as_ref())?;
    match scenario {
        Scenario::Baseline => third_boot(&paths, accel, &disk, &vars)?,
        Scenario::Options => options::boots(&paths, accel, &disk, &vars)?,
        Scenario::Overlays => overlays::boots(&paths, accel, &disk, &vars)?,
        Scenario::BootGood => fallback::boot_good(&paths, accel, &disk, &vars)?,
        Scenario::PowerCut => power_cut::boots(&paths, accel, &disk, &vars, power_cuts)?,
        Scenario::KernelLive | Scenario::KernelLiveReboot => kernel_live::boots(
            &paths,
            accel,
            &disk,
            &vars,
            scenario == Scenario::KernelLiveReboot,
        )?,
        Scenario::PostSwitchReset => power_cut::post_switch(&paths, accel, &disk, &vars)?,
        Scenario::Fallback | Scenario::FallbackReboot => fallback::boots(
            &paths,
            accel,
            &disk,
            &vars,
            scenario == Scenario::FallbackReboot,
        )?,
        Scenario::RootWait => root_wait::boots(&paths, accel, &disk, &vars)?,
        Scenario::Fsck => fsck::boots(&paths, accel, &disk, &vars)?,
        Scenario::Privileges => privileges::boots(&paths, accel, &disk, &vars)?,
        Scenario::Views => views::boots(&paths, accel, &disk, &vars)?,
        Scenario::Records => records::boots(&paths, accel, &disk, &vars)?,
        Scenario::Keeps => keeps::boots(&paths, accel, &disk, &vars)?,
        Scenario::Reconcile => reconcile::boots(&paths, accel, &disk, &vars)?,
        Scenario::EarlyFailure => early_failure::boots(&paths, accel, &disk, &vars)?,
        Scenario::Svc => svc::boots(&paths, accel, &disk, &vars)?,
        Scenario::EspInterrupt => {
            esp_interrupt::boots(&paths, accel, &disk, &vars, &installer)?;
            let _ = fs::remove_file(&installer.initrd);
        }
        Scenario::BreakPoints => {
            break_points::boots(&paths, accel, &disk, &vars, &installer)?;
            let _ = fs::remove_file(&installer.initrd);
        }
        Scenario::Panic => {
            panic::boots(&paths, accel, &disk, &vars, &installer)?;
            let _ = fs::remove_file(&installer.initrd);
        }
        Scenario::Reset => {
            reset::boots(&paths, accel, &disk, &vars, &installer)?;
            let _ = fs::remove_file(&installer.initrd);
        }
    }
    if !keep {
        for file in [disk, vars] {
            let _ = fs::remove_file(file);
        }
    }
    Ok(())
}

/// Installs the system onto `disk` from the installer machine.
fn install(
    paths: &Paths,
    accel: Accel,
    key: &str,
    disk: &Path,
    system: &System,
    fixture: Option<&usable::Fixture>,
    scenario: Scenario,
) -> Result<installer::Image> {
    let installer = installer::prepare(paths, key, system, fixture, scenario)?;
    let boot = Boot::Kernel {
        kernel: installer.kernel.clone(),
        initrd: installer.initrd.clone(),
        cmdline: "console=ttyS0 panic=-1 quiet".into(),
    };
    let timeout = Duration::from_secs(300 * u64::from(accel.slowdown()));
    let mut machine = Machine::start(
        accel,
        &boot,
        disk,
        &paths.work.join("install.log"),
        timeout,
        None,
        None,
    )?;
    machine.expect("the installer finishes", installer::DONE)?;
    machine.wait()?;
    check_install_result(&machine.transcript(), &paths.work.join("install.log"))?;
    eprintln!("laft-vmtest: ok: laft install succeeded");
    Ok(installer)
}

fn check_install_result(transcript: &str, log: &Path) -> Result<()> {
    let status = transcript
        .split(installer::DONE)
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_default();
    if status != "0" {
        return Err(fail(format!(
            "installer exited with status {status}, see {}",
            log.display()
        )));
    }
    Ok(())
}

/// Starts the installed system from `disk` through the firmware.
pub(crate) fn start(
    paths: &Paths,
    accel: Accel,
    disk: &Path,
    vars: &Path,
    log: &str,
    fixture: Option<&usable::Fixture>,
) -> Result<Machine> {
    let timeout = Duration::from_secs(240 * u64::from(accel.slowdown()));
    Machine::start(
        accel,
        &Boot::Uefi {
            vars: vars.to_path_buf(),
            allow_reboot: false,
            direct_disk: false,
        },
        disk,
        &paths.work.join(log),
        timeout,
        fixture,
        None,
    )
}

/// Logs in as root on the serial console.
pub(crate) fn login(machine: &mut Machine) -> Result<()> {
    machine.expect("the getty prompt", "laft-vm login:")?;
    machine.send("root\r")?;
    machine.expect("the password prompt", "Password:")?;
    // login discards what was typed before it turned echo off.
    std::thread::sleep(Duration::from_secs(1));
    machine.send("laft\r")?;
    // login may discard what is typed before the shell reads, so the first
    // command waits for the prompt.
    machine.expect("the shell prompt", "# ")?;
    shell(machine, "true").map(|_| ())
}

/// Waits until the emergency shell of `laft-boot` prints its prompt.
pub(crate) fn emergency_shell(machine: &mut Machine) -> Result<()> {
    machine.expect(
        "the emergency shell is announced",
        "laft-boot: emergency shell.",
    )?;
    machine.expect(
        "the retry and reboot hint",
        "laft-boot: type \"exit\" to retry the failed step, or \"reboot -f\" to reboot.",
    )?;
    machine.expect("the emergency shell prompt", "(laft-boot) # ")
}

/// Runs `command` in the root shell and returns what it printed.
pub(crate) fn shell(machine: &mut Machine, command: &str) -> Result<String> {
    // The quotes keep the echo of the typed line from matching the marker.
    machine.send(&format!("echo @@be''gin; {command}; echo @@e''nd\r"))?;
    machine.expect(&format!("the output of `{command}`"), "@@begin")?;
    let start = machine.position();
    machine.expect(&format!("the end of `{command}`"), "@@end")?;
    let end = machine.position() - "@@end".len();
    Ok(machine.printed(start, end))
}

/// Powers the machine off from the root shell and waits until it is off.
pub(crate) fn power_off(machine: &mut Machine) -> Result<()> {
    machine.send("runit-init 0\r")?;
    machine.expect("runit stage 3", "- runit: leave stage: /etc/runit/2")?;
    machine.expect("the power off", "- runit: power off...")?;
    let status = machine.wait()?;
    if !status.success() {
        return Err(fail(format!("QEMU exited with {status}")));
    }
    eprintln!("laft-vmtest: ok: the machine powered off");
    Ok(())
}

/// Fails unless `output` lacks `needle`, which describes what `what`
/// rules out.
pub(crate) fn check_absent(what: &str, output: &str, needle: &str) -> Result<()> {
    if output.contains(needle) {
        Err(fail(format!("{what}: unexpected {needle:?} in:\n{output}")))
    } else {
        eprintln!("laft-vmtest: ok: {what}");
        Ok(())
    }
}

/// Fails unless `output` contains `needle`.
pub(crate) fn check(what: &str, output: &str, needle: &str) -> Result<()> {
    if output.contains(needle) {
        eprintln!("laft-vmtest: ok: {what}");
        Ok(())
    } else {
        Err(fail(format!("{what}: expected {needle:?} in:\n{output}")))
    }
}

/// Boots the new system and checks every stage, then the booted system.
fn first_boot(
    paths: &Paths,
    accel: Accel,
    disk: &Path,
    vars: &Path,
    system: &System,
    fixture: Option<&usable::Fixture>,
) -> Result<()> {
    let mut machine = start(paths, accel, disk, vars, "boot-1.log", fixture)?;
    machine.expect("Limine loads", "Booting automatically")?;
    machine.expect("Limine loads the kernel", "linux: Loading kernel")?;
    machine.expect(
        "laft-boot selects the generation",
        "laft-boot: switching to generation 1",
    )?;
    machine.expect("the switch to the new root", "- runit: $Id")?;
    machine.expect("runit stage 1 starts", "- runit: enter stage: /etc/runit/1")?;
    machine.expect(
        "the early steps activate the generation",
        "activated   generation 1 at boot",
    )?;
    machine.expect("runit stage 2 starts", "- runit: enter stage: /etc/runit/2")?;
    machine.expect(
        "the marker service runs",
        "laft-vmtest: marker service is running",
    )?;
    login(&mut machine)?;
    check_absent(
        "every early service succeeded",
        &machine.transcript(),
        "laft: early service",
    )?;
    if matches!(system, System::SelfBuilt(_) | System::Usable(_)) {
        check_absent(
            "the EFI system partition is checked",
            &machine.transcript(),
            "mounted unchecked",
        )?;
    }
    // boot-complete and the getty start together, so the note of
    // `laft boot mark-good` may come before or after the prompt.
    check(
        "boot mark-good ran",
        &machine.transcript(),
        "generation 1 booted completely",
    )?;
    let config = shell(&mut machine, "grep -c @REPO_KEY@ /etc/laft/system.stav")?;
    check(
        "the installed configuration keeps its comment",
        &config,
        "1\r\n",
    )?;
    let state = shell(&mut machine, "cat /laft/state/boot.json")?;
    check(
        "generation 1 is the last good one",
        &state,
        "\"last_good\":1",
    )?;
    check("the trial ended", &state, "\"trial\":null")?;
    let links = shell(
        &mut machine,
        "readlink /run/laft/system; readlink /run/laft/booted",
    )?;
    check(
        "/run/laft/system and booted point at generation 1",
        &links,
        "mounts/1\r\nmounts/1",
    )?;
    let mounts = shell(
        &mut machine,
        "grep -E ' /laft | /run/laft/mounts/1 ' /proc/self/mountinfo",
    )?;
    check(
        "/laft is read-only, nosuid and nodev",
        &mounts,
        " /laft ro,nosuid,nodev",
    )?;
    check(
        "the generation is mounted read-only and nodev",
        &mounts,
        " /run/laft/mounts/1 ro,nodev",
    )?;
    secret_records(&mut machine)?;
    if let Some(fixture) = fixture {
        fixture.recheck(&mut machine)?;
        fixture.tools()?;
    }
    power_off(&mut machine)
}

/// Boots the system again and checks that the first boot was recorded as
/// good.
fn second_boot(
    paths: &Paths,
    accel: Accel,
    disk: &Path,
    vars: &Path,
    fixture: Option<&usable::Fixture>,
) -> Result<()> {
    let mut machine = start(paths, accel, disk, vars, "boot-2.log", fixture)?;
    machine.expect(
        "laft-boot selects the generation again",
        "laft-boot: switching to generation 1",
    )?;
    login(&mut machine)?;
    let state = shell(&mut machine, "cat /laft/state/boot.json")?;
    check("generation 1 is still good", &state, "\"good\":[1]")?;
    check("nothing is bad", &state, "\"bad\":[]")?;
    if let Some(fixture) = fixture {
        fixture.recheck(&mut machine)?;
    }
    power_off(&mut machine)
}

/// Boots a copy of `disk` and `vars`, so that the kept image stays as it
/// was installed, and checks [`apply_live`] on it. The copy is removed
/// afterwards.
fn third_boot(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let copies = [
        paths.work.join("apply.img"),
        paths.work.join("apply-vars.fd"),
    ];
    let copy = |from: &Path, to: &Path| {
        let _ = fs::remove_file(to);
        fs::copy(from, to).map_err(|e| fail(format!("copying {}: {e}", from.display())))
    };
    let result = copy(disk, &copies[0])
        .and_then(|_| copy(vars, &copies[1]))
        .and_then(|_| {
            let mut machine = start(paths, accel, &copies[0], &copies[1], "boot-3.log", None)?;
            login(&mut machine)?;
            apply_live(&mut machine)?;
            power_off(&mut machine)
        });
    for file in copies {
        let _ = fs::remove_file(file);
    }
    result
}

/// Adds a service and changes the hostname in the configuration, applies
/// it on the running system and checks, without a reboot, that the
/// service runs and the hostname changed.
fn apply_live(machine: &mut Machine) -> Result<()> {
    seed_legacy_config(machine)?;
    shell(
        machine,
        "sed -i -e 's/\"laft-vm\"/\"laft-vm2\"/' -e '$d' /etc/laft/system.stav && \
         printf '%s\\n' '  service hello {' \
         '    exec = [\"/usr/bin/sh\", \"-c\", \"exec sleep 2147483647\"]' '  }' '}' \
         >> /etc/laft/system.stav",
    )?;
    shell(
        machine,
        "chgrp wheel /etc/laft/hardware.stav && chmod g+w /etc/laft/hardware.stav",
    )?;
    let refused = shell(machine, "laft apply --yes; echo \"apply-status=$?\"")?;
    check(
        "unsafe configuration is refused",
        &refused,
        "apply-status=11",
    )?;
    check(
        "the unsafe import and writable group are named",
        &refused,
        "/etc/laft/hardware.stav is writable by group \"wheel\"",
    )?;
    check(
        "the permission error explains how to repair it",
        &refused,
        "configuration files must be writable only by root (chmod g-w, o-w)",
    )?;
    let unchanged = shell(machine, "readlink /run/laft/system")?;
    check(
        "permission refusal keeps the active generation",
        &unchanged,
        "mounts/1",
    )?;
    let applied = shell(
        machine,
        "laft apply --yes --allow-unsafe-permissions; echo \"apply-status=$?\"",
    )?;
    check(
        "the one-run permission override warns",
        &applied,
        "warning: /etc/laft/hardware.stav is writable by group \"wheel\"",
    )?;
    shell(machine, "chmod g-w /etc/laft/hardware.stav")?;
    check("laft apply succeeds", &applied, "apply-status=0")?;
    let links = shell(machine, "readlink /run/laft/system")?;
    check("generation 2 is active", &links, "mounts/2")?;
    let name = shell(machine, "uname -n")?;
    check("the new hostname is set", &name, "laft-vm2")?;
    let status = shell(machine, "sv status /run/runit/service/hello")?;
    check(
        "the new service runs",
        &status,
        "run: /run/runit/service/hello",
    )?;
    secret_records(machine)
}

/// Seeds a retained public password hash to exercise migration on live apply.
fn seed_legacy_config(machine: &mut Machine) -> Result<()> {
    let public = shell(machine, "cat /laft/gens/1/config.json")?;
    let public = public.trim();
    let legacy = public.replace("<secret>", "$6$laftvmtest$legacy-retained");
    if legacy == public {
        return Err(fail("the retained configuration has no secret marker"));
    }
    let old_hash = laft_core::Blake3Hash::of(public.as_bytes());
    let new_hash = laft_core::Blake3Hash::of(legacy.as_bytes());
    let script = format!(
        "set -e; mount --make-rprivate /; mount -o remount,bind,rw,nosuid,nodev /laft; \
         cd /laft/gens/1; chmod u+w .; \
         printf '%s' \"$(sed 's/<secret>/$6$laftvmtest$legacy-retained/g' config.json)\" > .legacy-config; \
         sed 's/{old_hash}/{new_hash}/g' gen.json > .legacy-gen; \
         chmod 444 .legacy-config .legacy-gen; \
         mv .legacy-config config.json; mv .legacy-gen gen.json; chmod 555 ."
    );
    let seeded = shell(
        machine,
        &format!(
            "unshare -m /usr/bin/sh -c '{}'; echo legacy-seed-status=$?",
            script.replace('\'', "'\\''")
        ),
    )?;
    check("a legacy record is seeded", &seeded, "legacy-seed-status=0")?;
    let readable = shell(
        machine,
        r#"su -s /usr/bin/sh nobody -c 'grep -Fq "\$6\$laftvmtest\$legacy-retained" /laft/gens/1/config.json'; echo legacy-readable-status=$?"#,
    )?;
    check(
        "the retained hash is public before migration",
        &readable,
        "legacy-readable-status=0",
    )
}

/// Checks public configuration and private account records with distinct uids.
fn secret_records(machine: &mut Machine) -> Result<()> {
    let public = shell(
        machine,
        r#"su -s /usr/bin/sh nobody -c 'test "$(id -u)" = 65534 || exit 1; for config in /laft/gens/[0-9]*/config.json; do test -r "$config" || exit 1; grep -q "<secret>" "$config" || exit 1; if grep -Fq "\$6\$laftvmtest\$" "$config"; then exit 1; fi; done; for accounts in /laft/gens/[0-9]*/accounts.json /run/laft/system/accounts.json /run/laft/booted/accounts.json; do if test -r "$accounts"; then exit 1; fi; done'; echo "public-records-status=$?""#,
    )?;
    check(
        "an unprivileged user reads redacted configurations but not account secrets",
        &public,
        "public-records-status=0",
    )?;
    let scan = shell(
        machine,
        r#"su -s /usr/bin/sh nobody -c 'test "$(id -u)" = 65534 || exit 1; matches=$(grep -rFl "\$6\$laftvmtest\$" /laft 2>/dev/null || :); test -z "$matches"'; echo "readable-secret-scan-status=$?""#,
    )?;
    check(
        "no readable file anywhere under /laft contains the synthetic hash",
        &scan,
        "readable-secret-scan-status=0",
    )?;
    let private = shell(
        machine,
        r#"(for accounts in /laft/gens/[0-9]*/accounts.json; do test "$(stat -c %a "$accounts")" = 600 && grep -Fq '$6$laftvmtest$' "$accounts" || exit 1; done); echo "private-records-status=$?""#,
    )?;
    check(
        "private account records retain the password hash with mode 0600",
        &private,
        "private-records-status=0",
    )
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
