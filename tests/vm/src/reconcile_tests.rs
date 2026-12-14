use super::{
    CONSOLE, DISABLED, ENVIRONMENT, GENERATION, LATE, LOGGED, NAME, RUNS, SERVICES, SLEEPS,
    UNREADY, VARIABLE, applies, generation, marker, others, pid, restarted, state,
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
fn the_late_service_checks_a_command_that_fails() {
    assert_eq!(LATE, "vmtest-late");
    assert_eq!(
        SLEEPS,
        "exec = [\"/usr/bin/sh\", \"-c\", \"exec sleep 2147483647\"]"
    );
    assert_eq!(
        UNREADY,
        [
            SLEEPS,
            "ready = check(cmd = [\"/usr/bin/false\"], timeout = 3)",
        ]
    );
}

#[test]
fn the_apply_replaces_the_declaration_and_applies_once() {
    assert!(applies(NAME, &CONSOLE).starts_with(
        "sed -i '/^  service vmtest-app {$/,/^  }$/d' /etc/laft/system.stav \
         && sed -i '$d' /etc/laft/system.stav \
         && printf '%s\\n' '  service vmtest-app {' \
         '    env = { \"LAFT_VMTEST\" = \"one\" }' \
         '    exec = [\"/usr/bin/sh\", \"-c\", \"echo vmtest-app started with ${LAFT_VMTEST:-none}; exec sleep 2147483647\"]' \
         '    log = console' '  }' '}' >> /etc/laft/system.stav \
         && NO_COLOR=1 laft apply --yes; echo \"apply-status=$?\"; sleep 2"
    ));
    assert!(
        applies(NAME, &DISABLED)
            .contains("printf '%s\\n' '  service vmtest-app {' '    enable = false' '  }' '}'")
    );
    assert!(
        applies(LATE, &UNREADY)
            .starts_with("sed -i '/^  service vmtest-late {$/,/^  }$/d' /etc/laft/system.stav")
    );
    assert!(applies(LATE, &UNREADY).contains(
        "'  service vmtest-late {' '    exec = [\"/usr/bin/sh\", \"-c\", \"exec sleep 2147483647\"]' \
         '    ready = check(cmd = [\"/usr/bin/false\"], timeout = 3)' '  }' '}'"
    ));
}

#[test]
fn every_service_but_the_two_declared_ones_is_listed_with_its_process() {
    assert_eq!(NAME, "vmtest-app");
    assert!(SERVICES.starts_with(
        "for s in /run/runit/service/*; do test -d \"$s/supervise\" || continue; \
         p=$(cat \"$s/supervise/pid\" 2>/dev/null); "
    ));
    assert!(SERVICES.ends_with("printf '%s=%s\\n' \"${s##*/}\" \"${p:-down}\"; done"));
    assert_eq!(
        others(),
        format!("{SERVICES} | grep -v '^vmtest-app=' | grep -v '^vmtest-late='")
    );
}

#[test]
fn the_report_and_the_marker_name_their_service() {
    assert!(state(NAME).starts_with(
        "d=/run/runit/service/vmtest-app; p=$(cat $d/supervise/pid 2>/dev/null); \
         echo \"pid=${p:-down}\"; test -d $d && echo in-supervisor || echo gone; "
    ));
    assert!(state(NAME).ends_with(
        "echo \"lines=$(grep -c . /var/log/vmtest-app/current 2>/dev/null)\"; \
         cat /var/log/vmtest-app/current 2>/dev/null"
    ));
    assert!(state(LATE).starts_with("d=/run/runit/service/vmtest-late; "));
    assert!(state(LATE).ends_with("cat /var/log/vmtest-late/current 2>/dev/null"));
    assert_eq!(
        marker(NAME),
        "test -e /run/runit/ready/vmtest-app && echo present || echo absent"
    );
    assert_eq!(
        marker(LATE),
        "test -e /run/runit/ready/vmtest-late && echo present || echo absent"
    );
    assert_eq!(
        GENERATION,
        "readlink /run/laft/system; laft --json boot list | tr '}' '\\n' \
         | grep '\"default\":true' | grep -o '\"generation\":[0-9]*'"
    );
}

#[test]
fn the_generation_is_the_one_that_is_active_and_default() {
    assert_eq!(
        generation("\r\nmounts/6\r\n\"generation\":6\r\n").unwrap(),
        "6"
    );
    assert!(generation("\r\nmounts/6\r\n\"generation\":5\r\n").is_err());
    assert!(generation("\r\nmounts/6\r\n").is_err());
    assert!(generation("\r\nmounts/x\r\n\"generation\":x\r\n").is_err());
    assert!(generation("").is_err());
    assert!(generation("\r\nmounts/6\r\n\"generation\":6\r\n\"generation\":5\r\n").is_err());
    assert_eq!(
        generation("\r\nmounts/12\r\n\"generation\":12\r\n").unwrap(),
        "12"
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
