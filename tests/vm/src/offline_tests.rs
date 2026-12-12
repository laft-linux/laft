use super::{DONE, reported};

#[test]
fn a_status_on_the_line_of_the_firmware_is_read() {
    let output = concat!(
        "SeaBIOS (version rel-1.17.0-0-gb52ca86e094d-prebuilt.qemu.org)\r\n",
        "Booting from ROM..laft-vmtest: offline disk finished with status 0\r\n",
        "[    0.271977] reboot: Power down\r\n"
    );
    assert_eq!(reported(output), Some("0"));
}

#[test]
fn a_status_on_its_own_line_is_read() {
    let output = format!("laft-vmtest: end history\r\n{DONE}1\r\n");
    assert_eq!(reported(&output), Some("1"));
}

#[test]
fn no_status_is_found_before_the_init_reports_one() {
    assert_eq!(reported("Booting from ROM...\r\n"), None);
}
