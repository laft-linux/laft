use super::{FAILING, FAILURES, LINE, LINKS, MISSING, SWITCHED, appends};

#[test]
fn the_service_names_itself_on_the_console_and_runs_on() {
    assert_eq!(SWITCHED[0], "  service vmtest-switched {");
    assert!(SWITCHED[1].contains(&format!("echo {LINE}; exec sleep 2147483647")));
    assert_eq!(SWITCHED[2], "    log = console");
    assert_eq!(SWITCHED[3], "  }");
}

#[test]
fn the_appended_lines_hold_no_single_quote() {
    for line in SWITCHED.iter().chain(&MISSING) {
        assert!(!line.contains('\''), "{line}");
    }
}

#[test]
fn the_filesystem_names_a_device_the_machine_does_not_have() {
    assert_eq!(
        MISSING,
        ["  fs \"/mnt/vmtest\" { device = \"/dev/vmtest-none\", fstype = ext4 }"]
    );
}

#[test]
fn the_failures_name_the_failed_service_and_what_runs_after_it() {
    assert_eq!(
        FAILING,
        "mount-fs failed\r\nrandom-seed skipped\r\nswap skipped\r\nsysctl skipped\r\n"
    );
    let mut sorted: Vec<&str> = FAILING.lines().collect();
    sorted.sort_unstable();
    assert_eq!(sorted, FAILING.lines().collect::<Vec<_>>());
    assert_eq!(
        FAILURES,
        "if test -e /run/laft/boot-failures; then sort /run/laft/boot-failures; \
         else echo none; fi"
    );
    assert_eq!(
        LINKS,
        "readlink /run/laft/system; readlink /run/laft/booted"
    );
}

#[test]
fn the_command_appends_the_lines_and_applies_once() {
    assert_eq!(
        appends(&MISSING),
        "sed -i '$d' /etc/laft/system.stav && printf '%s\\n' \
         '  fs \"/mnt/vmtest\" { device = \"/dev/vmtest-none\", fstype = ext4 }' '}' \
         >> /etc/laft/system.stav \
         && NO_COLOR=1 laft apply --yes; echo \"apply-status=$?\""
    );
    assert_eq!(
        appends(&SWITCHED),
        "sed -i '$d' /etc/laft/system.stav && printf '%s\\n' '  service vmtest-switched {' \
         '    exec = [\"/usr/bin/sh\", \"-c\", \"echo laft-vmtest: switched service is running; \
         exec sleep 2147483647\"]' '    log = console' '  }' '}' >> /etc/laft/system.stav \
         && NO_COLOR=1 laft apply --yes; echo \"apply-status=$?\""
    );
}
