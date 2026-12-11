//! Interrupting the EFI system partition writer on a disposable disk.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::cpio::{Archive, Kind};
use crate::installer::Image;
use crate::offline::Disk;
use crate::power_cut::{copy, remove};
use crate::qemu::Accel;
use crate::{Paths, Result, check, fail, login, power_off, shell, start};

const CUTS: [(&str, u64); 12] = [
    ("checked", 1),
    ("swept", 1),
    ("kernel", 1),
    ("initramfs", 1),
    ("loader", 1),
    ("trial", 1),
    ("index", 1),
    ("menu-temp", 1),
    ("menu-renamed", 2),
    ("menu-synced", 2),
    ("prune", 2),
    ("pruned", 2),
];

/// Runs the ESP writer at each checkpoint, then boots the resulting disk
/// with no menu input or repair. Exercises the old and new defaults in
/// separate control boots first.
///
/// # Errors
///
/// Fails if the fixture cannot be prepared, an interruption misses its
/// checkpoint, or the firmware does not boot the expected generation.
/// A failed copy remains available for diagnosis.
pub(crate) fn boots(
    paths: &Paths,
    accel: Accel,
    disk: &Path,
    vars: &Path,
    installer: &Image,
) -> Result<()> {
    let writer = build_writer(paths)?;
    let [seed_disk, seed_vars] = copy(paths, disk, vars, "esp-interrupt-seed")?;
    let stage = exercise(paths, accel, &seed_disk, installer, &writer, "stage")?;
    check(
        "generation 2 was staged without the real ESP",
        &stage,
        "laft-vmtest: staged generation 2 default",
    )?;
    let [old_disk, old_vars] = copy(paths, &seed_disk, &seed_vars, "esp-interrupt-old")?;
    boot(paths, accel, &old_disk, &old_vars, "old", 1)?;
    remove([old_disk, old_vars])?;

    for (point, generation) in std::iter::once(("complete", 2)).chain(CUTS) {
        let [disk, vars] = copy(
            paths,
            &seed_disk,
            &seed_vars,
            &format!("esp-interrupt-{point}"),
        )?;
        let output = exercise(paths, accel, &disk, installer, &writer, point)?;
        let result = if point == "complete" {
            "laft-vmtest: ESP writer completed".to_owned()
        } else {
            format!("laft-vmtest: killed ESP writer at {point}")
        };
        if !output.lines().any(|line| line == result) {
            return Err(fail(format!("the ESP writer did not report {result:?}")));
        }
        boot(paths, accel, &disk, &vars, point, generation)?;
        remove([disk, vars])?;
    }
    remove([seed_disk, seed_vars])
}

fn build_writer(paths: &Paths) -> Result<Vec<u8>> {
    let workspace = paths
        .source
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| fail("tests/vm is not inside a workspace"))?;
    let output = Command::new("cargo")
        .current_dir(workspace)
        .args([
            "test",
            "--release",
            "--locked",
            "-p",
            "laft-activate",
            "--lib",
            "--target",
            "x86_64-unknown-linux-musl",
            "--no-run",
            "--message-format=json",
        ])
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| fail(format!("building the ESP writer fixture: {e}")))?;
    let events = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        return Err(fail(format!(
            "building the ESP writer fixture: {}\n{events}",
            output.status
        )));
    }
    let artifacts: Vec<Value> = events
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| {
            event["reason"] == "compiler-artifact"
                && event["target"]["name"] == "laft_activate"
                && event["profile"]["test"] == true
        })
        .collect();
    let [artifact] = artifacts.as_slice() else {
        return Err(fail("expected one static laft-activate test executable"));
    };
    let path = artifact["executable"]
        .as_str()
        .ok_or_else(|| fail("Cargo did not report the writer fixture executable"))?;
    fs::read(path).map_err(|e| fail(format!("reading the writer fixture: {e}")))
}

fn exercise(
    paths: &Paths,
    accel: Accel,
    disk: &Path,
    installer: &Image,
    writer: &[u8],
    point: &str,
) -> Result<String> {
    let mut extra = Archive::default();
    extra.add(
        "offline-init",
        0o755,
        Kind::File(include_bytes!("../esp-interrupt-init.sh").to_vec()),
    );
    extra.add("esp-writer", 0o755, Kind::File(writer.to_vec()));
    extra.add("esp-case", 0o644, Kind::File(point.as_bytes().to_vec()));
    Disk::new(paths, accel, disk, installer)
        .run_initrd(&format!("esp-interrupt-{point}-write"), extra)
}

fn boot(
    paths: &Paths,
    accel: Accel,
    disk: &Path,
    vars: &Path,
    point: &str,
    generation: u64,
) -> Result<()> {
    let mut machine = start(
        paths,
        accel,
        disk,
        vars,
        &format!("esp-interrupt-{point}-boot.log"),
        None,
    )?;
    machine.expect("Limine chooses the saved default", "Booting automatically")?;
    machine.expect("Limine loads the kernel", "linux: Loading kernel")?;
    machine.expect(
        "the expected generation boots",
        &format!("laft-boot: switching to generation {generation} on "),
    )?;
    login(&mut machine)?;
    let cmdline = shell(&mut machine, "cat /proc/cmdline")?;
    if !cmdline
        .split_whitespace()
        .any(|word| word == format!("laft.gen={generation}"))
    {
        return Err(fail(format!(
            "{point}: unexpected command line {cmdline:?}"
        )));
    }
    let links = shell(
        &mut machine,
        "readlink -f /run/laft/booted; readlink -f /run/laft/system",
    )?;
    let target = format!("/run/laft/mounts/{generation}");
    if !links.trim().lines().eq([&target, &target]) {
        return Err(fail(format!(
            "{point}: unexpected generation links {links:?}"
        )));
    }
    power_off(&mut machine)
}
