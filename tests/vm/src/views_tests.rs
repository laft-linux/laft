use super::add_views_and_users;

#[test]
fn the_configuration_installs_the_stand_ins_and_declares_the_users_and_views() {
    let mut config = include_str!("../system.stav").to_string();
    add_views_and_users(&mut config).unwrap();
    assert!(config.contains(
        "packages = [busybox:static, runit:static, limine, laft, opendoas:static, linux-pam@1.0:static]"
    ));
    assert!(
        config.contains("user tester { uid = 1001, group = testers, shell = \"/usr/bin/sh\" }\n")
    );
    assert!(config.contains("user dev { uid = 1002, group = dev, shell = \"/usr/bin/sh\" }\n"));
    assert!(config.contains(
        r#"view dev {
    inherit = system
    users  = ["dev"]
    groups = ["testers"]
  }
"#
    ));
    assert!(config.ends_with(
        r#"  view pam-next {
    inherit  = system
    packages = [linux-pam@1.1:static]
    users    = ["dev"]
  }
}
"#
    ));
    assert_eq!(config.matches("user root {").count(), 1);
}

#[test]
fn the_edit_needs_the_package_line_the_users_block_and_the_end() {
    let mut config = String::from("users {\n");
    let error = add_views_and_users(&mut config).unwrap_err();
    assert_eq!(
        error,
        "the configuration lacks packages = [busybox:static, runit:static, limine, laft]"
    );
    assert_eq!(config, "users {\n");

    let mut config = include_str!("../system.stav").replace("  users {\n", "");
    let error = add_views_and_users(&mut config).unwrap_err();
    assert!(error.starts_with("the configuration lacks   users {\n"));

    let mut config = include_str!("../system.stav")
        .trim_end_matches("}\n")
        .to_string();
    let error = add_views_and_users(&mut config).unwrap_err();
    assert_eq!(
        error,
        "the configuration lacks   getty { ttys = [\"ttyS0\"] }\n}\n"
    );
    assert!(config.contains("user dev {"));
    assert!(!config.contains("view pam-next {"));
}

#[test]
fn the_stand_ins_and_the_overlay_pin_what_the_scenario_reads() {
    let opendoas = include_str!("../recipes/recipes/opendoas/package.stav");
    assert!(opendoas.contains("deps         = [linux-pam]"));

    let base = include_str!("../recipes/recipes/linux-pam/package.stav");
    let next = include_str!("../overlays/pam-next/recipes/linux-pam/package.stav");
    for recipe in [base, next] {
        assert!(recipe.contains("echo \"echo laft-vmtest: linux-pam $LAFT_VERSION\""));
    }
    assert!(base.contains("version  = \"1.0\""));
    assert!(next.contains("version  = \"1.1\""));

    let overlay = include_str!("../overlays/pam-next/recipes.stav");
    assert!(overlay.contains("replace = [\"linux-pam\"]"));
}
