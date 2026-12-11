//! Proving the harness can interrupt a boot and restart the same image.

use std::fs;
use std::path::Path;
use std::time::Duration;

use crate::qemu::{Accel, Boot, Machine, Monitor};
use crate::{Paths, Result, check_absent, fail, login, power_off, start};

/// Stops a boot at the boot menu and starts again from the same disk and
/// variables. The original installation is not used for the reset.
///
/// # Errors
///
/// Fails when a copy, stop, reboot or login fails. The copies stay for
/// diagnosis when the scenario fails.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let copied_disk = paths.work.join("reset.img");
    let copied_vars = paths.work.join("reset-vars.fd");
    for (from, to) in [(disk, &copied_disk), (vars, &copied_vars)] {
        let _ = fs::remove_file(to);
        fs::copy(from, to).map_err(|e| fail(format!("copying {}: {e}", from.display())))?;
    }
    {
        let monitor = Monitor::new(&paths.work)?;
        let mut machine = Machine::start(
            accel,
            &Boot::Uefi {
                vars: copied_vars.clone(),
            },
            &copied_disk,
            &paths.work.join("reset-stop.log"),
            Duration::from_secs(240 * u64::from(accel.slowdown())),
            None,
            Some(&monitor),
        )?;
        machine.quit_at(
            &monitor,
            "the boot menu countdown starts",
            "Booting automatically",
        )?;
        check_absent(
            "the stop precedes kernel loading",
            &machine.transcript(),
            "linux: Loading kernel",
        )?;
    }
    let mut machine = start(
        paths,
        accel,
        &copied_disk,
        &copied_vars,
        "reset-reboot.log",
        None,
    )?;
    machine.expect(
        "generation 1 boots after the reset",
        "laft-boot: switching to generation 1",
    )?;
    login(&mut machine)?;
    power_off(&mut machine)?;
    for file in [copied_disk, copied_vars] {
        fs::remove_file(&file).map_err(|e| fail(format!("removing {}: {e}", file.display())))?;
    }
    Ok(())
}
