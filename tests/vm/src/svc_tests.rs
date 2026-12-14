use super::{
    CHANGED, DOWN, ROTATION, RUNS, SERVICE, UP, VARIABLE, again, applies, pid_of, says,
    stopped_wait,
};

#[test]
fn the_service_names_its_start_and_prints_what_it_is_given() {
    assert_eq!(
        RUNS,
        "exec = [\"/usr/bin/sh\", \"-c\", \"echo vmtest-app started; while true; do if test -f \
         /run/vmtest-say; then while read l; do echo \\\"$l\\\"; done < /run/vmtest-say; \
         rm -f /run/vmtest-say; fi; sleep 0.2; done\"]"
    );
    assert_eq!(ROTATION, "rotate { size = 4096 }");
    assert_eq!(VARIABLE, "env = { \"LAFT_VMTEST\" = \"one\" }");
    assert_eq!(SERVICE, [RUNS, ROTATION]);
    assert_eq!(CHANGED, [VARIABLE, RUNS, ROTATION]);
}

#[test]
fn no_line_of_the_configuration_holds_a_single_quote() {
    for line in SERVICE.iter().chain(&CHANGED) {
        assert!(!line.contains('\''), "{line}");
    }
}

#[test]
fn the_apply_replaces_the_declaration_and_applies_once() {
    assert_eq!(
        applies(&SERVICE),
        format!(
            "sed -i '/^  service vmtest-app {{$/,/^  }}$/d' /etc/laft/system.stav \
             && sed -i '$d' /etc/laft/system.stav \
             && printf '%s\\n' '  service vmtest-app {{' '    {RUNS}' '    {ROTATION}' '  }}' '}}' \
             >> /etc/laft/system.stav \
             && NO_COLOR=1 laft apply --yes; echo \"apply-status=$?\""
        )
    );
    assert!(applies(&CHANGED).contains(&format!(
        "'  service vmtest-app {{' '    {VARIABLE}' '    {RUNS}' '    {ROTATION}' '  }}' '}}'"
    )));
}

#[test]
fn the_wait_for_a_new_process_is_bounded() {
    assert_eq!(
        again("169", 1),
        "i=0; while p=$(cat /run/runit/service/vmtest-app/supervise/pid); \
         test \"$p\" = '169' || test -z \"$p\" || ! test -e /run/runit/ready/vmtest-app \
         || test \"$(grep -c 'vmtest-app started' /var/log/vmtest-app/current)\" -le 1; \
         do sleep 0.25; i=$((i+1)); test \"$i\" -lt 60 || break; done; \
         echo \"lines=$(grep -c 'vmtest-app started' /var/log/vmtest-app/current)\"; \
         NO_COLOR=1 laft --json svc status vmtest-app"
    );
}

#[test]
fn the_wait_for_a_stop_needs_no_process_and_no_ready_marker() {
    assert_eq!(
        stopped_wait(),
        "i=0; while { test -s /run/runit/service/vmtest-app/supervise/pid \
         || test -e /run/runit/ready/vmtest-app; } && test \"$i\" -lt 60; \
         do sleep 0.25; i=$((i+1)); done; NO_COLOR=1 laft --json svc status vmtest-app"
    );
}

#[test]
fn the_process_id_is_read_behind_its_key() {
    let up = "lines=2\r\n{\"laft_json\":1,\"services\":[{\"name\":\"vmtest-app\",\"pid\":208,\
              \"ready\":true,\"state\":\"up\",\"uptime_secs\":0}]}\r\n";
    assert_eq!(pid_of(up).as_deref(), Some("208"));
    assert_eq!(
        pid_of("{\"name\":\"vmtest-app\",\"pid\":null,\"ready\":false,\"state\":\"down\"}"),
        None
    );
    assert_eq!(pid_of("no record"), None);
}

#[test]
fn the_records_name_the_state_of_the_service() {
    assert_eq!(UP, ",\"ready\":true,\"state\":\"up\",\"uptime_secs\":");
    assert_eq!(
        DOWN,
        "\"name\":\"vmtest-app\",\"pid\":null,\"ready\":false,\"state\":\"down\",\
         \"uptime_secs\":null"
    );
}

#[test]
fn the_line_the_service_prints_is_put_in_place_by_a_rename() {
    assert_eq!(
        says("before-rotation"),
        "printf '%s\\n' 'before-rotation' > /run/vmtest-say.new && \
         mv /run/vmtest-say.new /run/vmtest-say"
    );
}
