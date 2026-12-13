use super::{
    COLLECT, INHERITED, PINNED, SESSION, add_packages_and_user, applies, ends, private, replacement,
};

#[test]
fn the_configuration_installs_the_stand_ins_and_declares_the_user_and_no_view() {
    let mut config = include_str!("../system.stav").to_string();
    add_packages_and_user(&mut config).unwrap();
    assert!(config.contains(
        "packages = [busybox:static, runit:static, limine, laft, opendoas:static, linux-pam@1.0:static, evil-so:static]"
    ));
    assert!(config.contains("user dev { uid = 1002, group = dev, shell = \"/usr/bin/sh\" }\n"));
    assert!(!config.contains("view "));
    assert_eq!(config.matches("user root {").count(), 1);
}

#[test]
fn the_edit_needs_the_package_line_and_the_users_block() {
    let mut config = String::from("users {\n");
    let error = add_packages_and_user(&mut config).unwrap_err();
    assert_eq!(
        error,
        "the configuration lacks packages = [busybox:static, runit:static, limine, laft]"
    );
    assert_eq!(config, "users {\n");

    let mut config = include_str!("../system.stav").replace("  users {\n", "");
    let error = add_packages_and_user(&mut config).unwrap_err();
    assert_eq!(error, "the configuration lacks   users {\n");
}

#[test]
fn the_applies_add_the_view_and_then_replace_it() {
    let first = applies(&INHERITED, "$d");
    assert!(first.starts_with(
        "sed -i '$d' /etc/laft/system.stav && printf '%s\\n' '  view dev {' \
         '    inherit = system' '    users   = [\"dev\"]' '  }' '}' >> /etc/laft/system.stav"
    ));
    assert!(first.ends_with("laft apply --yes; echo \"apply-status=$?\""));

    let second = applies(&PINNED, "/^  view dev {$/,$d");
    assert!(second.starts_with("sed -i '/^  view dev {$/,$d' /etc/laft/system.stav && "));
    assert!(
        second.contains(
            "'    packages = [linux-pam@1.1:static]' '    users    = [\"dev\"]' '  }' '}'"
        )
    );
}

#[test]
fn a_private_command_gives_its_script_to_a_shell_in_one_argument() {
    assert_eq!(
        private("echo 'x'"),
        "unshare -m /usr/bin/sh -c 'echo '\\''x'\\'''"
    );
}

#[test]
fn a_replaced_record_is_copied_out_swapped_entered_and_put_back() {
    let script = replacement("/laft/views/dev/1", "view.json", "mkfifo view.json");
    assert!(
        script
            .starts_with("mount --make-rprivate /; mount -o remount,bind,rw,nosuid,nodev /laft; ")
    );
    assert!(script.contains(
        "mount -o remount,bind,rw,nodev /run/laft/$S; cd /laft/views/dev/1; \
         cp -p view.json /tmp/outside/view.json; rm view.json; mkfifo view.json; \
         laft-enter dev /usr/bin/id -u; echo \"enter-status=$?\"; \
         rm -f view.json; cp -p /tmp/outside/view.json view.json"
    ));
    assert!(script.ends_with("cp -p /tmp/outside/view.json view.json"));
}

#[test]
fn the_session_and_the_collection_name_what_the_scenario_reads() {
    assert!(SESSION.contains("laft-enter dev /usr/bin/sh -c 'echo $$ > /tmp/session.pid; "));
    assert!(SESSION.contains("sleep 600 & echo $! > /tmp/sleeper.pid; "));
    assert!(SESSION.ends_with("test -e /tmp/started && echo session-running"));

    let ended = ends("/tmp/sleeper.pid");
    assert!(ended.starts_with("kill $(cat /tmp/sleeper.pid); "));
    assert!(ended.ends_with("echo still-running || echo ended"));

    assert!(COLLECT.starts_with("laft gc --keep-generations 1 --keep-days 0 --explain; "));
    assert!(
        COLLECT
            .ends_with("test -d /laft/views/dev/1 && echo version-present || echo version-absent")
    );
}

#[test]
fn the_shared_library_marks_the_process_that_loads_it_and_ships_as_text() {
    let source = include_str!("../recipes/recipes/evil-so/evil.c");
    assert!(source.contains("__attribute__((constructor)) static void mark(void)"));
    assert!(source.contains("\"/tmp/evil-loaded\""));
    assert!(source.contains("\"euid=\""));
    assert!(source.contains("\" uid=\""));

    let recipe = include_str!("../recipes/recipes/evil-so/package.stav");
    assert!(recipe.contains("$CC -shared -fPIC -nostdlib -g0 -o"));
    assert!(recipe.contains("base64 -w 0"));
    assert!(recipe.contains("usr/bin/evil.so.b64"));
}
