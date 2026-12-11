//! Loading modules before and after rebooting following a live kernel upgrade.

use std::path::Path;

use serde_json::Value;

use crate::power_cut::{copy, remove};
use crate::qemu::{Accel, Machine};
use crate::{Paths, Result, check_absent, fail, login, power_off, shell, start};

const OLD_RELEASE: &str = "7.2.13_1";
const NEXT_RELEASE: &str = "7.3.8_1";
const MODULE: &str = "kernel/drivers/net/dummy.ko";

/// Switches to a generation with a different kernel, then loads an old
/// kernel module from the active generation without rebooting. With `reboot`,
/// also boots the new kernel and loads the module for that release.
///
/// # Errors
///
/// Fails if the real update, the generation or boot records, a module
/// load or the boot into the new kernel does not match, retaining the
/// disposable copies for diagnosis.
pub(crate) fn boots(
    paths: &Paths,
    accel: Accel,
    disk: &Path,
    vars: &Path,
    reboot: bool,
) -> Result<()> {
    let name = if reboot {
        "kernel-live-reboot"
    } else {
        "kernel-live"
    };
    let [disk, vars] = copy(paths, disk, vars, name)?;
    let mut machine = start(paths, accel, &disk, &vars, &format!("{name}.log"), None)?;
    login(&mut machine)?;
    check_links(&mut machine, 1, 1)?;
    let boot_id = shell(&mut machine, "cat /proc/sys/kernel/random/boot_id")?;
    let release = shell(&mut machine, "uname -r")?;
    if boot_id.trim().is_empty() || release.trim() != OLD_RELEASE {
        return Err(fail(format!(
            "expected the original kernel, got {release:?}"
        )));
    }
    let original = record(&mut machine, "/laft/gens/1/boot/boot.json")?;
    let original_id = original["kernel_id"].as_str();
    if original["kernel_release"] != OLD_RELEASE || original_id.is_none() {
        return Err(fail(format!(
            "unexpected original kernel record: {original}"
        )));
    }
    let before = module_inode(&mut machine)?;
    check_loaded(&mut machine, false)?;

    success(
        &mut machine,
        r#"sed -i '/^  boot {$/a\    kernel = linux-next' /etc/laft/system.stav && laft apply --yes --no-gc"#,
    )?;
    check_links(&mut machine, 1, 2)?;
    let current_boot_id = shell(&mut machine, "cat /proc/sys/kernel/random/boot_id")?;
    let current_release = shell(&mut machine, "uname -r")?;
    if current_boot_id.trim() != boot_id.trim() || current_release.trim() != OLD_RELEASE {
        return Err(fail("live apply changed the running kernel or boot ID"));
    }
    let next = record(&mut machine, "/laft/gens/2/boot/boot.json")?;
    let next_id = next["kernel_id"].as_str();
    if next["kernel_release"] != NEXT_RELEASE || next_id.is_none() || next_id == original_id {
        return Err(fail(format!(
            "expected a different boot kernel, got {next}"
        )));
    }
    let generation = record(&mut machine, "/laft/gens/2/gen.json")?;
    let packages = generation["packages"]
        .as_array()
        .ok_or_else(|| fail("generation 2 has no package list"))?;
    let carried = generation["carried_modules"]
        .as_array()
        .ok_or_else(|| fail("generation 2 has no carried module records"))?;
    if packages.iter().any(|p| p["name"] == "linux")
        || !packages
            .iter()
            .any(|p| p["name"] == "linux-next" && p["id"].as_str() == next_id)
        || !carried
            .iter()
            .any(|p| p["kernel"] == OLD_RELEASE && p["id"].as_str() == original_id)
    {
        return Err(fail(
            "generation 2 did not replace the kernel and carry the old modules",
        ));
    }
    if module_inode(&mut machine)? != before {
        return Err(fail("the active dummy module is not the carried module"));
    }
    load_dummy(&mut machine, OLD_RELEASE)?;
    eprintln!("laft-vmtest: ok: loaded dummy through the carried module tree on {OLD_RELEASE}");
    power_off(&mut machine)?;
    drop(machine);
    if reboot {
        let mut machine = start(paths, accel, &disk, &vars, "kernel-next-boot.log", None)?;
        machine.expect("Limine chooses the saved default", "Booting automatically")?;
        machine.expect("Limine loads the kernel", "linux: Loading kernel")?;
        machine.expect(
            "generation 2 boots",
            "laft-boot: switching to generation 2 on ",
        )?;
        login(&mut machine)?;
        check_absent(
            "every early service succeeded on the new kernel",
            &machine.transcript(),
            "laft: early service",
        )?;
        check_links(&mut machine, 2, 2)?;
        let cmdline = shell(&mut machine, "cat /proc/cmdline")?;
        if !cmdline.split_whitespace().any(|word| word == "laft.gen=2") {
            return Err(fail(format!("unexpected boot command line {cmdline:?}")));
        }
        let reboot_id = shell(&mut machine, "cat /proc/sys/kernel/random/boot_id")?;
        if reboot_id.trim().is_empty() || reboot_id.trim() == boot_id.trim() {
            return Err(fail("expected a new boot ID after reboot"));
        }
        let booted = record(&mut machine, "/laft/gens/2/boot/boot.json")?;
        let release = shell(&mut machine, "uname -r")?;
        if booted != next || release.trim() != NEXT_RELEASE {
            return Err(fail(format!(
                "expected the staged {NEXT_RELEASE} kernel after reboot, got {release:?} and {booted}"
            )));
        }
        load_dummy(&mut machine, NEXT_RELEASE)?;
        eprintln!("laft-vmtest: ok: loaded dummy on the new kernel {NEXT_RELEASE}");
        power_off(&mut machine)?;
    }
    remove([disk, vars])
}

fn load_dummy(machine: &mut Machine, release: &str) -> Result<()> {
    success(
        machine,
        &format!("grep -Fq '{MODULE}:' /usr/lib/modules/{release}/modules.dep"),
    )?;
    check_loaded(machine, false)?;
    success(machine, "modprobe dummy")?;
    check_loaded(machine, true)
}

fn check_links(machine: &mut Machine, booted: u64, active: u64) -> Result<()> {
    success(
        machine,
        &format!(
            r#"test "$(readlink -f /run/laft/booted)" = /run/laft/mounts/{booted} && test "$(readlink -f /run/laft/system)" = /run/laft/mounts/{active} && test "$(readlink -f /laft/gens/default)" = /laft/gens/{active}"#
        ),
    )?;
    Ok(())
}

fn module_inode(machine: &mut Machine) -> Result<String> {
    success(
        machine,
        &format!("stat -c '%d:%i' /usr/lib/modules/{OLD_RELEASE}/{MODULE}"),
    )
}

fn check_loaded(machine: &mut Machine, expected: bool) -> Result<()> {
    let modules = success(machine, "lsmod")?;
    if modules
        .lines()
        .any(|line| line.split_whitespace().next() == Some("dummy"))
        != expected
    {
        return Err(fail(format!(
            "expected dummy loaded={expected}, got:\n{modules}"
        )));
    }
    Ok(())
}

fn record(machine: &mut Machine, path: &str) -> Result<Value> {
    serde_json::from_str(&shell(machine, &format!("cat {path}"))?)
        .map_err(|e| fail(format!("reading {path}: {e}")))
}

fn success(machine: &mut Machine, command: &str) -> Result<String> {
    let output = shell(machine, &format!("{command}; echo status=$?"))?;
    let Some(output) = output.trim().strip_suffix("\r\nstatus=0") else {
        if output.trim() == "status=0" {
            return Ok(String::new());
        }
        return Err(fail(format!("`{command}` failed:\n{output}")));
    };
    Ok(output.trim().to_owned())
}
