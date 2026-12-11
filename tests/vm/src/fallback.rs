//! Exhausting a boot trial and recovering with the already loaded kernel.

use std::fs;
use std::path::Path;

use laft_core::{BootState, BootTrial};
use serde_json::Value;

use crate::qemu::{Accel, Machine};
use crate::{Paths, Result, check, check_absent, fail, login, power_off, shell, start};

/// Stages a failing generation on a copy, runs its three permitted boots,
/// and verifies that the fourth boot continues into the previous generation.
///
/// # Errors
///
/// Fails if the trial, any of the expected exits, or the fallback boot does
/// not match. The disk and firmware copies are kept on failure.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let trial_disk = paths.work.join("fallback.img");
    let trial_vars = paths.work.join("fallback-vars.fd");
    for (from, to) in [(disk, &trial_disk), (vars, &trial_vars)] {
        let _ = fs::remove_file(to);
        fs::copy(from, to).map_err(|e| fail(format!("copying {}: {e}", from.display())))?;
    }

    let mut machine = start(
        paths,
        accel,
        &trial_disk,
        &trial_vars,
        "fallback-stage.log",
        None,
    )?;
    stage(&mut machine)?;
    power_off(&mut machine)?;
    drop(machine);

    for attempt in 1..=3 {
        let mut machine = start(
            paths,
            accel,
            &trial_disk,
            &trial_vars,
            &format!("fallback-attempt-{attempt}.log"),
            None,
        )?;
        machine.expect(
            "generation 2 starts its trial boot",
            "laft-boot: switching to generation 2 on ",
        )?;
        machine.expect(
            "PID 1 exits with status 1",
            "Attempted to kill init! exitcode=0x00000100",
        )?;
        let status = machine.wait()?;
        if !status.success() {
            return Err(fail(format!(
                "trial boot {attempt}: QEMU exited with {status}"
            )));
        }
    }

    let mut machine = start(
        paths,
        accel,
        &trial_disk,
        &trial_vars,
        "fallback-recovered.log",
        None,
    )?;
    machine.expect(
        "the boot continues into generation 1",
        "laft-boot: switching to generation 1 on ",
    )?;
    login(&mut machine)?;
    let log = shell(&mut machine, "cat /run/laft/boot.log")?;
    check(
        "the fourth boot falls back in place",
        &log,
        "generation 2 failed 3 boots; continuing with generation 1",
    )?;
    let cmdline = shell(&mut machine, "cat /proc/cmdline")?;
    if !cmdline.split_whitespace().any(|word| word == "laft.gen=2") {
        return Err(fail(format!(
            "expected the original trial command line, got {cmdline:?}"
        )));
    }
    let booted = shell(&mut machine, "readlink -f /run/laft/booted")?;
    if booted.trim() != "/run/laft/mounts/1" {
        return Err(fail(format!(
            "expected to boot generation 1, got {booted:?}"
        )));
    }
    power_off(&mut machine)?;
    check_absent(
        "the fourth boot never switches to the failed generation",
        &machine.transcript(),
        "laft-boot: switching to generation 2 on ",
    )?;
    for file in [trial_disk, trial_vars] {
        fs::remove_file(&file).map_err(|e| fail(format!("removing {}: {e}", file.display())))?;
    }
    Ok(())
}

fn stage(machine: &mut Machine) -> Result<()> {
    login(machine)?;
    let applied = shell(
        machine,
        r#"sed -i 's/"laft.debug"/"laft.debug", "panic=-1"/' /etc/laft/system.stav && laft apply --boot --yes; echo "apply-status=$?""#,
    )?;
    check(
        "the next boot default is staged",
        &applied,
        "apply-status=0",
    )?;
    let history = shell(machine, "cat /laft/state/boot.json")?;
    let history = BootState::parse(history.trim().as_bytes())
        .map_err(|e| fail(format!("reading boot history after apply: {e}")))?;
    if history.last_good != Some(1)
        || history.trial
            != Some(BootTrial {
                generation: 2,
                tries_left: 3,
            })
    {
        return Err(fail(format!(
            "expected generation 2 on trial after generation 1, got {history:?}"
        )));
    }
    let good = boot_record(machine, 1)?;
    let trial = boot_record(machine, 2)?;
    for field in ["kernel_id", "initramfs"] {
        if good[field].as_str().is_none() || good[field] != trial[field] {
            return Err(fail(format!("the generations do not share {field}")));
        }
    }

    // An override in the kernel command line would also run after in-place fallback.
    let init = shell(
        machine,
        r#"unshare -m /usr/bin/sh -ec 'mount --make-rprivate /; mount -o remount,bind,rw,nosuid,nodev /laft; cd /laft/gens/2; test -x usr/bin/false; grep -Fq "\"exec\":[\"/usr/bin/runit\"]" gen.json; chmod u+w .; sed "s|\"exec\":\[\"/usr/bin/runit\"\]|\"exec\":[\"/usr/bin/false\"]|" gen.json > .false-init; grep -Fq "\"exec\":[\"/usr/bin/false\"]" .false-init; chmod 444 .false-init; sync; mv .false-init gen.json; chmod u-w .; sync'; echo "init-status=$?""#,
    )?;
    check(
        "only generation 2 has a failing PID 1",
        &init,
        "init-status=0",
    )
}

fn boot_record(machine: &mut Machine, generation: u64) -> Result<Value> {
    let record = shell(
        machine,
        &format!("cat /laft/gens/{generation}/boot/boot.json"),
    )?;
    serde_json::from_str(&record).map_err(|e| {
        fail(format!(
            "reading generation {generation}'s boot record: {e}"
        ))
    })
}
