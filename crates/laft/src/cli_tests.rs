use super::*;

#[test]
fn unsafe_permissions_override_is_explicit_on_supported_commands() {
    for command in ["apply", "plan", "check", "upgrade"] {
        let cli = Cli::try_parse_from(["laft", command, "--allow-unsafe-permissions"])
            .expect("the command accepts the override");
        let enabled = match cli.command {
            Command::Plan(args) => args.allow_unsafe_permissions,
            Command::Apply {
                allow_unsafe_permissions,
                ..
            }
            | Command::Upgrade {
                allow_unsafe_permissions,
                ..
            }
            | Command::Check {
                allow_unsafe_permissions,
                ..
            } => allow_unsafe_permissions,
            _ => panic!("a supported command"),
        };
        assert!(enabled, "{command}");
        let cli = Cli::try_parse_from(["laft", command]).expect("valid command");
        let enabled = match cli.command {
            Command::Plan(args) => args.allow_unsafe_permissions,
            Command::Apply {
                allow_unsafe_permissions,
                ..
            }
            | Command::Upgrade {
                allow_unsafe_permissions,
                ..
            }
            | Command::Check {
                allow_unsafe_permissions,
                ..
            } => allow_unsafe_permissions,
            _ => panic!("a supported command"),
        };
        assert!(!enabled, "{command} is strict by default");
    }
}

#[test]
fn unsafe_permissions_override_is_not_global_or_shared_with_other_commands() {
    let commands: &[&[&str]] = &[
        &["--allow-unsafe-permissions", "check"],
        &["eval", "--allow-unsafe-permissions"],
        &["repo", "sync", "--allow-unsafe-permissions"],
        &["view", "build", "--allow-unsafe-permissions"],
        &["install", "--allow-unsafe-permissions"],
        &["fmt", "--allow-unsafe-permissions"],
        &["options", "--allow-unsafe-permissions"],
        &["search", "test", "--allow-unsafe-permissions"],
    ];
    for args in commands {
        let result = Cli::try_parse_from(std::iter::once("laft").chain(args.iter().copied()));
        let error = result.expect_err("the override is not accepted here");
        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::UnknownArgument,
            "{args:?}"
        );
    }
}
