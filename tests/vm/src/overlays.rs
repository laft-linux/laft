//! Exercises path overlays on a booted copy of the minimal system.

use std::path::Path;

use crate::qemu::{Accel, Machine};
use crate::{Paths, Result, check, check_absent, fail, login, power_off, shell, start};

/// The recipe overlays of the scenario, below the configuration
/// directory.
const OVERLAYS: &str = "/etc/laft/overlays";

/// The base marker the core greeting recipe copies into its payload.
const BASE_MARKER: &str = "/usr/share/greeting/base-marker.txt";

/// The marker the patch of the `mine` overlay creates under `$SRC` and
/// its `post_install` phase copies into the payload.
const OVERLAY_MARKER: &str = "/usr/share/greeting/overlay-marker.txt";

/// The descriptor of the `mine` overlay.
const MINE_DESCRIPTOR: &str = include_str!("../overlays/mine/recipes.stav");

/// The patch of the `mine` overlay.
const MINE_PATCH: &str =
    include_str!("../overlays/mine/recipes/greeting/patches/0001-overlay-marker.patch");

/// The recipe of the `mine` overlay.
const MINE_RECIPE: &str = include_str!("../overlays/mine/recipes/greeting/package.stav");

/// The descriptor of the `standalone` overlay.
const STANDALONE_DESCRIPTOR: &str = include_str!("../overlays/standalone/recipes.stav");

/// The tool the `standalone` overlay installs.
const TOOL_SCRIPT: &str = include_str!("../overlays/standalone/recipes/overlay-tool/files/tool.sh");

/// The recipe of the `standalone` overlay.
const STANDALONE_RECIPE: &str =
    include_str!("../overlays/standalone/recipes/overlay-tool/package.stav");

/// The descriptor of the `replacement` overlay.
const REPLACEMENT_DESCRIPTOR: &str = include_str!("../overlays/replacement/recipes.stav");

/// The recipe of the `replacement` overlay.
const REPLACEMENT_RECIPE: &str =
    include_str!("../overlays/replacement/recipes/greeting/package.stav");

/// The bytes one serial command may carry, well below the line
/// discipline limits of the console.
const COMMAND_BUDGET: usize = 360;

/// The boots of the scenario, on a copy of the installed disk and its
/// variables, so that a kept image stays as it was installed. The copies
/// stay behind for diagnosis when the scenario fails.
///
/// # Errors
///
/// Fails when a boot step, a guest command or an assertion fails.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let copy = paths.work.join("overlays.img");
    let copy_vars = paths.work.join("overlays-vars.fd");
    let make_copy = |from: &Path, to: &Path| {
        let _ = std::fs::remove_file(to);
        std::fs::copy(from, to).map_err(|e| fail(format!("copying {}: {e}", from.display())))
    };
    let result = make_copy(disk, &copy)
        .and_then(|_| make_copy(vars, &copy_vars))
        .and_then(|_| {
            let mut machine = start(paths, accel, &copy, &copy_vars, "overlays-1.log", None)?;
            login(&mut machine)?;
            baseline(&mut machine)?;
            merged(&mut machine)?;
            let generation = active(&mut machine)?;
            up_to_date(&mut machine, &generation)?;
            refused_permissions(&mut machine, &generation)?;
            removed(&mut machine)?;
            standalone(&mut machine)?;
            replaced(&mut machine)?;
            power_off(&mut machine)
        });
    if result.is_ok() {
        for file in [&copy, &copy_vars] {
            let _ = std::fs::remove_file(file);
        }
    }
    result
}

fn baseline(machine: &mut Machine) -> Result<()> {
    guest(
        machine,
        "request greeting",
        "sed -i 's/laft\\]/laft, greeting]/' /etc/laft/system.stav",
    )?;
    let applied = apply(machine)?;
    no_build(&applied)?;
    base_payload(machine)
}

fn base_payload(machine: &mut Machine) -> Result<()> {
    version(machine, "greeting", "1.0-r1")?;
    let payload = guest(
        machine,
        "read the base greeting and its patch without the overlay patch",
        "cat /usr/share/greeting/greeting.txt /usr/share/greeting/base-marker.txt && \
         test ! -e /usr/share/greeting/overlay-marker.txt",
    )?;
    check(
        "the greeting is calm",
        &payload,
        "The greeting is calm.\r\n",
    )?;
    check(
        "the base patch is installed",
        &payload,
        "base greeting patch\r\n",
    )
}

/// Enables the `mine` overlay from its fixture files, applies it with a
/// plain `laft apply`, and checks the build, the merged payload and the
/// overlay inspection commands.
fn merged(machine: &mut Machine) -> Result<()> {
    let made = shell(
        machine,
        &format!("mkdir -p {OVERLAYS}/mine/recipes/greeting/patches && echo mine-made"),
    )?;
    check("the mine overlay tree is made", &made, "mine-made")?;
    put_file(
        machine,
        &format!("{OVERLAYS}/mine/recipes.stav"),
        MINE_DESCRIPTOR,
    )?;
    put_file(
        machine,
        &format!("{OVERLAYS}/mine/recipes/greeting/patches/0001-overlay-marker.patch"),
        MINE_PATCH,
    )?;
    put_file(
        machine,
        &format!("{OVERLAYS}/mine/recipes/greeting/package.stav"),
        MINE_RECIPE,
    )?;
    let enabled = shell(
        machine,
        "sed -i -e '$d' /etc/laft/system.stav && \
         printf '%s\\n' '  overlay mine { path = ./overlays/mine }' '}' >> /etc/laft/system.stav && \
         echo mine-enabled",
    )?;
    check("the mine overlay is enabled", &enabled, "mine-enabled")?;
    let applied = apply(machine)?;
    check(
        "apply merges greeting 2.0",
        &applied,
        "greeting 2.0  mine over core",
    )?;
    check(
        "apply builds the merged recipe",
        &applied,
        "from merged recipes",
    )?;
    version(machine, "greeting", "2.0-r1")?;
    let text = guest(
        machine,
        "read both installed patches",
        &format!("cat {BASE_MARKER} {OVERLAY_MARKER}"),
    )?;
    check(
        "the merged recipe keeps the base patch",
        &text,
        "base greeting patch\r\n",
    )?;
    check(
        "the overlay patch reaches the payload",
        &text,
        "overlaid by mine\r\n",
    )?;
    let list = guest(machine, "list overlays", "laft overlay list")?;
    if !list
        .lines()
        .any(|line| line.split_whitespace().eq(["mine", "core", "greeting"]))
    {
        return Err(fail(format!(
            "expected mine to extend core and contribute greeting in:\n{list}"
        )));
    }
    let diff = guest(
        machine,
        "compare greeting recipes",
        "laft overlay diff mine greeting",
    )?;
    check(
        "the recipe diff shows the version bump",
        &diff,
        "+ version: \"2.0\"",
    )
}

fn up_to_date(machine: &mut Machine, generation: &str) -> Result<()> {
    let again = apply(machine)?;
    check(
        "the identical apply is up to date",
        &again,
        "system is up to date",
    )?;
    no_build(&again)?;
    still_active(machine, generation)
}

fn refused_permissions(machine: &mut Machine, generation: &str) -> Result<()> {
    let recipe = format!("{OVERLAYS}/mine/recipes/greeting/package.stav");
    guest(
        machine,
        "make the overlay recipe group writable",
        &format!("chgrp wheel {recipe} && chmod g+w {recipe}"),
    )?;
    let denied = shell(machine, "laft apply --yes; echo denied-status=$?")?;
    check(
        "the group writable overlay is refused",
        &denied,
        "\r\ndenied-status=11\r\n",
    )?;
    check(
        "the refusal names the file and the group",
        &denied,
        &format!("{recipe} is writable by group \"wheel\""),
    )?;
    check(
        "the refusal explains the repair",
        &denied,
        "configuration files must be writable only by root (chmod g-w, o-w)",
    )?;
    still_active(machine, generation)?;
    guest(
        machine,
        "restore safe overlay permissions",
        &format!("chmod g-w {recipe} && chgrp root {recipe}"),
    )?;
    Ok(())
}

fn removed(machine: &mut Machine) -> Result<()> {
    guest(
        machine,
        "remove the mine overlay block",
        "sed -i '/overlay mine {/d' /etc/laft/system.stav",
    )?;
    let applied = apply(machine)?;
    no_build(&applied)?;
    base_payload(machine)?;
    let installed = guest(
        machine,
        "inspect the restored package",
        "laft info greeting@1.0",
    )?;
    if !installed
        .lines()
        .any(|line| line.split_whitespace().eq(["repo", "core"]))
    {
        return Err(fail(format!(
            "expected core to supply greeting 1.0 in:\n{installed}"
        )));
    }
    let list = guest(machine, "list overlays after removal", "laft overlay list")?;
    check_absent("mine is no longer enabled", &list, "mine")
}

/// Enables the `standalone` overlay, which adds the `overlay-tool`
/// package, and checks that the added package builds, installs and runs
/// with the mode its recipe sets.
fn standalone(machine: &mut Machine) -> Result<()> {
    let made = shell(
        machine,
        &format!(
            "mkdir -p {OVERLAYS}/standalone/recipes/overlay-tool/files && echo standalone-made"
        ),
    )?;
    check(
        "the standalone overlay tree is made",
        &made,
        "standalone-made",
    )?;
    put_file(
        machine,
        &format!("{OVERLAYS}/standalone/recipes.stav"),
        STANDALONE_DESCRIPTOR,
    )?;
    put_file(
        machine,
        &format!("{OVERLAYS}/standalone/recipes/overlay-tool/files/tool.sh"),
        TOOL_SCRIPT,
    )?;
    put_file(
        machine,
        &format!("{OVERLAYS}/standalone/recipes/overlay-tool/package.stav"),
        STANDALONE_RECIPE,
    )?;
    let enabled = shell(
        machine,
        "sed -i -e 's/greeting\\]/greeting, overlay-tool]/' -e '$d' /etc/laft/system.stav && \
         printf '%s\\n' '  overlay standalone { path = ./overlays/standalone }' '}' \
         >> /etc/laft/system.stav && echo standalone-enabled",
    )?;
    check(
        "the standalone overlay is enabled",
        &enabled,
        "standalone-enabled",
    )?;
    let applied = apply(machine)?;
    check(
        "apply adds overlay-tool 1.0",
        &applied,
        "overlay-tool 1.0  standalone added",
    )?;
    check(
        "apply builds the added package",
        &applied,
        "from merged recipes",
    )?;
    version(machine, "overlay-tool", "1.0-r1")?;
    run_tool(machine)?;
    let list = guest(machine, "list standalone overlay", "laft overlay list")?;
    check(
        "the overlay list names the added package",
        &list,
        "overlay-tool (added by standalone)",
    )
}

fn run_tool(machine: &mut Machine) -> Result<()> {
    let output = guest(machine, "run the installed tool", "overlay-tool")?;
    check(
        "the added tool prints its greeting",
        &output,
        "overlay-tool ready\r\n",
    )
}

/// Enables the `replacement` overlay beside the `standalone` one and
/// checks that the greeting is replaced completely: version 3.0, its own
/// text and neither marker in the payload, while the added tool keeps
/// running.
fn replaced(machine: &mut Machine) -> Result<()> {
    let made = shell(
        machine,
        &format!("mkdir -p {OVERLAYS}/replacement/recipes/greeting && echo replacement-made"),
    )?;
    check(
        "the replacement overlay tree is made",
        &made,
        "replacement-made",
    )?;
    put_file(
        machine,
        &format!("{OVERLAYS}/replacement/recipes.stav"),
        REPLACEMENT_DESCRIPTOR,
    )?;
    put_file(
        machine,
        &format!("{OVERLAYS}/replacement/recipes/greeting/package.stav"),
        REPLACEMENT_RECIPE,
    )?;
    let enabled = shell(
        machine,
        "sed -i -e '$d' /etc/laft/system.stav && \
         printf '%s\\n' '  overlay replacement { path = ./overlays/replacement }' '}' \
         >> /etc/laft/system.stav && echo replacement-enabled",
    )?;
    check(
        "the replacement overlay is enabled",
        &enabled,
        "replacement-enabled",
    )?;
    let applied = apply(machine)?;
    check(
        "apply replaces greeting 3.0",
        &applied,
        "greeting 3.0  replacement over core",
    )?;
    check(
        "apply builds the replacement",
        &applied,
        "from merged recipes",
    )?;
    version(machine, "greeting", "3.0-r1")?;
    let text = guest(
        machine,
        "read the replacement payload without the patch markers",
        &format!(
            "cat /usr/share/greeting/greeting.txt && test ! -e {BASE_MARKER} && test ! -e {OVERLAY_MARKER}"
        ),
    )?;
    check(
        "the replacement greeting is unique",
        &text,
        "The greeting is replaced.\r\n",
    )?;
    run_tool(machine)?;
    let list = guest(machine, "list replacement overlay", "laft overlay list")?;
    check(
        "the overlay list names the replacement",
        &list,
        "greeting (replaced by replacement)",
    )
}

fn apply(machine: &mut Machine) -> Result<String> {
    guest(machine, "apply the configuration", "laft apply --yes")
}

fn no_build(output: &str) -> Result<()> {
    check_absent(
        "apply does not build from merged recipes",
        output,
        "from merged recipes",
    )?;
    check_absent(
        "apply does not build from a snapshot",
        output,
        "from a recipe snapshot",
    )
}

fn active(machine: &mut Machine) -> Result<String> {
    let output = shell(machine, "readlink /run/laft/system")?;
    let link = output.trim();
    if link
        .strip_prefix("mounts/")
        .and_then(|n| n.parse::<u64>().ok())
        .is_none()
    {
        return Err(fail(format!(
            "expected an active generation, got {output:?}"
        )));
    }
    Ok(link.to_owned())
}

fn still_active(machine: &mut Machine, before: &str) -> Result<()> {
    let after = active(machine)?;
    if before != after {
        return Err(fail(format!(
            "active generation changed from {before} to {after}"
        )));
    }
    Ok(())
}

fn version(machine: &mut Machine, name: &str, expected: &str) -> Result<()> {
    let output = guest(
        machine,
        "read active generation packages",
        "n=$(readlink /run/laft/system) && laft gens show \"${n#mounts/}\" --packages",
    )?;
    if !output
        .lines()
        .any(|line| line.split_whitespace().take(2).eq([name, expected]))
    {
        return Err(fail(format!(
            "expected the active generation to install {name} {expected} in:\n{output}"
        )));
    }
    Ok(())
}

fn guest(machine: &mut Machine, what: &str, command: &str) -> Result<String> {
    let output = shell(machine, &format!("{command}; echo overlay-status=$?"))?;
    check(what, &output, "\r\noverlay-status=0\r\n")?;
    Ok(output)
}

/// Writes `text` to `path` on the machine: quoted lines appended in
/// commands that stay within [`COMMAND_BUDGET`], each proven by the
/// `file-ok` marker of its own command.
///
/// # Errors
///
/// Fails when a command fails or its marker is missing.
fn put_file(machine: &mut Machine, path: &str, text: &str) -> Result<()> {
    let room = COMMAND_BUDGET.saturating_sub(path.len() + 48);
    let mut chunks = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut used = 0;
    for line in text.lines() {
        if used + line.len() + 3 > room && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
            used = 0;
        }
        current.push(line);
        used += line.len() + 3;
    }
    chunks.push(current);
    for (at, chunk) in chunks.iter().enumerate() {
        let mut command = String::from("printf '%s\\n'");
        for line in chunk {
            command.push_str(&format!(" '{}'", line.replace('\'', "'\\''")));
        }
        command.push_str(if at == 0 { " > " } else { " >> " });
        command.push_str(path);
        command.push_str(" && echo file-ok");
        let out = shell(machine, &command)?;
        check(&format!("{path} lands"), &out, "file-ok")?;
    }
    Ok(())
}
