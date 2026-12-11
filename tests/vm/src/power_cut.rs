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
        let transcript = machine.transcript();
        for marker in [r#""event":"result""#, r#""event":"error""#, "@@apply-exit="] {
            check_absent(
                "apply did not finish before the power cut",
                &transcript,
                marker,
            )?;
        }
        drop(machine);
        recover(paths, accel, &copied, &format!("{name}-boot.log"), None)?;
        remove(copied)?;
    }
    eprintln!("laft-vmtest: {count}/{count} interrupted installs booted");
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

fn copy(paths: &Paths, disk: &Path, vars: &Path, name: &str) -> Result<[PathBuf; 2]> {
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

fn remove(copied: [PathBuf; 2]) -> Result<()> {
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
