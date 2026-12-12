use super::{MARKER, check_root};

#[test]
fn the_configuration_makes_the_system_check_the_root_filesystem_with_the_stand_in() {
    let mut config = include_str!("../system.stav").to_string();
    check_root(&mut config).unwrap();
    assert!(
        config
            .contains("packages = [busybox:static, runit:static, limine, laft, e2fsprogs:static]")
    );
    assert!(config.contains("fs \"/\" { fsck = true }"));
    assert!(
        config.contains("# The initramfs checks the root filesystem with the stand-in for e2fsck.")
    );
    assert!(!config.contains("fsck = false"));
    assert!(!config.contains("needs no e2fsck"));
}

#[test]
fn a_configuration_without_an_edited_line_is_refused() {
    let mut config = String::from("packages = [busybox]\n");
    let error = check_root(&mut config).unwrap_err();
    assert_eq!(
        error,
        "the configuration lacks packages = [busybox:static, runit:static, limine, laft]"
    );
    assert_eq!(config, "packages = [busybox]\n");

    let mut config = include_str!("../system.stav").replace("fsck = false", "fsck = true");
    let error = check_root(&mut config).unwrap_err();
    assert!(error.starts_with("the configuration lacks # The root filesystem is not checked"));
}

#[test]
fn the_stand_in_reads_the_marker_the_scenario_writes() {
    let stand_in = include_str!("../recipes/recipes/e2fsprogs/e2fsck");
    assert!(stand_in.contains("mount -t vfat /dev/vda1 /vmtest-esp"));
    assert!(stand_in.contains("exit \"$status\""));
    assert!(stand_in.contains("laft-vmtest: e2fsck $*"));
    assert!(stand_in.contains(&format!("rm -f /vmtest-esp/{MARKER}")));
    assert!(stand_in.contains("'' | *[!0-9]*) exit 0 ;;"));
}
