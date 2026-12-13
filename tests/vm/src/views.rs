//! Views on a booted machine: who may enter a view, what the session
//! shows, and which privileged programs it has.

use std::path::Path;

use crate::qemu::{Accel, Machine};
use crate::{Paths, Result, check, check_absent, login, power_off, replace, shell, start};

/// The line of packages that the edit replaces in the configuration of the
/// minimal system.
const PACKAGES: &str = "packages = [busybox:static, runit:static, limine, laft]";

/// Compares the mount table of the host with a copy taken before a session
/// of `pam-next` started: while the session runs and waits for a file, and
/// after its release. The session touches `started` once it runs. The
/// command then prints the table.
const MOUNT_TABLE: &str = "rm -f /tmp/started /tmp/release; \
     cp /proc/self/mountinfo /tmp/mounts.before; \
     (laft-enter pam-next sh -c 'touch /tmp/started; \
     while [ ! -e /tmp/release ]; do sleep 0.1; done' >/dev/null 2>&1 &); \
     i=0; while [ ! -e /tmp/started ] && [ \"$i\" -lt 100 ]; do sleep 0.1; i=$((i+1)); done; \
     test -e /tmp/started && echo session-running; \
     cmp /proc/self/mountinfo /tmp/mounts.before && echo same-while-running; \
     touch /tmp/release; sleep 1; \
     cmp /proc/self/mountinfo /tmp/mounts.before && echo same-after; \
     cat /proc/self/mountinfo";

/// Starts the installed system and checks its two views. The installer and
/// the boot leave `current` of a view unwritten and the first activation
/// writes it, so the scenario first applies a changed host name. Root, a
/// user of the `users` of `dev` and a member of a group of its `groups`
/// enter it and keep their uid, and another user is refused. In `dev` and
/// in `pam-next`, `/usr` shows the packages of the view. In `pam-next`,
/// `/etc/static` shows the configuration of the system, the mount info
/// shows the view read-only, and the mount table of the host stays the same
/// while a session runs and after it. The view that inherits the system
/// gives `doas` its setuid bit, and the view that pins another `linux-pam`
/// leaves `doas` the plain file of the store.
///
/// # Errors
///
/// Fails when a boot or a console check fails. The console log
/// `views.log` stays for diagnosis.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let mut machine = start(paths, accel, disk, vars, "views.log", None)?;
    login(&mut machine)?;
    current(&mut machine)?;
    authorization(&mut machine)?;
    isolation(&mut machine)?;
    privileged(&mut machine)?;
    power_off(&mut machine)
}

/// Applies a changed host name and requires that `current` of each view
/// names its version.
fn current(machine: &mut Machine) -> Result<()> {
    let applied = shell(
        machine,
        "sed -i 's/\"laft-vm\"/\"laft-vm2\"/' /etc/laft/system.stav && \
         laft apply --yes; echo \"apply-status=$?\"",
    )?;
    check("apply succeeds", &applied, "apply-status=0")?;
    for view in ["dev", "pam-next"] {
        let link = shell(machine, &format!("readlink /laft/views/{view}/current"))?;
        check(
            &format!("current of {view} names version 1 and nothing else"),
            &link,
            "\r\n1\r\n",
        )?;
    }
    Ok(())
}

/// Requires that root, a user of the `users` of `dev` and a member of a
/// group of its `groups` enter it and keep their uid, and that a user in
/// neither is refused.
fn authorization(machine: &mut Machine) -> Result<()> {
    let root = shell(
        machine,
        "laft-enter dev /usr/bin/id -u; echo \"enter-status=$?\"",
    )?;
    check(
        "root enters dev and stays root",
        &root,
        "\r\n0\r\nenter-status=0\r\n",
    )?;
    for (user, uid, what) in [
        (
            "tester",
            "1001",
            "a member of a group of the groups of dev enters",
        ),
        ("dev", "1002", "a user of the users of dev enters"),
    ] {
        let output = shell(machine, &enters(user, "dev"))?;
        check(what, &output, &format!("\r\n{uid}\r\nenter-status=0\r\n"))?;
    }
    let refused = shell(machine, &enters("vmtest", "dev"))?;
    check(
        "a user in neither the users nor a group of dev is refused",
        &refused,
        "laft-enter: uid 1000 may not enter view \"dev\"\r\nenter-status=1\r\n",
    )?;
    let outsider = shell(machine, &enters("tester", "pam-next"))?;
    check(
        "a member of a group of dev that pam-next does not list is refused",
        &outsider,
        "laft-enter: uid 1001 may not enter view \"pam-next\"\r\nenter-status=1\r\n",
    )
}

/// The command that enters `view` as `user`, prints the uid there and the
/// status of `laft-enter`.
fn enters(user: &str, view: &str) -> String {
    format!(
        "su -s /usr/bin/sh {user} -c 'laft-enter {view} /usr/bin/id -u; \
         echo \"enter-status=$?\"'"
    )
}

/// Requires that a session shows the packages of its view and the
/// configuration of the system, that its `/usr` is read-only, and that the
/// mount table of the host stays the same.
fn isolation(machine: &mut Machine) -> Result<()> {
    let shown = shell(
        machine,
        "/usr/bin/pam-version; \
         laft-enter dev /usr/bin/pam-version; \
         laft-enter pam-next /usr/bin/pam-version; \
         laft-enter pam-next cat /etc/static/hostname",
    )?;
    check(
        "the system and the views show their own linux-pam, and the view the host name",
        &shown,
        "laft-vmtest: linux-pam 1.0\r\n\
         laft-vmtest: linux-pam 1.0\r\n\
         laft-vmtest: linux-pam 1.1\r\n\
         laft-vm2\r\n",
    )?;
    let info = shell(
        machine,
        "laft-enter pam-next cat /proc/self/mountinfo; \
         laft-enter pam-next sh -c 'grep -F \" /run/laft/mounts/2/usr \" /proc/self/mountinfo | \
         cut -d \" \" -f4-6'; \
         laft-enter pam-next sh -c 'touch /usr/x'; echo \"touch-status=$?\"",
    )?;
    check(
        "the mount info of the session shows the view at /run/laft/mounts/2/usr ro,nosuid,nodev",
        &info,
        "\r\n/laft/views/pam-next/1/usr /run/laft/mounts/2/usr ro,nosuid,nodev,relatime\r\n",
    )?;
    check(
        "a write into the view fails with a read-only filesystem",
        &info,
        "touch: /usr/x: Read-only file system\r\ntouch-status=1\r\n",
    )?;
    let mounts = shell(machine, MOUNT_TABLE)?;
    check(
        "the mount table of the host is the same while the session runs and after it",
        &mounts,
        "session-running\r\nsame-while-running\r\nsame-after\r\n",
    )?;
    check_absent(
        "the mount table of the host does not show the view",
        &mounts,
        "/run/laft/mounts/2/usr",
    )
}

/// Requires that the view which inherits the system gives `doas` the
/// privileged copy of the system, and that the view which pins another
/// `linux-pam` holds the plain file of the store.
fn privileged(machine: &mut Machine) -> Result<()> {
    let files = shell(
        machine,
        "laft-enter dev stat -c '%n %a %u %g %h' /usr/bin/doas; \
         laft-enter pam-next stat -c '%n %a %u %g' /usr/bin/doas",
    )?;
    check(
        "dev holds the setuid copy of doas with one link",
        &files,
        "/usr/bin/doas 4755 0 0 1\r\n",
    )?;
    check(
        "pam-next holds the plain file of the store",
        &files,
        "/usr/bin/doas 555 0 0\r\n",
    )?;
    let inherited = shell(machine, &doas("dev", "dev"))?;
    check(
        "doas runs a command as root in the view that inherits the system",
        &inherited,
        "laft-vmtest: doas: euid=0 uid=1002\r\n\
         doas-status=0\r\n\
         0\r\n\
         doas-status=0\r\n",
    )?;
    let pinned = shell(machine, &doas("dev", "pam-next"))?;
    check(
        "doas fails and raises nothing in the view that pins another linux-pam",
        &pinned,
        "laft-vmtest: doas: euid=1002 uid=1002\r\n\
         doas-status=1\r\n\
         laft-vmtest: doas: euid=1002 uid=1002\r\n\
         doas-status=1\r\n",
    )?;
    let tester = shell(machine, &doas("tester", "dev"))?;
    check(
        "doas raises a member of a group of dev too",
        &tester,
        "laft-vmtest: doas: euid=0 uid=1001\r\n\
         doas-status=0\r\n\
         0\r\n\
         doas-status=0\r\n",
    )
}

/// The command that runs `doas` and then `doas id -u` in `view` as
/// `user`, each followed by the status of `doas`.
fn doas(user: &str, view: &str) -> String {
    format!(
        "su -s /usr/bin/sh {user} -c 'laft-enter {view} /usr/bin/doas; \
         echo \"doas-status=$?\"; laft-enter {view} /usr/bin/doas /usr/bin/id -u; \
         echo \"doas-status=$?\"'"
    )
}

/// Adds the stand-ins for `doas` and `linux-pam`, three users and the two
/// views to the configuration of the minimal system.
///
/// # Errors
///
/// Fails when the configuration lacks a line the edit replaces.
pub(crate) fn add_views_and_users(config: &mut String) -> Result<()> {
    replace(
        config,
        PACKAGES,
        "packages = [busybox:static, runit:static, limine, laft, opendoas:static, linux-pam@1.0:static]",
    )?;
    replace(
        config,
        "  users {\n",
        r#"  users {
    group vmtest { gid = 1000 }
    user vmtest { uid = 1000, group = vmtest, shell = "/usr/bin/sh" }
    group testers { gid = 1001 }
    user tester { uid = 1001, group = testers, shell = "/usr/bin/sh" }
    group dev { gid = 1002 }
    user dev { uid = 1002, group = dev, shell = "/usr/bin/sh" }
"#,
    )?;
    replace(
        config,
        "  getty { ttys = [\"ttyS0\"] }\n}\n",
        r#"  getty { ttys = ["ttyS0"] }

  view dev {
    inherit = system
    users  = ["dev"]
    groups = ["testers"]
  }

  view pam-next {
    inherit  = system
    packages = [linux-pam@1.1:static]
    users    = ["dev"]
  }
}
"#,
    )
}

#[cfg(test)]
#[path = "views_tests.rs"]
mod tests;
