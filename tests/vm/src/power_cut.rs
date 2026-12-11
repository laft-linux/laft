//! Abruptly stopping a VM during a live update and booting its disk again.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use crate::qemu::{Accel, Boot, Machine};
use crate::{Paths, Result, check_absent, fail, login, power_off, run, shell};

const HOLD: &str = "laft-vmtest: power-cut service started";
const PLAN: &str = r#"{"event":"plan","plan":"#;
const APPLY: &str = "laft --json apply --yes --no-gc; echo @@apply-''exit=$?";

/// Runs a clean control and cuts power to independent copies of the same
/// known-good installation during live apply. Boots each interrupted copy.
///
/// # Errors
///
/// Fails if the control, interruption or recovery does not work. Keeps
/// the failing disk, firmware variables and serial logs for diagnosis.
pub(crate) fn boots(
    paths: &Paths,
    accel: Accel,
    disk: &Path,
    vars: &Path,
    count: u32,
) -> Result<()> {
    let copied = copy(paths, disk, vars, "power-cut-control")?;
    let mut machine = start(paths, accel, &copied, "power-cut-control-apply.log")?;
    prepare(&mut machine, false)?;
    let output = shell(&mut machine, APPLY)?;
    check_status("uninterrupted apply", &output, "@@apply-exit=0")?;
    check_generation(&mut machine, 1, 2)?;
    power_off(&mut machine)?;
    drop(machine);
    recover(paths, accel, &copied, "power-cut-control-boot.log", Some(2))?;
    remove(copied)?;

    let mut random =
        File::open("/dev/urandom").map_err(|e| fail(format!("opening /dev/urandom: {e}")))?;
    for n in 1..=count {
        eprintln!("laft-vmtest: power cut {n}/{count}");
        let name = format!("power-cut-{n:03}");
        let copied = copy(paths, disk, vars, &name)?;
        let mut machine = start(paths, accel, &copied, &format!("{name}-apply.log"))?;
        prepare(&mut machine, true)?;
        machine.send(&format!("{APPLY}\r"))?;
        machine.expect("laft apply plans the update", PLAN)?;
        let (window, max_ms) = if n % 2 == 1 {
            ("after planning", 180)
        } else {
            machine.expect("the new service starts during live apply", HOLD)?;
            ("during live service reconciliation", 900)
        };
        let mut bytes = [0; 2];
        random
            .read_exact(&mut bytes)
            .map_err(|e| fail(format!("reading /dev/urandom: {e}")))?;
        let delay_ms = u64::from(u16::from_ne_bytes(bytes)) % max_ms * u64::from(accel.slowdown());
        eprintln!("laft-vmtest: cutting power {delay_ms} ms {window} (cache=none, {accel:?})");
        let start = Instant::now();
        thread::sleep(Duration::from_millis(delay_ms));
        machine.cut_power()?;
        eprintln!(
            "laft-vmtest: QEMU reaped after {} ms",
            start.elapsed().as_millis()
        );
        require_interrupted(&machine)?;
        drop(machine);
        recover(paths, accel, &copied, &format!("{name}-boot.log"), None)?;
        remove(copied)?;
    }
    eprintln!("laft-vmtest: {count}/{count} interrupted installs booted");
    Ok(())
}

fn require_interrupted(machine: &Machine) -> Result<()> {
    let transcript = machine.transcript();
    for marker in [r#""event":"result""#, r#""event":"error""#, "@@apply-exit="] {
        check_absent(
            "apply did not finish before the power cut",
            &transcript,
            marker,
        )?;
    }
    Ok(())
}

fn prepare(machine: &mut Machine, hold: bool) -> Result<()> {
    login(machine)?;
    let mut command = format!(
        r#"sed -i '$d' /etc/laft/system.stav && printf '%s\n' '  service vmtest-power-cut {{' '    exec = ["/usr/bin/sh", "-c", "echo {HOLD}; exec sleep 2147483647"]' '    ready = check(cmd = ["/usr/bin/test", "!", "-e", "/run/vmtest-power-cut"], timeout = 60)' '    log = console' '  }}' '}}' >> /etc/laft/system.stav"#
    );
    if hold {
        command.push_str(" && touch /run/vmtest-power-cut");
    }
    command.push_str(" && sync; echo prepare-status=$?");
    let output = shell(machine, &command)?;
    check_status("configuring the new service", &output, "prepare-status=0")
}

fn check_status(task: &str, output: &str, marker: &str) -> Result<()> {
    if !output.lines().any(|line| line == marker) {
        return Err(fail(format!("{task} failed:\n{output}")));
    }
    Ok(())
}

fn recover(
    paths: &Paths,
    accel: Accel,
    copied: &[PathBuf; 2],
    log: &str,
    require: Option<u32>,
) -> Result<()> {
    let mut machine = start(paths, accel, copied, log)?;
    machine.expect("Limine boots the disk", "linux: Loading kernel")?;
    login(&mut machine)?;
    if let Some(generation) = require {
        check_generation(&mut machine, generation, generation)?;
    } else {
        let output = links(&mut machine)?;
        match output.trim().lines().collect::<Vec<_>>().as_slice() {
            ["/run/laft/mounts/1", "/run/laft/mounts/1"] => {
                eprintln!("laft-vmtest: recovered generation 1")
            }
            ["/run/laft/mounts/2", "/run/laft/mounts/2"] => {
                eprintln!("laft-vmtest: recovered generation 2")
            }
            _ => {
                return Err(fail(format!(
                    "expected matching booted and active generations 1 or 2: {output:?}"
                )));
            }
        }
    }
    power_off(&mut machine)
}

fn links(machine: &mut Machine) -> Result<String> {
    shell(
        machine,
        "readlink -f /run/laft/booted; readlink -f /run/laft/system",
    )
}

fn check_generation(machine: &mut Machine, booted: u32, active: u32) -> Result<()> {
    let output = links(machine)?;
    if !output.trim().lines().eq([
        format!("/run/laft/mounts/{booted}"),
        format!("/run/laft/mounts/{active}"),
    ]) {
        return Err(fail(format!(
            "expected booted generation {booted} and active {active}, got {output:?}"
        )));
    }
    Ok(())
}

/// Copies a disk and firmware variables under a scenario-specific name.
///
/// # Errors
///
/// Fails if an existing copy cannot be replaced or a copy cannot be made.
pub(crate) fn copy(paths: &Paths, disk: &Path, vars: &Path, name: &str) -> Result<[PathBuf; 2]> {
    let dest = [
        paths.work.join(format!("{name}.img")),
        paths.work.join(format!("{name}-vars.fd")),
    ];
    for (from, to) in [disk, vars].into_iter().zip(&dest) {
        if to.exists() {
            fs::remove_file(to).map_err(|e| fail(format!("removing {}: {e}", to.display())))?;
        }
        run(Command::new("cp")
            .args(["--sparse=always", "--reflink=auto"])
            .arg(from)
            .arg(to))?;
    }
    Ok(dest)
}

/// Removes the disposable disk and firmware variables after a successful boot.
///
/// # Errors
///
/// Fails if either copy cannot be removed.
pub(crate) fn remove(copied: [PathBuf; 2]) -> Result<()> {
    for file in copied {
        fs::remove_file(&file).map_err(|e| fail(format!("removing {}: {e}", file.display())))?;
    }
    Ok(())
}

fn start(paths: &Paths, accel: Accel, copied: &[PathBuf; 2], log: &str) -> Result<Machine> {
    Machine::start(
        accel,
        &Boot::Uefi {
            vars: copied[1].clone(),
            allow_reboot: false,
            direct_disk: true,
        },
        &copied[0],
        &paths.work.join(log),
        Duration::from_secs(240 * u64::from(accel.slowdown())),
        None,
        None,
    )
}

const RECONCILED: &str = "laft-vmtest: kernel-fs sees reconciled generation 1";

/// Adds the probe to the installed generation's early boot graph.
///
/// # Errors
///
/// Fails if the configuration does not end with a system block.
pub(crate) fn add_early_probe(config: &mut String) -> Result<()> {
    let end = config.trim_end().len();
    if !config[..end].ends_with('}') {
        return Err(fail("the recovery fixture needs a system block"));
    }
    config.truncate(end - 1);
    config.push_str(include_str!("../post-switch-early.stav"));
    config.push_str("}\n");
    Ok(())
}

/// Interrupts a live apply after the new generation has replaced `/etc`,
/// then checks that boot reconciles `/etc` before `kernel-fs` runs.
///
/// # Errors
///
/// Fails if the live state, transaction, cut or recovered boot differs
/// from the expected state. Retains the interrupted disk on failure.
pub(crate) fn post_switch(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let copied = copy(paths, disk, vars, "post-switch-reset")?;
    let mut machine = start(paths, accel, &copied, "post-switch-apply.log")?;
    login(&mut machine)?;
    let config = include_str!("../post-switch-update.stav")
        .replace('\\', "\\\\")
        .replace('\'', "'\\''")
        .replace('\n', "\\n");
    let output = shell(
        &mut machine,
        &format!(
            "sed -i '$d' /etc/laft/system.stav && printf '%b' '{config}}}\\n' >> /etc/laft/system.stav && sync; echo prepare-status=$?"
        ),
    )?;
    check_status(
        "configuring the post-switch update",
        &output,
        "prepare-status=0",
    )?;
    machine.send(&format!("{APPLY}\r"))?;
    machine.expect("laft apply plans the update", PLAN)?;
    machine.expect(
        "the switched generation reports its journal",
        "@@post-switch\r\n",
    )?;
    let start_of_snapshot = machine.position();
    let end_marker = "@@end-switch\r\n";
    machine.expect("the journal snapshot is complete", end_marker)?;
    let snapshot = machine.printed(start_of_snapshot, machine.position() - end_marker.len());
    let (boot_id, txid) = switched_journal(&snapshot)?;
    machine.cut_power()?;
    require_interrupted(&machine)?;
    drop(machine);

    let mut machine = start(paths, accel, &copied, "post-switch-boot.log")?;
    machine.expect(
        "the saved default boots generation 1",
        "laft-boot: switching to generation 1 on ",
    )?;
    login(&mut machine)?;
    let transcript = machine.transcript();
    let recovery = format!(
        "recovered: transaction {txid} (apply) was interrupted while activating generation 2"
    );
    let outcome = "the machine rebooted, so generation 2 was not activated";
    let Some((_, early)) = transcript.split_once(&recovery) else {
        return Err(fail(format!("missing recovery of {txid} after the reset")));
    };
    if !early
        .split_once(outcome)
        .is_some_and(|(_, rest)| rest.contains(RECONCILED))
    {
        return Err(fail(
            "kernel-fs did not see the reconciled generation after recovery",
        ));
    }
    check_absent(
        "the early services succeeded",
        &transcript,
        "laft: early service",
    )?;
    let actual_boot_id = shell(&mut machine, "cat /proc/sys/kernel/random/boot_id")?;
    if actual_boot_id.trim().is_empty() || actual_boot_id.trim() == boot_id {
        return Err(fail("expected a different boot ID after resetting the VM"));
    }
    power_off(&mut machine)?;
    drop(machine);
    remove(copied)
}

fn switched_journal(snapshot: &str) -> Result<(&str, String)> {
    let (boot_id, record) = snapshot
        .split_once('\n')
        .ok_or_else(|| fail("missing journal record"))?;
    let boot_id = boot_id.trim();
    let journal: serde_json::Value = serde_json::from_str(record)
        .map_err(|e| fail(format!("reading the post-switch journal: {e}")))?;
    let (Some(txid), Some(steps), Some(finished)) = (
        journal["txid"].as_str().filter(|txid| !txid.is_empty()),
        journal["activation"].as_array(),
        journal["finished"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok()),
    ) else {
        return Err(fail(format!("incomplete activation journal: {journal}")));
    };
    if boot_id.is_empty()
        || journal["boot_id"] != boot_id
        || journal["command"] != "apply"
        || journal["previous"] != 1
        || journal["generation"] != 2
        || journal["state"] != "activating"
        || steps.get(finished).and_then(serde_json::Value::as_str) != Some("services")
        || !steps[..finished].iter().any(|step| step == "switch")
    {
        return Err(fail(format!(
            "cut would not interrupt the journal after switch: {journal}"
        )));
    }
    Ok((boot_id, txid.to_owned()))
}
