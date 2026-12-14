//! What `laft svc` does on a booted machine: `status` reports a service
//! from the records of its supervisor, `stop`, `start` and `restart`
//! change what runs until the next apply, each command refuses what it
//! must refuse, and `log` prints a log and follows it across a rotation.

use std::path::Path;

use crate::qemu::{Accel, Machine};
use crate::{Paths, Result, check, fail, login, power_off, shell, start};

/// The service the scenario declares: it names its start in what it
/// prints, prints every line of `/run/vmtest-say` whenever the file
/// appears and removes the file. The lines it is given hold no space.
const RUNS: &str = "exec = [\"/usr/bin/sh\", \"-c\", \"echo vmtest-app started; while true; do if test -f /run/vmtest-say; \
     then while read l; do echo \\\"$l\\\"; done < /run/vmtest-say; rm -f /run/vmtest-say; fi; sleep 0.2; done\"]";

/// The log of the service rotates when a line would make its current
/// file larger than 4096 bytes.
const ROTATION: &str = "rotate { size = 4096 }";

/// A variable in the environment of the service.
const VARIABLE: &str = "env = { \"LAFT_VMTEST\" = \"one\" }";

/// The lines of the declaration of the service, logged, as the first
/// apply adds it.
const SERVICE: [&str; 2] = [RUNS, ROTATION];

/// The lines of the declaration with a variable in the environment,
/// which changes the configuration of the service.
const CHANGED: [&str; 3] = [VARIABLE, RUNS, ROTATION];

/// Prints the JSON record of the service as `laft svc status` reports it.
const JSON: &str = "NO_COLOR=1 laft --json svc status vmtest-app";

/// The rest of the JSON record of a running service, after its process
/// id: ready and up.
const UP: &str = ",\"ready\":true,\"state\":\"up\",\"uptime_secs\":";

/// The JSON record of a stopped service: down, without a process.
const DOWN: &str =
    "\"name\":\"vmtest-app\",\"pid\":null,\"ready\":false,\"state\":\"down\",\"uptime_secs\":null";

/// The file that holds the process id of what the supervisor of the
/// service runs, the service or its finish script. It is empty when the
/// supervisor runs nothing.
const PID: &str = "/run/runit/service/vmtest-app/supervise/pid";

/// The ready marker of the service.
const READY: &str = "/run/runit/ready/vmtest-app";

/// Counts the lines of the current log file of the service that name a
/// start.
const LINES: &str = "echo \"lines=$(grep -c 'vmtest-app started' /var/log/vmtest-app/current)\"";

/// Runs `laft svc stop`, with its status on a line of its own.
const STOP: &str = "NO_COLOR=1 laft svc stop vmtest-app; echo \"stop-status=$?\"";
/// Runs `laft svc start`, with its status on a line of its own.
const START: &str = "NO_COLOR=1 laft svc start vmtest-app; echo \"start-status=$?\"";
/// Runs `laft svc restart`, with its status on a line of its own.
const RESTART: &str = "NO_COLOR=1 laft svc restart vmtest-app; echo \"restart-status=$?\"";

/// Starts `laft svc log -f` in the background, writing to a file, and
/// saves its process id.
const FOLLOW: &str = "NO_COLOR=1 laft svc log -f vmtest-app > /run/vmtest-follow 2>&1 & \
     echo $! > /run/vmtest-follower.pid";

/// Waits up to five seconds until the follower printed the log so far,
/// then counts the lines of it that name a start.
const DUMP: &str = "i=0; while test \"$(grep -c 'vmtest-app started' /run/vmtest-follow)\" -lt 3 \
     && test \"$i\" -lt 50; do sleep 0.1; i=$((i+1)); done; \
     grep -c 'vmtest-app started' /run/vmtest-follow";

/// Waits up to ten seconds until the service consumed the file it was
/// given.
const CONSUMED: &str = "i=0; while test -e /run/vmtest-say && test \"$i\" -lt 100; do sleep 0.1; \
     i=$((i+1)); done; test ! -e /run/vmtest-say && echo consumed";

/// Waits up to ten seconds until the logger rotated the log, which it
/// names with a time stamp and the ending `.s`.
const ROTATED: &str = "i=0; while ! ls /var/log/vmtest-app/@*.s >/dev/null 2>&1 && \
     test \"$i\" -lt 100; do sleep 0.1; i=$((i+1)); done; \
     ls /var/log/vmtest-app/@*.s >/dev/null 2>&1 && echo rotated";

/// Waits up to ten seconds until the follower printed the line after the
/// rotation.
const SEEN: &str = "i=0; while ! grep -q after-rotation /run/vmtest-follow && \
     test \"$i\" -lt 100; do sleep 0.1; i=$((i+1)); done; \
     grep -q after-rotation /run/vmtest-follow && echo seen";

/// Waits up to five seconds until the follower printed the line before
/// the rotation.
const PRINTED_BEFORE: &str = "i=0; while ! grep -q before-rotation /run/vmtest-follow && \
     test \"$i\" -lt 50; do sleep 0.1; i=$((i+1)); done; \
     grep -q before-rotation /run/vmtest-follow && echo printed";

/// Ends the follower and waits up to five seconds until its process is
/// gone.
const ENDED: &str = "p=$(cat /run/vmtest-follower.pid); kill \"$p\"; i=0; \
     while test -e /proc/$p && test \"$i\" -lt 50; do sleep 0.1; i=$((i+1)); done; \
     test ! -e /proc/$p && echo follower-gone";

/// Prints what the follower printed without the time stamps of the
/// logger and without the lines of the starts, with the long line
/// shortened.
const PRINTED: &str = "sed 's/x\\{20,\\}/XS/' /run/vmtest-follow | cut -d' ' -f2- | \
     grep -v 'vmtest-app started'";

/// The command that makes the service print a line of 5000 characters.
const BIG: &str = "(head -c 5000 /dev/zero | tr '\\0' x; echo) > /run/vmtest-say.new && \
     mv /run/vmtest-say.new /run/vmtest-say";

/// Starts the installed system and checks what `laft svc` does on it.
/// The machine boots once and logs in. A first apply adds the logged
/// service vmtest-app, and `laft svc status` shows it up, ready and with
/// its process id, in JSON and in the table of the service and of every
/// service. The directory of its log and its file `current` belong to
/// the `log` account. `laft svc stop` ends its process and leaves it
/// down, `laft svc start` runs it again under a new process id, and
/// `laft svc restart` under another; each start adds a line to the log
/// of the service. `laft svc status` and `laft svc stop` refuse an
/// unknown service with status 2, `laft svc stop` refuses an early
/// service and a caller who is not root with status 1, and `laft svc
/// log` refuses a service that logs to the console with status 1. The
/// refusals leave the service under its process. `laft svc log` prints
/// the whole log. `laft svc log -f` prints on across a rotation: the
/// line before it, the end of the line that causes it and the line
/// after it, in this order. A line of 5000 characters rotates the log
/// when it would make its current file larger than 4096 bytes, and the
/// rotated file holds exactly 4096 bytes. With the line before the
/// rotation in the log, `laft svc log -n 2` prints it and the start
/// before it. After `laft svc stop`, an apply that changes the service
/// starts it again. The machine powers off with runit-init 0.
///
/// # Errors
///
/// Fails when a boot or a console check fails. The console log `svc.log`
/// stays for diagnosis.
pub(crate) fn boots(paths: &Paths, accel: Accel, disk: &Path, vars: &Path) -> Result<()> {
    let mut machine = start(paths, accel, disk, vars, "svc.log", None)?;
    login(&mut machine)?;
    let first = adds(&mut machine)?;
    let second = stops_and_starts(&mut machine, &first)?;
    let third = restarts(&mut machine, &second)?;
    refuses(&mut machine, &third)?;
    logs(&mut machine)?;
    configured_again(&mut machine, &third)?;
    power_off(&mut machine)
}

/// Requires that the first apply adds the service, that `laft svc
/// status` shows it up, ready and with its process id in JSON and in
/// both tables, and that the directory of its log and its file `current`
/// belong to the `log` account. Returns the process id.
fn adds(machine: &mut Machine) -> Result<String> {
    let applied = shell(machine, &applies(&SERVICE))?;
    check(
        "the first apply adds the service",
        &applied,
        "  services\r\n    + vmtest-app\r\n",
    )?;
    check("the apply succeeds", &applied, "apply-status=0\r\n")?;
    let pid = runs_again(machine, "", 0)?;
    check(
        "the table shows the service up, ready and with that process",
        &shell(machine, "NO_COLOR=1 laft svc status vmtest-app")?,
        &format!("vmtest-app  up     yes    {pid}"),
    )?;
    check(
        "the table of every service shows it too",
        &shell(machine, "NO_COLOR=1 laft svc status")?,
        &format!("vmtest-app     up     yes    {pid}"),
    )?;
    check(
        "the directory of the log and its current file belong to the log account",
        &shell(
            machine,
            "stat -c '%U:%G %a %n' /var/log/vmtest-app /var/log/vmtest-app/current",
        )?,
        "log:log 750 /var/log/vmtest-app\r\nlog:log 644 /var/log/vmtest-app/current\r\n",
    )?;
    Ok(pid)
}

/// Requires that `laft svc stop` ends the process `before` and leaves
/// the service down, and that `laft svc start` runs it again under a new
/// process id. Returns the new process id.
fn stops_and_starts(machine: &mut Machine, before: &str) -> Result<String> {
    check(
        "laft svc stop ends with status 0",
        &shell(machine, STOP)?,
        "stop-status=0\r\n",
    )?;
    stopped(machine, before)?;
    check(
        "laft svc start ends with status 0",
        &shell(machine, START)?,
        "start-status=0\r\n",
    )?;
    runs_again(machine, before, 1)
}

/// Requires that `laft svc restart` runs the service under a process id
/// other than `before`. Returns the new process id.
fn restarts(machine: &mut Machine, before: &str) -> Result<String> {
    check(
        "laft svc restart ends with status 0",
        &shell(machine, RESTART)?,
        "restart-status=0\r\n",
    )?;
    runs_again(machine, before, 2)
}

/// Requires that the service has stopped: its supervisor runs no
/// process, the service is no longer ready, `laft svc status` shows it
/// down in JSON and in the table, and the process `before` is gone.
/// A stop ends the process of the service and then runs its finish
/// script for the restart delay. The supervisor empties the pid file
/// before it writes the process id of the finish script, and the
/// script removes the ready marker once it runs, so this waits up to
/// fifteen seconds until the pid file is empty and the marker is gone.
fn stopped(machine: &mut Machine, before: &str) -> Result<()> {
    let waited = shell(machine, &stopped_wait())?;
    check(
        "laft svc status shows the service down without a process",
        &waited,
        DOWN,
    )?;
    check(
        "its table row says down and not ready",
        &shell(machine, "NO_COLOR=1 laft svc status vmtest-app")?,
        "vmtest-app  down   no     -    -",
    )?;
    check(
        "the process of the service ended",
        &shell(
            machine,
            &format!("test ! -e /proc/{before} && echo process-gone"),
        )?,
        "process-gone\r\n",
    )
}

/// The command that waits up to fifteen seconds until the pid file of
/// the service is empty and its ready marker is gone, then prints the
/// record of the service.
fn stopped_wait() -> String {
    format!(
        "i=0; while {{ test -s {PID} || test -e {READY}; }} && test \"$i\" -lt 60; \
         do sleep 0.25; i=$((i+1)); done; {JSON}"
    )
}

/// Requires that the service runs again: waits up to fifteen seconds
/// until its supervisor runs a process id other than `before`, which is
/// empty when nothing ran before, the service is ready and its log holds
/// more than `lines` lines that name a start. Requires then that the
/// log holds one more of them and that `laft svc status` shows the
/// service ready and up, and returns its process id. `laft svc stop`,
/// `start`, `restart` and an apply bring the service there in their own
/// time: a restart first runs the finish script of the service, and
/// `laft svc restart` may return before that.
fn runs_again(machine: &mut Machine, before: &str, lines: usize) -> Result<String> {
    let report = shell(machine, &again(before, lines))?;
    check(
        "the log of the service holds one more start",
        &report,
        &format!("lines={}\r\n", lines + 1),
    )?;
    let pid = running(&report)?;
    if pid == before {
        return Err(fail(format!(
            "the service still runs under process {pid} fifteen seconds later"
        )));
    }
    if !before.is_empty() {
        eprintln!("laft-vmtest: ok: the service runs under a new process, {before} then {pid}");
    }
    Ok(pid)
}

/// The command that waits up to fifteen seconds until the supervisor of
/// the service runs a process other than `before`, the service is ready
/// and more than `lines` lines of its log name a start, then counts
/// those lines and prints the record of the service.
fn again(before: &str, lines: usize) -> String {
    format!(
        "i=0; while p=$(cat {PID}); test \"$p\" = '{before}' || test -z \"$p\" \
         || ! test -e {READY} \
         || test \"$(grep -c 'vmtest-app started' /var/log/vmtest-app/current)\" -le {lines}; \
         do sleep 0.25; i=$((i+1)); test \"$i\" -lt 60 || break; done; {LINES}; {JSON}"
    )
}

/// Requires that `report`, which ends with the JSON record of the
/// service, shows the service ready and up, and returns its process id.
fn running(report: &str) -> Result<String> {
    let Some(pid) = pid_of(report) else {
        return Err(fail(format!(
            "the record of the service names no process:\n{report}"
        )));
    };
    check(
        "laft svc status shows the service ready and up",
        report,
        &format!("\"pid\":{pid}{UP}"),
    )?;
    Ok(pid)
}

/// The process id in the JSON record of the service in `report`, or
/// `None` when the record names none.
fn pid_of(report: &str) -> Option<String> {
    let pid: String = report
        .split_once("\"pid\":")?
        .1
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    (!pid.is_empty()).then_some(pid)
}

/// Requires that `laft svc status` and `laft svc stop` refuse an unknown
/// service with status 2, that `laft svc stop` refuses an early service
/// and a caller who is not root with status 1, and that the service
/// keeps its process `pid`.
fn refuses(machine: &mut Machine, pid: &str) -> Result<()> {
    check(
        "laft svc status refuses an unknown service",
        &shell(
            machine,
            "NO_COLOR=1 laft svc status vmtest-none; echo \"status-status=$?\"",
        )?,
        "error: no service vmtest-none is enabled\r\nstatus-status=2\r\n",
    )?;
    check(
        "laft svc stop refuses an unknown service",
        &shell(
            machine,
            "NO_COLOR=1 laft svc stop vmtest-none; echo \"stop-status=$?\"",
        )?,
        "error: no service vmtest-none is enabled\r\nstop-status=2\r\n",
    )?;
    check(
        "and an early service",
        &shell(
            machine,
            "NO_COLOR=1 laft svc stop mount-fs; echo \"stop-status=$?\"",
        )?,
        "mount-fs belongs to the early boot graph, which no supervisor runs\r\nstop-status=1\r\n",
    )?;
    check(
        "and a caller who is not root",
        &shell(
            machine,
            "su -s /usr/bin/sh nobody -c 'NO_COLOR=1 laft svc stop vmtest-app'; \
             echo \"stop-status=$?\"",
        )?,
        "laft svc stop needs root (try: doas laft svc stop)\r\nstop-status=1\r\n",
    )?;
    let after = running(&shell(machine, JSON)?)?;
    if after != pid {
        return Err(fail(format!(
            "a refusal changed the service: it ran under process {pid} and runs under {after}"
        )));
    }
    eprintln!("laft-vmtest: ok: the refusals change nothing");
    Ok(())
}

/// Requires that `laft svc log` prints the last lines of the log, that
/// it refuses a service that does not log to a file, and that `laft svc
/// log -f` prints on across a rotation: the line before the rotation,
/// the end of the line that causes it and the line after it, in this
/// order. The follower reads the log four times a second, so the
/// rotation waits until it printed the line before it. With that line
/// in the log, the last two lines differ from the first two, and
/// `laft svc log -n 2` prints them: a start and that line.
fn logs(machine: &mut Machine) -> Result<()> {
    check(
        "laft svc log prints the whole log while it is shorter than 50 lines",
        &shell(
            machine,
            "NO_COLOR=1 laft svc log vmtest-app | grep -c 'vmtest-app started'",
        )?,
        "3\r\n",
    )?;
    check(
        "laft svc log refuses a service that logs to the console",
        &shell(
            machine,
            "NO_COLOR=1 laft svc log vmtest-marker; echo \"log-status=$?\"",
        )?,
        "error: service vmtest-marker logs to the console, so it has no log file: its output \
         goes to /dev/console, which is the last console= device of the kernel command line\r\n\
         log-status=1\r\n",
    )?;
    shell(machine, FOLLOW)?;
    check(
        "the follower prints the log so far",
        &shell(machine, DUMP)?,
        "3\r\n",
    )?;
    check(
        "the service prints the line before the rotation",
        &shell(machine, &format!("{}; {CONSUMED}", says("before-rotation")))?,
        "consumed\r\n",
    )?;
    check(
        "and the follower prints it",
        &shell(machine, PRINTED_BEFORE)?,
        "printed\r\n",
    )?;
    let last = shell(
        machine,
        "NO_COLOR=1 laft svc log vmtest-app -n 2 | cut -d' ' -f2-",
    )?;
    if last.trim() != "vmtest-app started\r\nbefore-rotation" {
        return Err(fail(format!(
            "laft svc log -n 2 did not print the last two lines:\n{last}"
        )));
    }
    eprintln!("laft-vmtest: ok: laft svc log -n 2 prints the last two lines");
    check(
        "a line of 5000 characters rotates the log",
        &shell(machine, &format!("{BIG}; {ROTATED}"))?,
        "rotated\r\n",
    )?;
    check(
        "the rotated file holds exactly 4096 bytes",
        &shell(machine, "cat /var/log/vmtest-app/@*.s | wc -c")?,
        "4096\r\n",
    )?;
    check(
        "and the service prints the line after the rotation",
        &shell(machine, &format!("{}; {CONSUMED}", says("after-rotation")))?,
        "consumed\r\n",
    )?;
    check(
        "the follower prints the line after the rotation",
        &shell(machine, SEEN)?,
        "seen\r\n",
    )?;
    check(
        "the follower ends",
        &shell(machine, ENDED)?,
        "follower-gone\r\n",
    )?;
    let printed = shell(machine, PRINTED)?;
    if printed.trim() != "before-rotation\r\nXS\r\nafter-rotation" {
        return Err(fail(format!(
            "the follower did not print the three lines in order:\n{printed}"
        )));
    }
    eprintln!("laft-vmtest: ok: laft svc log -f prints on across a rotation");
    Ok(())
}

/// Requires that an apply which changes the service after `laft svc
/// stop` starts it again. The rotation moved every line of the log that
/// names a start into the rotated file, so the current file holds none.
fn configured_again(machine: &mut Machine, before: &str) -> Result<()> {
    check(
        "laft svc stop ends with status 0",
        &shell(machine, STOP)?,
        "stop-status=0\r\n",
    )?;
    stopped(machine, before)?;
    let applied = shell(machine, &applies(&CHANGED))?;
    check(
        "the apply restarts the service for its changed configuration",
        &applied,
        "vmtest-app  configuration changed\r\n",
    )?;
    check("the apply succeeds", &applied, "apply-status=0\r\n")?;
    runs_again(machine, before, 0).map(|_| ())
}

/// The command that makes the service print `line`: it writes the line
/// to a file and renames it into place, so that the service never reads
/// a half-written file. `line` holds no single quote.
fn says(line: &str) -> String {
    format!(
        "printf '%s\\n' '{line}' > /run/vmtest-say.new && mv /run/vmtest-say.new /run/vmtest-say"
    )
}

/// The command that replaces the declaration of the service with
/// `lines`, indented, and applies the result. Without colors, the plan
/// of the apply prints plain rows.
fn applies(lines: &[&str]) -> String {
    let mut declaration = vec!["  service vmtest-app {".to_owned()];
    declaration.extend(lines.iter().map(|line| format!("    {line}")));
    declaration.push("  }".to_owned());
    declaration.push("}".to_owned());
    let quoted: Vec<String> = declaration.iter().map(|line| format!("'{line}'")).collect();
    format!(
        "sed -i '/^  service vmtest-app {{$/,/^  }}$/d' /etc/laft/system.stav \
         && sed -i '$d' /etc/laft/system.stav \
         && printf '%s\\n' {} >> /etc/laft/system.stav \
         && NO_COLOR=1 laft apply --yes; echo \"apply-status=$?\"",
        quoted.join(" ")
    )
}

#[cfg(test)]
#[path = "svc_tests.rs"]
mod tests;
