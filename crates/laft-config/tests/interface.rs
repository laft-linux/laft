//! The host interface of the system configuration.

mod support;

use stav::{Diagnostics, Host, ImportRoot, MemoryLoader};
use support::DISKS;

/// Checks `body` as the system of `system.stav` against the interface.
fn check(body: &str) -> Result<stav::Checked, Diagnostics> {
    let interface = laft_config::interface().expect("the interface is written");
    let text = format!("import \"std/services\" as services\nsystem {{\n{DISKS}\n{body}\n}}\n");
    let loader = MemoryLoader::new().with_file("etc/system.stav", text);
    let (host, mut root) =
        Host::from_interface("system.stav", &interface, loader).expect("the interface is valid");
    root.entries.push("etc/system.stav".into());
    root.import_roots.push(ImportRoot::new("etc"));
    stav::check(&host, &root)
}

#[test]
fn a_configuration_checks_against_the_interface_with_any_package_options() {
    let body = "hostname = \"forge\"\ninclude services.sshd()\n\
                package { greeting { mood = loud } }\n\
                view dev { packages = [ripgrep]\n package { hello { banner = true } } }";
    let checked = check(body);
    assert!(checked.is_ok(), "{}", checked.err().unwrap());
}

#[test]
fn a_type_error_is_found_through_the_interface() {
    let errors = check("hostname = 1").expect_err("a hostname is a string");
    let codes: Vec<&str> = errors.iter().map(|item| item.diagnostic.code).collect();
    assert_eq!(codes, ["E0401"], "{errors}");
}

#[test]
fn the_interface_is_the_same_every_time() {
    let first = laft_config::interface().expect("written");
    assert_eq!(first, laft_config::interface().expect("written"));
    assert!(first.contains("#! module std/services\n"), "{first}");
    assert!(first.contains("#! module std/desktop\n"), "{first}");
}
