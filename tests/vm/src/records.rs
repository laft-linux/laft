//! The records that `laft-enter` reads and keeps on a booted machine: a
//! view version out of step with the active generation, the environment
//! of the caller, records replaced as root, and garbage collection
//! against a running session.

use std::path::Path;

use crate::qemu::{Accel, Machine};
use crate::{Paths, Result, check, login, power_off, replace, shell, start};

/// The line of packages that the edit replaces in the configuration of the
/// minimal system.
const PACKAGES: &str = "packages = [busybox:static, runit:static, limine, laft]";

/// The directory outside `/laft/views` that holds a copy of each record
/// while it is replaced, and where a symlink in place of `current` leads.
const OUTSIDE: &str = "/tmp/outside";

/// The view `dev` as the first apply declares it: it inherits the packages
/// of the system and allows the user `dev`.
const INHERITED: [&str; 4] = [
    "  view dev {",
    "    inherit = system",
    "    users   = [\"dev\"]",
    "  }",
];

/// The view `dev` as the second apply declares it: it pins the version of
/// `linux-pam` that the overlay `pam-next` holds, which makes it another
/// version of the view.
const PINNED: [&str; 5] = [
    "  view dev {",
    "    inherit  = system",
    "    packages = [linux-pam@1.1:static]",
    "    users    = [\"dev\"]",
    "  }",
];

/// The note `laft-enter` prints when `current` names a version other than
/// the one the active generation records for the view.
const NOTE: &str = "laft-enter: note: privileged programs are unavailable in view \"dev\" until the next laft apply\r\n";

/// The line of the plan of a collection that keeps the first version of
/// `dev` because a session holds it.
const KEPT: &str = "kept     view dev@1     in use\r\n";

/// The end of a collection that succeeded and found the first version of
/// `dev` on disk.
const PRESENT: &str = "gc-status=0\r\nversion-present\r\n";

/// The command that enters `dev` as root, prints the uid there and the
/// status of `laft-enter`.
const ENTER: &str = "laft-enter dev /usr/bin/id -u; echo \"enter-status=$?\"";

/// Makes `/laft` and the mounted directory of the active generation
/// writable for root. The mounts belong to the private mount namespace of
/// the command, while the files beneath them are the real ones.
const WRITABLE: &str = "mount --make-rprivate /; mount -o remount,bind,rw,nosuid,nodev /laft; \
     S=$(readlink /run/laft/system); mount -o remount,bind,rw,nodev /run/laft/$S; ";

/// Starts a session of `dev` whose command becomes a long sleep and whose
/// background process sleeps as long, and waits until the command runs.
/// The command leaves the process ids in `/tmp/session.pid` and
/// `/tmp/sleeper.pid`.
const SESSION: &str = "rm -f /tmp/started; \
     (laft-enter dev /usr/bin/sh -c 'echo $$ > /tmp/session.pid; sleep 600 & echo $! > /tmp/sleeper.pid; \
     touch /tmp/started; exec sleep 600' >/dev/null 2>&1 &); \
     i=0; while [ ! -e /tmp/started ] && [ \"$i\" -lt 100 ]; do sleep 0.1; i=$((i+1)); done; \
     test -e /tmp/started && echo session-running";

/// Collects with a policy that keeps only the active generation beside the
/// booted one, explains every decision, and says whether the first
/// version of `dev` is still on disk.
const COLLECT: &str = "laft gc --keep-generations 1 --keep-days 0 --explain; echo \"gc-status=$?\"; \
     test -d /laft/views/dev/1 && echo version-present || echo version-absent";

/// Starts the installed system, which declares no view, and checks how
/// `laft-enter` treats the records it reads and the view version it keeps.
/// A first apply declares the view `dev`, which inherits the packages of
/// the system, and neither `laft install` nor the activation at boot
/// writes `current`, so the view can be entered from that generation on.
/// A shared library that marks the process loading it marks nothing when
/// root and the user of the view offer it through `LD_PRELOAD`, and the
/// verbose mode of the allocator changes nothing but its diagnostics. As
/// root in a private mount namespace, a `current` that leads outside
/// `/laft/views`, and a `view.json` or `privileged.json` replaced by a
/// symlink, a FIFO, a file of another user or a file writable by group,
/// make `laft-enter` refuse with exit status 1. A session of the first
/// version of `dev` keeps running while a second apply gives the view a
/// second version. With `current` pointing back at the first version,
/// `laft-enter` prints the note that privileged programs are unavailable,
/// binds none and still enters. Garbage collection keeps the first version
/// while the session runs and while a background process that inherited
/// the lock of the session outlives it, and removes it once that process
/// ended.
///
/// # Errors
///
/// Fails when a boot or a console check fails. The console log
/// `records.log` stays for diagnosis.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let mut machine = start(paths, accel, disk, vars, "records.log", None)?;
    login(&mut machine)?;
    declares(&mut machine)?;
    environment(&mut machine)?;
    replaced(&mut machine)?;
    collected(&mut machine)?;
    power_off(&mut machine)
}

/// Adds the stand-ins for `doas` and `linux-pam`, the package that holds
/// the shared library, and the user `dev` to the configuration of the
/// minimal system. The configuration declares no view: the first apply on
/// the booted machine adds it, so that the booted generation, which
/// garbage collection always keeps, refers to no view version.
///
/// # Errors
///
/// Fails when the configuration lacks a line the edit replaces.
pub(crate) fn add_packages_and_user(config: &mut String) -> Result<()> {
    replace(
        config,
        PACKAGES,
        "packages = [busybox:static, runit:static, limine, laft, opendoas:static, linux-pam@1.0:static, evil-so:static]",
    )?;
    replace(
        config,
        "  users {\n",
        "  users {\n    group dev { gid = 1002 }\n    user dev { uid = 1002, group = dev, shell = \"/usr/bin/sh\" }\n",
    )
}

/// Applies a configuration that declares `dev`, and requires that it is
/// version 1 with the setuid copy of `doas`.
fn declares(machine: &mut Machine) -> Result<()> {
    shell(machine, &format!("mkdir {OUTSIDE}"))?;
    let applied = shell(machine, &applies(&INHERITED, "$d"))?;
    check(
        "the apply that declares dev succeeds",
        &applied,
        "apply-status=0\r\n",
    )?;
    let link = shell(machine, "readlink /laft/views/dev/current")?;
    check(
        "current names version 1 and nothing else",
        &link,
        "\r\n1\r\n",
    )?;
    let files = shell(
        machine,
        "laft-enter dev stat -c '%n %a %u %g %h' /usr/bin/doas",
    )?;
    check(
        "dev holds the setuid copy of doas with one link",
        &files,
        "/usr/bin/doas 4755 0 0 1\r\n",
    )
}

/// Requires that the shared library marks nothing while root and the user
/// of the view offer it through `LD_PRELOAD`, and that a tuning variable
/// of the allocator changes nothing but its diagnostics.
fn environment(machine: &mut Machine) -> Result<()> {
    let decoded = shell(
        machine,
        "base64 -d /usr/bin/evil.so.b64 > /tmp/evil.so; od -An -tx1 -N 20 /tmp/evil.so",
    )?;
    check(
        "the decoded library is an ELF shared object for x86_64",
        &decoded,
        " 7f 45 4c 46 02 01 01 00 00 00 00 00 00 00 00 00\r\n 03 00 3e 00\r\n",
    )?;
    let root = shell(
        machine,
        "rm -f /tmp/evil-loaded; LD_PRELOAD=/tmp/evil.so laft-enter dev /usr/bin/true; \
         echo \"enter-status=$?\"; test -e /tmp/evil-loaded && echo marker-created || echo marker-absent",
    )?;
    check(
        "root offering the library through LD_PRELOAD enters and leaves no marker",
        &root,
        "enter-status=0\r\nmarker-absent\r\n",
    )?;
    let user = shell(
        machine,
        "rm -f /tmp/evil-loaded; su -s /usr/bin/sh dev -c 'LD_PRELOAD=/tmp/evil.so \
         laft-enter dev /usr/bin/id -u; echo \"enter-status=$?\"'; \
         test -e /tmp/evil-loaded && echo marker-created || echo marker-absent",
    )?;
    check(
        "dev offering the library through LD_PRELOAD enters and leaves no marker",
        &user,
        "\r\n1002\r\nenter-status=0\r\nmarker-absent\r\n",
    )?;
    let verbose = shell(
        machine,
        "MIMALLOC_VERBOSE=1 laft-enter dev /usr/bin/id -u; echo \"enter-status=$?\"",
    )?;
    check(
        "the allocator reports the options it read",
        &verbose,
        "mimalloc: process init",
    )?;
    check(
        "the verbose option is the one set",
        &verbose,
        "option 'verbose': 1",
    )?;
    check(
        "laft-enter enters as before with the variable set",
        &verbose,
        "mimalloc: reserved 1048576 KiB memory\r\n0\r\nenter-status=0\r\n",
    )
}

/// Requires that `laft-enter` refuses with exit status 1 when `current`
/// leads outside `/laft/views`, and when a record is a symlink, a FIFO, a
/// file of another user or a file writable by group, and that every
/// record is back in place afterwards.
fn replaced(machine: &mut Machine) -> Result<()> {
    let link = private(&format!(
        "{WRITABLE}rm /laft/views/dev/current; ln -s {OUTSIDE} /laft/views/dev/current; \
         {ENTER}; rm /laft/views/dev/current; ln -s 1 /laft/views/dev/current"
    ));
    let output = shell(machine, &link)?;
    check(
        "laft-enter refuses a current that leads outside /laft/views",
        &output,
        "laft-enter: /laft/views/dev/current does not name a view version\r\nenter-status=1\r\n",
    )?;
    for (dir, name) in [
        ("/laft/views/dev/1", "view.json"),
        ("/run/laft/mounts/2", "privileged.json"),
    ] {
        let path = format!("{dir}/{name}");
        for (how, change, refusal) in [
            (
                "a symlink",
                format!("ln -s {OUTSIDE}/{name} {name}"),
                format!("opening {path}: Symbolic link loop (os error 40)"),
            ),
            (
                "a FIFO",
                format!("mkfifo {name}"),
                format!("{path}: not a regular file"),
            ),
            (
                "a file owned by another user",
                format!("cp {OUTSIDE}/{name} {name}; chown 1002 {name}; chmod 444 {name}"),
                format!("{path}: not owned by root"),
            ),
            (
                "a file writable by group",
                format!("cp {OUTSIDE}/{name} {name}; chmod 664 {name}"),
                format!("{path}: writable by group or others"),
            ),
        ] {
            let output = shell(machine, &private(&replacement(dir, name, &change)))?;
            check(
                &format!("laft-enter refuses {name} replaced by {how}"),
                &output,
                &format!("laft-enter: {refusal}\r\nenter-status=1\r\n"),
            )?;
        }
    }
    let intact = shell(machine, ENTER)?;
    check(
        "every record is back in place",
        &intact,
        "\r\n0\r\nenter-status=0\r\n",
    )
}

/// Starts a session of the first version of `dev`, gives the view a second
/// version, and requires that `laft-enter` enters the first version
/// without privileged programs once `current` names it again, and that
/// garbage collection keeps that version while a process holds the lock of
/// the session on it.
fn collected(machine: &mut Machine) -> Result<()> {
    let started = shell(machine, SESSION)?;
    check(
        "a session of the first version of dev runs",
        &started,
        "session-running\r\n",
    )?;
    let applied = shell(machine, &applies(&PINNED, "/^  view dev {$/,$d"))?;
    check(
        "the apply that gives dev another version succeeds",
        &applied,
        "apply-status=0\r\n",
    )?;
    let shown = shell(
        machine,
        "readlink /laft/views/dev/current; ls -1 /laft/views/dev; \
         laft-enter dev /usr/bin/pam-version",
    )?;
    check(
        "current names version 2, and both versions exist",
        &shown,
        "\r\n2\r\n1\r\n2\r\ncurrent\r\n",
    )?;
    check(
        "version 2 shows the linux-pam it pins",
        &shown,
        "laft-vmtest: linux-pam 1.1\r\n",
    )?;
    out_of_step(machine)?;
    let first = shell(machine, COLLECT)?;
    check(
        "garbage collection keeps the version while the session runs",
        &first,
        KEPT,
    )?;
    check(
        "the collection succeeds and the version is on disk",
        &first,
        PRESENT,
    )?;
    let ended = shell(machine, &ends("/tmp/session.pid"))?;
    check("the command of the session ended", &ended, "ended\r\n")?;
    let sleeper = shell(
        machine,
        "s=$(cat /tmp/sleeper.pid); kill -0 $s && echo sleeper-running; \
         ls -l /proc/$s/fd | grep -c '/laft/views/dev/1/view.json'",
    )?;
    check(
        "a background process of the session runs with the lock on view.json",
        &sleeper,
        "sleeper-running\r\n1\r\n",
    )?;
    let second = shell(machine, COLLECT)?;
    check(
        "garbage collection keeps the version while that process runs",
        &second,
        KEPT,
    )?;
    check("the version is still on disk", &second, PRESENT)?;
    let ended = shell(machine, &ends("/tmp/sleeper.pid"))?;
    check("the background process ended", &ended, "ended\r\n")?;
    let third = shell(machine, COLLECT)?;
    check(
        "garbage collection removes the version once nothing holds the lock",
        &third,
        "deleted  view dev@1     no retained generation references it\r\n",
    )?;
    check(
        "the collection succeeds and the version is gone",
        &third,
        "gc-status=0\r\nversion-absent\r\n",
    )?;
    check(
        "it reports the view version it removed",
        &third,
        "removed 0 generations, 1 view version, 0 store entries, 0 boot files",
    )
}

/// Points `current` back at version 1 as root in a private mount
/// namespace, and requires the note, no privileged file and a command
/// that runs.
fn out_of_step(machine: &mut Machine) -> Result<()> {
    let output = shell(
        machine,
        &private(&format!(
            "{WRITABLE}rm /laft/views/dev/current; ln -s 1 /laft/views/dev/current; \
         {ENTER}; laft-enter dev stat -c '%n %a %u %g' /usr/bin/doas; \
         laft-enter dev /usr/bin/pam-version; \
         su -s /usr/bin/sh dev -c 'laft-enter dev /usr/bin/doas /usr/bin/id -u; \
         echo \"doas-status=$?\"'; \
         rm /laft/views/dev/current; ln -s 2 /laft/views/dev/current"
        )),
    )?;
    check(
        "root entering the version that current names hears the note and runs the command",
        &output,
        &format!("{NOTE}0\r\nenter-status=0\r\n"),
    )?;
    check(
        "the session binds no privileged file",
        &output,
        &format!("{NOTE}/usr/bin/doas 555 0 0\r\n"),
    )?;
    check(
        "the session shows the packages of that version",
        &output,
        &format!("{NOTE}laft-vmtest: linux-pam 1.0\r\n"),
    )?;
    check(
        "doas does not raise dev there",
        &output,
        &format!("{NOTE}laft-vmtest: doas: euid=1002 uid=1002\r\ndoas-status=1\r\n"),
    )
}

/// The command that applies the configuration with `view` as its views. It
/// drops from the line that `remove` selects to the end, appends `view`
/// and the closing brace of `system`, and applies the result.
fn applies(view: &[&str], remove: &str) -> String {
    let lines: Vec<String> = view
        .iter()
        .chain([&"}"])
        .map(|line| format!("'{line}'"))
        .collect();
    format!(
        "sed -i '{remove}' /etc/laft/system.stav && printf '%s\\n' {} >> /etc/laft/system.stav && \
         laft apply --yes; echo \"apply-status=$?\"",
        lines.join(" ")
    )
}

/// The command that runs `script` as root in a private mount namespace.
fn private(script: &str) -> String {
    format!(
        "unshare -m /usr/bin/sh -c '{}'",
        script.replace('\'', "'\\''")
    )
}

/// The script that keeps a copy of the record `name` beneath `dir`,
/// replaces it as `change` says, enters `dev`, and puts the record back.
fn replacement(dir: &str, name: &str, change: &str) -> String {
    format!(
        "{WRITABLE}cd {dir}; cp -p {name} {OUTSIDE}/{name}; rm {name}; {change}; {ENTER}; \
         rm -f {name}; cp -p {OUTSIDE}/{name} {name}"
    )
}

/// The command that ends the process whose id `file` holds, waits for it,
/// and says whether it ended.
fn ends(file: &str) -> String {
    format!(
        "kill $(cat {file}); \
         i=0; while kill -0 $(cat {file}) 2>/dev/null && [ \"$i\" -lt 100 ]; do sleep 0.1; i=$((i+1)); done; \
         kill -0 $(cat {file}) 2>/dev/null && echo still-running || echo ended"
    )
}

#[cfg(test)]
#[path = "records_tests.rs"]
mod tests;
