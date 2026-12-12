//! The shell at the break points of `laft-boot`, and the boot continuing.

use std::path::{Path, PathBuf};

use crate::installer::Image;
use crate::offline::Disk;
use crate::power_cut::{copy, remove};
use crate::qemu::{Accel, Machine};
use crate::{
    Paths, Result, check, check_absent, emergency_shell, fail, login, power_off, shell, start,
};

/// Boots a copy of the installed disk twice, with one break point on the
/// kernel command line of its menu entry each time. Every break point
/// must start the emergency shell at its place in the boot, and leaving
/// the shell must let the boot reach the login.
///
/// # Errors
///
/// Fails when the copy, an offline edit of the menu, a boot or a console
/// check fails. The copies stay for diagnosis when the scenario fails.
pub(crate) fn boots(
    paths: &Paths,
    accel: Accel,
    disk: &Path,
    vars: &Path,
    installer: &Image,
) -> Result<()> {
    let copied = copy(paths, disk, vars, "break-points")?;
    let offline = Disk::new(paths, accel, &copied[0], installer);
    let (menu, _) = offline.read()?;

    let mut machine = shell_at(paths, accel, &copied, &offline, &menu, "premount")?;
    check_absent(
        "no module is loaded at the premount break point",
        &machine.transcript(),
        "laft-boot: loaded ",
    )?;
    let mounts = shell(&mut machine, "cat /proc/mounts")?;
    check(
        "the mount table is readable in the premount shell",
        &mounts,
        " /proc proc ",
    )?;
    check_absent(
        "the root is not mounted at the premount break point",
        &mounts,
        " /newroot ",
    )?;
    machine.send("exit\r")?;
    machine.expect(
        "the modules load after the premount break point",
        "laft-boot: loaded ",
    )?;
    reaches_login(&mut machine)?;

    let mut machine = shell_at(paths, accel, &copied, &offline, &menu, "preswitch")?;
    let mounts = shell(&mut machine, "cat /proc/mounts")?;
    check(
        "the root is mounted at the preswitch break point",
        &mounts,
        " /newroot ",
    )?;
    check(
        "the initramfs is still the root filesystem at the preswitch break point",
        &mounts,
        "rootfs / rootfs ",
    )?;
    machine.send("exit\r")?;
    reaches_login(&mut machine)?;

    remove(copied)
}

/// Puts `laft.break=<point>` on the kernel command line of the menu entry
/// and boots the copy until the emergency shell of that break point.
fn shell_at(
    paths: &Paths,
    accel: Accel,
    copied: &[PathBuf; 2],
    offline: &Disk,
    menu: &str,
    point: &str,
) -> Result<Machine> {
    let edited = menu.replacen(
        "\n    cmdline: ",
        &format!("\n    cmdline: laft.break={point} "),
        1,
    );
    if edited == menu {
        return Err(fail("offline limine.conf lacks the kernel command line"));
    }
    offline.write_menu(&edited)?;
    let mut machine = start(
        paths,
        accel,
        &copied[0],
        &copied[1],
        &format!("break-{point}.log"),
        None,
    )?;
    machine.expect(
        &format!("the {point} break point is reached"),
        &format!("laft-boot: break point {point} reached (laft.break={point})"),
    )?;
    emergency_shell(&mut machine)?;
    Ok(machine)
}

/// Requires that the boot, once the emergency shell is left, switches to
/// the new root and reaches the login, then powers the machine off.
fn reaches_login(machine: &mut Machine) -> Result<()> {
    machine.expect(
        "the boot continues to the switch",
        "laft-boot: switching to generation 1",
    )?;
    login(machine)?;
    power_off(machine)
}
