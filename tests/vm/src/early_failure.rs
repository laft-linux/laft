//! What a booted machine does around a reboot and a failing early
//! service: a reboot after a live apply boots the new generation, and a
//! boot whose mount-fs fails records the failure and the services it
//! skips, announces it, and still reaches a getty.

use std::path::Path;
use std::time::Duration;

use crate::fallback::{copy_boot, remove_boot};
use crate::qemu::{Accel, Boot, Machine};
use crate::{Paths, Result, check, check_absent, fail, login, power_off, shell};

/// The line the service of the new generations prints on the console.
const LINE: &str = "laft-vmtest: switched service is running";

/// The service that only the generations after the first apply have. It
/// names itself on the console and runs on.
const SWITCHED: [&str; 4] = [
    "  service vmtest-switched {",
    "    exec = [\"/usr/bin/sh\", \"-c\", \"echo laft-vmtest: switched service is running; \
     exec sleep 2147483647\"]",
    "    log = console",
    "  }",
];

/// The filesystem on a device that the machine does not have. The early
/// service mount-fs fails on it.
const MISSING: [&str; 1] =
    ["  fs \"/mnt/vmtest\" { device = \"/dev/vmtest-none\", fstype = ext4 }"];

/// The lines of `/run/laft/boot-failures` after the boot in which
/// mount-fs fails, in sorted order: the failed service and the three
/// early services that run after it.
const FAILING: &str =
    "mount-fs failed\r\nrandom-seed skipped\r\nswap skipped\r\nsysctl skipped\r\n";

/// Prints the lines of `/run/laft/boot-failures` in sorted order, or
/// `none` when the boot wrote no such file.
const FAILURES: &str = "if test -e /run/laft/boot-failures; then sort /run/laft/boot-failures; \
     else echo none; fi";

/// Names the generation that is active and the one that booted.
const LINKS: &str = "readlink /run/laft/system; readlink /run/laft/booted";

/// Starts a copy of the installed system on a machine that a guest may
/// reboot, and checks what a reboot and a failing early service do. A
/// first apply adds the service vmtest-switched. A reboot with runit-init
/// 6 boots the new generation: the service runs, the getty answers, the
/// active and the booted generation are the new one, and no early service
/// failed. A second apply adds a filesystem on a device the machine does
/// not have. After the next reboot the console announces that mount-fs
/// failed, `/run/laft/boot-failures` lists mount-fs as failed and
/// random-seed, swap and sysctl as skipped, `laft svc status` shows
/// mount-fs as failed and swap as down, the service of the new generation
/// runs, and the getty answers. `laft boot mark-good` then marks the boot
/// good, although an early service failed. The machine powers off with
/// runit-init 0.
///
/// # Errors
///
/// Fails when a boot or a console check fails, and keeps the copy of the
/// disk and its firmware variables then. The console log
/// `early-failure.log` stays for diagnosis.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let [disk, vars] = copy_boot(paths, disk, vars, "early-failure")?;
    let timeout = Duration::from_secs(240 * u64::from(accel.slowdown()));
    let booted = Machine::start(
        accel,
        &Boot::Uefi {
            vars: vars.clone(),
            allow_reboot: true,
            direct_disk: false,
        },
        &disk,
        &paths.work.join("early-failure.log"),
        timeout,
        None,
        None,
    )
    .and_then(|mut machine| {
        login(&mut machine)?;
        switched(&mut machine)?;
        failing(&mut machine)?;
        power_off(&mut machine)
    });
    booted?;
    remove_boot([disk, vars])
}

/// Requires that the machine reboots into the generation of a live
/// apply: the service the apply added runs, the getty answers, the
/// active and the booted generation are the new one, and no early
/// service failed.
fn switched(machine: &mut Machine) -> Result<()> {
    let applied = shell(machine, &appends(&SWITCHED))?;
    check(
        "the apply adds the service",
        &applied,
        "  services\r\n    + vmtest-switched\r\n",
    )?;
    check("the apply succeeds", &applied, "apply-status=0\r\n")?;
    reboot(machine, "2")?;
    check(
        "the new generation is active and booted",
        &shell(machine, LINKS)?,
        "mounts/2\r\nmounts/2\r\n",
    )?;
    recorded(machine, "none", "no early service is recorded as failed")?;
    check_absent(
        "the console announces no failed early service",
        &machine.transcript(),
        "laft: early service",
    )
}

/// Requires that a boot whose mount-fs fails is announced, recorded and
/// still usable, and that `laft boot mark-good` marks it good.
fn failing(machine: &mut Machine) -> Result<()> {
    let applied = shell(machine, &appends(&MISSING))?;
    check("the apply succeeds", &applied, "apply-status=0\r\n")?;
    check(
        "the new generation is active",
        &shell(machine, "readlink /run/laft/system")?,
        "mounts/3\r\n",
    )?;
    reboot(machine, "3")?;
    check(
        "the console announces that mount-fs failed",
        &machine.transcript(),
        "laft: early service mount-fs failed\r\n",
    )?;
    recorded(
        machine,
        FAILING,
        "mount-fs is recorded as failed, and random-seed, swap and sysctl as skipped",
    )?;
    let states = shell(machine, "laft --json svc status mount-fs swap")?;
    check(
        "laft svc status shows mount-fs as failed and not ready",
        &states,
        "\"name\":\"mount-fs\",\"pid\":null,\"ready\":false,\"state\":\"failed\"",
    )?;
    check(
        "and swap as down and not ready",
        &states,
        "\"name\":\"swap\",\"pid\":null,\"ready\":false,\"state\":\"down\"",
    )?;
    let marked = shell(machine, "laft boot mark-good; echo \"mark-status=$?\"")?;
    check(
        "laft boot mark-good marks the boot good although mount-fs failed",
        &marked,
        "generation 3 booted completely\r\nmark-status=0\r\n",
    )
}

/// Reboots the machine from the root shell with runit-init 6 and waits
/// until generation `generation` runs its services and the getty answers.
fn reboot(machine: &mut Machine, generation: &str) -> Result<()> {
    machine.send("runit-init 6\r")?;
    machine.expect("runit stage 3", "- runit: leave stage: /etc/runit/2")?;
    machine.expect("the guest reboots", "reboot: Restarting system")?;
    machine.expect(
        "the guest returns to the boot menu",
        "Booting automatically",
    )?;
    machine.expect(
        "the boot menu boots the new generation",
        &format!("laft-boot: switching to generation {generation} "),
    )?;
    machine.expect("the service of the new generation runs", LINE)?;
    login(machine)
}

/// Requires that `/run/laft/boot-failures` holds exactly the lines of
/// `expected`, or does not exist when `expected` is `none`. `what`
/// describes what that proves.
fn recorded(machine: &mut Machine, expected: &str, what: &str) -> Result<()> {
    let lines = shell(machine, FAILURES)?;
    if lines.trim() != expected.trim() {
        return Err(fail(format!("{what}: expected {expected:?} in:\n{lines}")));
    }
    eprintln!("laft-vmtest: ok: {what}");
    Ok(())
}

/// The command that replaces the closing brace of the system block in
/// the configuration with `lines` and a closing brace, and applies the
/// result. Without colors, the plan of the apply prints plain rows.
fn appends(lines: &[&str]) -> String {
    let quoted: Vec<String> = lines
        .iter()
        .chain([&"}"])
        .map(|line| format!("'{line}'"))
        .collect();
    format!(
        "sed -i '$d' /etc/laft/system.stav && printf '%s\\n' {} >> /etc/laft/system.stav \
         && NO_COLOR=1 laft apply --yes; echo \"apply-status=$?\"",
        quoted.join(" ")
    )
}

#[cfg(test)]
#[path = "early_failure_tests.rs"]
mod tests;
