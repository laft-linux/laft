use super::{
    CONSOLE, DISABLED, ENVIRONMENT, LOGGED, MARKER, NAME, RUNS, SERVICES, STATE, VARIABLE, applies,
    others, pid, restarted,
};

#[test]
fn the_service_names_its_start_with_its_variable_and_runs_on() {
    assert_eq!(
        RUNS,
        "exec = [\"/usr/bin/sh\", \"-c\", \
         \"echo vmtest-app started with ${LAFT_VMTEST:-none}; exec sleep 2147483647\"]"
    );
    assert_eq!(LOGGED, [RUNS]);
    assert_eq!(VARIABLE, [ENVIRONMENT, RUNS]);
    assert_eq!(CONSOLE, [ENVIRONMENT, RUNS, "log = console"]);
    assert_eq!(DISABLED, ["enable = false"]);
}

#[test]
fn the_apply_replaces_the_declaration_and_applies_once() {
    assert!(applies(&CONSOLE).starts_with(
        "sed -i '/^  service vmtest-app {$/,/^  }$/d' /etc/laft/system.stav \
         && sed -i '$d' /etc/laft/system.stav \
         && printf '%s\\n' '  service vmtest-app {' \
         '    env = { \"LAFT_VMTEST\" = \"one\" }' \
         '    exec = [\"/usr/bin/sh\", \"-c\", \"echo vmtest-app started with ${LAFT_VMTEST:-none}; exec sleep 2147483647\"]' \
         '    log = console' '  }' '}' >> /etc/laft/system.stav \
         && NO_COLOR=1 laft apply --yes; echo \"apply-status=$?\"; sleep 2"
    ));
    assert!(
        applies(&DISABLED)
            .contains("printf '%s\\n' '  service vmtest-app {' '    enable = false' '  }' '}'")
    );
}

#[test]
fn every_service_but_the_declared_one_is_listed_with_its_process() {
    assert_eq!(NAME, "vmtest-app");
    assert!(SERVICES.starts_with(
        "for s in /run/runit/service/*; do test -d \"$s/supervise\" || continue; \
         p=$(cat \"$s/supervise/pid\" 2>/dev/null); "
    ));
    assert!(SERVICES.ends_with("printf '%s=%s\\n' \"${s##*/}\" \"${p:-down}\"; done"));
    assert_eq!(others(), format!("{SERVICES} | grep -v '^vmtest-app='"));
}

#[test]
fn the_report_reads_the_supervisor_the_marker_and_the_log() {
    assert!(STATE.starts_with(
        "d=/run/runit/service/vmtest-app; p=$(cat $d/supervise/pid 2>/dev/null); \
         echo \"pid=${p:-down}\"; test -d $d && echo in-supervisor || echo gone; "
    ));
    assert!(STATE.ends_with(
        "echo \"lines=$(grep -c . /var/log/vmtest-app/current 2>/dev/null)\"; \
         cat /var/log/vmtest-app/current 2>/dev/null"
    ));
    assert_eq!(
        MARKER,
        "test -e /run/runit/ready/vmtest-app && echo present || echo absent"
    );
}

#[test]
fn the_process_id_is_the_one_the_supervisor_records() {
    assert_eq!(pid("\r\npid=187\r\nin-supervisor\r\n").unwrap(), "187");
    assert!(pid("pid=down\r\ngone\r\n").is_err());
    assert!(pid("pid=\r\n").is_err());
    assert!(pid("pid=18x\r\n").is_err());
    assert!(pid("").is_err());
}

#[test]
fn a_restart_needs_another_process() {
    assert_eq!(restarted("pid=190\r\n", "187").unwrap(), "190");
    assert!(restarted("pid=187\r\n", "187").is_err());
    assert!(restarted("pid=down\r\n", "187").is_err());
}
