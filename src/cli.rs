//! Per-invocation presentation. Clap still owns parsing, validation, the
//! version output, exit statuses and the machine names of every option.
use crate::{
    Cli,
    language::{self, Language, Msg},
};
use clap::{Command, CommandFactory, Parser, error::ErrorKind};
use serde_json::json;
use std::{ffi::OsString, fmt::Write, process::ExitCode};

pub fn run() -> ExitCode {
    let args = match Cli::try_parse() {
        Ok(args) => args,
        Err(error) => return usage(error),
    };
    let locale = language::resolve("cli", args.language.as_deref().unwrap_or_default());
    match super::execute(args, locale) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!(
                "{}: {}",
                locale.format("cli.error", &json!({})),
                failure(locale, &error)
            );
            ExitCode::FAILURE
        }
    }
}

// Print only the public outer diagnostic, never anyhow's full chain, the
// invocation (which may contain secrets), or a backtrace.
fn failure(locale: Language, error: &anyhow::Error) -> String {
    if let Some(text) = crate::problem::presentation(error) {
        return text.render(locale);
    }
    // A fixed Msg in anyhow::Context has no parameters. Only translate it
    // when it is already the public diagnostic. A nested Text may include
    // private arguments and must never be recovered via downcast_ref.
    if let Some(message) = error.downcast_ref::<Msg>()
        && message.to_string() == error.to_string()
    {
        return message.presentation().render(locale);
    }
    if let Some(io) = error.downcast_ref::<std::io::Error>()
        && let Some(number) = io.raw_os_error()
    {
        return format!(
            "{} · {}",
            locale.format("cli.system", &json!({})),
            std::io::Error::from_raw_os_error(number)
        );
    }
    locale.format("cli.failed", &json!({}))
}

// Help and argument errors are produced before Clap returns a Cli. Read
// only the two global options at this stage. This never dispatches a command.
fn help_target(
    root: &Command,
    args: impl Iterator<Item = OsString>,
    mut tag: String,
) -> (&Command, Language) {
    let mut args = args;
    let mut command = None;
    while let Some(value) = args.next() {
        let Some(arg) = value.to_str() else { continue };
        match arg {
            "--" => break,
            "--home" => {
                args.next();
            }
            "--language" => {
                tag = args
                    .next()
                    .and_then(|v| v.into_string().ok())
                    .unwrap_or_default()
            }
            _ if arg.starts_with("--language=") => tag = arg["--language=".len()..].to_owned(),
            "help" => (),
            _ if command.is_none() => {
                command = root.find_subcommand(arg).filter(|v| !v.is_hide_set())
            }
            _ => (),
        }
    }
    (command.unwrap_or(root), language::resolve("cli", &tag))
}

fn usage(error: clap::Error) -> ExitCode {
    use ErrorKind::*;
    if error.kind() == DisplayVersion {
        error.exit()
    }
    let mut root = Cli::command();
    root.build();
    let (cmd, language) = help_target(
        &root,
        std::env::args_os().skip(1),
        std::env::var("ARIVO_LANGUAGE").unwrap_or_default(),
    );
    let code = error.exit_code();
    match error.kind() {
        DisplayHelp => print!("{}", help(cmd, language)),
        DisplayHelpOnMissingArgumentOrSubcommand => eprint!("{}", help(cmd, language)),
        kind => {
            let key = match kind {
                InvalidValue | ValueValidation | TooFewValues | TooManyValues
                | WrongNumberOfValues => "cli.invalid_value",
                InvalidSubcommand | MissingSubcommand => "cli.invalid_command",
                UnknownArgument => "cli.unknown_option",
                MissingRequiredArgument => "cli.missing",
                ArgumentConflict => "cli.conflict",
                _ => "cli.invalid",
            };
            let name = invocation(cmd);
            // Show only known option names. Clap may include user input in
            // contexts such as the unknown argument or its supplied value.
            let flags = std::env::args_os()
                .skip(1)
                .filter_map(|s| s.into_string().ok())
                .filter_map(|s| {
                    s.strip_prefix("--")
                        .map(|v| v.split('=').next().unwrap().to_owned())
                })
                .filter(|s| {
                    cmd.get_arguments()
                        .any(|a| a.get_long() == Some(s.as_str()))
                })
                .map(|s| format!("--{s}"))
                .collect::<Vec<_>>()
                .join(" ");
            eprintln!(
                "{}: {} {flags}\n{}",
                language.format("cli.error", &json!({})),
                language.format(key, &json!({})),
                language.format("cli.help_hint", &json!({"command":name}))
            );
        }
    }
    ExitCode::from(code as u8)
}

fn invocation(command: &Command) -> String {
    match command.get_name() {
        "arivo" => "arivo".into(),
        name => format!("arivo {name}"),
    }
}

fn help(command: &Command, locale: Language) -> String {
    let tr = |key: &str| locale.format(key, &json!({}));
    let title = |cmd: &Command| tr(&format!("cli.command.{}", cmd.get_name().replace('-', "_")));
    let root = command.get_name() == "arivo";
    let mut out = if root {
        tr("cli.about")
    } else {
        title(command)
    };
    let current = locale.format(
        "cli.language_current",
        &json!({"current": locale.native_name()}),
    );
    let choices = language::available("cli")
        .iter()
        .map(|tag| format!("{} ({tag})", language::resolve("cli", tag).native_name()))
        .collect::<Vec<_>>()
        .join(" · ");
    write!(
        out,
        "\n{current}\n{choices}\n\n{}: {} [{}]",
        tr("cli.usage"),
        invocation(command),
        tr("cli.flags")
    )
    .unwrap();
    if root {
        writeln!(out, " <{}>\n\n{}:", tr("cli.command"), tr("cli.commands")).unwrap();
        for cmd in command.get_subcommands().filter(|cmd| !cmd.is_hide_set()) {
            writeln!(out, "  {:20} {}", cmd.get_name(), title(cmd)).unwrap();
        }
    } else {
        for arg in command.get_positionals().filter(|arg| !arg.is_hide_set()) {
            let value = arg.get_id().as_str().to_ascii_uppercase();
            if arg.is_required_set() {
                write!(out, " <{value}>").unwrap();
            } else {
                write!(out, " [{value}]").unwrap();
            }
        }
        out.push('\n');
    }
    writeln!(out, "\n{}:", tr("cli.options")).unwrap();
    for arg in command.get_arguments().filter(|arg| !arg.is_hide_set()) {
        let id = arg.get_id().as_str();
        let key = match (command.get_name(), id) {
            (_, "language") => "cli.language".into(),
            ("install", "http_ip") => "cli.option.http_install".into(),
            ("settings", "profile") => "cli.option.profile_settings".into(),
            ("update", "expected") => "cli.option.expected_update".into(),
            ("join", "yes") => "cli.option.yes_join".into(),
            _ => format!("cli.option.{id}"),
        };
        let mut flag = arg
            .get_short()
            .map(|c| format!("-{c}, "))
            .unwrap_or_default();
        if let Some(long) = arg.get_long() {
            write!(flag, "--{long} ").unwrap();
        }
        if arg.get_action().takes_values() {
            write!(flag, "<{}>", id.to_ascii_uppercase()).unwrap();
        }
        writeln!(out, "  {flag:28} {}", tr(&key)).unwrap();
        if let Some(env) = arg.get_env() {
            writeln!(out, "      {}", env.to_string_lossy()).unwrap();
        }
        if arg.get_action().takes_values()
            && let Some(value) = arg.get_default_values().first()
        {
            writeln!(
                out,
                "      {}: {}",
                tr("cli.default"),
                value.to_string_lossy()
            )
            .unwrap();
        }
        let values = arg.get_possible_values();
        if !values.is_empty() {
            writeln!(
                out,
                "      {}: {}",
                tr("cli.values"),
                values
                    .iter()
                    .map(|v| v.get_name())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .unwrap();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn help_covers_every_public_command_and_preserves_flags() {
        let mut root = Cli::command();
        root.build();
        for tag in language::available("cli") {
            let locale = language::resolve("cli", tag);
            for command in std::iter::once(&root).chain(
                root.get_subcommands()
                    .filter(|cmd| !cmd.is_hide_set() && cmd.get_name() != "help"),
            ) {
                let output = help(command, locale);
                assert!(!output.contains("L-"), "{tag} · {output}");
                assert!(output.contains(locale.native_name()));
                if matches!(command.get_name(), "install" | "settings") {
                    let settings = locale.format("cli.option.profile_settings", &json!({}));
                    let install = locale.format("cli.option.profile", &json!({}));
                    assert_eq!(output.contains(&settings), command.get_name() == "settings");
                    assert_eq!(output.contains(&install), command.get_name() == "install");
                }
                for arg in command.get_arguments().filter(|arg| !arg.is_hide_set()) {
                    if let Some(flag) = arg.get_long() {
                        assert!(output.contains(&format!("--{flag}")), "{tag} · {flag}");
                    }
                }
            }
        }
    }

    #[test]
    fn explicit_choices_and_failures_are_local_to_the_invocation() {
        let root = Cli::command();
        let select = |input: &[&str]| {
            let (cmd, lang) = help_target(&root, input.iter().map(OsString::from), "ru".into());
            (cmd.get_name().to_owned(), lang.tag())
        };
        assert_eq!(
            select(&["--home", "agent", "help", "install", "--language=de_AT"]),
            ("install".into(), "de")
        );
        assert_eq!(
            select(&["--language", "invalid", "lan"]),
            ("lan".into(), "en")
        );
        assert_eq!(select(&["health", "--help"]), ("arivo".into(), "ru"));
        assert_eq!(
            select(&["settings", "--", "--language=en"]),
            ("settings".into(), "ru")
        );
        let hidden = anyhow::Error::new(language::Text::literal("private marker"))
            .context("safe external context");
        let io =
            anyhow::Error::new(std::io::Error::from_raw_os_error(98)).context("private marker");
        let title = anyhow::anyhow!("private marker").context(Msg("server.installer.sudo"));
        let error = Msg("server.installer.sudo").because(anyhow::anyhow!("sensitive detail"));
        for tag in ["en", "de", "ru"] {
            let locale = language::resolve("cli", tag);
            let public = failure(locale, &error);
            assert_eq!(public, locale.format("server.installer.sudo", &json!({})));
            assert!(!public.contains("sensitive detail"));
            assert_eq!(
                failure(locale, &hidden),
                locale.format("cli.failed", &json!({}))
            );
            assert_eq!(failure(locale, &title), public);
            let code = failure(locale, &io);
            assert!(code.contains("os error 98") && !code.contains("private marker"));
        }
    }
}
