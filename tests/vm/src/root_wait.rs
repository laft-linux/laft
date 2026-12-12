//! The emergency shell when the root device never appears.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::power_cut::{copy, remove};
use crate::qemu::Accel;
use crate::{Paths, Result, check, check_absent, fail, run, shell, start};

/// The prompt of the emergency shell.
const PROMPT: &str = "(laft-boot) # ";

/// The default wait of `laft-boot` for the root device, used when neither
/// the system configuration nor the kernel command line sets it.
const ROOT_WAIT: Duration = Duration::from_secs(30);

/// How much sooner than the wait the shell may be seen. The host notices
/// the line of Limine late when the machine is loaded, and the exact
/// number is proven by the timeout message.
const EARLY: Duration = Duration::from_secs(5);

/// How much later than the wait the shell may be seen, before the slowdown
/// of the accelerator is applied. The kernel needs that time to start.
const LATE: Duration = Duration::from_secs(60);

/// Boots a copy of the installed disk with its root partition deleted from
/// the partition table. The wait for the root device must time out after
/// the default wait, the devices seen must be listed and the emergency
/// shell must start. Leaving the shell retries the wait, and `reboot -f`
/// ends the machine.
///
/// # Errors
///
/// Fails when the copy, the boot, a console check or the reboot fails. The
/// copies stay for diagnosis when the scenario fails.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let copied = copy(paths, disk, vars, "root-wait")?;
    run(Command::new("sfdisk")
        .args(["--quiet", "--delete"])
        .arg(&copied[0])
        .arg("2"))?;
    let mut machine = start(paths, accel, &copied[0], &copied[1], "root-wait.log", None)?;
    machine.expect("Limine loads the kernel", "linux: Loading kernel")?;
    let started = Instant::now();
    let timed_out = format!(
        "laft-boot: timed out after {}s waiting for UUID=",
        ROOT_WAIT.as_secs()
    );
    machine.expect("the wait for the root device times out", &timed_out)?;
    let listing_from = machine.position();
    machine.expect(
        "the emergency shell is announced",
        "laft-boot: emergency shell.",
    )?;
    let waited = started.elapsed();
    let latest = ROOT_WAIT + LATE * accel.slowdown();
    if !(ROOT_WAIT - EARLY..=latest).contains(&waited) {
        return Err(fail(format!(
            "the shell came {waited:?} after Limine loaded the kernel, not between {}s and {latest:?}",
            (ROOT_WAIT - EARLY).as_secs()
        )));
    }
    eprintln!("laft-vmtest: ok: the shell came {waited:?} after Limine loaded the kernel");

    let listing = machine.printed(listing_from, machine.position());
    let devices = listing
        .split_once("block devices seen:")
        .ok_or_else(|| fail(format!("the devices seen are not listed in:\n{listing}")))?
        .1;
    let lines = devices.split_whitespace().collect::<Vec<_>>().join(" ");
    check(
        "the disk is listed without a filesystem",
        &lines,
        "vda (no filesystem)",
    )?;
    check("the EFI partition is listed as vfat", &lines, "vda1 vfat")?;
    check_absent("the deleted root partition is not listed", devices, "vda2")?;

    machine.expect(
        "the retry and reboot hint",
        "laft-boot: type \"exit\" to retry the failed step, or \"reboot -f\" to reboot.",
    )?;
    machine.expect("the shell prompt", PROMPT)?;
    let mounts = shell(&mut machine, "cat /proc/mounts")?;
    check(
        "the mount table is readable in the shell",
        &mounts,
        " /proc proc ",
    )?;
    check_absent(
        "no root filesystem is mounted in the shell",
        &mounts,
        " /newroot ",
    )?;

    machine.expect("the shell prompt returns", PROMPT)?;
    machine.send("exit\r")?;
    machine.expect("leaving the shell retries the wait", &timed_out)?;
    machine.expect("the shell returns after the retried wait", PROMPT)?;

    machine.send("reboot -f\r")?;
    let status = machine.wait()?;
    if !status.success() {
        return Err(fail(format!("QEMU exited with {status}")));
    }
    eprintln!("laft-vmtest: ok: reboot -f ended the machine");
    remove(copied)
}
