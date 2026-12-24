use std::path::Path;

use super::{
    build::{build, build_in_memory},
    draft,
    init::init,
    inspect, transmute,
};
use crate::core::{CompiledCssInMemory, ConfigInMemory, CssOptimizer, GrimoireCssError};

#[derive(Debug, Clone, Copy, Default)]
pub struct CliOptions {
    /// `build --optimize`.
    pub optimize: bool,
    /// `build --dry-run`.
    pub dry_run: bool,
    /// `init --auto`.
    pub auto: bool,
    /// `init --tokens`.
    pub tokens: bool,
}

/// Runs machine-readable commands before banner, spinner and optimizer setup.
pub fn process_machine_readable_mode(args: &[String]) -> Option<Result<(), GrimoireCssError>> {
    match args.get(1).map(String::as_str) {
        Some(verb) if inspect::VERBS.contains(&verb) => {
            Some(inspect::run_inspect_cli(args.to_vec()))
        }
        Some("draft") => Some(draft::run(&args[2..]).inspect_err(|error| {
            eprintln!("{}", error.report());
        })),
        Some("transmute") => Some(
            transmute::run_transmute_cli(args.to_vec()).map_err(|error| {
                eprintln!("Error: {error}");
                error
            }),
        ),
        _ => None,
    }
}

/// Dispatches `init` and `build` after parsing their command-specific options.
pub fn process_mode_and_handle_with_options(
    mode: &str,
    current_dir: &Path,
    options: CliOptions,
) -> Result<(), GrimoireCssError> {
    match mode {
        "init" => {
            init(
                current_dir,
                mode,
                super::InitOptions {
                    auto: options.auto,
                    tokens: options.tokens,
                },
            )?;
        }
        "build" => {
            build(
                current_dir,
                mode,
                super::build::BuildOptions {
                    optimize: options.optimize,
                    dry_run: options.dry_run,
                },
            )?;
        }
        _ => return Err(GrimoireCssError::InvalidInput(mode.to_string())),
    }
    Ok(())
}

pub fn handle_in_memory<O: CssOptimizer>(
    config: &ConfigInMemory,
    css_optimizer: &O,
) -> Result<Vec<CompiledCssInMemory>, GrimoireCssError> {
    build_in_memory(css_optimizer, config)
}
