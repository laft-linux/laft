//! The exit status of the check of the root filesystem: one that makes
//! `laft-boot` reboot, and one that starts the emergency shell.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::power_cut::{copy, remove};
use crate::qemu::{Accel, Boot, Machine};
use crate::{
    Paths, Result, check, check_absent, emergency_shell, fail, login, power_off, shell, start,
};

/// The file on the EFI partition that holds the exit status of the next
/// check of the root filesystem.
const MARKER: &str = "laft-vmtest-fsck";

/// Starts three machines on a copy of the installed disk. Its system
/// checks the root filesystem with a stand-in for e2fsck, whose exit status
/// comes from [`MARKER`] on the EFI partition, which the root shell writes.
/// Status 2 must reboot the machine, and the next boot must run the check
/// again and reach the login. Status 4 must start the emergency shell with
/// the hint to repair, and the hinted command followed by leaving the
/// shell must run the check again and reach the login.
///
/// # Errors
///
/// Fails when the copy, a boot or a console check fails. The copies stay
/// for diagnosis when the scenario fails.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let copied = copy(paths, disk, vars, "fsck")?;

    let mut machine = start(paths, accel, &copied[0], &copied[1], "fsck-arm-2.log", None)?;
    login(&mut machine)?;
    arm(&mut machine, "2")?;
    power_off(&mut machine)?;

    let mut machine = rebooting(paths, accel, &copied, "fsck-reboot.log")?;
    machine.expect("Limine loads the kernel", "linux: Loading kernel")?;
    checked(&mut machine)?;
    let after_check = machine.position();
    machine.expect("the machine reboots into the menu", "Booting automatically")?;
    let until_menu = machine.printed(after_check, machine.position());
    check(
        "the guest restarts itself right after the check",
        &until_menu,
        "reboot: Restarting system",
    )?;
    check_absent(
        "no emergency shell comes before the restart",
        &until_menu,
        "emergency shell",
    )?;
    machine.expect("Limine loads the kernel again", "linux: Loading kernel")?;
    checked(&mut machine)?;
    login(&mut machine)?;
    arm(&mut machine, "4")?;
    power_off(&mut machine)?;

    let mut machine = start(
        paths,
        accel,
        &copied[0],
        &copied[1],
        "fsck-repair.log",
        None,
    )?;
    machine.expect("Limine loads the kernel", "linux: Loading kernel")?;
    checked(&mut machine)?;
    machine.expect(
        "the check reports errors that need a repair",
        "laft-boot: /usr/bin/e2fsck found errors on /dev/vda2 (exit status: 4)",
    )?;
    machine.expect(
        "the boot hints at the command that repairs",
        "run \"/usr/bin/e2fsck /dev/vda2\" to repair the filesystem manually, then exit",
    )?;
    emergency_shell(&mut machine)?;
    let repair = shell(&mut machine, "/usr/bin/e2fsck /dev/vda2")?;
    check(
        "the hinted command runs the stand-in",
        &repair,
        "laft-vmtest: e2fsck /dev/vda2",
    )?;
    machine.send("exit\r")?;
    checked(&mut machine)?;
    machine.expect(
        "the boot continues to the switch",
        "laft-boot: switching to generation 1",
    )?;
    login(&mut machine)?;
    power_off(&mut machine)?;

    remove(copied)
}

/// Makes the installed system check its root filesystem with the stand-in
/// for e2fsck.
///
/// # Errors
///
/// Fails when the configuration lacks a line the edit replaces.
pub(crate) fn check_root(config: &mut String) -> Result<()> {
    replace(
        config,
        "packages = [busybox:static, runit:static, limine, laft]",
        "packages = [busybox:static, runit:static, limine, laft, e2fsprogs:static]",
    )?;
    replace(
        config,
        "# The root filesystem is not checked, so the initramfs needs no e2fsck.\n  fs \"/\" { fsck = false }",
        "# The initramfs checks the root filesystem with the stand-in for e2fsck.\n  fs \"/\" { fsck = true }",
    )
}

/// Replaces the first `before` in `config` with `after`.
///
/// # Errors
///
/// Fails when `config` lacks `before`.
fn replace(config: &mut String, before: &str, after: &str) -> Result<()> {
    if !config.contains(before) {
        return Err(fail(format!("the configuration lacks {before}")));
    }
    *config = config.replacen(before, after, 1);
    Ok(())
}

/// Writes `status` into the marker on the EFI partition of the machine,
/// mounting the partition from the root shell, and reads it back.
fn arm(machine: &mut Machine, status: &str) -> Result<()> {
    let output = shell(
        machine,
        &format!(
            "mkdir -p /vmtest-esp && mount -t vfat /dev/vda1 /vmtest-esp && echo {status} > /vmtest-esp/{MARKER} && sync && echo marker=$(cat /vmtest-esp/{MARKER}) && umount /vmtest-esp"
        ),
    )?;
    check(
        &format!("the marker with status {status} is on the EFI partition"),
        &output,
        &format!("marker={status}"),
    )
}

/// Requires that the initramfs checks the root filesystem with the
/// stand-in for e2fsck.
fn checked(machine: &mut Machine) -> Result<()> {
    machine.expect(
        "the root filesystem is checked",
        "laft-boot: checking /dev/vda2",
    )?;
    machine.expect(
        "the stand-in for e2fsck checks the root filesystem",
        "laft-vmtest: e2fsck -p /dev/vda2",
    )
}

/// Starts the installed system from the copy through the firmware, and
/// lets a reboot of the guest start it again instead of ending the machine.
fn rebooting(paths: &Paths, accel: Accel, copied: &[PathBuf; 2], log: &str) -> Result<Machine> {
    Machine::start(
        accel,
        &Boot::Uefi {
            vars: copied[1].clone(),
            allow_reboot: true,
            direct_disk: false,
        },
        &copied[0],
        &paths.work.join(log),
        Duration::from_secs(240 * u64::from(accel.slowdown())),
        None,
        None,
    )
}

#[cfg(test)]
#[path = "fsck_tests.rs"]
mod tests;
