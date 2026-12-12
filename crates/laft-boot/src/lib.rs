//! `laft-boot`, the init of the Laft initramfs.
//!
//! It runs as PID 1 before the root filesystem is mounted. It mounts the
//! kernel filesystems, loads the configured kernel modules, waits for the
//! boot devices, unlocks LUKS devices, checks and mounts the root, chooses
//! and counts the generation to boot, mounts that generation, makes `/laft`
//! read-only and finally switches to the new root and executes the
//! generation's init. Every failure before the switch drops to an
//! emergency shell, after which the failed step is retried. A failed
//! switch reboots the machine.
//!
//! The configuration comes from `/laft-boot.json` in the initramfs and from
//! the `laft.*` parameters on the kernel command line.
//!
//! The boot counting decisions in [`counting`] and the reading of
//! generations in [`generation`] are public, so that tests of the crates
//! that write generations and boot state can check them against what
//! `laft-boot` does.

#![forbid(unsafe_code)]

mod boot;
mod cmdline;
mod config;
pub mod counting;
mod device;
mod files;
pub mod generation;
mod log;
mod options;
mod plan;
mod probe;
mod programs;
mod shell;

pub use log::console;

/// Runs the whole boot as PID 1 and executes the chosen generation's init.
/// It never returns, because PID 1 must not exit. A panic drops to the
/// emergency shell and then reboots the machine.
///
/// # Panics
///
/// With `laft.test.panic` on the kernel command line, right after the
/// command line is read. The hook turns this panic into the emergency shell
/// and a reboot like any other.
pub fn run() -> ! {
    std::panic::set_hook(Box::new(shell::on_panic));
    boot::run()
}
