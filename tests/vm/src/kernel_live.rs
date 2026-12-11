//! Loading an old-kernel module after a live kernel upgrade.

use std::path::Path;

use serde_json::Value;

use crate::power_cut::{copy, remove};
use crate::qemu::{Accel, Machine};
use crate::{Paths, Result, fail, login, power_off, shell, start};

const OLD_RELEASE: &str = "7.2.13_1";
const NEXT_RELEASE: &str = "7.3.8_1";
const MODULE: &str = "kernel/drivers/net/dummy.ko";

/// Switches to a generation with a different kernel, then loads an old
/// kernel module from the active generation without rebooting.
///
/// # Errors
///
/// Fails if the real update, generation metadata or module load does not
/// match, retaining the disposable copies for diagnosis.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let [disk, vars] = copy(paths, disk, vars, "kernel-live")?;
    let mut machine = start(paths, accel, &disk, &vars, "kernel-live.log", None)?;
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
    success(
        &mut machine,
        &format!("grep -Fq '{MODULE}:' /usr/lib/modules/{OLD_RELEASE}/modules.dep"),
    )?;
    check_loaded(&mut machine, false)?;
    success(&mut machine, "modprobe dummy")?;
    check_loaded(&mut machine, true)?;
    eprintln!("laft-vmtest: ok: loaded dummy through the carried module tree on {OLD_RELEASE}");
    power_off(&mut machine)?;
    drop(machine);
    remove([disk, vars])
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
