use super::add_packages_and_user;

#[test]
fn the_configuration_installs_the_stand_ins_and_declares_the_user() {
    let mut config = include_str!("../system.stav").to_string();
    add_packages_and_user(&mut config).unwrap();
    assert!(config.contains(
        "packages = [busybox:static, runit:static, limine, laft, opendoas:static, shadow:static, libcap:static]"
    ));
    assert!(config.contains("group vmtest { gid = 1000 }\n"));
    assert!(
        config.contains("user vmtest { uid = 1000, group = vmtest, shell = \"/usr/bin/sh\" }\n")
    );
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
    assert!(error.starts_with("the configuration lacks   users {\n"));
}

#[test]
fn the_stand_ins_print_what_the_scenario_reads() {
    let doas = include_str!("../recipes/recipes/opendoas/doas.c");
    assert!(doas.contains("laft-vmtest: doas: euid=%u uid=%u"));
    assert!(doas.contains("execvp(argv[1], argv + 1)"));

    let newuidmap = include_str!("../recipes/recipes/shadow/newuidmap.c");
    assert!(newuidmap.contains("laft-vmtest: newuidmap: cap_setuid %s"));
    assert!(newuidmap.contains("1U << CAP_SETUID"));
    assert!(
        newuidmap.contains("effective ? \"effective\" : permitted ? \"permitted\" : \"missing\"")
    );

    let getcap = include_str!("../recipes/recipes/libcap/getcap.c");
    assert!(getcap.contains("\"security.capability\""));
    assert!(getcap.contains("first ? \" \" : \",\""));
    assert!(getcap.contains("first_group ? '=' : '+'"));
}

#[test]
fn the_recipes_request_the_privileges_the_scenario_finds() {
    let opendoas = include_str!("../recipes/recipes/opendoas/package.stav");
    assert!(opendoas.contains("setuid       = [\"usr/bin/doas\"]"));
    assert!(opendoas.contains("chmod 4755 \"$DESTDIR/usr/bin/doas\""));

    let shadow = include_str!("../recipes/recipes/shadow/package.stav");
    assert!(shadow.contains("caps         = { \"usr/bin/newuidmap\" = \"cap_setuid=ep\" }"));
}
