use anyhow::Result;
use clap::error::ErrorKind;
use clap::{CommandFactory, Parser as ClapParser};
use cli::command::{Cli, Commands, LogFormat};
use cli::decode::cmd_decode;
use cli::info::cmd_info;
use cli::verify::cmd_verify;
use indicatif::MultiProgress;
use indicatif_log_bridge::LogWrapper;
use log::info;
use std::io::IsTerminal;

// The format writers model more of CAF, Wave64 and their integer encodings
// than the CLI currently emits.
#[allow(dead_code)]
mod byteorder;
#[allow(dead_code)]
mod caf;
mod cli;
mod code;
mod damf;
mod exit;
mod input;
mod json;
mod out;
pub(crate) mod timestamp;
#[allow(dead_code)]
mod wav;

/// The record a command's final error is written as in a JSON log, at any log level.
const ERROR_TARGET: &str = "truehdd::error";

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    if let Commands::Decode(args) = &cli.command
        && let Err(message) = args.check_stdout()
    {
        Cli::command()
            .error(ErrorKind::ArgumentConflict, message)
            .exit();
    }

    match run(&cli) {
        Ok(()) => std::process::ExitCode::from(exit::SUCCESS as u8),
        Err(error) => {
            if matches!(cli.log_format, LogFormat::Json)
                && log::log_enabled!(target: ERROR_TARGET, log::Level::Error)
            {
                match code::of(&error) {
                    (code, Some(rule)) => {
                        log::error!(target: ERROR_TARGET, code, rule:% = rule; "{error:#}")
                    }
                    (code, None) => log::error!(target: ERROR_TARGET, code; "{error:#}"),
                }
            } else {
                // Not through the log, which the user may have turned off
                eprintln!("Error: {error:#}");
            }
            std::process::ExitCode::from(exit::code_for(&error) as u8)
        }
    }
}

fn run(cli: &Cli) -> Result<()> {
    let base_level = cli.loglevel.to_level_filter();

    let multi = MultiProgress::new();

    let mut env_builder = env_logger::Builder::from_default_env();
    env_builder.filter_level(base_level);
    // verify reports every check itself, so the library logging the same checks would
    // bury the report. Raising the log level past info asks for the internals anyway.
    if matches!(cli.command, Commands::Verify(_)) && base_level <= log::LevelFilter::Info {
        env_builder.filter_module("truehd", log::LevelFilter::Off);
    }
    match cli.log_format {
        LogFormat::Plain => {
            env_builder.format_timestamp_secs();
        }
        LogFormat::Json => {
            env_builder.filter(Some(ERROR_TARGET), log::LevelFilter::Error);
            env_builder.format(|buf, record| {
                use std::io::Write;
                let mut members = json::Members::default();
                record
                    .key_values()
                    .visit(&mut members)
                    .map_err(std::io::Error::other)?;
                writeln!(
                    buf,
                    "{{\"ts\":{},\"lvl\":{},\"msg\":{}{}}}",
                    json::escape(&buf.timestamp().to_string()),
                    json::escape(record.level().as_str()),
                    json::escape(&record.args().to_string()),
                    members.0
                )
            });
        }
    }

    // A JSON log carries progress as records of its own, whatever level it is read
    // at, and a bar drawn over it would only break its lines. So does a plain log that
    // is not a terminal, where no bar can be drawn.
    let progress_records = cli.progress
        && (matches!(cli.log_format, LogFormat::Json) || !std::io::stderr().is_terminal());
    if progress_records {
        env_builder.filter(Some(cli::decode::PROGRESS_TARGET), log::LevelFilter::Info);
    }

    let pb = if cli.progress && !progress_records {
        let logger = env_builder.build();
        LogWrapper::new(multi.clone(), logger).try_init()?;
        Some(&multi)
    } else {
        env_builder.try_init()?;
        None
    };

    info!("{}", cli::command::VERSION_INFO);

    match cli.command {
        Commands::Decode(ref args) => cmd_decode(args, cli, pb)?,
        Commands::Info(ref args) => cmd_info(args, cli, pb)?,
        Commands::Verify(ref args) => cmd_verify(args, cli, pb)?,
    }

    Ok(())
}
