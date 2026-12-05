use super::*;

#[test]
fn the_first_line_is_the_message_and_the_rest_is_context() {
    let failure = Failure::general("view \"system\": 1 path conflict\n  usr/bin/vi\n");
    assert_eq!(failure.message, "view \"system\": 1 path conflict");
    assert_eq!(failure.context, ["  usr/bin/vi"]);
    assert_eq!(failure.exit, exit::FAILURE);
}

#[test]
fn alternatives_errors_are_conflicts_and_other_resolution_errors_are_not() {
    let alternative = laft_resolve::Error {
        view: "system".into(),
        kind: Box::new(laft_resolve::ErrorKind::AlternativeAmbiguous {
            group: "vi".parse().expect("valid"),
            members: vec![
                "neovim".parse().expect("valid"),
                "vim".parse().expect("valid"),
            ],
        }),
    };
    assert_eq!(Failure::from(alternative).exit, exit::CONFLICT);
    let missing = laft_resolve::Error {
        view: "system".into(),
        kind: Box::new(laft_resolve::ErrorKind::NoCandidate {
            request: "htpo".into(),
            target: "htpo".parse().expect("valid"),
            origin: "/etc/laft/system.stav:3:14".into(),
            available: vec![],
            replaced_by: vec![],
        }),
    };
    let failure = Failure::from(missing);
    assert_eq!(failure.exit, exit::RESOLVE);
    assert_eq!(failure.code.as_deref(), Some("S001"));
}

#[test]
fn a_busy_lock_and_path_conflicts_keep_their_meaning() {
    let conflicts = laft_store::Error::Conflicts {
        view: "system".into(),
        conflicts: vec![laft_store::Conflict {
            path: "usr/bin/vi".into(),
            owners: vec!["neovim 0.11.4-r1".into(), "vim 9.1-r1".into()],
        }],
    };
    let failure = Failure::from(conflicts);
    assert_eq!(failure.exit, exit::CONFLICT);
    assert!(failure.context.iter().any(|c| c.contains("usr/bin/vi")));
}

#[test]
fn only_permission_errors_suppress_the_human_configuration_summary() {
    for (items, expected) in [
        (
            vec![
                stav::Diagnostic::error("C1304", stav::Span { start: 0, end: 0 }, "unsafe file"),
                stav::Diagnostic::warning("W0302", stav::Span { start: 0, end: 0 }, "unused let"),
            ],
            true,
        ),
        (
            vec![
                stav::Diagnostic::error("C1304", stav::Span { start: 0, end: 0 }, "unsafe file"),
                stav::Diagnostic::error(
                    "E0603",
                    stav::Span { start: 0, end: 0 },
                    "division by zero",
                ),
            ],
            false,
        ),
        (
            vec![stav::Diagnostic::warning(
                "C1304",
                stav::Span { start: 0, end: 0 },
                "unsafe file",
            )],
            false,
        ),
    ] {
        let report =
            laft_config::Report::default().with_items(items.into_iter().map(|diagnostic| {
                stav::FileDiagnostic {
                    file: None,
                    diagnostic,
                }
            }));
        let failure = Failure::config(report);
        assert_eq!(failure.permission_denial(), expected);
        assert!(failure.message.starts_with("the configuration has "));
    }
    assert!(!Failure::general("another failure").permission_denial());
}
