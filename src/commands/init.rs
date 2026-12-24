use crate::{
    buffer::add_message,
    core::{ConfigFs, GrimoireCssError, source_store::SourceStore},
};
use std::path::Path;

/// Options of `grimoire_css init`.
#[derive(Debug, Clone, Copy, Default)]
pub struct InitOptions {
    /// `init --auto`: write the source files that `init` finds as inputs. Without it, the config
    /// has no inputs.
    pub auto: bool,
    /// `init --tokens`: write the starting scale to `grimoire/tokens.css`, list the file in the
    /// shared styles and turn on the token mode.
    pub tokens: bool,
}

/// Where `init --tokens` writes the scale, relative to the project root.
pub(crate) const TOKENS_PATH: &str = "grimoire/tokens.css";

/// The starting scale of `init --tokens`: spacing, text sizes and radii. It has no
/// colors: a project sets them with its themes.
pub(crate) const TOKENS_CSS: &str = "\
/* Design tokens of the project. A spell reads a token as $name: padding:$space-2.
   The CSS gets var(--space-2), so a theme can set a name again under its selector.
   Add your colors here, for example --brand: #1d4ed8; and write color:$brand. */
:root {
  --space-1: 4px;
  --space-2: 8px;
  --space-3: 12px;
  --space-4: 16px;
  --space-5: 24px;
  --space-6: 32px;
  --space-7: 48px;
  --space-8: 64px;

  --text-sm: 14px;
  --text-base: 16px;
  --text-lg: 18px;
  --text-xl: 20px;
  --text-2xl: 24px;

  --radius-sm: 4px;
  --radius-md: 8px;
  --radius-lg: 12px;
}
";

/// The line that `init --tokens` adds to `grimoire/AGENTS.md`.
const TOKENS_NOTE: &str = "\n## Tokens of this project\n\n\
Take colors, spacing, text sizes and radii from the tokens in grimoire/tokens.css: write padding:$space-2.\n\
grimoire_css list vars prints the tokens.\n";

/// Creates a configuration only when the file is missing.
/// A read or parse error leaves the existing file intact.
pub fn init(
    current_dir: &Path,
    mode: &str,
    options: InitOptions,
) -> Result<ConfigFs, GrimoireCssError> {
    init_in_store(
        current_dir,
        mode,
        &SourceStore::new(current_dir),
        Some(options),
    )
}

/// `build` creates a missing config with the inputs that `init --auto` finds.
pub(crate) fn init_with_store(
    current_dir: &Path,
    mode: &str,
    store: &SourceStore,
) -> Result<ConfigFs, GrimoireCssError> {
    init_in_store(
        current_dir,
        mode,
        store,
        Some(InitOptions {
            auto: true,
            tokens: false,
        }),
    )
}

pub(crate) fn init_existing_with_store(
    current_dir: &Path,
    mode: &str,
    store: &SourceStore,
) -> Result<ConfigFs, GrimoireCssError> {
    init_in_store(current_dir, mode, store, None)
}

/// `creation`: the options for a missing config, or `None` when only an existing config is allowed.
fn init_in_store(
    current_dir: &Path,
    mode: &str,
    store: &SourceStore,
    creation: Option<InitOptions>,
) -> Result<ConfigFs, GrimoireCssError> {
    match ConfigFs::load_with_store(current_dir, store) {
        Ok(config) => {
            if mode == "init" {
                create_agent_reference(current_dir)?;
                link_root_agents(current_dir)?;
                add_message(format!(
                    "Configuration is present at {}.",
                    current_dir.display()
                ));
                // `init` never rewrites a config.
                if creation.is_some_and(|options| options.tokens) {
                    add_message(
                        "--tokens applies to a new config, so nothing is changed. To add tokens by hand: put a CSS file with --name values in \"styles\" of a \"shared\" entry and set \"tokens\": \"warn\". Run grimoire_css guide config."
                            .to_string(),
                    );
                }
            }

            Ok(config)
        }
        Err(err) => match err {
            GrimoireCssError::Io(ref error)
                if creation.is_some() && error.kind() == std::io::ErrorKind::NotFound =>
            {
                // NotFound from a dependency is not permission to replace main config.
                if current_dir
                    .join("grimoire/config/grimoire.config.json")
                    .try_exists()?
                {
                    return Err(err);
                }
                let auto = creation.is_some_and(|options| options.auto);
                let inputs = if auto {
                    super::input_discovery::discover_input_paths(current_dir)?
                } else {
                    Vec::new()
                };
                let exclude_implicit_inputs = auto && !inputs.is_empty();
                let tokens = creation.is_some_and(|options| options.tokens);
                // The scale comes first: the new config lists the file as a required style.
                let scale_created = tokens && create_tokens_file(current_dir)?;
                let config = ConfigFs::create_default_if_missing(
                    current_dir,
                    inputs,
                    exclude_implicit_inputs,
                    tokens.then_some(TOKENS_PATH),
                )?;
                report_created_config(&config, auto);
                if tokens {
                    let file = match scale_created {
                        true => format!(
                            "Created {TOKENS_PATH}: the scale of spacing, text sizes and radii."
                        ),
                        false => format!("{TOKENS_PATH} is present and is not changed."),
                    };
                    add_message(format!(
                        "{file} The config lists it in \"styles\" and sets \"tokens\": \"warn\". Write padding:$space-2; add your colors to the file."
                    ));
                }
                create_agent_reference(current_dir)?;
                if tokens {
                    add_tokens_note(current_dir)?;
                }
                link_root_agents(current_dir)?;
                ConfigFs::load_with_store(current_dir, store)
            }
            GrimoireCssError::Serde(_) => {
                let err_msg = format!("Failed to parse config. {err}");
                Err(GrimoireCssError::InvalidInput(err_msg))
            }
            _ => Err(err),
        },
    }
}

/// What `init` wrote and what to do next, one line for each item.
fn report_created_config(config: &ConfigFs, auto: bool) {
    add_message("Created grimoire/config/grimoire.config.json.".to_string());
    let Some(project) = config.projects.first() else {
        return;
    };
    let fix = "Put the paths of your source files in \"inputPaths\" in grimoire/config/grimoire.config.json.";
    if project.input_paths.is_empty() {
        if auto {
            add_message(format!(
                "Inputs: none (this folder has no source files). {fix}"
            ));
        } else {
            add_message(format!("Inputs: none. {fix}"));
        }
    } else {
        add_message(format!("Inputs: {}.", project.input_paths.join(", ")));
    }
    let output = match (&project.output_dir_path, &project.single_output_file_name) {
        (Some(directory), Some(file)) => format!("{directory}/{file}"),
        _ => return,
    };
    // The shared reset file goes first, so that the spells come after the reset.
    let shared: Vec<&str> = config
        .shared
        .iter()
        .flatten()
        .map(|shared| shared.output_path.as_str())
        .collect();
    let links: Vec<String> = shared
        .iter()
        .copied()
        .chain([output.as_str()])
        .map(|path| format!("<link rel=\"stylesheet\" href=\"{path}\">"))
        .collect();
    add_message(format!(
        "Output: {} (reset) and {output}. For HTML in the project root, add these links to <head> in order. {} \
         For nested HTML, prefix both hrefs with ../ for each directory below the project root.",
        shared.join(", "),
        links.join(" ")
    ));
}

/// Writes the starting scale. An existing file stays as it is; the result says whether the
/// file was created.
fn create_tokens_file(current_dir: &Path) -> Result<bool, GrimoireCssError> {
    use std::io::Write;
    crate::core::Filesystem::get_or_create_grimoire_path(current_dir)?;
    match std::fs::File::create_new(current_dir.join(TOKENS_PATH)) {
        Ok(mut file) => {
            file.write_all(TOKENS_CSS.as_bytes())?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Adds the tokens section to the handbook of the project once.
fn add_tokens_note(current_dir: &Path) -> Result<(), GrimoireCssError> {
    use std::io::Write;
    let path = current_dir.join(AGENT_REFERENCE_PATH);
    if std::fs::read_to_string(&path)?.contains(TOKENS_NOTE.trim_start()) {
        return Ok(());
    }
    let mut file = std::fs::OpenOptions::new().append(true).open(&path)?;
    file.write_all(TOKENS_NOTE.as_bytes())?;
    Ok(())
}

/// Path of the syntax reference for coding agents, next to the config.
pub(crate) const AGENT_REFERENCE_PATH: &str = "grimoire/AGENTS.md";

/// Handbook navigation in the project's `AGENTS.md`.
const ROOT_POINTER: &str = "## Grimoire CSS\n\n\
This project uses Grimoire CSS for styles. Start with grimoire_css guide quick.\n\
Add grimoire_css guide advanced for color functions, animations and rejected forms.\n\
Alternatively, grimoire_css guide spells covers both quick and advanced in one topic.\n\
Find other topics with grimoire_css guide --help. grimoire/AGENTS.md contains the full handbook.\n";

/// Agents load the project `AGENTS.md` themselves, not `grimoire/AGENTS.md`.
/// Only adds: creates the file, or appends the section when the file does not name the reference yet.
fn link_root_agents(current_dir: &Path) -> Result<(), GrimoireCssError> {
    use std::io::Write;
    let path = current_dir.join("AGENTS.md");
    let existing = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::File::create_new(&path) {
                Ok(mut file) => {
                    file.write_all(ROOT_POINTER.as_bytes())?;
                    add_message(format!(
                        "Created AGENTS.md with a pointer to {AGENT_REFERENCE_PATH}."
                    ));
                    return Ok(());
                }
                // Created by someone else since the read: treat it as an existing file.
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    std::fs::read(&path)?
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(error) => return Err(error.into()),
    };
    if existing
        .windows(AGENT_REFERENCE_PATH.len())
        .any(|window| window == AGENT_REFERENCE_PATH.as_bytes())
    {
        return Ok(());
    }
    let separator = if existing.is_empty() {
        ""
    } else if existing.ends_with(b"\n") {
        "\n"
    } else {
        "\n\n"
    };
    let mut file = std::fs::OpenOptions::new().append(true).open(&path)?;
    file.write_all(format!("{separator}{ROOT_POINTER}").as_bytes())?;
    add_message(format!(
        "Added a pointer to {AGENT_REFERENCE_PATH} at the end of AGENTS.md."
    ));
    Ok(())
}

fn create_agent_reference(current_dir: &Path) -> Result<(), GrimoireCssError> {
    use std::io::Write;
    let path = current_dir.join(AGENT_REFERENCE_PATH);
    let mut file = match std::fs::File::create_new(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    file.write_all(crate::AGENT_REFERENCE.as_bytes())?;
    add_message(format!(
        "Created {AGENT_REFERENCE_PATH}: the full Grimoire CSS handbook. Run grimoire_css guide --help for topics."
    ));
    Ok(())
}
