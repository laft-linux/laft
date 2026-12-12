//! The emergency shell after a panic of `laft-boot`, and the reboot that
//! follows when the shell is left.

use std::path::Path;
use std::time::Duration;

use crate::installer::Image;
use crate::offline::Disk;
use crate::power_cut::{copy, remove};
use crate::qemu::{Accel, Boot, Machine, Monitor};
use crate::{Paths, Result, check, emergency_shell, shell};

/// Boots a copy of the installed disk with `laft.test.panic` on the kernel
/// command line of its menu entry. `laft-boot` must report its panic on the
/// console and run the emergency shell, and the machine must restart once
/// the shell is left. The menu entry keeps the parameter, so the next boot
/// panics the same way, and the machine is stopped in that shell.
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
    let copied = copy(paths, disk, vars, "panic")?;
    let offline = Disk::new(paths, accel, &copied[0], installer);
    let (menu, _) = offline.read()?;
    offline.write_menu_with_parameter(&menu, "laft.test.panic")?;

    let monitor = Monitor::new(&paths.work)?;
    let mut machine = Machine::start(
        accel,
        &Boot::Uefi {
            vars: copied[1].clone(),
            allow_reboot: true,
            direct_disk: false,
        },
        &copied[0],
        &paths.work.join("panic.log"),
        Duration::from_secs(240 * u64::from(accel.slowdown())),
        None,
        Some(&monitor),
    )?;
    reports_panic(&mut machine)?;
    emergency_shell(&mut machine)?;
    let cmdline = shell(&mut machine, "cat /proc/cmdline")?;
    check(
        "the kernel command line carries the parameter",
        &cmdline,
        "laft.test.panic",
    )?;
    machine.send("exit\r")?;
    machine.expect(
        "laft-boot reboots once the shell is left",
        "rebooting after the panic",
    )?;
    machine.expect("the guest restarts itself", "reboot: Restarting system")?;
    machine.expect("the machine boots the menu again", "Booting automatically")?;
    machine.expect("Limine loads the kernel again", "linux: Loading kernel")?;
    reports_panic(&mut machine)?;
    machine.expect(
        "the emergency shell is announced again",
        "laft-boot: emergency shell.",
    )?;
    machine.quit_at(
        &monitor,
        "the emergency shell prompt of the next boot",
        "(laft-boot) # ",
    )?;
    remove(copied)
}

/// Requires the report of a panic of `laft-boot` whose message names the
/// test parameter.
fn reports_panic(machine: &mut Machine) -> Result<()> {
    machine.expect("laft-boot reports a panic", "laft-boot panicked at")?;
    machine.expect(
        "the panic comes from the test parameter",
        "laft.test.panic is on the kernel command line",
    )
}
