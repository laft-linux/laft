//! Reading and changing an installed disk from the installer kernel.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use laft_core::BootState;

use crate::cpio::{Archive, Kind};
use crate::installer::Image;
use crate::qemu::{Accel, Boot, Machine};
use crate::{Paths, Result, fail};

const DONE: &str = "laft-vmtest: offline disk finished with status ";

const INIT: &str = r#"#!/bin/busybox sh
. /setup
emit() {
  printf 'laft-vmtest: begin %s\n' "$1" &&
  od -v -An -tx1 "$2" &&
  printf 'laft-vmtest: end %s\n' "$1"
}
read_disk() {
  mount -t vfat -o ro /dev/vda1 /mnt || return
  emit menu /mnt/limine.conf
  result=$?
  umount /mnt || return
  [ "$result" -eq 0 ] || return

  mount -t ext4 -o ro,noload /dev/vda2 /mnt || return
  emit history /mnt/laft/state/boot.json
  result=$?
  umount /mnt || return
  return "$result"
}
write_menu() {
  mount -t vfat /dev/vda1 /mnt || return
  temp=$(mktemp /mnt/.menu.XXXXXX) &&
  cp /menu.next "$temp" &&
  sync &&
  mv -f "$temp" /mnt/limine.conf
  result=$?
  umount /mnt || return
  return "$result"
}
if [ -f /menu.next ]; then
  write_menu
else
  read_disk
fi
result=$?
sync || result=1
printf 'laft-vmtest: offline disk finished with status %s\n' "$result"
poweroff -f
"#;

/// A disposable disk opened by the installer kernel instead of its own bootloader.
pub(crate) struct Disk<'a> {
    paths: &'a Paths,
    accel: Accel,
    path: &'a Path,
    installer: &'a Image,
}

impl<'a> Disk<'a> {
    /// Uses the same kernel and storage drivers as `installer`.
    pub(crate) fn new(
        paths: &'a Paths,
        accel: Accel,
        path: &'a Path,
        installer: &'a Image,
    ) -> Self {
        Self {
            paths,
            accel,
            path,
            installer,
        }
    }

    /// Reads the ESP menu and the root's boot history from read-only mounts.
    ///
    /// # Errors
    ///
    /// Fails if the VM cannot read the files or the returned data is invalid.
    pub(crate) fn read(&self) -> Result<(String, BootState)> {
        let output = self.run("offline-read", None)?;
        let menu = String::from_utf8(decode(&output, "menu")?)
            .map_err(|e| fail(format!("offline limine.conf: {e}")))?;
        let state = BootState::parse(&decode(&output, "history")?)
            .map_err(|e| fail(format!("offline boot.json: {e}")))?;
        Ok((menu, state))
    }

    /// Replaces `limine.conf` at the root of the ESP and unmounts it.
    ///
    /// # Errors
    ///
    /// Fails if the VM cannot write or unmount the ESP or power off cleanly.
    pub(crate) fn write_menu(&self, menu: &str) -> Result<()> {
        self.run("offline-write", Some(menu)).map(|_| ())
    }

    /// Puts `parameter` in front of the kernel command line of the first
    /// menu entry in `menu`, and replaces the menu on the ESP with the
    /// result.
    ///
    /// # Errors
    ///
    /// Fails if `menu` has no kernel command line to edit, or if the ESP
    /// cannot be written or unmounted.
    pub(crate) fn write_menu_with_parameter(&self, menu: &str, parameter: &str) -> Result<()> {
        let edited = menu.replacen(
            "\n    cmdline: ",
            &format!("\n    cmdline: {parameter} "),
            1,
        );
        if edited == menu {
            return Err(fail("offline limine.conf lacks the kernel command line"));
        }
        self.write_menu(&edited)
    }

    fn run(&self, name: &str, menu: Option<&str>) -> Result<String> {
        // A second newc archive supplies rdinit and its input without letting
        // menu text become shell input or running the installer's usual init.
        let mut extra = Archive::default();
        extra.add("offline-init", 0o755, Kind::File(INIT.as_bytes().to_vec()));
        if let Some(menu) = menu {
            extra.add("menu.next", 0o644, Kind::File(menu.as_bytes().to_vec()));
        }
        self.run_initrd(name, extra)
    }

    /// Runs the installer kernel with an appended archive containing `/offline-init`.
    ///
    /// # Errors
    ///
    /// Fails if the archive cannot be written or the guest does not emit
    /// a successful offline status and power off.
    pub(crate) fn run_initrd(&self, name: &str, extra: Archive) -> Result<String> {
        let initrd = self.paths.work.join(format!("{name}.cpio"));
        fs::copy(&self.installer.initrd, &initrd)
            .and_then(|_| OpenOptions::new().append(true).open(&initrd))
            .and_then(|mut file| file.write_all(&extra.finish()))
            .map_err(|e| fail(format!("{}: {e}", initrd.display())))?;
        let boot = Boot::Kernel {
            kernel: self.installer.kernel.clone(),
            initrd: initrd.clone(),
            cmdline: "console=ttyS0 panic=-1 quiet rdinit=/offline-init".into(),
        };
        let log = self.paths.work.join(format!("{name}.log"));
        let mut machine = Machine::start(
            self.accel,
            &boot,
            self.path,
            &log,
            Duration::from_secs(120 * u64::from(self.accel.slowdown())),
            None,
            None,
        )?;
        let status = machine.wait()?;
        let output = machine.transcript();
        let result = reported(&output);
        if !status.success() || result != Some("0") {
            return Err(fail(format!(
                "{name}: guest status {result:?}, QEMU {status}, see {}",
                log.display()
            )));
        }
        fs::remove_file(&initrd).map_err(|e| fail(format!("{}: {e}", initrd.display())))?;
        Ok(output)
    }
}

/// The status the offline init reported, or `None` when it did not. The
/// status can share its line with the last message of the firmware, which
/// can end without a newline.
fn reported(output: &str) -> Option<&str> {
    output
        .lines()
        .find_map(|line| line.split_once(DONE).map(|(_, status)| status))
}

fn decode(output: &str, name: &str) -> Result<Vec<u8>> {
    let (_, data) = output
        .split_once(&format!("laft-vmtest: begin {name}\r\n"))
        .ok_or_else(|| fail(format!("offline disk did not report {name}")))?;
    let (hex, _) = data
        .split_once(&format!("laft-vmtest: end {name}\r\n"))
        .ok_or_else(|| fail(format!("offline disk did not finish reporting {name}")))?;
    hex.split_ascii_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).map_err(|e| fail(format!("offline {name}: {e}"))))
        .collect()
}

#[cfg(test)]
#[path = "offline_tests.rs"]
mod tests;
