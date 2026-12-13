//! What a booted system keeps: the kernel settings of the base part after
//! the boot, an unmanaged file of `/etc` in the face of an apply that
//! manages it, and a program of a generation through the collection of
//! that generation.

use std::path::Path;

use crate::qemu::{Accel, Machine};
use crate::{Paths, Result, check, fail, login, power_off, shell, start};

/// The kernel settings of the base part and the value the kernel shows
/// for each after the boot, in the order of its table.
const SYSCTL: [(&str, &str); 22] = [
    ("kernel.kptr_restrict", "1"),
    ("kernel.dmesg_restrict", "1"),
    ("kernel.yama.ptrace_scope", "1"),
    ("kernel.unprivileged_bpf_disabled", "1"),
    ("net.core.bpf_jit_harden", "2"),
    ("kernel.perf_event_paranoid", "2"),
    ("kernel.sysrq", "176"),
    ("dev.tty.ldisc_autoload", "0"),
    ("fs.protected_symlinks", "1"),
    ("fs.protected_hardlinks", "1"),
    ("fs.protected_fifos", "2"),
    ("fs.protected_regular", "2"),
    ("fs.suid_dumpable", "0"),
    ("net.ipv4.ping_group_range", "0\t2147483647"),
    ("net.ipv4.tcp_syncookies", "1"),
    ("net.ipv4.conf.all.accept_redirects", "0"),
    ("net.ipv4.conf.default.accept_redirects", "0"),
    ("net.ipv6.conf.all.accept_redirects", "0"),
    ("net.ipv6.conf.default.accept_redirects", "0"),
    ("net.ipv4.conf.all.send_redirects", "0"),
    ("net.ipv4.conf.all.accept_source_route", "0"),
    ("net.ipv4.conf.all.rp_filter", "2"),
];

/// The file entry that makes a generation manage `/etc/resolv.conf`.
const MANAGED: [&str; 3] = [
    "  file \"/etc/resolv.conf\" {",
    "    text = \"nameserver 127.0.0.1\"",
    "  }",
];

/// The active and the booted generation, the resolver file, and the
/// generation the boot menu boots by default.
const STATE: &str = "readlink /run/laft/system; readlink /run/laft/booted; \
     cat /etc/resolv.conf; \
     laft --json boot list | tr '}' '\\n' | grep '\"default\":true' | grep -o '\"generation\":[0-9]*'";

/// Starts the program from the active generation, records its process id
/// and the number of that generation, waits until it mapped the file of
/// its package, and names where the mapping leads. An empty record of the
/// generation proves nothing.
const START: &str = "/usr/bin/sleeper 600 >/dev/null 2>&1 & echo $! > /tmp/sleeper.pid; \
     g=$(readlink /run/laft/system); echo \"${g##*/}\" > /tmp/sleeper.generation; \
     i=0; p=$(cat /tmp/sleeper.pid); \
     while ! grep -q sleeper.txt /proc/$p/maps 2>/dev/null && [ \"$i\" -lt 100 ]; do sleep 0.1; i=$((i+1)); done; \
     grep -q sleeper.txt /proc/$p/maps && echo sleeper-mapped; \
     n=$(cat /tmp/sleeper.generation); test -n \"$n\" \
     && grep -qF \"/$n/usr/lib/sleeper.txt\" /proc/$p/maps && echo mapped-from-generation";

/// The command that records the entry of the program's package in the
/// store and prints it.
const STORED: &str = "ls -d /laft/store/*-sleeper-* > /tmp/sleeper.store; cat /tmp/sleeper.store";

/// Reports on the program after the collection: whether it runs, its
/// program and the file it mapped as the kernel names them, and the text
/// of that file, read through the mapping.
const RUNNING: &str = "p=$(cat /tmp/sleeper.pid); kill -0 $p && echo process-alive; \
     awk '$(NF-1) ~ /sleeper/ {print $(NF-1), $NF}' /proc/$p/maps | sort -u; \
     r=$(awk '$NF == \"(deleted)\" && $(NF-1) ~ /\\/usr\\/lib\\/sleeper\\.txt$/ {print $1; exit}' /proc/$p/maps); \
     cat /proc/$p/map_files/$r";

/// Collects with a policy that keeps only the active generation beside the
/// booted one, and requires that the plan deletes the generation the
/// program started from and its package, and that the directories of both
/// are gone. An empty record proves nothing.
const COLLECT: &str = "laft gc --keep-generations 1 --keep-days 0 --explain > /tmp/plan; echo \"gc-status=$?\"; \
     n=$(cat /tmp/sleeper.generation); \
     test -n \"$n\" && grep -qF \"deleted  gen $n \" /tmp/plan && echo generation-collected; \
     grep -qF 'deleted  sleeper ' /tmp/plan && echo package-collected; \
     test -n \"$n\" && test ! -e /laft/gens/$n && echo generation-gone; \
     s=$(cat /tmp/sleeper.store); test -n \"$s\" && test ! -e \"$s\" && echo package-gone";

/// Starts the installed system and checks what it keeps. Every kernel
/// setting of the base part reads back from the kernel as listed. An
/// unmanaged `/etc/resolv.conf` that root wrote stops an apply whose
/// generation manages it with status 6, and leaves the active and the
/// booted generation, the boot default and the file as they were. The same
/// apply with `--adopt` succeeds: laft manages the file and keeps what root
/// wrote beside it. A program of a package maps a file of that package and
/// keeps running with the file readable after an apply removed the
/// package and a collection deleted the generation it started from and
/// the package itself.
///
/// # Errors
///
/// Fails when a boot or a console check fails. The console log
/// `keeps.log` stays for diagnosis.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let mut machine = start(paths, accel, disk, vars, "keeps.log", None)?;
    login(&mut machine)?;
    hardening(&mut machine)?;
    unmanaged(&mut machine)?;
    survives(&mut machine)?;
    power_off(&mut machine)
}

/// Requires that every kernel setting of the base part reads back from
/// the kernel with the value the base part gives it.
fn hardening(machine: &mut Machine) -> Result<()> {
    let read = shell(machine, &settings())?;
    check(
        "every kernel setting of the base part reads back as listed",
        &read,
        &listed(),
    )
}

/// Requires that an unmanaged `/etc/resolv.conf` stops an apply whose
/// generation manages it with status 6 and changes nothing that runs, and
/// that `--adopt` moves it aside and lets laft manage the file.
fn unmanaged(machine: &mut Machine) -> Result<()> {
    let written = shell(
        machine,
        "echo 'nameserver 192.0.2.1' > /etc/resolv.conf; cat /etc/resolv.conf",
    )?;
    check(
        "root writes a resolver file into /etc",
        &written,
        "\r\nnameserver 192.0.2.1\r\n",
    )?;
    let before = shell(machine, STATE)?;
    check(
        "the booted generation is active and the boot default",
        &before,
        "\r\nmounts/1\r\nmounts/1\r\nnameserver 192.0.2.1\r\n\"generation\":1\r\n",
    )?;
    let refused = shell(machine, &applies(""))?;
    check(
        "the apply that manages the file stops with status 6",
        &refused,
        "error: 1 path in /etc is not managed by laft\r\n  /etc/resolv.conf exists and is not managed by laft\r\n  hint: run `laft apply --adopt /etc/resolv.conf` to move it aside as /etc/resolv.conf.laft-orig\r\napply-status=6\r\n",
    )?;
    let after = shell(machine, STATE)?;
    if before.trim() != after.trim() {
        return Err(fail(format!(
            "the refused apply changed the system:\nbefore: {before}\nafter: {after}"
        )));
    }
    eprintln!(
        "laft-vmtest: ok: the active and the booted generation, the boot default and the file are unchanged"
    );
    let adopted = shell(machine, &applies("--adopt /etc/resolv.conf"))?;
    check(
        "the apply with --adopt succeeds",
        &adopted,
        "apply-status=0\r\n",
    )?;
    let files = shell(
        machine,
        "readlink /etc/resolv.conf; printf '%s\\n' \"$(cat /etc/resolv.conf)\"; \
         cat /etc/resolv.conf.laft-orig",
    )?;
    check(
        "laft manages the file and keeps what root wrote beside it",
        &files,
        "/etc/static/resolv.conf\r\nnameserver 127.0.0.1\r\nnameserver 192.0.2.1\r\n",
    )
}

/// Requires that a program keeps running with the file it mapped readable
/// after a collection deleted the generation it started from and the
/// package that holds both.
fn survives(machine: &mut Machine) -> Result<()> {
    let added = shell(machine, &packages(true))?;
    check(
        "the apply that adds the package puts it into the system",
        &added,
        "+ sleeper:static  1.0-r1\r\n",
    )?;
    check(
        "the apply that adds the package ends with status 0",
        &added,
        "apply-status=0\r\n",
    )?;
    let started = shell(machine, START)?;
    check(
        "the program maps the file of its package from the active generation",
        &started,
        "sleeper-mapped\r\nmapped-from-generation\r\n",
    )?;
    let stored = shell(machine, STORED)?;
    check(
        "the package is in the store",
        &stored,
        "-sleeper-1.0+static\r\n",
    )?;
    let removed = shell(machine, &packages(false))?;
    check(
        "the apply that removes the package takes it out of the system",
        &removed,
        "- sleeper:static  1.0-r1\r\n",
    )?;
    check(
        "the apply that removes the package ends with status 0",
        &removed,
        "apply-status=0\r\n",
    )?;
    let collected = shell(machine, COLLECT)?;
    check(
        "garbage collection deletes the generation the program started from and its package",
        &collected,
        "generation-collected\r\npackage-collected\r\n",
    )?;
    check(
        "the directory of that generation is gone",
        &collected,
        "generation-gone\r\n",
    )?;
    check(
        "the directory of the package in the store is gone",
        &collected,
        "package-gone\r\n",
    )?;
    check("the collection succeeds", &collected, "gc-status=0\r\n")?;
    let running = shell(machine, RUNNING)?;
    check("the program keeps running", &running, "process-alive\r\n")?;
    check(
        "the kernel names its program and the file it mapped as deleted",
        &running,
        "usr/bin/sleeper (deleted)\r\n/usr/lib/sleeper.txt (deleted)\r\n",
    )?;
    check(
        "the mapped file still reads its text through the mapping",
        &running,
        "laft-vmtest: sleeper library\r\n",
    )?;
    shell(machine, "kill $(cat /tmp/sleeper.pid)")?;
    Ok(())
}

/// The command that prints every kernel setting of the base part with the
/// value the kernel holds for it.
fn settings() -> String {
    let keys: Vec<&str> = SYSCTL.iter().map(|(key, _)| *key).collect();
    format!(
        "for k in {}; do printf '%s=' \"$k\"; cat \"/proc/sys/$(echo \"$k\" | tr . /)\"; done",
        keys.join(" ")
    )
}

/// The listing of [`settings`] when every kernel setting holds the value
/// the base part gives it.
fn listed() -> String {
    SYSCTL
        .iter()
        .map(|(key, value)| format!("{key}={value}\r\n"))
        .collect()
}

/// The command that applies the configuration with the file entry that
/// manages `/etc/resolv.conf`. A configuration without the entry gets it
/// appended, one with it stays as it is, so that a second call leaves the
/// entry in it once. `option` is added to `laft apply`.
fn applies(option: &str) -> String {
    let lines: Vec<String> = MANAGED
        .iter()
        .chain([&"}"])
        .map(|line| format!("'{line}'"))
        .collect();
    let option = if option.is_empty() {
        String::new()
    } else {
        format!(" {option}")
    };
    format!(
        "grep -qF 'file \"/etc/resolv.conf\"' /etc/laft/system.stav \
         || {{ sed -i '$d' /etc/laft/system.stav && printf '%s\\n' {} >> /etc/laft/system.stav; }} && \
         laft apply --yes{option}; echo \"apply-status=$?\"",
        lines.join(" ")
    )
}

/// The command that puts the program into the packages of the system, or
/// takes it out again, and applies the result.
fn packages(program: bool) -> String {
    let edit = if program {
        "s/^  packages = \\[/  packages = [sleeper:static, /"
    } else {
        "s/^  packages = \\[sleeper:static, /  packages = [/"
    };
    format!("sed -i '{edit}' /etc/laft/system.stav && laft apply --yes; echo \"apply-status=$?\"")
}

#[cfg(test)]
#[path = "keeps_tests.rs"]
mod tests;
