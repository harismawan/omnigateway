#![forbid(unsafe_code)]
mod args;
mod commands;
mod context;
mod date;
mod output;
mod registry;
mod service;
use std::{io::IsTerminal, process::ExitCode};

pub fn run(argv: Vec<String>) -> ExitCode {
    if argv.iter().any(|s| s == "--version") {
        println!("{}", option_env!("OMNI_CLI_VERSION").unwrap_or("0.0.0-dev"));
        return ExitCode::SUCCESS;
    }
    let help = argv.iter().any(|s| matches!(s.as_str(), "--help" | "-h"));
    let Some((command, rest)) = args::resolve(&argv) else {
        if help || argv.iter().all(|s| s.starts_with('-')) {
            println!("{}", registry::help());
            return ExitCode::SUCCESS;
        }
        eprintln!(
            "unknown command: {}",
            argv.iter()
                .filter(|s| !s.starts_with('-'))
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
        );
        eprintln!("run omni --help for the command list");
        return ExitCode::from(2);
    };
    if help {
        println!("{}", registry::command_help(&command));
        return ExitCode::SUCCESS;
    }
    if command.starts_with("plugin ") {
        eprintln!("plugins are not supported in this release");
        return ExitCode::FAILURE;
    }
    let Some(command) = registry::implemented(&command) else {
        eprintln!("{command} is not yet available in the Rust CLI");
        return ExitCode::FAILURE;
    };
    if command != "list" {
        let result = args::parse_command(&rest, &command)
            .map_err(|e| (2, e))
            .and_then(|(flags, positional, allow)| {
                if command.starts_with("db-") {
                    if command == "db-restore" && positional.first().is_none_or(|id| id.is_empty())
                    {
                        return Err((2, "snapshot id is required".into()));
                    }
                    commands::database::run(&command, &flags, &positional).map_err(|e| (1, e))
                } else if command == "status" {
                    commands::status::run(&flags).map_err(|e| (1, e))
                } else if command == "health" {
                    commands::health::run(&flags).map_err(|e| (1, e))
                } else if service::owns(&command) {
                    service::run(&command, &flags)
                } else if command == "admin-set-password" {
                    commands::password::run(&flags).map_err(|e| (1, e))
                } else if command.starts_with("setup-") {
                    commands::setup::run(&command, &flags).map_err(|e| (1, e))
                } else if command.starts_with("models-") {
                    commands::models::run(&command, &flags, &positional, &allow)
                } else if command.starts_with("credentials-") {
                    commands::credentials::run(&command, &flags, &positional)
                } else if command == "connect" {
                    commands::oauth::connect(&flags, &positional)
                } else if command.starts_with("settings-") {
                    commands::settings::run(&command, &flags, &positional)
                } else if commands::observability::owns(&command) {
                    commands::observability::run(&command, &flags, &positional)
                } else {
                    commands::mutations::run(&command, &flags, &positional, &allow)
                }
            });
        return match result {
            Ok(out) => {
                if !commands::observability::owns(&command) && !service::owns(&command) {
                    println!("{out}");
                }
                if command.starts_with("setup-")
                    && let Ok((flags, _, _)) = args::parse_command(&rest, &command)
                    && !flags.contains_key("json")
                    && !flags.contains_key("key")
                {
                    eprintln!(
                        "no --key given: the files carry a placeholder, so paste your key over it"
                    );
                }
                ExitCode::SUCCESS
            }
            Err((code, error)) => {
                // Reporting a failed terminal write must not itself abort.
                let _reported = std::io::Write::write_fmt(
                    &mut std::io::stderr().lock(),
                    format_args!("{error}\n"),
                );
                if code == 2 {
                    let usage = registry::COMMANDS
                        .iter()
                        .find(|(n, _, _)| n.replace(' ', "-") == command)
                        .map(|(_, u, _)| *u);
                    eprintln!(
                        "usage: omni {}",
                        usage.unwrap_or_else(|| commands::mutations::usage(&command))
                    );
                }
                ExitCode::from(code)
            }
        };
    }
    let flags = match args::parse(&rest) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}\nusage: omni keys list");
            return ExitCode::from(2);
        }
    };
    let result = (|| {
        let store = context::open(&flags)?;
        let now = chrono::Utc::now().timestamp_millis();
        let data = omni_control::keys::list_keys(&store, now).map_err(|e| e.to_string())?;
        let color = !flags.contains_key("no-color")
            && std::env::var("NO_COLOR").unwrap_or_default().is_empty()
            && std::io::stdout().is_terminal();
        Ok::<_, String>(if flags.contains_key("json") {
            data.json()
        } else {
            output::human(&data, now, color)?
        })
    })();
    match result {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            let (stderr, code) = render_command_error(&e);
            eprint!("{stderr}");
            ExitCode::from(code)
        }
    }
}

fn render_command_error(error: &str) -> (String, u8) {
    (format!("{error}\n"), 1)
}

#[cfg(test)]
mod restore_error_tests {
    #[test]
    fn restore_failures_render_without_undo_or_cause() {
        use omni_control::database::{RestoreError, SwapFailedError};
        for cause in ["rename failed", "unlink failed", "reopen failed"] {
            for reopened in [true, false] {
                let error = RestoreError::Swap(SwapFailedError {
                    pre_restore_snapshot_id: "undo-id".into(),
                    cause: cause.into(),
                    reopened,
                });
                assert_eq!(
                    super::render_command_error(&error.to_string()),
                    (
                        "the database swap failed and the database may be incomplete\n".into(),
                        1
                    )
                );
            }
        }
        assert_eq!(
            super::render_command_error(
                &RestoreError::Ordinary("snapshot failed".into()).to_string()
            ),
            ("snapshot failed\n".into(), 1)
        );
    }
}
