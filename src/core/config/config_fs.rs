//! Read and validate project settings and external configuration files.

use crate::{
    buffer::add_message,
    core::{
        Filesystem, GrimoireCssError, ScrollDefinition,
        animations::animation_file::check_animation_file,
        source_file::SourceText,
        source_store::{DirectorySelection, SourceRole, SourceStore},
    },
};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::Arc,
};

/// Lists external config files in sorted order, treating the directory literally.
#[cfg(feature = "analyzer")]
pub(crate) fn external_config_files(
    config_dir: &Path,
    suffix: &str,
) -> Result<Vec<std::path::PathBuf>, GrimoireCssError> {
    let mut paths = fs::read_dir(config_dir)?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.strip_prefix("grimoire."))
                    .is_some_and(|name| name.ends_with(suffix))
        })
        .collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}

/// Represents the main configuration structure for GrimoireCSS.
#[derive(Debug, Clone)]
pub struct ConfigFs {
    pub variables: Option<Vec<(String, String)>>,
    pub scrolls: Option<HashMap<String, ScrollDefinition>>,
    pub projects: Vec<ConfigFsProject>,
    pub shared: Option<Vec<ConfigFsShared>>,
    pub critical: Option<Vec<ConfigFsCritical>>,
    /// A set of shared spells used across different projects.
    pub shared_spells: HashSet<String>,
    pub lock: Option<bool>,
    /// Minify and rewrite the CSS for browser targets on every build, as `build --optimize` does.
    pub optimize: bool,

    pub custom_animations: HashMap<String, Arc<SourceText>>,
    /// The area and clause names of the project: the config keys `areas` and `clauses`.
    pub names: super::ProjectNames,
    /// The token mode of the project: the config key `tokens`.
    pub tokens: super::TokenPolicy,
    /// The tokens that the CSS of the project declares: `--name` in the files of `styles` and
    /// in `cssVariables`.
    pub css_tokens: crate::core::css_tokens::CssTokens,
}

/// Output of the shared entry with the reset that a new config gets.
pub(crate) const DEFAULT_SHARED_OUTPUT: &str = "dist/base.css";

/// Shared configuration for GrimoireCSS projects.
#[derive(Debug, Clone, Hash)]
pub struct ConfigFsShared {
    pub output_path: String,
    /// Prepend the built-in neutral reset (border-box, zero margins, ...).
    pub reset: bool,
    pub styles: Option<Vec<String>>,
    pub css_custom_properties: Option<Vec<ConfigFsCssCustomProperties>>,
}

/// Critical styles configuration to be inlined into specific HTML files.
#[derive(Debug, Clone, Hash)]
pub struct ConfigFsCritical {
    /// Configured patterns; resolved again for each build.
    pub file_to_inline_paths: Vec<String>,
    /// Prepend the built-in neutral reset (border-box, zero margins, ...).
    pub reset: bool,
    pub styles: Option<Vec<String>>,
    pub css_custom_properties: Option<Vec<ConfigFsCssCustomProperties>>,
}

/// Represents custom CSS properties associated with specific elements.
#[derive(Debug, Clone, Hash)]
pub struct ConfigFsCssCustomProperties {
    /// The at-rule around the rule (`@media (prefers-color-scheme: dark)`), if any.
    pub at_rule: Option<String>,
    /// The selector that gets the variables (`:root`, `[data-theme=dark]`, `.dark`).
    pub selector: String,
    /// Variable names without `--` (a configured `--name` is stored as `name`) and values, in config order.
    pub css_variables: Vec<(String, String)>,
}

/// Represents a project in GrimoireCSS.
#[derive(Debug, Clone, Hash)]
pub struct ConfigFsProject {
    pub project_name: String,
    /// Configured patterns in order; discovery resolves current membership.
    pub input_paths: Vec<String>,
    pub exclude_implicit_inputs: bool,
    pub output_dir_path: Option<String>,
    pub single_output_file_name: Option<String>,
}

// ---

const TOP_KEYS: &[&str] = &[
    "$schema",
    "variables",
    "scrolls",
    "properties",
    "areas",
    "clauses",
    "tokens",
    "projects",
    "shared",
    "critical",
    "lock",
    "optimize",
];
// `output` belongs to projects and to shared entries, so it is in both lists.
const PROJECT_KEYS: &[&str] = &[
    "projectName",
    "inputPaths",
    "excludeImplicitInputs",
    "output",
];
const ENTRY_KEYS: &[&str] = &[
    "output",
    "fileToInlinePaths",
    "reset",
    "styles",
    "cssVariables",
];

/// After a parse error: a key that is valid at another level of the config gets a
/// message that says where it belongs. Other errors keep the parser message.
fn misplaced_key(content: &str) -> Option<String> {
    let root = serde_json::from_str::<serde_json::Value>(content).ok()?;
    let root = root.as_object()?;
    let foreign = |keys: &[&str], own: &[&str]| -> Option<String> {
        keys.iter()
            .find(|key| {
                !own.contains(key)
                    && (TOP_KEYS.contains(key)
                        || PROJECT_KEYS.contains(key)
                        || ENTRY_KEYS.contains(key))
            })
            .map(|key| (*key).to_owned())
    };
    let destination = |key: &str| {
        if TOP_KEYS.contains(&key) {
            format!("'{key}' is a top-level key")
        } else if PROJECT_KEYS.contains(&key) {
            format!("'{key}' is a project key")
        } else {
            format!("'{key}' is a shared or critical key")
        }
    };
    let fix = |key: &str| {
        if TOP_KEYS.contains(&key) {
            "Move it next to \"projects\"."
        } else if PROJECT_KEYS.contains(&key) {
            "Put it in a \"projects\" entry."
        } else {
            "Put it in a \"shared\" or \"critical\" entry."
        }
    };
    let keys: Vec<&str> = root.keys().map(String::as_str).collect();
    if let Some(key) = foreign(&keys, TOP_KEYS) {
        return Some(format!(
            "{}, but it is at the top level. {}",
            destination(&key),
            fix(&key)
        ));
    }
    for (list, own) in [
        ("projects", PROJECT_KEYS),
        ("shared", ENTRY_KEYS),
        ("critical", ENTRY_KEYS),
    ] {
        let entries = root.get(list).and_then(serde_json::Value::as_array);
        for (index, entry) in entries.into_iter().flatten().enumerate() {
            let keys: Vec<&str> = entry.as_object()?.keys().map(String::as_str).collect();
            if let Some(key) = foreign(&keys, own) {
                return Some(format!(
                    "{}, but it is in {list}[{index}]. {}",
                    destination(&key),
                    fix(&key)
                ));
            }
        }
    }
    None
}

/// The main struct used to represent the JSON structure of the GrimoireCSS configuration.
///
/// This struct is used internally to serialize and deserialize the configuration data.
#[derive(Serialize, Deserialize, Debug, Clone)]
// Unknown keys fail the build, matching the schema's additionalProperties: false.
#[serde(deny_unknown_fields)]
struct ConfigFsJSON {
    #[serde(rename = "$schema")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Optional framework-level variables used during compilation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variables: Option<HashMap<String, String>>,
    /// Optional shared configuration settings used across multiple projects.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scrolls: Option<Vec<ConfigFsScrollJSON>>,
    /// CSS property names that the engine does not list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub properties: Option<Vec<String>>,
    /// Names for areas: `"tablet": "(width>=900px)"` makes `tablet__gap:8px` a spell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub areas: Option<std::collections::BTreeMap<String, String>>,
    /// Names for clauses: `"dark": "[data-theme=dark]_&"` makes `{$dark}color:white` a spell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clauses: Option<std::collections::BTreeMap<String, String>>,
    /// The token mode: `"warn"`, `"error"` or an object with `level`, `also`, `except`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<super::TokenPolicyJSON>,
    /// A list of projects included in the configuration.
    pub projects: Vec<ConfigFsProjectJSON>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared: Option<Vec<ConfigFsSharedJSON>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub critical: Option<Vec<ConfigFsCriticalJSON>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optimize: Option<bool>,
}

/// Represents a scrolls which may contain external or combined CSS rules.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ConfigFsScrollJSON {
    pub name: String,
    pub spells: Vec<String>,
    #[serde(rename = "spellsByArgs")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spells_by_args: Option<HashMap<String, Vec<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extends: Option<Vec<String>>,
}

/// A struct representing a project within GrimoireCSS.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFsProjectJSON {
    /// The name of the project; `main` when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    /// A list of input paths for the project.
    pub input_paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_implicit_inputs: Option<bool>,
    /// The CSS file of the project (`dist/styles.css`), or a directory ending with `/` for one CSS
    /// file per input.
    pub output: String,
}

/// Represents shared configuration settings used across multiple projects.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFsSharedJSON {
    /// The CSS file of this entry.
    pub output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub styles: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub css_variables: Option<IndexMap<String, CssVariablesJSON>>,
}

/// Represents critical styles configuration for inlining into HTML files.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFsCriticalJSON {
    pub file_to_inline_paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub styles: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub css_variables: Option<IndexMap<String, CssVariablesJSON>>,
}

/// One value of `cssVariables`: the variables of a selector, or, under an at-rule key such as
/// `@media (prefers-color-scheme: dark)`, a map of selectors to their variables. Key order is kept: a later
/// rule wins over an earlier one of equal specificity.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(untagged)]
enum CssVariablesJSON {
    Variables(IndexMap<String, String>),
    Nested(IndexMap<String, IndexMap<String, String>>),
}

impl Default for ConfigFs {
    /// Provides a default configuration for `Config`, initializing the `scrolls`, `projects`, and other fields.
    fn default() -> Self {
        let projects = vec![ConfigFsProject {
            project_name: "main".to_string(),
            input_paths: Vec::new(),
            exclude_implicit_inputs: false,
            output_dir_path: Some("dist".to_string()),
            single_output_file_name: Some("styles.css".to_string()),
        }];

        Self {
            scrolls: None,
            shared: None,
            critical: None,
            projects,
            variables: None,
            shared_spells: HashSet::new(),
            custom_animations: HashMap::new(),
            lock: None,
            optimize: false,
            names: super::ProjectNames::default(),
            tokens: super::TokenPolicy::default(),
            css_tokens: Default::default(),
        }
    }
}

impl ConfigFs {
    pub(crate) fn draft_json(
        styles: Vec<String>,
        variables: Option<&str>,
    ) -> Result<String, GrimoireCssError> {
        let css_variables = variables.map(serde_json::from_str).transpose()?;
        Ok(serde_json::to_string_pretty(&ConfigFsJSON {
            tokens: None,
            schema: None,
            variables: None,
            scrolls: None,
            properties: None,
            areas: None,
            clauses: None,
            projects: vec![ConfigFsProjectJSON {
                project_name: None,
                input_paths: vec!["*.html".into()],
                exclude_implicit_inputs: Some(true),
                output: "dist/styles.css".into(),
            }],
            shared: Some(vec![ConfigFsSharedJSON {
                output: DEFAULT_SHARED_OUTPUT.into(),
                reset: Some(true),
                styles: Some(styles),
                css_variables,
            }]),
            critical: None,
            lock: None,
            optimize: None,
        })?)
    }

    /// Loads the configuration from the file system.
    ///
    /// Reads a JSON configuration file from the file system and deserializes it into a `Config` object.
    /// Also searches for and loads any external scroll files (grimoire.*.scrolls.json)
    /// and any external variables files (grimoire.*.variables.json).
    ///
    /// # Errors
    ///
    /// Returns a `GrimoireCssError` if reading or parsing the file fails.
    pub fn load(current_dir: &Path) -> Result<Self, GrimoireCssError> {
        let config_path = Filesystem::get_config_path(current_dir)?;
        Self::load_from_path(
            current_dir,
            &config_path,
            &SourceStore::new(current_dir),
            true,
        )
    }

    /// Loads configuration for read-only analysis without creating or pruning
    /// project directories.
    #[cfg(feature = "analyzer")]
    pub(crate) fn load_read_only(current_dir: &Path) -> Result<Self, GrimoireCssError> {
        let config_path = current_dir.join("grimoire/config/grimoire.config.json");
        Self::load_from_path(
            current_dir,
            &config_path,
            &SourceStore::new(current_dir),
            false,
        )
    }

    #[cfg(feature = "analyzer")]
    pub(crate) fn load_read_only_with_store(
        current_dir: &Path,
        store: &SourceStore,
    ) -> Result<Self, GrimoireCssError> {
        Self::load_from_path(
            current_dir,
            &current_dir.join("grimoire/config/grimoire.config.json"),
            store,
            false,
        )
    }

    pub(crate) fn load_with_store(
        current_dir: &Path,
        store: &SourceStore,
    ) -> Result<Self, GrimoireCssError> {
        let path = current_dir.join("grimoire/config/grimoire.config.json");
        Self::load_from_path(current_dir, &path, store, true)
    }

    fn load_from_path(
        current_dir: &Path,
        config_path: &Path,
        store: &SourceStore,
        prune_empty_animations: bool,
    ) -> Result<Self, GrimoireCssError> {
        let (_, source) = store.capture(config_path, SourceRole::Config)?;
        let content = source.content().expect("captured config");
        let mut definition_counts = super::scroll_limits::DefinitionCounts::default();
        definition_counts
            .check_json(content.as_str())
            .map_err(|error| error.with_source(source.clone()))?;
        let json_config: ConfigFsJSON =
            serde_json::from_str(content.as_str()).map_err(|error| {
                misplaced_key(content.as_str())
                    .map_or_else(|| error.into(), GrimoireCssError::InvalidInput)
            })?;
        Self::validate_scroll_inheritance(json_config.scrolls.as_deref().unwrap_or_default())?;
        Self::validate_custom_properties(&json_config)?;
        let mut config =
            Self::from_json(json_config).map_err(|error| error.with_source(source.clone()))?;

        // Load custom animations
        config.custom_animations =
            Self::find_custom_animations_with_cleanup(current_dir, store, prune_empty_animations)?;

        // Load external scroll files
        config.scrolls = Self::load_external_scrolls(
            current_dir,
            store,
            config.scrolls,
            &mut definition_counts,
        )?;

        // Load external variable files
        config.variables = Self::load_external_variables(current_dir, store, config.variables)?;

        config.css_tokens = Self::load_css_tokens(current_dir, store, &config)?;
        config
            .css_tokens
            .check_against(config.variables.as_deref().unwrap_or_default())
            .map_err(|error| error.with_source(source.clone()))?;

        Ok(config)
    }

    /// Reads the CSS tokens of the project: each CSS file of `shared.styles` and
    /// `critical.styles`, then `cssVariables`. A file is an input of the settings, so a
    /// session reloads the config when it changes.
    fn load_css_tokens(
        current_dir: &Path,
        store: &SourceStore,
        config: &Self,
    ) -> Result<crate::core::css_tokens::CssTokens, GrimoireCssError> {
        let mut tokens = crate::core::css_tokens::CssTokens::default();
        let shared = config
            .shared
            .iter()
            .flatten()
            .map(|item| (&item.styles, &item.css_custom_properties));
        let critical = config
            .critical
            .iter()
            .flatten()
            .map(|item| (&item.styles, &item.css_custom_properties));
        let entries = shared.chain(critical).collect::<Vec<_>>();
        let mut seen = HashSet::new();
        for style in entries
            .iter()
            .flat_map(|(styles, _)| styles.iter().flatten())
        {
            let path = current_dir.join(style);
            if !path.is_file() || !seen.insert(path.clone()) {
                continue;
            }
            // A file that cannot be read is reported by the build, where the styles of
            // `shared` and `critical` are required inputs.
            let Ok((_, source)) = store.capture(&path, SourceRole::ExternalConfig) else {
                continue;
            };
            tokens.add_css(style, source.content().expect("captured style").as_str());
        }
        for rule in entries.iter().flat_map(|(_, rules)| rules.iter().flatten()) {
            for (name, value) in &rule.css_variables {
                tokens.add("\"cssVariables\" in the config", name, value);
            }
        }
        Ok(tokens)
    }

    /// Initialize an absent main config without replacing a concurrently created file.
    pub(crate) fn create_default_if_missing(
        current_dir: &Path,
        input_paths: Vec<String>,
        exclude_implicit_inputs: bool,
        tokens_file: Option<&str>,
    ) -> Result<Self, GrimoireCssError> {
        use std::io::Write;
        let mut config = Self::default();
        config.projects[0].input_paths = input_paths;
        config.projects[0].exclude_implicit_inputs = exclude_implicit_inputs;
        // A new project gets the neutral reset in its own shared file, as Tailwind gets preflight.
        config.shared = Some(vec![ConfigFsShared {
            output_path: DEFAULT_SHARED_OUTPUT.to_string(),
            reset: true,
            // `init --tokens`: the scale file is a style and the token mode warns.
            styles: tokens_file.map(|path| vec![path.to_string()]),
            css_custom_properties: None,
        }]);
        if tokens_file.is_some() {
            config.tokens.level = super::TokenLevel::Warn;
        }
        let content = serde_json::to_vec_pretty(&config.to_json())?;
        let path = Filesystem::get_config_path(current_dir)?;
        fs::File::create_new(path)?.write_all(&content)?;
        Ok(config)
    }

    /// Saves the current configuration to the file system.
    ///
    /// Serializes the current configuration into JSON format and writes it to the file system.
    ///
    /// # Errors
    ///
    /// Returns a `GrimoireCssError` if writing to the file system fails.
    pub fn save(&self, current_dir: &Path) -> Result<(), GrimoireCssError> {
        let config_path = Filesystem::get_config_path(current_dir)?;
        let json_config = self.to_json();
        let content = serde_json::to_string_pretty(&json_config)?;
        fs::write(&config_path, content)?;

        Ok(())
    }

    /// Collect shared and critical styles so project outputs can exclude them.
    fn get_common_spells_set(config: &ConfigFsJSON) -> HashSet<String> {
        let mut common_spells = HashSet::new();

        if let Some(shared) = &config.shared {
            for shared_item in shared {
                if let Some(styles) = &shared_item.styles {
                    common_spells.extend(styles.iter().cloned());
                }
            }
        }

        if let Some(critical) = &config.critical {
            for critical_item in critical {
                if let Some(styles) = &critical_item.styles {
                    common_spells.extend(styles.iter().cloned());
                }
            }
        }

        common_spells
    }

    /// Validate the deserialized settings and resolve project defaults.
    fn from_json(json_config: ConfigFsJSON) -> Result<Self, GrimoireCssError> {
        let shared_spells = Self::get_common_spells_set(&json_config);

        let variables = json_config.variables.map(|vars| {
            let mut sorted_vars: Vec<_> = vars.into_iter().collect();
            sorted_vars.sort_by(|a, b| a.0.cmp(&b.0));
            sorted_vars
        });

        let projects = Self::projects_from_json(json_config.projects);

        let shared = Self::shared_from_json(json_config.shared);
        let critical = Self::critical_from_json(json_config.critical);
        let mut scrolls = Self::scrolls_from_json(json_config.scrolls)?;
        // A declared property shares the name table with scrolls, so a token needs one lookup.
        for name in json_config.properties.into_iter().flatten() {
            scrolls
                .get_or_insert_with(HashMap::new)
                .entry(name)
                .or_insert_with(|| ScrollDefinition {
                    declared_property: true,
                    ..ScrollDefinition::default()
                });
        }

        let names = super::ProjectNames {
            areas: json_config.areas.unwrap_or_default(),
            clauses: json_config.clauses.unwrap_or_default(),
        };
        names.check()?;
        let tokens = super::TokenPolicy::from_json(json_config.tokens)?;

        Ok(ConfigFs {
            variables,
            scrolls,
            projects,
            shared,
            critical,
            shared_spells,
            names,
            tokens,
            css_tokens: Default::default(),
            custom_animations: HashMap::new(),
            lock: json_config.lock,
            optimize: json_config.optimize.unwrap_or(false),
        })
    }

    /// Converts shared JSON configuration into internal structure.
    fn shared_from_json(shared: Option<Vec<ConfigFsSharedJSON>>) -> Option<Vec<ConfigFsShared>> {
        shared.map(|shared_vec| {
            shared_vec
                .into_iter()
                .map(|c| ConfigFsShared {
                    output_path: c.output,
                    reset: c.reset.unwrap_or(false),
                    styles: c.styles,
                    css_custom_properties: Self::css_variables_from_json(c.css_variables),
                })
                .collect()
        })
    }

    /// Converts critical JSON configuration into internal structure.
    fn critical_from_json(
        critical: Option<Vec<ConfigFsCriticalJSON>>,
    ) -> Option<Vec<ConfigFsCritical>> {
        critical.map(|critical_vec| {
            critical_vec
                .into_iter()
                .map(|c| ConfigFsCritical {
                    file_to_inline_paths: c.file_to_inline_paths,
                    reset: c.reset.unwrap_or(false),
                    styles: c.styles,
                    css_custom_properties: Self::css_variables_from_json(c.css_variables),
                })
                .collect()
        })
    }

    /// `dataParam` and `dataValue` come together, or neither.
    /// A key that starts with `@` is an at-rule and holds selectors; any other key is a selector and
    /// holds variables.
    fn validate_custom_properties(config: &ConfigFsJSON) -> Result<(), GrimoireCssError> {
        let entries = config
            .shared
            .iter()
            .flatten()
            .map(|entry| ("shared", entry.css_variables.as_ref()))
            .chain(
                config
                    .critical
                    .iter()
                    .flatten()
                    .map(|entry| ("critical", entry.css_variables.as_ref())),
            );
        for (list, map) in entries {
            for (key, value) in map.into_iter().flatten() {
                let at_rule = key.starts_with('@');
                match value {
                    CssVariablesJSON::Nested(_) if !at_rule => {
                        return Err(GrimoireCssError::InvalidInput(format!(
                            "cssVariables in \"{list}\": \"{key}\" is a selector, so its value is variables, for example \
{{\"bg\": \"#111\"}}. Only a key that starts with '@' holds selectors."
                        )));
                    }
                    CssVariablesJSON::Variables(vars) if at_rule && !vars.is_empty() => {
                        return Err(GrimoireCssError::InvalidInput(format!(
                            "cssVariables in \"{list}\": \"{key}\" is an at-rule, so its value is selectors with \
variables, for example {{\":root\": {{\"bg\": \"#111\"}}}}."
                        )));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn validate_scroll_inheritance(scrolls: &[ConfigFsScrollJSON]) -> Result<(), GrimoireCssError> {
        let mut by_name = HashMap::new();
        for scroll in scrolls {
            by_name.entry(scroll.name.as_str()).or_insert(scroll);
        }
        let mut complete = HashSet::new();
        let mut active = HashSet::new();
        for scroll in scrolls {
            let mut pending = vec![(scroll.name.as_str(), false)];
            while let Some((name, leaving)) = pending.pop() {
                if leaving {
                    active.remove(name);
                    complete.insert(name);
                    continue;
                }
                if complete.contains(name) {
                    continue;
                }
                if !active.insert(name) {
                    return Err(GrimoireCssError::InvalidInput(format!(
                        "Cyclic scroll inheritance involving '{name}'"
                    )));
                }
                pending.push((name, true));
                if let Some(parents) = by_name.get(name).and_then(|scroll| scroll.extends.as_ref())
                {
                    for parent in parents.iter().rev() {
                        if by_name.contains_key(parent.as_str()) {
                            pending.push((parent.as_str(), false));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn scrolls_from_json(
        scrolls: Option<Vec<ConfigFsScrollJSON>>,
    ) -> Result<Option<HashMap<String, ScrollDefinition>>, GrimoireCssError> {
        let Some(raw) = scrolls else {
            return Ok(None);
        };
        if raw.len() > 4096 {
            return Err(crate::core::input_limits::exceeded(
                "config scroll definitions",
                4096,
                (0, 0),
            ));
        }
        let mut first = HashMap::new();
        for (i, definition) in raw.iter().enumerate() {
            first.entry(definition.name.as_str()).or_insert(i);
        }
        let mut memo = vec![None; raw.len()];
        let mut active = Vec::new();
        let mut depths = vec![0usize; raw.len()];
        let mut count = 0usize;
        fn admit(count: &mut usize, length: usize) -> Result<(), GrimoireCssError> {
            *count = count
                .checked_add(length)
                .filter(|&n| n <= 100_000)
                .ok_or_else(|| {
                    crate::core::input_limits::exceeded("config spells", 100_000, (0, 0))
                })?;
            Ok(())
        }
        fn resolve(
            i: usize,
            raw: &[ConfigFsScrollJSON],
            first: &HashMap<&str, usize>,
            memo: &mut [Option<ScrollDefinition>],
            active: &mut Vec<usize>,
            count: &mut usize,
            depths: &mut [usize],
        ) -> Result<(), GrimoireCssError> {
            if memo[i].is_some() {
                return Ok(());
            }
            if active.contains(&i) {
                return Err(GrimoireCssError::InvalidInput(format!(
                    "Cyclic scroll inheritance involving '{}'",
                    raw[i].name
                )));
            }
            if active.len() >= 64 {
                return Err(crate::core::input_limits::exceeded(
                    "scroll expansion depth",
                    64,
                    (0, 0),
                ));
            }
            active.push(i);
            let mut result = ScrollDefinition::default();
            depths[i] = 1;
            for parent in raw[i].extends.iter().flatten() {
                if let Some(&p) = first.get(parent.as_str()) {
                    resolve(p, raw, first, memo, active, count, depths)?;
                    depths[i] = depths[i].max(depths[p] + 1);
                    if depths[i] > 64 {
                        return Err(crate::core::input_limits::exceeded(
                            "scroll expansion depth",
                            64,
                            (0, 0),
                        ));
                    }
                    let inherited = memo[p].as_ref().expect("resolved parent");
                    admit(count, inherited.spells.len())?;
                    result.spells.extend(inherited.spells.iter().cloned());
                    for (arity, spells) in inherited.spells_by_args.iter().flatten() {
                        admit(count, spells.len())?;
                        result
                            .spells_by_args
                            .get_or_insert_with(HashMap::new)
                            .entry(arity.clone())
                            .or_default()
                            .extend(spells.iter().cloned());
                    }
                }
            }
            admit(count, raw[i].spells.len())?;
            result.spells.extend(raw[i].spells.iter().cloned());
            for (arity, spells) in raw[i].spells_by_args.iter().flatten() {
                admit(count, spells.len())?;
                result
                    .spells_by_args
                    .get_or_insert_with(HashMap::new)
                    .entry(arity.clone())
                    .or_default()
                    .extend(spells.iter().cloned());
            }
            active.pop();
            memo[i] = Some(result);
            Ok(())
        }
        for i in 0..raw.len() {
            resolve(
                i,
                &raw,
                &first,
                &mut memo,
                &mut active,
                &mut count,
                &mut depths,
            )?;
        }
        let mut output = HashMap::new();
        for (definition, resolved) in raw.into_iter().zip(memo) {
            output.insert(definition.name, resolved.expect("resolved definition"));
        }
        Ok(Some(output))
    }

    /// Converts `cssVariables` to rules in config order.
    fn css_variables_from_json(
        map: Option<IndexMap<String, CssVariablesJSON>>,
    ) -> Option<Vec<ConfigFsCssCustomProperties>> {
        let name = |name: String| name.strip_prefix("--").map_or(name.clone(), str::to_owned);
        let variables = |vars: IndexMap<String, String>| {
            vars.into_iter()
                .map(|(key, value)| (name(key), value))
                .collect::<Vec<_>>()
        };
        map.map(|map| {
            let mut rules = Vec::new();
            for (key, value) in map {
                match value {
                    CssVariablesJSON::Variables(vars) if key.starts_with('@') => {
                        // An empty at-rule entry holds no selector (validated above).
                        debug_assert!(vars.is_empty());
                    }
                    CssVariablesJSON::Variables(vars) => rules.push(ConfigFsCssCustomProperties {
                        at_rule: None,
                        selector: key,
                        css_variables: variables(vars),
                    }),
                    CssVariablesJSON::Nested(selectors) => {
                        for (selector, vars) in selectors {
                            rules.push(ConfigFsCssCustomProperties {
                                at_rule: Some(key.clone()),
                                selector,
                                css_variables: variables(vars),
                            });
                        }
                    }
                }
            }
            rules
        })
    }

    /// Converts a list of project JSON configurations to the internal `Project` type.
    fn projects_from_json(projects: Vec<ConfigFsProjectJSON>) -> Vec<ConfigFsProject> {
        projects
            .into_iter()
            .map(|p| {
                // `dist/` writes one CSS file per input; `dist/styles.css` writes one file.
                let (output_dir_path, single_output_file_name) = match p.output.strip_suffix('/') {
                    Some(dir) => (dir.to_string(), None),
                    None => {
                        let path = Path::new(&p.output);
                        (
                            path.parent()
                                .map(|dir| dir.to_string_lossy().into_owned())
                                .unwrap_or_default(),
                            path.file_name()
                                .map(|name| name.to_string_lossy().into_owned()),
                        )
                    }
                };
                ConfigFsProject {
                    project_name: p.project_name.unwrap_or_else(|| "main".to_string()),
                    input_paths: p.input_paths,
                    exclude_implicit_inputs: p.exclude_implicit_inputs.unwrap_or(false),
                    output_dir_path: Some(output_dir_path),
                    single_output_file_name,
                }
            })
            .collect()
    }

    /// Converts the internal `Config` into its JSON representation.
    fn to_json(&self) -> ConfigFsJSON {
        let variables_hash_map = self.variables.as_ref().map(|vars| {
            let mut sorted_vars: Vec<_> = vars.iter().collect();
            sorted_vars.sort_by(|a, b| a.0.cmp(&b.0));
            sorted_vars
                .into_iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        });

        ConfigFsJSON {
            schema: Some("https://raw.githubusercontent.com/persevie/grimoire-css/main/src/core/config/config-schema.json".to_string()),
            variables: variables_hash_map,
            scrolls: Self::scrolls_to_json(self.scrolls.clone()),
            properties: self.declared_properties(),
            areas: (!self.names.areas.is_empty()).then(|| self.names.areas.clone()),
            clauses: (!self.names.clauses.is_empty()).then(|| self.names.clauses.clone()),
            tokens: self.tokens.to_json(),
            projects: Self::projects_to_json(self.projects.clone()),
            shared: Self::shared_to_json(self.shared.as_ref()),
            critical: Self::critical_to_json(self.critical.as_ref()),
            lock: self.lock,
            optimize: self.optimize.then_some(true),
        }
    }

    /// Converts the internal list of shared configurations into JSON.
    fn shared_to_json(shared: Option<&Vec<ConfigFsShared>>) -> Option<Vec<ConfigFsSharedJSON>> {
        shared.map(|common_vec: &Vec<ConfigFsShared>| {
            common_vec
                .iter()
                .map(|c| ConfigFsSharedJSON {
                    output: c.output_path.clone(),
                    reset: c.reset.then_some(true),
                    styles: c.styles.clone(),
                    css_variables: Self::css_variables_to_json(c.css_custom_properties.as_ref()),
                })
                .collect()
        })
    }

    /// Converts the internal list of critical configurations into JSON.
    fn critical_to_json(
        critical: Option<&Vec<ConfigFsCritical>>,
    ) -> Option<Vec<ConfigFsCriticalJSON>> {
        critical.map(|common_vec| {
            common_vec
                .iter()
                .map(|c| ConfigFsCriticalJSON {
                    file_to_inline_paths: c.file_to_inline_paths.clone(),
                    reset: c.reset.then_some(true),
                    styles: c.styles.clone(),
                    css_variables: Self::css_variables_to_json(c.css_custom_properties.as_ref()),
                })
                .collect()
        })
    }

    /// Converts rules back to `cssVariables`, grouping rules of one at-rule under its key.
    fn css_variables_to_json(
        rules: Option<&Vec<ConfigFsCssCustomProperties>>,
    ) -> Option<IndexMap<String, CssVariablesJSON>> {
        rules.map(|rules| {
            let mut map: IndexMap<String, CssVariablesJSON> = IndexMap::new();
            for rule in rules {
                let vars: IndexMap<String, String> = rule.css_variables.iter().cloned().collect();
                match &rule.at_rule {
                    None => {
                        map.insert(rule.selector.clone(), CssVariablesJSON::Variables(vars));
                    }
                    Some(at_rule) => {
                        let entry = map
                            .entry(at_rule.clone())
                            .or_insert_with(|| CssVariablesJSON::Nested(IndexMap::new()));
                        if let CssVariablesJSON::Nested(selectors) = entry {
                            selectors.insert(rule.selector.clone(), vars);
                        }
                    }
                }
            }
            map
        })
    }

    fn declared_properties(&self) -> Option<Vec<String>> {
        let mut names: Vec<String> = self
            .scrolls
            .iter()
            .flatten()
            .filter(|(_, definition)| definition.declared_property)
            .map(|(name, _)| name.clone())
            .collect();
        names.sort();
        (!names.is_empty()).then_some(names)
    }

    fn scrolls_to_json(
        config_scrolls: Option<HashMap<String, ScrollDefinition>>,
    ) -> Option<Vec<ConfigFsScrollJSON>> {
        config_scrolls.map(|scrolls| {
            let mut scrolls_vec = Vec::new();
            for (name, def) in scrolls {
                if def.declared_property {
                    continue;
                }
                scrolls_vec.push(ConfigFsScrollJSON {
                    name,
                    spells: def.spells,
                    spells_by_args: def.spells_by_args,
                    extends: None,
                });
            }
            scrolls_vec
        })
    }

    /// Converts the internal list of `Project` into its JSON representation.
    fn projects_to_json(projects: Vec<ConfigFsProject>) -> Vec<ConfigFsProjectJSON> {
        projects
            .into_iter()
            .map(|p| {
                let dir = p.output_dir_path.unwrap_or_else(|| "dist".to_string());
                let output = match p.single_output_file_name {
                    Some(file) if dir.is_empty() => file,
                    Some(file) => format!("{dir}/{file}"),
                    None => format!("{dir}/"),
                };
                ConfigFsProjectJSON {
                    project_name: (p.project_name != "main").then_some(p.project_name),
                    input_paths: p.input_paths,
                    exclude_implicit_inputs: p.exclude_implicit_inputs.then_some(true),
                    output,
                }
            })
            .collect()
    }

    /// Load project animations by file stem. A missing animation directory is valid.
    #[cfg(test)]
    fn find_custom_animations(
        current_dir: &Path,
    ) -> Result<HashMap<String, Arc<SourceText>>, GrimoireCssError> {
        Self::find_custom_animations_with_cleanup(current_dir, &SourceStore::new(current_dir), true)
    }

    fn find_custom_animations_with_cleanup(
        current_dir: &Path,
        store: &SourceStore,
        prune_empty: bool,
    ) -> Result<HashMap<String, Arc<SourceText>>, GrimoireCssError> {
        let animations_dir = current_dir.join("grimoire/animations");

        if !animations_dir.exists() {
            store.observe_directory(&animations_dir, DirectorySelection::Animations, &[])?;
            return Ok(HashMap::new());
        }

        let listing = store.directory_entries(&animations_dir)?;
        store.observe_directory(&animations_dir, DirectorySelection::Animations, &listing)?;
        let mut entries = listing.into_iter().peekable();

        if entries.peek().is_none() {
            if prune_empty {
                add_message("No custom animations were found in the 'animations' directory. Deleted unnecessary 'animations' directory".to_string());
                fs::remove_dir(&animations_dir)?;
            }
            return Ok(HashMap::new());
        }

        let mut map = HashMap::new();

        for path in entries {
            if path.extension().is_some_and(|extension| extension == "css") {
                if let Some(file_stem) = path.file_stem().and_then(|name| name.to_str()) {
                    let (_, source) = store.capture(&path, SourceRole::Animation)?;
                    let text = source.content().expect("captured animation").clone();
                    // Other CSS in the file would silently lose to the spell rules.
                    if let Err(problem) = check_animation_file(file_stem, text.as_str()) {
                        return Err(GrimoireCssError::CompileError {
                            message: problem.message,
                            span: problem.span,
                            label: problem.label,
                            help: Some(problem.help),
                            source_file: Some(source),
                        });
                    }
                    map.insert(file_stem.to_owned(), text);
                }
            } else {
                add_message(format!(
                    "Only CSS files are supported in the 'animations' directory. Skipping non-CSS entry: {}.",
                    path.display()
                ));
            }
        }

        Ok(map)
    }

    fn external_files_with_store(
        store: &SourceStore,
        directory: &Path,
        suffix: &str,
    ) -> Result<crate::core::directory_listing::DirectoryListing, GrimoireCssError> {
        let mut entries = store.directory_entries(directory)?;
        store.observe_directory(
            directory,
            DirectorySelection::ExternalConfig(suffix.to_owned()),
            &entries,
        )?;
        entries.retain(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix("grimoire."))
                .is_some_and(|name| name.ends_with(suffix))
        });
        Ok(entries)
    }

    /// Merge external scroll files in sorted order, counting definitions across files.
    fn load_external_scrolls(
        current_dir: &Path,
        store: &SourceStore,
        existing_scrolls: Option<HashMap<String, ScrollDefinition>>,
        definition_counts: &mut super::scroll_limits::DefinitionCounts,
    ) -> Result<Option<HashMap<String, ScrollDefinition>>, GrimoireCssError> {
        let config_dir = Filesystem::get_or_create_grimoire_path(current_dir)?.join("config");

        let mut all_scrolls = existing_scrolls.unwrap_or_default();
        let mut retained_spells = all_scrolls.values().try_fold(0usize, |count, definition| {
            std::iter::once(definition.spells.len())
                .chain(
                    definition
                        .spells_by_args
                        .iter()
                        .flat_map(|map| map.values().map(Vec::len)),
                )
                .try_fold(count, |n, length| {
                    n.checked_add(length)
                        .filter(|&n| n <= 100_000)
                        .ok_or_else(|| {
                            crate::core::input_limits::exceeded("config spells", 100_000, (0, 0))
                        })
                })
        })?;
        let mut existing_scroll_names: HashSet<String> = all_scrolls.keys().cloned().collect();
        let mut external_files_found = false;

        let entries = Self::external_files_with_store(store, &config_dir, ".scrolls.json")?;
        for entry in entries {
            if let Some(file_name) = entry.file_name().and_then(|s| s.to_str()) {
                // Read and parse the external scroll file
                let (_, source) = store.capture(&entry, SourceRole::ExternalConfig)?;
                definition_counts
                    .check_json(source.content().expect("captured external config").as_str())
                    .map_err(|error| error.with_source(source.clone()))?;
                let json = serde_json::from_str::<serde_json::Value>(
                    source.content().expect("captured external config").as_str(),
                )?;
                // Extract and process scrolls from the JSON
                if let Some(scrolls) = json.get("scrolls").and_then(|s| s.as_array()) {
                    external_files_found = true;

                    // Parse each scroll from the array
                    for scroll in scrolls {
                        if let (Some(name), Some(spells_arr)) = (
                            scroll.get("name").and_then(|n| n.as_str()),
                            scroll.get("spells").and_then(|s| s.as_array()),
                        ) {
                            // Don't override existing scrolls from main config, just add new ones
                            if !existing_scroll_names.contains(name) {
                                if all_scrolls.len() >= 4096 {
                                    return Err(crate::core::input_limits::exceeded(
                                        "config scroll definitions",
                                        4096,
                                        (0, 0),
                                    )
                                    .with_source(source.clone()));
                                }
                                let added =
                                    spells_arr.iter().filter(|value| value.is_string()).count()
                                        + scroll
                                            .get("spellsByArgs")
                                            .and_then(|value| value.as_object())
                                            .into_iter()
                                            .flat_map(|map| map.values())
                                            .filter_map(|value| value.as_array())
                                            .flatten()
                                            .filter(|value| value.is_string())
                                            .count();
                                retained_spells = retained_spells
                                    .checked_add(added)
                                    .filter(|&n| n <= 100_000)
                                    .ok_or_else(|| {
                                        crate::core::input_limits::exceeded(
                                            "config spells",
                                            100_000,
                                            (0, 0),
                                        )
                                        .with_source(source.clone())
                                    })?;
                                // Convert the spell array to Vec<String>
                                let spells: Vec<String> = spells_arr
                                    .iter()
                                    .filter_map(|s| s.as_str().map(|s| s.to_string()))
                                    .collect();

                                // Optional spellsByArgs
                                let spells_by_args = scroll
                                    .get("spellsByArgs")
                                    .and_then(|s| s.as_object())
                                    .and_then(|obj| {
                                        let mut map: HashMap<String, Vec<String>> = HashMap::new();
                                        for (k, v) in obj {
                                            if let Some(arr) = v.as_array() {
                                                let spells: Vec<String> = arr
                                                    .iter()
                                                    .filter_map(|s| {
                                                        s.as_str().map(|s| s.to_string())
                                                    })
                                                    .collect();
                                                map.insert(k.clone(), spells);
                                            }
                                        }
                                        if map.is_empty() { None } else { Some(map) }
                                    });

                                // Insert new scroll
                                all_scrolls.insert(
                                    name.to_string(),
                                    ScrollDefinition {
                                        spells,
                                        spells_by_args,
                                        declared_property: false,
                                    },
                                );
                                existing_scroll_names.insert(name.to_string());
                            }
                            // Existing scrolls from main config have higher priority
                        }
                    }

                    add_message(format!("Loaded external scrolls from '{file_name}'"));
                }
            }
        }

        // Only return Some if we have scrolls, otherwise None
        if all_scrolls.is_empty() {
            Ok(None)
        } else {
            // Add a message if we loaded external scrolls
            if external_files_found {
                add_message("External scroll files were merged with configuration".to_string());
            }
            Ok(Some(all_scrolls))
        }
    }

    /// Merge external variables in sorted file order and check for duplicate names.
    fn load_external_variables(
        current_dir: &Path,
        store: &SourceStore,
        existing_variables: Option<Vec<(String, String)>>,
    ) -> Result<Option<Vec<(String, String)>>, GrimoireCssError> {
        let config_dir = Filesystem::get_or_create_grimoire_path(current_dir)?.join("config");

        let mut all_variables = existing_variables.unwrap_or_default();
        let mut existing_keys: HashSet<String> =
            all_variables.iter().map(|(key, _)| key.clone()).collect();
        let mut external_files_found = false;

        let entries = Self::external_files_with_store(store, &config_dir, ".variables.json")?;
        for entry in entries {
            if let Some(file_name) = entry.file_name().and_then(|s| s.to_str()) {
                // Read and parse the external variables file
                let (_, source) = store.capture(&entry, SourceRole::ExternalConfig)?;
                let json = serde_json::from_str::<serde_json::Value>(
                    source.content().expect("captured external config").as_str(),
                )?;
                // Extract and process variables from the JSON
                if let Some(variables) = json.get("variables").and_then(|v| v.as_object()) {
                    external_files_found = true;

                    // Parse each variable from the object
                    for (key, value) in variables {
                        if let Some(value_str) = value.as_str() {
                            // If the key doesn't exist yet, add it
                            if !existing_keys.contains(key) {
                                all_variables.push((key.clone(), value_str.to_string()));
                                existing_keys.insert(key.clone());
                            }
                            // If the key exists, we don't override it - first come, first served
                        }
                    }

                    add_message(format!("Loaded external variables from '{file_name}'"));
                }
            }
        }

        // Sort variables by key for consistency
        if !all_variables.is_empty() {
            all_variables.sort_by(|a, b| a.0.cmp(&b.0));

            // Add a message if we loaded external variables
            if external_files_found {
                add_message("External variable files were merged with configuration".to_string());
            }
            Ok(Some(all_variables))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    fn definition(name: &str, spells: Vec<String>, extends: &[&str]) -> ConfigFsScrollJSON {
        ConfigFsScrollJSON {
            name: name.into(),
            spells,
            spells_by_args: None,
            extends: (!extends.is_empty()).then(|| extends.iter().map(|s| s.to_string()).collect()),
        }
    }

    #[test]
    fn bounded_inheritance_preserves_first_parent_and_last_duplicate_output() {
        let raw = vec![
            definition("same", vec!["color:red".into()], &[]),
            definition("same", vec!["color:blue".into()], &[]),
            definition("child", vec!["height:1px".into()], &["same"]),
        ];
        let result = ConfigFs::scrolls_from_json(Some(raw)).unwrap().unwrap();
        assert_eq!(result["same"].spells, ["color:blue"]);
        assert_eq!(result["child"].spells, ["color:red", "height:1px"]);
    }

    #[test]
    fn inherited_definition_storage_and_logical_depth_are_bounded_before_copying() {
        let raw = vec![
            definition("base", vec!["color:red".into(); 25_000], &[]),
            definition("twice", Vec::new(), &["base", "base"]),
        ];
        let result = ConfigFs::scrolls_from_json(Some(raw.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(result["twice"].spells.len(), 50_000);
        let mut over = raw;
        over.push(definition("more", Vec::new(), &["twice"]));
        assert!(matches!(
            ConfigFs::scrolls_from_json(Some(over)),
            Err(GrimoireCssError::ResourceLimit {
                resource: "config spells",
                limit: 100_000,
                ..
            })
        ));
        let mut chain = Vec::new();
        for i in 0..64 {
            chain.push(definition(&format!("s{i}"), Vec::new(), &[]));
            if i > 0 {
                chain[i].extends = Some(vec![format!("s{}", i - 1)]);
            }
        }
        assert!(ConfigFs::scrolls_from_json(Some(chain.clone())).is_ok());
        chain.push(definition("last", Vec::new(), &["s63"]));
        assert!(matches!(
            ConfigFs::scrolls_from_json(Some(chain)),
            Err(GrimoireCssError::ResourceLimit {
                resource: "scroll expansion depth",
                limit: 64,
                ..
            })
        ));
    }

    #[test]
    fn real_config_count_failure_preserves_existing_artifacts_and_original_source() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
        fs::create_dir(root.path().join("dist")).unwrap();
        fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
        let output = root.path().join("dist/main.css");
        fs::write(&output, "sentinel").unwrap();
        let main = root.path().join("grimoire/config/grimoire.config.json");
        let definitions: Vec<_> = (0..4097)
            .map(|i| serde_json::json!({"name":format!("s{i}"),"spells":[]}))
            .collect();
        let bytes =
            serde_json::to_vec(&serde_json::json!({"projects":[],"scrolls":definitions})).unwrap();
        fs::write(&main, &bytes).unwrap();
        let error = crate::build(root.path()).unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::ResourceLimit {
                resource: "config scroll definitions",
                limit: 4096,
                ..
            }
        ));
        assert_eq!(error.source().unwrap().path(), Some(main.as_path()));
        assert_eq!(fs::read(output).unwrap(), b"sentinel");
        assert_eq!(fs::read(main).unwrap(), bytes);
    }

    // The real filesystem config and project role share one admitted CSS
    // allocation; clones retain the reservation after the store disappears.
    #[test]
    fn captured_animation_config_clones_keep_exact_shared_admission() {
        use crate::core::capture_budget::CaptureBudget;
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
        fs::create_dir(root.path().join("grimoire/animations")).unwrap();
        let main = r#"{"projects":[]}"#;
        let css = "@keyframes turn{to{opacity:0}}";
        fs::write(
            root.path().join("grimoire/config/grimoire.config.json"),
            main,
        )
        .unwrap();
        let path = root.path().join("grimoire/animations/turn.css");
        fs::write(&path, css).unwrap();
        let budget = Arc::new(CaptureBudget::new(main.len() + css.len(), 2));
        let store = SourceStore::with_budget(root.path(), &budget);
        let config = ConfigFs::load_with_store(root.path(), &store).unwrap();
        let (_, project) = store.capture(&path, SourceRole::Project).unwrap();
        assert!(Arc::ptr_eq(
            &config.custom_animations["turn"],
            project.content().unwrap()
        ));
        let retained = config.clone();
        drop(project);
        drop(config);
        drop(store);
        fs::remove_file(path).unwrap();
        assert_eq!(retained.custom_animations["turn"].as_str(), css);
        let spare = budget.reserve(main.len()).unwrap();
        assert!(budget.reserve(1).is_err(), "retained CSS is still charged");
        drop(retained);
        let restored = budget.reserve(css.len()).unwrap();
        drop(restored);
        drop(spare);
    }

    // Configuration aliases merge with project membership, and the
    // same store validates the logical initialization binding before generation.
    #[cfg(unix)]
    #[test]
    fn external_main_alias_shares_capture_and_retarget_invalidates_attempt() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("grimoire/config");
        fs::create_dir_all(&directory).unwrap();
        let main = directory.join("grimoire.config.json");
        let alias = directory.join("grimoire.link.variables.json");
        fs::write(&main, r#"{"projects":[],"variables":{"size":"10px"}}"#).unwrap();
        symlink("grimoire.config.json", &alias).unwrap();
        let store = SourceStore::new(root.path());
        let config = ConfigFs::load_with_store(root.path(), &store).unwrap();
        assert_eq!(config.variables.unwrap(), [("size".into(), "10px".into())]);
        let (main_id, main_view) = store.capture(&main, SourceRole::Project).unwrap();
        let (alias_id, alias_view) = store.capture(&alias, SourceRole::ExternalConfig).unwrap();
        assert_eq!(main_id, alias_id);
        assert!(Arc::ptr_eq(
            main_view.content().unwrap(),
            alias_view.content().unwrap()
        ));
        fs::write(directory.join("other.json"), r#"{"projects":[]}"#).unwrap();
        fs::remove_file(&alias).unwrap();
        symlink("other.json", &alias).unwrap();
        assert!(
            matches!(store.validate(1), Err(GrimoireCssError::SourceChanged { path }) if path == alias)
        );
    }

    #[test]
    fn default_initialization_does_not_replace_an_existing_config() {
        let root = tempfile::tempdir().unwrap();
        let path = super::Filesystem::get_config_path(root.path()).unwrap();
        let original = br#"{"projects":[],"variables":{"keep":"user data"}}"#;
        std::fs::write(&path, original).unwrap();
        let error =
            super::ConfigFs::create_default_if_missing(root.path(), Vec::new(), false, None)
                .unwrap_err();
        assert!(matches!(error, super::GrimoireCssError::Io(ref error)
            if error.kind() == std::io::ErrorKind::AlreadyExists));
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    use super::*;
    use std::fs::File;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn test_default_config() {
        let config = ConfigFs::default();
        assert!(config.variables.is_none());
        assert!(config.scrolls.is_none());
        assert!(config.shared.is_none());
        assert!(config.critical.is_none());
        assert_eq!(config.projects.len(), 1);
        assert_eq!(config.projects[0].project_name, "main");
    }

    #[test]
    fn loaded_project_rediscovers_patterns_without_reloading_config() {
        let root = tempdir().unwrap();
        fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
        fs::create_dir(root.path().join("src")).unwrap();
        fs::write(
            root.path().join("grimoire/config/grimoire.config.json"),
            serde_json::to_vec(&serde_json::json!({
                "projects":[{"projectName":"main","inputPaths":["src/*.txt"], "output": "dist/styles.css"}]
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(root.path().join("src/a.txt"), "\"color:red\"").unwrap();
        let config = ConfigFs::load(root.path()).unwrap();
        let parser = crate::core::parser::ParserFs::new(root.path()).with_scrolls(&config.scrolls);
        let tokens = || {
            parser
                .collect_source_files(
                    &config.projects[0].input_paths,
                    &crate::core::source_store::SourceStore::new(root.path()),
                )
                .and_then(|sources| parser.classes_from_sources(&sources))
                .unwrap()
                .into_iter()
                .flat_map(|(_, classes)| classes.into_iter().map(|(raw, _)| raw))
                .collect::<Vec<_>>()
        };
        assert_eq!(tokens(), ["color:red"]);
        fs::remove_file(root.path().join("src/a.txt")).unwrap();
        fs::write(root.path().join("src/b.txt"), "\"color:blue\"").unwrap();
        assert_eq!(tokens(), ["color:blue"]);
        assert_eq!(config.projects[0].input_paths, ["src/*.txt"]);
    }

    #[test]
    fn test_load_nonexistent_config() {
        let dir = tempdir().unwrap();
        let result = ConfigFs::load(dir.path());
        assert!(result.is_err());
    }

    #[test]
    fn test_save_and_load_config() {
        let dir = tempdir().unwrap();
        let config = ConfigFs::default();
        config.save(dir.path()).expect("Failed to save config");

        let loaded_config = ConfigFs::load(dir.path()).expect("Failed to load config");
        assert_eq!(
            config.projects[0].project_name,
            loaded_config.projects[0].project_name
        );
    }

    // A saved config keeps both output forms, the optional project name and the
    // key order of cssVariables, which is the CSS order of the rules.
    #[test]
    fn project_names_load_and_save() {
        // `areas` and `clauses` survive a load and a save; a config without them gets no key.
        let json: ConfigFsJSON = serde_json::from_str(
            r#"{"projects":[],"areas":{"tablet":"(width>=900px)"},"clauses":{"dark":"[data-theme=dark]_&"}}"#,
        )
        .unwrap();
        let config = ConfigFs::from_json(json).unwrap();
        assert_eq!(config.names.areas["tablet"], "(width>=900px)");
        let saved = serde_json::to_value(config.to_json()).unwrap();
        assert_eq!(saved["areas"]["tablet"], "(width>=900px)");
        assert_eq!(saved["clauses"]["dark"], "[data-theme=dark]_&");

        let plain: ConfigFsJSON = serde_json::from_str(r#"{"projects":[]}"#).unwrap();
        let saved = serde_json::to_value(ConfigFs::from_json(plain).unwrap().to_json()).unwrap();
        assert!(saved.get("areas").is_none() && saved.get("clauses").is_none());

        let wrong: ConfigFsJSON =
            serde_json::from_str(r#"{"projects":[],"areas":{"print":"(width>=900px)"}}"#).unwrap();
        let error = ConfigFs::from_json(wrong).unwrap_err().to_string();
        assert!(error.contains("\"areas.print\""), "{error}");
    }

    #[test]
    fn save_keeps_output_forms_and_css_variables_order() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("grimoire/config/grimoire.config.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let shared = r##"[{"output":"dist/theme.css","cssVariables":{":root":{"bg":"#fff"},"[data-theme=dark]":{"bg":"#111"},"@media (prefers-color-scheme: dark)":{":root":{"bg":"#111"}}}}]"##;
        fs::write(
            &path,
            format!(
                r#"{{"projects":[{{"inputPaths":["a.html"],"output":"dist/styles.css"}},{{"projectName":"pages","inputPaths":["b.html"],"output":"dist/pages/"}}],"shared":{shared}}}"#
            ),
        )
        .unwrap();
        let config = ConfigFs::load(dir.path()).unwrap();
        assert_eq!(config.projects[0].project_name, "main");
        assert_eq!(config.projects[1].single_output_file_name, None);
        config.save(dir.path()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["projects"][0].get("projectName"), None);
        assert_eq!(saved["projects"][0]["output"], "dist/styles.css");
        assert_eq!(saved["projects"][1]["output"], "dist/pages/");
        let text = fs::read_to_string(&path).unwrap();
        let order: Vec<_> = [":root", "[data-theme=dark]", "@media"]
            .iter()
            .map(|key| text.find(key).unwrap())
            .collect();
        assert!(order.is_sorted(), "{text}");
    }

    #[test]
    fn test_find_custom_animations_empty() {
        let dir = tempdir().unwrap();
        let animations = ConfigFs::find_custom_animations(dir.path()).unwrap();
        assert!(animations.is_empty());
    }

    #[test]
    fn test_find_custom_animations_with_files() {
        let dir = tempdir().unwrap();
        let animations_dir = dir.path().join("grimoire").join("animations");
        fs::create_dir_all(&animations_dir).unwrap();

        let animation_file = animations_dir.join("fade_in.css");
        let mut file = File::create(&animation_file).unwrap();
        writeln!(
            file,
            "@keyframes fade_in {{ from {{ opacity: 0; }} to {{ opacity: 1; }} }}"
        )
        .unwrap();

        let animations = ConfigFs::find_custom_animations(dir.path()).unwrap();
        assert_eq!(animations.len(), 1);
        assert!(animations.contains_key("fade_in"));
    }

    #[test]
    fn test_get_common_spells_set() {
        let json = ConfigFsJSON {
            tokens: None,
            areas: None,
            clauses: None,
            schema: None,
            variables: None,
            scrolls: None,
            properties: None,
            projects: vec![],
            shared: Some(vec![ConfigFsSharedJSON {
                output: "styles.css".to_string(),
                reset: None,
                styles: Some(vec!["spell1".to_string(), "spell2".to_string()]),
                css_variables: None,
            }]),
            critical: Some(vec![ConfigFsCriticalJSON {
                file_to_inline_paths: vec!["index.html".to_string()],
                reset: None,
                styles: Some(vec!["spell3".to_string()]),
                css_variables: None,
            }]),
            lock: None,
            optimize: None,
        };

        let common_spells = ConfigFs::get_common_spells_set(&json);
        assert_eq!(common_spells.len(), 3);
        assert!(common_spells.contains("spell1"));
        assert!(common_spells.contains("spell2"));
        assert!(common_spells.contains("spell3"));
    }

    #[test]
    fn test_load_external_scrolls_no_files() {
        let dir = tempdir().unwrap();
        let config_dir = dir.path().join("grimoire").join("config");
        fs::create_dir_all(&config_dir).unwrap();

        // Create a basic config file to prevent load() from failing
        let config_file = config_dir.join("grimoire.config.json");
        let config_content = r#"{
            "projects": [
                {
                    "projectName": "main",
                    "inputPaths": [], "output": "dist/styles.css"
                }
            ]
        }"#;
        fs::write(&config_file, config_content).unwrap();

        // No external scroll files
        let result = ConfigFs::load_external_scrolls(
            dir.path(),
            &SourceStore::new(dir.path()),
            None,
            &mut super::super::scroll_limits::DefinitionCounts::default(),
        )
        .unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn test_load_external_scrolls_single_file() {
        let dir = tempdir().unwrap();
        let config_dir = dir.path().join("grimoire").join("config");
        fs::create_dir_all(&config_dir).unwrap();

        // Create a basic config file to prevent load() from failing
        let config_file = config_dir.join("grimoire.config.json");
        let config_content = r#"{
            "projects": [
                {
                    "projectName": "main",
                    "inputPaths": [], "output": "dist/styles.css"
                }
            ]
        }"#;
        fs::write(&config_file, config_content).unwrap();

        // Create an external scrolls file
        let scrolls_file = config_dir.join("grimoire.tailwindcss.scrolls.json");
        let scrolls_content = r#"{
            "scrolls": [
                {
                    "name": "tw-btn",
                    "spells": [
                        "padding:4px",
                        "background:blue",
                        "color:white",
                        "border-radius:4px"
                    ]
                }
            ]
        }"#;
        fs::write(&scrolls_file, scrolls_content).unwrap();

        // Load external scrolls
        let result = ConfigFs::load_external_scrolls(
            dir.path(),
            &SourceStore::new(dir.path()),
            None,
            &mut super::super::scroll_limits::DefinitionCounts::default(),
        )
        .unwrap();
        assert!(result.is_some());

        let scrolls = result.unwrap();
        assert_eq!(scrolls.len(), 1);
        assert!(scrolls.contains_key("tw-btn"));
        assert_eq!(scrolls.get("tw-btn").unwrap().spells.len(), 4);
    }

    #[test]
    fn test_load_external_scrolls_multiple_files() {
        let dir = tempdir().unwrap();
        let config_dir = dir.path().join("grimoire").join("config");
        fs::create_dir_all(&config_dir).unwrap();

        // Create a basic config file
        let config_file = config_dir.join("grimoire.config.json");
        let config_content = r#"{
            "projects": [
                {
                    "projectName": "main",
                    "inputPaths": [], "output": "dist/styles.css"
                }
            ]
        }"#;
        fs::write(&config_file, config_content).unwrap();

        // Create first external scrolls file
        let scrolls_file1 = config_dir.join("grimoire.tailwindcss.scrolls.json");
        let scrolls_content1 = r#"{
            "scrolls": [
                {
                    "name": "tw-btn",
                    "spells": [
                        "padding:4px",
                        "background:blue",
                        "color:white",
                        "border-radius:4px"
                    ]
                }
            ]
        }"#;
        fs::write(&scrolls_file1, scrolls_content1).unwrap();

        // Create second external scrolls file
        let scrolls_file2 = config_dir.join("grimoire.bootstrap.scrolls.json");
        let scrolls_content2 = r#"{
            "scrolls": [
                {
                    "name": "bs-card",
                    "spells": [
                        "border:1px_solid_#ccc",
                        "border-radius:8px",
                        "box-shadow:0_2px_8px_rgba(0,0,0,0.1)"
                    ]
                }
            ]
        }"#;
        fs::write(&scrolls_file2, scrolls_content2).unwrap();

        // Load external scrolls
        let result = ConfigFs::load_external_scrolls(
            dir.path(),
            &SourceStore::new(dir.path()),
            None,
            &mut super::super::scroll_limits::DefinitionCounts::default(),
        )
        .unwrap();
        assert!(result.is_some());

        let scrolls = result.unwrap();
        assert_eq!(scrolls.len(), 2);
        assert!(scrolls.contains_key("tw-btn"));
        assert!(scrolls.contains_key("bs-card"));
        assert_eq!(scrolls.get("tw-btn").unwrap().spells.len(), 4);
        assert_eq!(scrolls.get("bs-card").unwrap().spells.len(), 3);
    }

    #[test]
    fn test_merge_with_existing_scrolls() {
        let dir = tempdir().unwrap();
        let config_dir = dir.path().join("grimoire").join("config");
        fs::create_dir_all(&config_dir).unwrap();

        // Create a basic config file
        let config_file = config_dir.join("grimoire.config.json");
        let config_content = r#"{
            "scrolls": [
                {
                    "name": "main-btn",
                    "spells": [
                        "padding:10px",
                        "font-weight:bold",
                        "color:black"
                    ]
                }
            ],
            "projects": [
                {
                    "projectName": "main",
                    "inputPaths": [], "output": "dist/styles.css"
                }
            ]
        }"#;
        fs::write(&config_file, config_content).unwrap();

        // Create an external scrolls file
        let scrolls_file = config_dir.join("grimoire.extra.scrolls.json");
        let scrolls_content = r#"{
            "scrolls": [
                {
                    "name": "main-btn",
                    "spells": [
                        "background:green",
                        "{:hover}background:darkgreen"
                    ]
                },
                {
                    "name": "extra-btn",
                    "spells": [
                        "font-size:16px",
                        "margin:10px"
                    ]
                }
            ]
        }"#;
        fs::write(&scrolls_file, scrolls_content).unwrap();

        // Create mock existing scrolls
        let mut existing_scrolls = HashMap::new();
        existing_scrolls.insert(
            "main-btn".to_string(),
            ScrollDefinition {
                spells: vec![
                    "padding:10px".to_string(),
                    "font-weight:bold".to_string(),
                    "color:black".to_string(),
                ],
                spells_by_args: None,
                declared_property: false,
            },
        );

        // Load and merge external scrolls
        let result = ConfigFs::load_external_scrolls(
            dir.path(),
            &SourceStore::new(dir.path()),
            Some(existing_scrolls),
            &mut super::super::scroll_limits::DefinitionCounts::default(),
        )
        .unwrap();
        assert!(result.is_some());

        let scrolls = result.unwrap();
        assert_eq!(scrolls.len(), 2);

        // Check that main-btn has combined spells from both sources
        assert!(scrolls.contains_key("main-btn"));
        assert_eq!(scrolls.get("main-btn").unwrap().spells.len(), 3);

        assert!(scrolls.contains_key("extra-btn"));
        assert_eq!(scrolls.get("extra-btn").unwrap().spells.len(), 2);
    }

    #[test]
    fn test_full_config_with_external_scrolls() {
        let dir = tempdir().unwrap();
        let config_dir = dir.path().join("grimoire").join("config");
        fs::create_dir_all(&config_dir).unwrap();

        // Create a basic config file
        let config_file = config_dir.join("grimoire.config.json");
        let config_content = r#"{
            "scrolls": [
                {
                    "name": "base-btn",
                    "spells": [
                        "padding:10px",
                        "border-radius:4px"
                    ]
                }
            ],
            "projects": [
                {
                    "projectName": "main",
                    "inputPaths": [], "output": "dist/styles.css"
                }
            ]
        }"#;
        fs::write(&config_file, config_content).unwrap();

        // Create an external scrolls file
        let scrolls_file = config_dir.join("grimoire.theme.scrolls.json");
        let scrolls_content = r#"{
            "scrolls": [
                {
                    "name": "theme-btn",
                    "spells": [
                        "background:purple",
                        "color:white"
                    ]
                }
            ]
        }"#;
        fs::write(&scrolls_file, scrolls_content).unwrap();

        // Load the full configuration
        let config = ConfigFs::load(dir.path()).expect("Failed to load config");

        // Check that both scrolls are loaded
        assert!(config.scrolls.is_some());
        let scrolls = config.scrolls.unwrap();
        assert_eq!(scrolls.len(), 2);
        assert!(scrolls.contains_key("base-btn"));
        assert!(scrolls.contains_key("theme-btn"));
    }

    #[test]
    fn test_load_external_variables_no_files() {
        let dir = tempdir().unwrap();
        let config_dir = dir.path().join("grimoire").join("config");
        fs::create_dir_all(&config_dir).unwrap();

        // Create a basic config file to prevent load() from failing
        let config_file = config_dir.join("grimoire.config.json");
        let config_content = r#"{
            "projects": [
                {
                    "projectName": "main",
                    "inputPaths": [], "output": "dist/styles.css"
                }
            ]
        }"#;
        fs::write(&config_file, config_content).unwrap();

        // No external variable files
        let result =
            ConfigFs::load_external_variables(dir.path(), &SourceStore::new(dir.path()), None)
                .unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn test_load_external_variables_single_file() {
        let dir = tempdir().unwrap();
        let config_dir = dir.path().join("grimoire").join("config");
        fs::create_dir_all(&config_dir).unwrap();

        // Create a basic config file to prevent load() from failing
        let config_file = config_dir.join("grimoire.config.json");
        let config_content = r#"{
            "projects": [
                {
                    "projectName": "main",
                    "inputPaths": [], "output": "dist/styles.css"
                }
            ]
        }"#;
        fs::write(&config_file, config_content).unwrap();

        // Create an external variables file
        let vars_file = config_dir.join("grimoire.theme.variables.json");
        let vars_content = r##"{
            "variables": {
                "primary-color": "#3366ff",
                "secondary-color": "#ff6633",
                "font-size-base": "16px"
            }
        }"##;
        fs::write(&vars_file, vars_content).unwrap();

        // Load external variables
        let result =
            ConfigFs::load_external_variables(dir.path(), &SourceStore::new(dir.path()), None)
                .unwrap();
        assert!(result.is_some());

        let variables = result.unwrap();
        assert_eq!(variables.len(), 3);

        // Check that variables are sorted by key
        assert_eq!(variables[0].0, "font-size-base");
        assert_eq!(variables[0].1, "16px");
        assert_eq!(variables[1].0, "primary-color");
        assert_eq!(variables[1].1, "#3366ff");
        assert_eq!(variables[2].0, "secondary-color");
        assert_eq!(variables[2].1, "#ff6633");
    }

    #[test]
    fn test_load_external_variables_multiple_files() {
        let dir = tempdir().unwrap();
        let config_dir = dir.path().join("grimoire").join("config");
        fs::create_dir_all(&config_dir).unwrap();

        // Create a basic config file
        let config_file = config_dir.join("grimoire.config.json");
        let config_content = r#"{
            "projects": [
                {
                    "projectName": "main",
                    "inputPaths": [], "output": "dist/styles.css"
                }
            ]
        }"#;
        fs::write(&config_file, config_content).unwrap();

        // Create first external variables file
        let vars_file1 = config_dir.join("grimoire.colors.variables.json");
        let vars_content1 = r##"{
            "variables": {
                "primary-color": "#3366ff",
                "secondary-color": "#ff6633"
            }
        }"##;
        fs::write(&vars_file1, vars_content1).unwrap();

        // Create second external variables file
        let vars_file2 = config_dir.join("grimoire.typography.variables.json");
        let vars_content2 = r##"{
            "variables": {
                "font-size-base": "16px",
                "font-family-sans": "Arial, sans-serif"
            }
        }"##;
        fs::write(&vars_file2, vars_content2).unwrap();

        // Load external variables
        let result =
            ConfigFs::load_external_variables(dir.path(), &SourceStore::new(dir.path()), None)
                .unwrap();
        assert!(result.is_some());

        let variables = result.unwrap();
        assert_eq!(variables.len(), 4);

        // Create a map for easier testing
        let var_map: HashMap<String, String> = variables.into_iter().collect();
        assert!(var_map.contains_key("primary-color"));
        assert!(var_map.contains_key("secondary-color"));
        assert!(var_map.contains_key("font-size-base"));
        assert!(var_map.contains_key("font-family-sans"));

        assert_eq!(var_map.get("primary-color").unwrap(), "#3366ff");
        assert_eq!(
            var_map.get("font-family-sans").unwrap(),
            "Arial, sans-serif"
        );
    }

    #[test]
    fn test_merge_with_existing_variables() {
        let dir = tempdir().unwrap();
        let config_dir = dir.path().join("grimoire").join("config");
        fs::create_dir_all(&config_dir).unwrap();

        // Create a basic config file with variables
        let config_file = config_dir.join("grimoire.config.json");
        let config_content = r##"{
            "variables": {
                "primary-color": "#3366ff",
                "font-size-base": "16px"
            },
            "projects": [
                {
                    "projectName": "main",
                    "inputPaths": [], "output": "dist/styles.css"
                }
            ]
        }"##;
        fs::write(&config_file, config_content).unwrap();

        // Create an external variables file
        let vars_file = config_dir.join("grimoire.extra.variables.json");
        let vars_content = r##"{
            "variables": {
                "secondary-color": "#ff6633",
                "primary-color": "#ff0000",
                "spacing-unit": "8px"
            }
        }"##;
        fs::write(&vars_file, vars_content).unwrap();

        // Create mock existing variables
        let existing_variables = vec![
            ("primary-color".to_string(), "#3366ff".to_string()),
            ("font-size-base".to_string(), "16px".to_string()),
        ];

        // Load and merge external variables
        let result = ConfigFs::load_external_variables(
            dir.path(),
            &SourceStore::new(dir.path()),
            Some(existing_variables),
        )
        .unwrap();
        assert!(result.is_some());

        let variables = result.unwrap();
        assert_eq!(variables.len(), 4); // primary-color, font-size-base, secondary-color, spacing-unit

        // Create a map for easier testing
        let var_map: HashMap<String, String> = variables.into_iter().collect();

        // Primary color should remain from the original config (not overwritten)
        assert_eq!(var_map.get("primary-color").unwrap(), "#3366ff");

        // New variables should be added
        assert_eq!(var_map.get("secondary-color").unwrap(), "#ff6633");
        assert_eq!(var_map.get("spacing-unit").unwrap(), "8px");

        // Original variables should be preserved
        assert_eq!(var_map.get("font-size-base").unwrap(), "16px");
    }

    #[test]
    fn test_full_config_with_external_variables() {
        let dir = tempdir().unwrap();
        let config_dir = dir.path().join("grimoire").join("config");
        fs::create_dir_all(&config_dir).unwrap();

        // Create a basic config file with variables
        let config_file = config_dir.join("grimoire.config.json");
        let config_content = r##"{
            "variables": {
                "primary-color": "#3366ff"
            },
            "projects": [
                {
                    "projectName": "main",
                    "inputPaths": [], "output": "dist/styles.css"
                }
            ]
        }"##;
        fs::write(&config_file, config_content).unwrap();

        // Create an external variables file
        let vars_file = config_dir.join("grimoire.theme.variables.json");
        let vars_content = r##"{
            "variables": {
                "secondary-color": "#ff6633",
                "spacing-unit": "8px"
            }
        }"##;
        fs::write(&vars_file, vars_content).unwrap();

        // Load the full configuration
        let config = ConfigFs::load(dir.path()).expect("Failed to load config");

        // Check that variables from both sources are loaded
        assert!(config.variables.is_some());
        let variables = config.variables.unwrap();
        assert_eq!(variables.len(), 3);

        // Variables should be sorted by key
        assert_eq!(variables[0].0, "primary-color");
        assert_eq!(variables[1].0, "secondary-color");
        assert_eq!(variables[2].0, "spacing-unit");
    }
}
