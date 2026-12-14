//! How the services of a booted machine follow an apply: a changed
//! environment restarts only its service, a changed log redefines the
//! service, a disabled service stops and leaves the supervisor, and a
//! service that never becomes ready makes the apply fail.

use std::path::Path;

use crate::qemu::{Accel, Machine};
use crate::{Paths, Result, check, check_absent, fail, login, power_off, shell, start};

/// The name of the first service the scenario declares.
const NAME: &str = "vmtest-app";

/// The name of the service that never becomes ready.
const LATE: &str = "vmtest-late";

/// The command of the service: it names its start in what it prints, with
/// the value of `LAFT_VMTEST` or `none` when it has none, and runs on.
const RUNS: &str = "exec = [\"/usr/bin/sh\", \"-c\", \
     \"echo vmtest-app started with ${LAFT_VMTEST:-none}; exec sleep 2147483647\"]";

/// The line that gives the service its variable.
const ENVIRONMENT: &str = "env = { \"LAFT_VMTEST\" = \"one\" }";

/// The declaration of the service as the first apply adds it, logged.
const LOGGED: [&str; 1] = [RUNS];

/// The declaration with a variable in its environment.
const VARIABLE: [&str; 2] = [ENVIRONMENT, RUNS];

/// The declaration with its output on the console instead of in a log.
const CONSOLE: [&str; 3] = [ENVIRONMENT, RUNS, "log = console"];

/// The declaration that disables the service.
const DISABLED: [&str; 1] = ["enable = false"];

/// The command of the service that never becomes ready: it runs on.
const SLEEPS: &str = "exec = [\"/usr/bin/sh\", \"-c\", \"exec sleep 2147483647\"]";

/// The declaration of the service that never becomes ready: a readiness
/// check that fails every time gives up after three seconds.
const UNREADY: [&str; 2] = [
    SLEEPS,
    "ready = check(cmd = [\"/usr/bin/false\"], timeout = 3)",
];

/// Lists every service of the supervisor with the process id its
/// supervisor records, or `down` when it runs none.
const SERVICES: &str = "for s in /run/runit/service/*; do test -d \"$s/supervise\" || continue; \
     p=$(cat \"$s/supervise/pid\" 2>/dev/null); printf '%s=%s\\n' \"${s##*/}\" \"${p:-down}\"; done";

/// Names the generation that is active and the one the boot menu boots
/// by default.
const GENERATION: &str = "readlink /run/laft/system; \
     laft --json boot list | tr '}' '\\n' | grep '\"default\":true' | grep -o '\"generation\":[0-9]*'";

/// Starts the installed system and checks how its services follow an
/// apply. The scenario declares a service and applies four declarations
/// of it in turn. Logged, the service is added: it runs ready with a logger,
/// and its first line is in its log file. With a variable in its
/// environment, the apply restarts it and nothing else: it runs ready
/// under a new process id, and its second line names the new value. With
/// its output on the console, the apply redefines it: it runs ready under
/// a new process id, without a logger, its line appears on the console
/// and no line is added to its log file. Disabled, the apply removes it:
/// its directory and its process are gone, while its ready marker stays.
/// A fifth apply adds a service whose readiness check never succeeds: the
/// apply ends with status 3, the new generation is active and the default
/// of the boot menu, and the service runs without a ready marker. After
/// each apply every other service keeps its process id.
///
/// # Errors
///
/// Fails when a boot or a console check fails. The console log
/// `reconcile.log` stays for diagnosis.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let mut machine = start(paths, accel, disk, vars, "reconcile.log", None)?;
    login(&mut machine)?;
    let first = adds(&mut machine)?;
    let second = restarts(&mut machine, &first)?;
    let third = redefines(&mut machine, &second)?;
    disables(&mut machine, &third)?;
    fails(&mut machine)?;
    power_off(&mut machine)
}

/// Requires that the first apply adds the service, logged, and nothing
/// else: it runs ready, with a logger and only its first line in its
/// log file, prints nothing on the console, and every other service
/// keeps its process id. Returns its process id.
fn adds(machine: &mut Machine) -> Result<String> {
    let listing = shell(machine, &others())?;
    let applied = shell(machine, &applies(NAME, &LOGGED))?;
    check(
        "the first apply adds the service",
        &applied,
        "  services\r\n    + vmtest-app\r\n",
    )?;
    check("the apply succeeds", &applied, "apply-status=0\r\n")?;
    check_absent(
        "the logged service prints nothing on the console",
        &applied,
        "vmtest-app started",
    )?;
    let state = shell(machine, &state(NAME))?;
    check(
        "the service is in the supervisor with a logger and one line in its log",
        &state,
        "in-supervisor\r\nlogger\r\nlines=1\r\n",
    )?;
    check(
        "it is ready",
        &shell(machine, &marker(NAME))?,
        "present\r\n",
    )?;
    check(
        "its line names no value",
        &state,
        " vmtest-app started with none\r\n",
    )?;
    let pid = pid(&state)?;
    eprintln!("laft-vmtest: ok: the service runs under process {pid}");
    unchanged(machine, &listing)?;
    Ok(pid)
}

/// Requires that an apply which gives the service a variable in its
/// environment restarts it and nothing else: it runs ready under a
/// process id other than `before`, its second line names the new value,
/// nothing appears on the console, and every other service keeps its
/// process id. Returns its process id.
fn restarts(machine: &mut Machine, before: &str) -> Result<String> {
    let listing = shell(machine, &others())?;
    let applied = shell(machine, &applies(NAME, &VARIABLE))?;
    check(
        "the apply restarts the service for its changed configuration",
        &applied,
        "vmtest-app  configuration changed\r\n",
    )?;
    check("the apply succeeds", &applied, "apply-status=0\r\n")?;
    check_absent(
        "the restarted service keeps its output off the console",
        &applied,
        "vmtest-app started with one",
    )?;
    let state = shell(machine, &state(NAME))?;
    let after = restarted(&state, before)?;
    check(
        "the service is in the supervisor with its logger",
        &state,
        "in-supervisor\r\nlogger\r\n",
    )?;
    check(
        "it is ready again",
        &shell(machine, &marker(NAME))?,
        "present\r\n",
    )?;
    check("its log holds one line per start", &state, "lines=2\r\n")?;
    check(
        "its second line names the new value",
        &state,
        " vmtest-app started with one\r\n",
    )?;
    unchanged(machine, &listing)?;
    Ok(after)
}

/// Requires that an apply which moves the output of the service to the
/// console redefines it and nothing else: it runs ready under a process
/// id other than `before`, without a logger, its line appears on the
/// console, no line is added to its log file, and every other service
/// keeps its process id. Returns its process id.
fn redefines(machine: &mut Machine, before: &str) -> Result<String> {
    let listing = shell(machine, &others())?;
    let applied = shell(machine, &applies(NAME, &CONSOLE))?;
    check(
        "the apply redefines the service for its changed log",
        &applied,
        "vmtest-app  definition changed\r\n",
    )?;
    check("the apply succeeds", &applied, "apply-status=0\r\n")?;
    check(
        "the redefined service writes its output to the console",
        &applied,
        "vmtest-app started with one\r\n",
    )?;
    let state = shell(machine, &state(NAME))?;
    let after = restarted(&state, before)?;
    check(
        "the service is in the supervisor without a logger",
        &state,
        "in-supervisor\r\nno-logger\r\n",
    )?;
    check(
        "it is ready again",
        &shell(machine, &marker(NAME))?,
        "present\r\n",
    )?;
    check("no line is added to its log file", &state, "lines=2\r\n")?;
    check(
        "its log still holds the line of the restart",
        &state,
        " vmtest-app started with one\r\n",
    )?;
    unchanged(machine, &listing)?;
    Ok(after)
}

/// Requires that an apply which disables the service removes it and
/// nothing else: its directory and the process it ran as `before` are
/// gone, and every other service keeps its process id. The ready marker
/// of the removed service is left behind, because its finish script
/// cannot read the spec of a service the active generation no longer
/// has.
fn disables(machine: &mut Machine, before: &str) -> Result<()> {
    let listing = shell(machine, &others())?;
    let applied = shell(machine, &applies(NAME, &DISABLED))?;
    check(
        "the apply removes the service",
        &applied,
        "  services\r\n    - vmtest-app\r\n",
    )?;
    check("the apply succeeds", &applied, "apply-status=0\r\n")?;
    let state = shell(machine, &state(NAME))?;
    check(
        "no directory and no logger are left",
        &state,
        "gone\r\nno-logger\r\n",
    )?;
    check(
        "the ready marker of the removed service is left behind",
        &shell(machine, &marker(NAME))?,
        "present\r\n",
    )?;
    check("no line is added to its log file", &state, "lines=2\r\n")?;
    check(
        "its log still holds the line of the restart",
        &state,
        " vmtest-app started with one\r\n",
    )?;
    let ended = shell(
        machine,
        &format!("test -n '{before}' && test ! -e /proc/{before} && echo process-gone"),
    )?;
    check(
        "the process of the service ended",
        &ended,
        "process-gone\r\n",
    )?;
    unchanged(machine, &listing)
}

/// Requires that an apply which adds a service whose readiness check
/// never succeeds ends with status 3: the new generation is active and
/// the default of the boot menu, the service runs without a ready marker,
/// and every other service keeps its process id.
fn fails(machine: &mut Machine) -> Result<()> {
    let listing = shell(machine, &others())?;
    let before = generation(&shell(machine, GENERATION)?)?;
    let applied = shell(machine, &applies(LATE, &UNREADY))?;
    check(
        "the apply adds the service",
        &applied,
        "  services\r\n    + vmtest-late\r\n",
    )?;
    check(
        "the apply ends with status 3",
        &applied,
        "apply-status=3\r\n",
    )?;
    let state = shell(machine, &state(LATE))?;
    check(
        "the service is in the supervisor with its logger",
        &state,
        "in-supervisor\r\nlogger\r\n",
    )?;
    let pid = pid(&state)?;
    eprintln!("laft-vmtest: ok: the service runs under process {pid}");
    check(
        "it has no ready marker",
        &shell(machine, &marker(LATE))?,
        "absent\r\n",
    )?;
    let after = generation(&shell(machine, GENERATION)?)?;
    if after == before {
        return Err(fail(format!("the apply kept generation {before}")));
    }
    eprintln!("laft-vmtest: ok: the new generation {after} is active and the default");
    unchanged(machine, &listing)
}

/// Requires that the listing of every other service is `before` still.
fn unchanged(machine: &mut Machine, before: &str) -> Result<()> {
    let after = shell(machine, &others())?;
    if before.trim() != after.trim() {
        return Err(fail(format!(
            "an apply changed another service:\nbefore: {before}\nafter: {after}"
        )));
    }
    eprintln!("laft-vmtest: ok: every other service keeps its process");
    Ok(())
}

/// The number of the generation that the report of `GENERATION` names
/// as active and as the only default of the boot menu, when both are the
/// same.
fn generation(report: &str) -> Result<String> {
    let active = report
        .split("\r\n")
        .find_map(|line| line.strip_prefix("mounts/"))
        .unwrap_or_default();
    let default: String = report
        .split("\"generation\":")
        .nth(1)
        .unwrap_or_default()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let one = report.matches("\"generation\":").count() == 1;
    if !one || active.is_empty() || active != default || !active.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(fail(format!(
            "no generation is active and the only default:\n{report}"
        )));
    }
    Ok(active.to_owned())
}

/// The process id the report `state` names, when it names one.
fn pid(state: &str) -> Result<String> {
    let line = state
        .split("\r\n")
        .find_map(|line| line.strip_prefix("pid="))
        .unwrap_or_default();
    if line.is_empty() || !line.bytes().all(|b| b.is_ascii_digit()) {
        return Err(fail(format!("the service runs no process:\n{state}")));
    }
    Ok(line.to_owned())
}

/// The process id the report `state` names, when it differs from `before`.
fn restarted(state: &str, before: &str) -> Result<String> {
    let after = pid(state)?;
    if after == before {
        return Err(fail(format!(
            "the service kept its process {after}:\n{state}"
        )));
    }
    eprintln!("laft-vmtest: ok: the service runs under a new process, {before} then {after}");
    Ok(after)
}

/// The command that replaces the declaration of the service `name` with
/// the lines of `body` and applies the result. A declaration that is there
/// leaves first, so that the configuration holds one afterwards. Without
/// colors, the plan of the apply prints plain rows. The last sleep gives
/// the service time to print before the capture ends.
fn applies(name: &str, body: &[&str]) -> String {
    let mut lines = vec![format!("  service {name} {{")];
    lines.extend(body.iter().map(|line| format!("    {line}")));
    lines.push("  }".to_owned());
    lines.push("}".to_owned());
    let quoted: Vec<String> = lines.iter().map(|line| format!("'{line}'")).collect();
    format!(
        "sed -i '/^  service {name} {{$/,/^  }}$/d' /etc/laft/system.stav \
         && sed -i '$d' /etc/laft/system.stav \
         && printf '%s\\n' {} >> /etc/laft/system.stav \
         && NO_COLOR=1 laft apply --yes; echo \"apply-status=$?\"; sleep 2",
        quoted.join(" ")
    )
}

/// The command that reports on the service `name`: the process id its
/// supervisor records, or `down` when it runs none; whether its directory
/// is in the scan directory of the supervisor; whether it has a logger;
/// the lines of its log file; and that file.
fn state(name: &str) -> String {
    format!(
        "d=/run/runit/service/{name}; p=$(cat $d/supervise/pid 2>/dev/null); \
         echo \"pid=${{p:-down}}\"; test -d $d && echo in-supervisor || echo gone; \
         test -e $d/log/run && echo logger || echo no-logger; \
         echo \"lines=$(grep -c . /var/log/{name}/current 2>/dev/null)\"; \
         cat /var/log/{name}/current 2>/dev/null"
    )
}

/// The command that reports whether the ready marker of the service
/// `name` exists: `present` or `absent`.
fn marker(name: &str) -> String {
    format!("test -e /run/runit/ready/{name} && echo present || echo absent")
}

/// The command that lists every service of the supervisor but the two
/// the scenario declares.
fn others() -> String {
    format!("{SERVICES} | grep -v '^{NAME}=' | grep -v '^{LATE}='")
}

#[cfg(test)]
#[path = "reconcile_tests.rs"]
mod tests;
