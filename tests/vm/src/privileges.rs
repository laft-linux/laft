//! Privileges on a booted machine: the store holds none, a generation
//! honors them where it is mounted, and not below `/laft`.

use std::path::Path;

use crate::qemu::{Accel, Machine};
use crate::{Paths, Result, check, check_absent, login, power_off, replace, shell, start};

/// The line of packages that the edit replaces in the configuration of the
/// minimal system.
const PACKAGES: &str = "packages = [busybox:static, runit:static, limine, laft]";

/// The start of the path of a store entry, before the name of its package.
const ENTRY: &str = "/laft/store/*-";

/// Starts the installed system and checks where its privileges live and
/// where they do not. As root, a write into the store fails, no file of the
/// store has a setuid or setgid bit or a capability, the metadata of the
/// stand-ins records their requests, and the active generation has the
/// privileged copies. As `vmtest`, `doas` and `newuidmap` work through
/// `/usr/bin` and raise nothing through the path below `/laft`. Two applies
/// that change only the host name then make generations 1 and 2 old, and the
/// same must hold for them.
///
/// # Errors
///
/// Fails when a boot or a console check fails. The console log
/// `privileges.log` stays for diagnosis.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let mut machine = start(paths, accel, disk, vars, "privileges.log", None)?;
    login(&mut machine)?;
    store(&mut machine)?;
    copies(&mut machine)?;
    honored_and_inert(&mut machine, &[1])?;
    let mut name = "laft-vm";
    for (generation, next) in [(2, "laft-vm2"), (3, "laft-vm3")] {
        let applied = shell(
            &mut machine,
            &format!(
                "sed -i 's/\"{name}\"/\"{next}\"/' /etc/laft/system.stav && \
                 laft apply --yes; echo \"apply-status=$?\""
            ),
        )?;
        check(
            &format!("apply {} succeeds", generation - 1),
            &applied,
            "apply-status=0",
        )?;
        let active = shell(&mut machine, "readlink /run/laft/system")?;
        check(
            &format!("generation {generation} is active"),
            &active,
            &format!("mounts/{generation}"),
        )?;
        name = next;
        let old: Vec<_> = (1..generation).collect();
        honored_and_inert(&mut machine, &old)?;
    }
    power_off(&mut machine)
}

/// Adds the stand-ins for `doas`, `newuidmap` and `getcap` to the packages
/// and declares the user the scenario runs programs as.
///
/// # Errors
///
/// Fails when the configuration lacks a line the edit replaces.
pub(crate) fn add_packages_and_user(config: &mut String) -> Result<()> {
    replace(
        config,
        PACKAGES,
        "packages = [busybox:static, runit:static, limine, laft, opendoas:static, shadow:static, libcap:static]",
    )?;
    replace(
        config,
        "  users {\n",
        "  users {\n    \
         group vmtest { gid = 1000 }\n    \
         user vmtest { uid = 1000, group = vmtest, shell = \"/usr/bin/sh\" }\n",
    )
}

/// Requires as root that the store refuses a write and holds no privilege,
/// while the generation below `/laft` keeps both.
fn store(machine: &mut Machine) -> Result<()> {
    let refused = shell(
        machine,
        &format!(
            "for entry in {ENTRY}opendoas-1.0+static; do \
             touch \"$entry/usr/bin/x\"; echo \"touch-status=$?\"; ls -1 \"$entry/usr/bin\"; done"
        ),
    )?;
    check_absent("the glob of the entry of opendoas expanded", &refused, "*")?;
    check(
        "a write into the store fails with a read-only filesystem",
        &refused,
        "usr/bin/x: Read-only file system\r\ntouch-status=1\r\ndoas\r\n",
    )?;
    check_absent(
        "the failed write leaves no file behind",
        &refused,
        "\r\nx\r\n",
    )?;
    let scanned = shell(
        machine,
        "find /laft/store -perm /6000; getcap -r /laft/store; \
         find /laft/gens/1 -perm -4000; getcap -r /laft/gens/1",
    )?;
    check_absent(
        "no file of the store has a setuid or setgid bit or a capability",
        &scanned,
        "/laft/store",
    )?;
    check(
        "the generation below /laft keeps the setuid bit of doas",
        &scanned,
        "/laft/gens/1/usr/bin/doas\r\n",
    )?;
    check(
        "the generation below /laft keeps the setuid bit of laft-enter",
        &scanned,
        "/laft/gens/1/usr/bin/laft-enter\r\n",
    )?;
    check(
        "the generation below /laft keeps the capability of newuidmap",
        &scanned,
        "/laft/gens/1/usr/bin/newuidmap cap_setuid=ep\r\n",
    )
}

/// Requires as root that the metadata of the stand-ins records their
/// requests, that the store holds the plain files, and that the active
/// generation holds copies with the privilege and the content of the store.
fn copies(machine: &mut Machine) -> Result<()> {
    let doas = format!("{ENTRY}opendoas-1.0+static");
    let newuidmap = format!("{ENTRY}shadow-1.0+static");
    let meta = shell(
        machine,
        &format!("cat {doas}/.laft/meta.json {newuidmap}/.laft/meta.json"),
    )?;
    check(
        "the metadata of opendoas records the setuid request",
        &meta,
        "\"requested_privileges\":[{\"mode\":2541,\"path\":\"usr/bin/doas\"}]",
    )?;
    check(
        "the metadata of shadow records the capability request",
        &meta,
        "\"requested_privileges\":[{\"caps\":\"cap_setuid=ep\",\"mode\":493,\
         \"path\":\"usr/bin/newuidmap\"}]",
    )?;
    let files = shell(
        machine,
        &format!(
            "stat -c '%a %u %g' {doas}/usr/bin/doas; \
             stat -c '%n %a %u %g %h' /usr/bin/doas /usr/bin/newuidmap; \
             getcap /usr/bin/newuidmap; \
             entry=$(ls -d {newuidmap}) && \
             test \"$(sha256sum < /usr/bin/newuidmap)\" = \
             \"$(sha256sum < $entry/usr/bin/newuidmap)\" && echo same-hash"
        ),
    )?;
    check(
        "the store holds doas with neither the setuid bit nor write bits",
        &files,
        "\r\n555 0 0\r\n",
    )?;
    check(
        "doas is setuid root with one link",
        &files,
        "/usr/bin/doas 4755 0 0 1\r\n",
    )?;
    check(
        "newuidmap has no setuid bit and one link",
        &files,
        "/usr/bin/newuidmap 755 0 0 1\r\n",
    )?;
    check(
        "newuidmap holds cap_setuid",
        &files,
        "/usr/bin/newuidmap cap_setuid=ep\r\n",
    )?;
    check(
        "the copy of newuidmap has the content of the store file",
        &files,
        "same-hash\r\n",
    )
}

/// Requires as `vmtest` that `doas` and `newuidmap` raise the user through
/// `/usr/bin`, and that the copies of the generations `old` below `/laft`
/// leave the user without any privilege.
fn honored_and_inert(machine: &mut Machine, old: &[u32]) -> Result<()> {
    let mut command =
        String::from("/usr/bin/doas; /usr/bin/doas /usr/bin/id -u; /usr/bin/newuidmap");
    let mut expected = String::from(
        "laft-vmtest: doas: euid=0 uid=1000\n0\nlaft-vmtest: newuidmap: cap_setuid effective\n",
    );
    for generation in old {
        command.push_str(&format!(
            "; /laft/gens/{generation}/usr/bin/doas; /laft/gens/{generation}/usr/bin/newuidmap"
        ));
        expected.push_str(
            "laft-vmtest: doas: euid=1000 uid=1000\nlaft-vmtest: newuidmap: cap_setuid missing\n",
        );
    }
    let output = shell(machine, &format!("su -s /usr/bin/sh vmtest -c '{command}'"))?;
    check(
        &format!(
            "doas and newuidmap raise vmtest through /usr/bin and not below /laft, \
             generations {old:?}"
        ),
        &output,
        &expected.replace('\n', "\r\n"),
    )
}

#[cfg(test)]
#[path = "privileges_tests.rs"]
mod tests;
