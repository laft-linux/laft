//! Completing boot trials and recovering from failed ones.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use laft_core::{BootEventKind, BootState, BootTrial};
use serde_json::Value;

use crate::qemu::{Accel, Boot, Machine};
use crate::{Paths, Result, check, check_absent, fail, login, power_off, shell, start};

/// Stages a failing generation on a copy, runs its three permitted boots,
/// and verifies that the next boot recovers to the previous generation.
/// With `reboot`, the trial instead uses a different kernel and must reboot.
///
/// # Errors
///
/// Fails if the trial, any of the expected exits, or the fallback boot does
/// not match. The disk and firmware copies are kept on failure.
pub(crate) fn boots(
    paths: &Paths,
    accel: Accel,
    disk: &Path,
    vars: &Path,
    reboot: bool,
) -> Result<()> {
    let [trial_disk, trial_vars] = copy_boot(paths, disk, vars, "fallback")?;

    let mut machine = start(
        paths,
        accel,
        &trial_disk,
        &trial_vars,
        "fallback-stage.log",
        None,
    )?;
    let [good, trial] = stage_failure(&mut machine, reboot)?;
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
        expect_kernel(&mut machine, &trial)?;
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

    let mut machine = Machine::start(
        accel,
        &Boot::Uefi {
            vars: trial_vars.clone(),
            allow_reboot: reboot,
            direct_disk: false,
        },
        &trial_disk,
        &paths.work.join("fallback-recovered.log"),
        Duration::from_secs(240 * u64::from(accel.slowdown())),
        None,
        None,
    )?;
    expect_kernel(&mut machine, &trial)?;
    if reboot {
        machine.expect(
            "the guest returns to the boot menu",
            "Booting automatically",
        )?;
        expect_kernel(&mut machine, &good)?;
    }
    machine.expect(
        "the boot continues into generation 1",
        "laft-boot: switching to generation 1 on ",
    )?;
    login(&mut machine)?;
    if reboot {
        menu_default(&mut machine, "2")?;
    } else {
        let log = shell(&mut machine, "cat /run/laft/boot.log")?;
        check(
            "the fourth boot falls back in place",
            &log,
            "generation 2 failed 3 boots; continuing with generation 1",
        )?;
    }
    let cmdline = shell(&mut machine, "cat /proc/cmdline")?;
    let expected = if reboot { "laft.gen=1" } else { "laft.gen=2" };
    if !cmdline.split_whitespace().any(|word| word == expected) {
        return Err(fail(format!(
            "expected {expected} on the command line, got {cmdline:?}"
        )));
    }
    let release = shell(&mut machine, "uname -r")?;
    if Some(release.trim()) != good["kernel_release"].as_str() {
        return Err(fail(format!(
            "the recovered kernel has unexpected release {release:?}"
        )));
    }
    let booted = shell(&mut machine, "readlink -f /run/laft/booted")?;
    if booted.trim() != "/run/laft/mounts/1" {
        return Err(fail(format!(
            "expected to boot generation 1, got {booted:?}"
        )));
    }
    history_and_notice(&mut machine)?;
    power_off(&mut machine)?;
    check_absent(
        "the fourth boot never switches to the failed generation",
        &machine.transcript(),
        "laft-boot: switching to generation 2 on ",
    )?;
    check_absent(
        "the recovery boot does not panic",
        &machine.transcript(),
        "Attempted to kill init!",
    )?;
    drop(machine);
    let mut machine = start(
        paths,
        accel,
        &trial_disk,
        &trial_vars,
        "fallback-next-boot.log",
        None,
    )?;
    expect_kernel(&mut machine, &good)?;
    machine.expect(
        "the saved default boots generation 1",
        "laft-boot: switching to generation 1 on ",
    )?;
    login(&mut machine)?;
    let repeat = shell(
        &mut machine,
        "laft --no-pager gens list; echo gens-status=$?",
    )?;
    check("the query still succeeds", &repeat, "gens-status=0")?;
    check_absent(
        "the acknowledged notice does not repeat after reboot",
        &repeat,
        "The machine fell back",
    )?;
    power_off(&mut machine)?;
    drop(machine);
    remove_boot([trial_disk, trial_vars])
}

/// Verifies that the boot-complete service marks a new trial good.
///
/// # Errors
///
/// Fails if staging, the trial boot, its history, or shutdown fails. The
/// disk and firmware copies are kept on failure.
pub(crate) fn boot_good(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let [disk, vars] = copy_boot(paths, disk, vars, "boot-good")?;
    let mut machine = start(paths, accel, &disk, &vars, "boot-good-stage.log", None)?;
    login(&mut machine)?;
    stage_trial(
        &mut machine,
        r#"sed -i 's/"laft.debug"/"laft.debug", "loglevel=4"/' /etc/laft/system.stav"#,
    )?;
    power_off(&mut machine)?;
    drop(machine);

    let mut machine = start(paths, accel, &disk, &vars, "boot-good.log", None)?;
    machine.expect(
        "generation 2 starts its trial boot",
        "laft-boot: switching to generation 2 on ",
    )?;
    login(&mut machine)?;
    // The note may come before the login prompt because the services run concurrently.
    let marker = "generation 2 booted completely";
    if !machine.transcript().contains(marker) {
        machine.expect("boot-complete marks generation 2 good", marker)?;
    }
    let booted = shell(&mut machine, "readlink -f /run/laft/booted")?;
    if booted.trim() != "/run/laft/mounts/2" {
        return Err(fail(format!(
            "expected to boot generation 2, got {booted:?}"
        )));
    }
    let history = boot_state(&mut machine)?;
    if history.last_good != Some(2)
        || !history.good.iter().copied().eq([1, 2])
        || history.trial.is_some()
        || !history.bad.is_empty()
        || !history.events.is_empty()
    {
        return Err(fail(format!("expected a completed trial, got {history:?}")));
    }
    eprintln!("laft-vmtest: ok: generation 2 is good and no longer on trial");
    power_off(&mut machine)?;
    drop(machine);
    remove_boot([disk, vars])
}

/// Copies the installed disk and its firmware variables to `name.img`
/// and `name-vars.fd` in the work directory.
///
/// # Errors
///
/// Fails when a copy cannot be made.
pub(crate) fn copy_boot(
    paths: &Paths,
    disk: &Path,
    vars: &Path,
    name: &str,
) -> Result<[PathBuf; 2]> {
    let trial_disk = paths.work.join(format!("{name}.img"));
    let trial_vars = paths.work.join(format!("{name}-vars.fd"));
    for (from, to) in [(disk, &trial_disk), (vars, &trial_vars)] {
        let _ = fs::remove_file(to);
        fs::copy(from, to).map_err(|e| fail(format!("copying {}: {e}", from.display())))?;
    }

    Ok([trial_disk, trial_vars])
}

/// Removes the copies that [`copy_boot`] made.
///
/// # Errors
///
/// Fails when a copy cannot be removed.
pub(crate) fn remove_boot(files: [PathBuf; 2]) -> Result<()> {
    for file in files {
        fs::remove_file(&file).map_err(|e| fail(format!("removing {}: {e}", file.display())))?;
    }
    Ok(())
}

fn history_and_notice(machine: &mut Machine) -> Result<()> {
    let before = shell(machine, "cat /laft/state/boot.json")?;
    let history = BootState::parse(before.trim().as_bytes())
        .map_err(|e| fail(format!("reading fallback history: {e}")))?;
    if !history.bad.iter().copied().eq([2])
        || !history.good.iter().copied().eq([1])
        || history.last_good != Some(1)
        || history.trial.is_some()
        || !matches!(history.events.as_slice(), [event] if event.kind == BootEventKind::Fallback && event.from == 2 && event.to == 1)
    {
        return Err(fail(format!("unexpected fallback history: {history:?}")));
    }
    let json = shell(machine, "laft --json gens list")?;
    let _: Value =
        serde_json::from_str(&json).map_err(|e| fail(format!("reading generations JSON: {e}")))?;
    let notice = shell(machine, "laft --no-pager gens list; echo gens-status=$?")?;
    check("the query succeeds", &notice, "gens-status=0")?;
    check(
        "the first human command reports fallback",
        &notice,
        "warning: generation 2 failed to boot. The machine fell back to generation 1.",
    )?;
    let after = shell(machine, "cat /laft/state/boot.json")?;
    if before.trim() != after.trim() {
        return Err(fail("reporting fallback changed boot history"));
    }
    Ok(())
}

fn stage_failure(machine: &mut Machine, reboot: bool) -> Result<[Value; 2]> {
    login(machine)?;
    let kernel = if reboot {
        "-e '/^  boot {$/a\\    kernel = linux-next'"
    } else {
        ""
    };
    stage_trial(
        machine,
        &format!(
            r#"sed -i {kernel} -e 's/"laft.debug"/"laft.debug", "panic=-1"/' /etc/laft/system.stav"#
        ),
    )?;
    let good = boot_record(machine, 1)?;
    let trial = boot_record(machine, 2)?;
    for field in ["kernel_id", "kernel_release", "initramfs"] {
        let (a, b) = (good[field].as_str(), trial[field].as_str());
        if a.is_none() || b.is_none() || (a != b) != reboot {
            return Err(fail(format!(
                "unexpected {field} for the two generations: {a:?}, {b:?}"
            )));
        }
    }
    if reboot {
        menu_default(machine, "1")?;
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
    )?;
    Ok([good, trial])
}

fn stage_trial(machine: &mut Machine, edit_config: &str) -> Result<()> {
    let applied = shell(
        machine,
        &format!(r#"{edit_config} && laft apply --boot --yes; echo "apply-status=$?""#),
    )?;
    if !applied.lines().any(|line| line == "apply-status=0") {
        return Err(fail(format!("could not stage a boot trial:\n{applied}")));
    }
    let history = boot_state(machine)?;
    if history.last_good != Some(1)
        || !history.good.iter().copied().eq([1])
        || history.trial
            != Some(BootTrial {
                generation: 2,
                tries_left: 3,
            })
        || !history.bad.is_empty()
        || !history.events.is_empty()
    {
        return Err(fail(format!(
            "expected generation 2 on trial after generation 1, got {history:?}"
        )));
    }
    eprintln!("laft-vmtest: ok: generation 2 has a fresh three-try trial");
    Ok(())
}

fn boot_state(machine: &mut Machine) -> Result<BootState> {
    let history = shell(machine, "cat /laft/state/boot.json")?;
    BootState::parse(history.trim().as_bytes())
        .map_err(|e| fail(format!("reading boot history: {e}")))
}

fn expect_kernel(machine: &mut Machine, record: &Value) -> Result<()> {
    let id = record["kernel_id"]
        .as_str()
        .ok_or_else(|| fail("boot record lacks a kernel id"))?;
    machine.expect(
        "Limine loads the expected kernel",
        &format!("linux: Loading kernel `boot():/laft/{id}.vmlinuz"),
    )
}

fn menu_default(machine: &mut Machine, entry: &str) -> Result<()> {
    let output = shell(machine, "grep '^default_entry:' /boot/limine.conf")?;
    if output.trim() != format!("default_entry: {entry}") {
        return Err(fail(format!(
            "expected boot menu default {entry}, got {output:?}"
        )));
    }
    Ok(())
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
