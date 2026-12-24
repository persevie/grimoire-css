mod session;
mod workspace;
#[cfg(feature = "mcp")]
use crate::transmutator::{Transmutation, TransmuteOptions, transmute_css, transmute_paths};
use crate::{
    GrimoireCssError, Spell,
    config::{ConfigFs, external_config_files},
    core::{
        Filesystem,
        css_builder::CssBuilder,
        input_paths::{literal_pattern, resolve_pattern},
        invalid_value::{INVALID_VALUE, spell_value_warning},
        token_policy::{LiteralKind, spell_literals, token_finding, tokens_with_value},
        unitless_length::{unitless_length, unitless_length_text},
        variable_reference::{variable_issue, variable_issue_text},
    },
    infrastructure::LightningCssOptimizer,
};
use serde::Serialize;
use serde_json::{Value, json};
pub use session::{AnalysisRequest, AnalysisSession, AnalysisSnapshot};
#[cfg(feature = "mcp")]
use std::io::Write;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
#[cfg(feature = "mcp")]
pub(crate) use workspace::WorkspaceRequest;
pub use workspace::{AnalysisTask, AnalysisWorkspace};

use glob::glob;

#[derive(Debug, Clone, Serialize)]
pub struct ExplainClassTokenResult {
    pub class_token: String,
    pub expanded_spells: Vec<String>,
    pub css: String,
}

pub struct Analyzer;

#[derive(Debug, Clone, Serialize)]
pub struct DryOccurrence {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub tokens: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DryCandidate {
    pub tokens: Vec<String>,
    pub support: usize,
    pub occurrences: Vec<DryOccurrence>,
}

/// A color or a length that the sources write as a literal.
#[derive(Debug, Clone, Serialize)]
pub struct RepeatedValue {
    /// The literal in lower case; a short hex color has two digits for each one.
    pub value: String,
    /// `"color"` or `"length"`.
    pub kind: &'static str,
    pub count: usize,
    /// The tokens of the project that have this value, without `$`.
    pub tokens: Vec<String>,
    pub occurrences: Vec<TokenOccurrence>,
}

/// The literals of the sources that could be tokens.
#[derive(Debug, Clone, Serialize)]
pub struct RepeatedValuesResult {
    /// Literals that no token has and that occur at least `min_uses` times.
    pub repeated: Vec<RepeatedValue>,
    /// Literals that a token of the project already has.
    pub use_variable: Vec<RepeatedValue>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DryCandidatesResult {
    pub files_scanned: usize,
    pub class_occurrences: usize,
    pub candidates: Vec<DryCandidate>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TokenOccurrence {
    pub token: String,
    pub file: String,
    pub byte_offset: usize,
    pub byte_len: usize,
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScrollReference {
    pub scroll: String,
    pub arity: usize,
    pub occurrence: TokenOccurrence,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpellReference {
    pub spell: String,
    pub occurrence: TokenOccurrence,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpellFrequency {
    pub spell: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndexError {
    pub file: String,
    pub byte_offset: usize,
    pub byte_len: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndexResult {
    pub files_scanned: usize,
    pub token_occurrences: usize,
    pub scroll_references: Vec<ScrollReference>,
    pub top_expanded_spells: Vec<SpellFrequency>,
    pub css_variables_read: Vec<String>,
    pub css_variables_written: Vec<String>,
    pub errors: Vec<IndexError>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VariableReference {
    pub variable: String,
    pub kind: String,
    pub spell: String,
    pub occurrence: TokenOccurrence,
}

#[derive(Debug, Clone, Serialize)]
pub struct GrimoireVariableDefinition {
    pub name: String,
    /// The value of a config variable, or `var(--name)` for a token that the CSS of the
    /// project declares.
    pub value: String,
    /// `"css"` for a CSS token; absent for a config variable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    /// The value of each declaration of a CSS token.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
}

impl GrimoireVariableDefinition {
    fn config(name: String, value: String) -> Self {
        Self {
            name,
            value,
            source: None,
            values: Vec::new(),
        }
    }

    /// The tokens that the CSS of the project declares, for `list vars` and `config`.
    fn css(tokens: &crate::core::css_tokens::CssTokens) -> impl Iterator<Item = Self> + '_ {
        tokens.iter().map(|(name, values)| Self {
            name: name.to_string(),
            value: format!("var(--{name})"),
            source: Some("css"),
            values: values.to_vec(),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GrimoireVariableReference {
    pub variable: String,
    pub spell: String,
    pub occurrence: TokenOccurrence,
}

#[derive(Debug, Clone, Serialize)]
pub struct LintMessage {
    pub level: String,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occurrence: Option<TokenOccurrence>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LintResult {
    pub errors: Vec<LintMessage>,
    pub warnings: Vec<LintMessage>,
    pub notes: Vec<LintMessage>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfigProjectSummary {
    pub name: String,
    pub input_paths: Vec<String>,
    pub output_dir_path: Option<String>,
    pub single_output_file_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfigSummary {
    pub config_path: String,
    pub projects: Vec<ConfigProjectSummary>,
    pub scrolls: Vec<String>,
    pub variables: Vec<GrimoireVariableDefinition>,
    pub shared_spells: Vec<String>,
    pub custom_animations: Vec<String>,
    pub css_custom_properties: Vec<String>,
    pub external_scroll_files: Vec<String>,
    pub external_variable_files: Vec<String>,
    /// The area names of the project; the key is absent when the config has none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub areas: Vec<GrimoireVariableDefinition>,
    /// The clause names of the project; the key is absent when the config has none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clauses: Vec<GrimoireVariableDefinition>,
    /// The token mode of the config key `tokens`; absent when the mode is off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<crate::core::TokenPolicyJSON>,
}

#[cfg(feature = "mcp")]
#[derive(Debug, Clone, Serialize)]
pub struct ValidationIssue {
    pub stage: String,
    pub path: String,
    pub message: String,
}

#[cfg(feature = "mcp")]
#[derive(Debug, Clone, Serialize)]
pub struct ConfigValidationResult {
    pub valid: bool,
    pub config_path: String,
    pub schema_valid: bool,
    pub engine_load_valid: bool,
    pub issues: Vec<ValidationIssue>,
}

#[cfg(feature = "mcp")]
#[derive(Debug, Clone, Serialize)]
pub struct SpellValidationItem {
    pub token: String,
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expanded_spells: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub css: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[cfg(feature = "mcp")]
#[derive(Debug, Clone, Serialize)]
pub struct SpellsValidationResult {
    pub valid: bool,
    pub checked: usize,
    pub items: Vec<SpellValidationItem>,
}

#[cfg(feature = "mcp")]
#[derive(Debug, Clone, Serialize)]
pub struct BuildCheckResult {
    pub attempted: bool,
    pub successful: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[cfg(feature = "mcp")]
#[derive(Debug, Clone, Serialize)]
pub struct ProjectCheckResult {
    pub valid: bool,
    pub config: ConfigValidationResult,
    pub spells_valid: bool,
    pub spell_errors: Vec<IndexError>,
    pub lint_clean: bool,
    pub lint: LintResult,
    pub build: BuildCheckResult,
}

#[cfg(feature = "mcp")]
#[derive(Debug, Clone, Serialize)]
pub struct TransmutationValidationResult {
    pub valid: bool,
    pub transmutation: Transmutation,
    pub validation: SpellsValidationResult,
}

#[cfg(feature = "mcp")]
#[derive(Debug, Clone, Serialize)]
pub struct CssImportResult {
    pub valid: bool,
    pub import_path: String,
    pub transmutation: Transmutation,
    pub validation: SpellsValidationResult,
    pub project_check: Option<ProjectCheckResult>,
    pub rolled_back: bool,
    pub rollback_error: Option<String>,
    pub error: Option<String>,
    pub build_outputs_transactional: bool,
    pub warning: String,
}

#[cfg(feature = "mcp")]
fn is_valid_import_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[cfg(feature = "mcp")]
fn collect_existing_scroll_names(
    config_path: &Path,
    config_dir: &Path,
    excluded: &Path,
) -> Result<HashSet<String>, GrimoireCssError> {
    let mut names = scroll_names_from_file(config_path)?;
    for path in external_config_files(config_dir, ".scrolls.json")? {
        if path != excluded {
            names.extend(scroll_names_from_file(&path)?);
        }
    }
    Ok(names)
}

#[cfg(feature = "mcp")]
fn scroll_names_from_file(path: &Path) -> Result<HashSet<String>, GrimoireCssError> {
    let value: Value = serde_json::from_slice(&fs::read(path)?)?;
    Ok(value
        .get("scrolls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|scroll| scroll.get("name").and_then(Value::as_str))
        .map(str::to_string)
        .collect())
}

#[cfg(feature = "mcp")]
fn validate_external_config_files(
    current_dir: &Path,
    validator: &jsonschema::Validator,
) -> Vec<ValidationIssue> {
    let config_dir = current_dir.join("grimoire/config");
    let mut issues = Vec::new();

    for (suffix, property) in [
        (".scrolls.json", "scrolls"),
        (".variables.json", "variables"),
    ] {
        let paths = match external_config_files(&config_dir, suffix) {
            Ok(paths) => paths,
            Err(error) => {
                issues.push(ValidationIssue {
                    stage: "external_discovery".to_string(),
                    path: Analyzer::to_rel(current_dir, &config_dir),
                    message: error.to_string(),
                });
                continue;
            }
        };

        for path in paths {
            let display_path = Analyzer::to_rel(current_dir, &path);
            let content = match fs::read_to_string(&path) {
                Ok(content) => content,
                Err(error) => {
                    issues.push(ValidationIssue {
                        stage: "external_read".to_string(),
                        path: display_path,
                        message: error.to_string(),
                    });
                    continue;
                }
            };
            let external: Value = match serde_json::from_str(&content) {
                Ok(external) => external,
                Err(error) => {
                    issues.push(ValidationIssue {
                        stage: "external_json".to_string(),
                        path: display_path,
                        message: error.to_string(),
                    });
                    continue;
                }
            };
            let Some(object) = external.as_object() else {
                issues.push(ValidationIssue {
                    stage: "external_schema".to_string(),
                    path: display_path,
                    message: "external config must be a JSON object".to_string(),
                });
                continue;
            };
            if object.len() != 1 || !object.contains_key(property) {
                issues.push(ValidationIssue {
                    stage: "external_schema".to_string(),
                    path: display_path,
                    message: format!("external config must contain only '{property}'"),
                });
                continue;
            }

            let mut synthetic = json!({"projects":[]});
            synthetic[property] = object[property].clone();
            issues.extend(
                validator
                    .iter_errors(&synthetic)
                    .map(|error| ValidationIssue {
                        stage: "external_schema".to_string(),
                        path: display_path.clone(),
                        message: error.to_string(),
                    }),
            );
        }
    }

    issues
}

#[cfg(feature = "mcp")]
fn atomic_write(path: &Path, bytes: &[u8], replace: bool) -> Result<(), GrimoireCssError> {
    let parent = path.parent().ok_or_else(|| {
        GrimoireCssError::InvalidPath(format!("Path has no parent: {}", path.display()))
    })?;
    fs::create_dir_all(parent)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".grimoire-import-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut file = builder.tempfile_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(path)
    } else {
        file.persist_noclobber(path)
    }
    .map_err(|error| GrimoireCssError::Io(error.error))?;
    Ok(())
}

#[cfg(feature = "mcp")]
fn restore_import(
    path: &Path,
    previous: Option<&[u8]>,
    installed: &[u8],
) -> Result<(), GrimoireCssError> {
    match fs::read(path) {
        Ok(current) if current == installed => {}
        Ok(_) => {
            return Err(GrimoireCssError::RuntimeError(format!(
                "Import target changed concurrently; refusing to roll it back: {}",
                path.display()
            )));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(GrimoireCssError::RuntimeError(format!(
                "Import target was removed concurrently; refusing to recreate it: {}",
                path.display()
            )));
        }
        Err(error) => return Err(GrimoireCssError::Io(error)),
    }

    if let Some(bytes) = previous {
        atomic_write(path, bytes, true)
    } else {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(GrimoireCssError::Io(error)),
        }
    }
}

impl Analyzer {
    pub fn load_config(current_dir: &Path) -> Result<ConfigFs, GrimoireCssError> {
        ConfigFs::load_read_only(current_dir)
    }

    #[cfg(feature = "mcp")]
    /// Validates main and external configs against the schema, then loads them.
    pub fn validate_config(current_dir: &Path) -> Result<ConfigValidationResult, GrimoireCssError> {
        let config_path = current_dir.join("grimoire/config/grimoire.config.json");
        let display_path = Self::to_rel(current_dir, &config_path);
        let content = match fs::read_to_string(&config_path) {
            Ok(content) => content,
            Err(error) => {
                return Ok(ConfigValidationResult {
                    valid: false,
                    config_path: display_path.clone(),
                    schema_valid: false,
                    engine_load_valid: false,
                    issues: vec![ValidationIssue {
                        stage: "read".to_string(),
                        path: display_path,
                        message: error.to_string(),
                    }],
                });
            }
        };

        let instance: Value = match serde_json::from_str(&content) {
            Ok(instance) => instance,
            Err(error) => {
                return Ok(ConfigValidationResult {
                    valid: false,
                    config_path: display_path.clone(),
                    schema_valid: false,
                    engine_load_valid: false,
                    issues: vec![ValidationIssue {
                        stage: "json".to_string(),
                        path: display_path,
                        message: error.to_string(),
                    }],
                });
            }
        };

        let schema: Value =
            serde_json::from_str(include_str!("../core/config/config-schema.json"))?;
        let validator = jsonschema::validator_for(&schema).map_err(|error| {
            GrimoireCssError::RuntimeError(format!("Invalid embedded config schema: {error}"))
        })?;
        let mut issues = validator
            .iter_errors(&instance)
            .map(|error| ValidationIssue {
                stage: "schema".to_string(),
                path: error.instance_path().to_string(),
                message: error.to_string(),
            })
            .collect::<Vec<_>>();
        issues.extend(validate_external_config_files(current_dir, &validator));
        let schema_valid = issues.is_empty();

        let engine_load_valid = match Self::load_config(current_dir) {
            Ok(_) => true,
            Err(error) => {
                issues.push(ValidationIssue {
                    stage: "engine_load".to_string(),
                    path: display_path.clone(),
                    message: error.to_string(),
                });
                false
            }
        };

        Ok(ConfigValidationResult {
            valid: schema_valid && engine_load_valid,
            config_path: display_path,
            schema_valid,
            engine_load_valid,
            issues,
        })
    }

    #[cfg(feature = "mcp")]
    /// Validates each Spell or Scroll invocation by parsing and compiling it.
    pub fn validate_spells(
        current_dir: &Path,
        tokens: &[String],
    ) -> Result<SpellsValidationResult, GrimoireCssError> {
        Ok(Self::validate_spells_using(tokens, |token| {
            Self::explain_class_token(current_dir, token)
        }))
    }

    #[cfg(feature = "mcp")]
    fn validate_spells_using(
        tokens: &[String],
        explain: impl Fn(&str) -> Result<ExplainClassTokenResult, GrimoireCssError>,
    ) -> SpellsValidationResult {
        let items = tokens
            .iter()
            .map(|token| match explain(token) {
                Ok(result) => SpellValidationItem {
                    token: token.clone(),
                    valid: true,
                    expanded_spells: Some(result.expanded_spells),
                    css: Some(result.css),
                    error: None,
                },
                Err(error) => SpellValidationItem {
                    token: token.clone(),
                    valid: false,
                    expanded_spells: None,
                    css: None,
                    error: Some(error.to_string()),
                },
            })
            .collect::<Vec<_>>();
        SpellsValidationResult {
            valid: !items.is_empty() && items.iter().all(|item| item.valid),
            checked: items.len(),
            items,
        }
    }

    #[cfg(feature = "mcp")]
    fn validate_transmuted_spells(
        config: &ConfigFs,
        transmutation: &Transmutation,
    ) -> Result<SpellsValidationResult, GrimoireCssError> {
        let names = config
            .scrolls
            .as_ref()
            .map(|scrolls| scrolls.keys().cloned().collect())
            .unwrap_or_default();
        transmutation.validate_component_scroll_conflicts(&names)?;
        let tokens = transmutation
            .scrolls
            .iter()
            .flat_map(|scroll| scroll.spells.iter().cloned())
            .collect::<Vec<_>>();
        Ok(Self::validate_spells_using(&tokens, |token| {
            Self::explain_class_token_with_config(config, token)
        }))
    }

    #[cfg(feature = "mcp")]
    pub fn transmute_and_validate(
        current_dir: &Path,
        css: &str,
        options: TransmuteOptions,
    ) -> Result<TransmutationValidationResult, GrimoireCssError> {
        let transmutation = transmute_css(css, options)?;
        let config = Self::load_config(current_dir)?;
        let validation = Self::validate_transmuted_spells(&config, &transmutation)?;

        Ok(TransmutationValidationResult {
            valid: validation.valid,
            transmutation,
            validation,
        })
    }

    #[cfg(feature = "mcp")]
    pub fn import_css(
        current_dir: &Path,
        content: Option<&str>,
        paths: Option<&[String]>,
        import_name: &str,
        options: TransmuteOptions,
        replace: bool,
    ) -> Result<CssImportResult, GrimoireCssError> {
        let worker = crate::core::build_workers::WorkerPermit::acquire(None)?;
        let config_path = current_dir.join("grimoire/config/grimoire.config.json");
        if !config_path.is_file() {
            return Err(GrimoireCssError::InvalidInput(
                "Grimoire CSS is not initialized; call grimoire_init before importing CSS".into(),
            ));
        }
        if !is_valid_import_name(import_name) {
            return Err(GrimoireCssError::InvalidInput(
                "import_name must contain only ASCII letters, digits, '-' or '_'".into(),
            ));
        }
        if content.is_some() == paths.is_some() {
            return Err(GrimoireCssError::InvalidInput(
                "CSS import requires exactly one of content or paths".into(),
            ));
        }

        let config_dir = current_dir.join("grimoire/config");
        let target = config_dir.join(format!("grimoire.{import_name}.scrolls.json"));
        let import_path = Self::to_rel(current_dir, &target);
        let transaction_lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(config_dir.join(".grimoire-css-import.lock"))?;
        transaction_lock.lock()?;

        let initial_config = Self::validate_config(current_dir)?;
        if !initial_config.valid {
            return Err(GrimoireCssError::InvalidInput(
                "The existing project configuration is invalid; fix it before importing CSS".into(),
            ));
        }

        let transmutation = if let Some(css) = content {
            transmute_css(css, options)?
        } else {
            let patterns = paths.unwrap_or_default();
            transmute_paths(current_dir, patterns, options)?
        };
        let existing_names = collect_existing_scroll_names(&config_path, &config_dir, &target)?;
        let mut config = Self::load_config(current_dir)?;
        // Exclude definitions removed by this replacement from conflict checks.
        if let Some(scrolls) = &mut config.scrolls {
            scrolls.retain(|name, _| existing_names.contains(name));
        }
        let validation = Self::validate_transmuted_spells(&config, &transmutation)?;
        let warning = "Build outputs follow the existing build semantics and are not part of the import transaction".to_string();

        if !validation.valid {
            return Ok(CssImportResult {
                valid: false,
                import_path,
                transmutation,
                validation,
                project_check: None,
                rolled_back: false,
                rollback_error: None,
                error: Some("Generated spells were rejected by the Grimoire CSS engine".into()),
                build_outputs_transactional: false,
                warning,
            });
        }

        let previous = match fs::read(&target) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(GrimoireCssError::Io(error)),
        };
        if previous.is_some() && !replace {
            return Err(GrimoireCssError::InvalidInput(format!(
                "Import file '{}' already exists; pass replace=true to replace it",
                import_path
            )));
        }

        let conflicts = transmutation
            .scrolls
            .iter()
            .map(|scroll| scroll.name.as_str())
            .filter(|name| existing_names.contains(*name))
            .collect::<Vec<_>>();
        if !conflicts.is_empty() {
            return Err(GrimoireCssError::InvalidInput(format!(
                "scroll name conflict: {}",
                conflicts.join(", ")
            )));
        }

        let external = json!({
            "scrolls": transmutation.scrolls.iter().map(|scroll| json!({
                "name": scroll.name,
                "spells": scroll.spells,
            })).collect::<Vec<_>>()
        });
        let encoded = serde_json::to_vec_pretty(&external)?;
        atomic_write(&target, &encoded, previous.is_some())?;

        // The composite engine check admits its snapshot/build separately.
        drop(worker);
        match Self::check_project(current_dir) {
            Ok(project_check) if project_check.valid => Ok(CssImportResult {
                valid: true,
                import_path,
                transmutation,
                validation,
                project_check: Some(project_check),
                rolled_back: false,
                rollback_error: None,
                error: None,
                build_outputs_transactional: false,
                warning,
            }),
            Ok(project_check) => {
                let rollback = restore_import(&target, previous.as_deref(), &encoded);
                Ok(CssImportResult {
                    valid: false,
                    import_path,
                    transmutation,
                    validation,
                    project_check: Some(project_check),
                    rolled_back: rollback.is_ok(),
                    rollback_error: rollback.err().map(|error| error.to_string()),
                    error: Some("Project verification failed after CSS import".into()),
                    build_outputs_transactional: false,
                    warning,
                })
            }
            Err(error) => {
                let message = error.to_string();
                let rollback = restore_import(&target, previous.as_deref(), &encoded);
                Ok(CssImportResult {
                    valid: false,
                    import_path,
                    transmutation,
                    validation,
                    project_check: None,
                    rolled_back: rollback.is_ok(),
                    rollback_error: rollback.err().map(|error| error.to_string()),
                    error: Some(message),
                    build_outputs_transactional: false,
                    warning,
                })
            }
        }
    }

    #[cfg(feature = "mcp")]
    /// Validates configuration, indexes and lints spells, then builds the project.
    pub fn check_project(current_dir: &Path) -> Result<ProjectCheckResult, GrimoireCssError> {
        let config = Self::validate_config(current_dir)?;
        if !config.valid {
            return Ok(Self::invalid_project_check(config));
        }
        let mut session = AnalysisSession::one_shot(current_dir)?;
        let snapshot = session.snapshot(&crate::Cancellation::default())?;
        let index = Self::index_snapshot(&snapshot, 0)?;
        let lint = Self::lint_snapshot(&snapshot)?;
        Ok(Self::project_check_parts(
            config,
            index,
            lint,
            crate::build(current_dir).map(drop),
        ))
    }
    #[cfg(feature = "mcp")]
    pub(crate) fn invalid_project_check(config: ConfigValidationResult) -> ProjectCheckResult {
        ProjectCheckResult {
            valid: false,
            config,
            spells_valid: false,
            spell_errors: Vec::new(),
            lint_clean: false,
            lint: LintResult {
                errors: Vec::new(),
                warnings: Vec::new(),
                notes: Vec::new(),
            },
            build: BuildCheckResult {
                attempted: false,
                successful: false,
                error: Some("Build skipped because the configuration is invalid".into()),
            },
        }
    }
    #[cfg(feature = "mcp")]
    pub(crate) fn project_check_parts(
        config: ConfigValidationResult,
        index: IndexResult,
        lint: LintResult,
        build: Result<(), GrimoireCssError>,
    ) -> ProjectCheckResult {
        let spells_valid = index.errors.is_empty();
        let lint_clean = lint.errors.is_empty() && lint.warnings.is_empty();
        let build = match build {
            Ok(()) => BuildCheckResult {
                attempted: true,
                successful: true,
                error: None,
            },
            Err(error) => BuildCheckResult {
                attempted: true,
                successful: false,
                error: Some(error.to_string()),
            },
        };
        ProjectCheckResult {
            valid: config.valid && spells_valid && lint_clean && build.successful,
            config,
            spells_valid,
            spell_errors: index.errors,
            lint_clean,
            lint,
            build,
        }
    }

    /// Finds variable and Scroll references, with a fallback to Spell references.
    pub fn refs(current_dir: &Path, target: &str) -> Result<Value, GrimoireCssError> {
        let mut session = AnalysisSession::one_shot(current_dir)?;
        let snapshot = session.snapshot(&crate::Cancellation::default())?;
        Self::refs_snapshot(&snapshot, target)
    }

    pub fn refs_snapshot(
        snapshot: &AnalysisSnapshot,
        target: &str,
    ) -> Result<Value, GrimoireCssError> {
        let config = snapshot.config.as_ref();
        let is_dollar = target.starts_with('$');
        let variable = target.trim_start_matches('$');
        let known_variable = config
            .variables
            .as_ref()
            .is_some_and(|variables| variables.iter().any(|(name, _)| name == variable));
        let known_scroll = config
            .scrolls
            .as_ref()
            .is_some_and(|scrolls| scrolls.contains_key(target));
        let mut results = Vec::new();

        if is_dollar || known_variable {
            let references = Self::refs_grimoire_variable_snapshot(snapshot, variable)?;
            if !references.is_empty() {
                results.push(json!({"kind":"var","name":variable,"refs":references}));
            }
        }
        if known_scroll {
            let references = Self::refs_scroll_snapshot(snapshot, target)?;
            if !references.is_empty() {
                results.push(json!({"kind":"scroll","name":target,"refs":references}));
            }
        }
        if results.is_empty() && !is_dollar {
            let references = Self::refs_spell_snapshot(snapshot, target)?;
            if !references.is_empty() {
                results.push(json!({"kind":"spell","name":target,"refs":references}));
            }
        }

        Ok(if results.is_empty() {
            json!({
                "query":target,
                "results":[],
                "note":"No references found. If you meant a variable, try prefixing with '$' (e.g. $spacing-unit)."
            })
        } else {
            json!({"query":target,"results":results})
        })
    }

    /// Returns project statistics, optionally filtered by group or token.
    pub fn stats(
        current_dir: &Path,
        group: Option<&str>,
        token: Option<&str>,
        top: usize,
    ) -> Result<Value, GrimoireCssError> {
        let mut session = AnalysisSession::one_shot(current_dir)?;
        let snapshot = session.snapshot(&crate::Cancellation::default())?;
        Self::stats_snapshot(&snapshot, group, token, top)
    }

    pub fn stats_snapshot(
        snapshot: &AnalysisSnapshot,
        group: Option<&str>,
        token: Option<&str>,
        top: usize,
    ) -> Result<Value, GrimoireCssError> {
        let group = group.unwrap_or("all");
        if !matches!(group, "all" | "spells" | "scrolls" | "vars") {
            return Err(GrimoireCssError::InvalidInput(format!(
                "Unknown stats group: {group}"
            )));
        }

        let config = snapshot.config.as_ref();
        let index = Self::index_snapshot(snapshot, top)?;
        let mut output = serde_json::Map::new();
        output.insert("top".to_string(), json!(top));

        if let Some(token) = token {
            let variable = token.trim_start_matches('$');
            let known_variable = token.starts_with('$')
                || config
                    .variables
                    .as_ref()
                    .is_some_and(|variables| variables.iter().any(|(name, _)| name == variable));
            let known_scroll = config
                .scrolls
                .as_ref()
                .is_some_and(|scrolls| scrolls.contains_key(token));

            if known_variable {
                let references = Self::refs_grimoire_variable_snapshot(snapshot, variable)?;
                output.insert(
                    "token".to_string(),
                    json!({"kind":"var","name":variable,"count":references.len()}),
                );
            } else if known_scroll {
                let count = index
                    .scroll_references
                    .iter()
                    .filter(|reference| reference.scroll == token)
                    .count();
                output.insert(
                    "token".to_string(),
                    json!({"kind":"scroll","name":token,"count":count}),
                );
            } else {
                let count = Self::refs_spell_snapshot(snapshot, token)?.len() as u64;
                output.insert(
                    "token".to_string(),
                    if count > 0 {
                        json!({"kind":"spell","name":token,"count":count})
                    } else {
                        json!({
                            "error":"Unknown token",
                            "hint":"Provide a scroll name, $var name, or a spell"
                        })
                    },
                );
            }
            return Ok(Value::Object(output));
        }

        if matches!(group, "all" | "spells") {
            output.insert("spells".to_string(), json!(index.top_expanded_spells));
        }
        if matches!(group, "all" | "scrolls") {
            let mut counts = HashMap::<String, u64>::new();
            for reference in &index.scroll_references {
                *counts.entry(reference.scroll.clone()).or_insert(0) += 1;
            }
            let mut items = counts
                .into_iter()
                .map(|(spell, count)| SpellFrequency { spell, count })
                .collect::<Vec<_>>();
            items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.spell.cmp(&b.spell)));
            items.truncate(top);
            output.insert("scrolls".to_string(), json!(items));
        }
        if matches!(group, "all" | "vars") {
            let mut variables = config
                .variables
                .as_ref()
                .map(|variables| {
                    variables
                        .iter()
                        .map(|(name, _)| name.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            variables.sort();
            variables.dedup();
            let mut items = Vec::new();
            for variable in variables {
                items.push(SpellFrequency {
                    count: Self::refs_grimoire_variable_snapshot(snapshot, &variable)?.len() as u64,
                    spell: variable,
                });
            }
            items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.spell.cmp(&b.spell)));
            items.truncate(top);
            output.insert("vars".to_string(), json!(items));
        }

        Ok(Value::Object(output))
    }

    /// Explain a spell such as `{:hover}background-color:red` or a configured scroll.
    ///
    /// Returns:
    /// - resolved spells (scroll expansion if applicable)
    /// - compiled CSS for the exact class token
    pub fn explain_class_token(
        current_dir: &Path,
        class_token: &str,
    ) -> Result<ExplainClassTokenResult, GrimoireCssError> {
        let config_fs = Self::load_config(current_dir)?;
        Self::explain_class_token_with_config(&config_fs, class_token)
    }

    pub(crate) fn explain_class_token_with_config(
        config_fs: &ConfigFs,
        class_token: &str,
    ) -> Result<ExplainClassTokenResult, GrimoireCssError> {
        let shared_spells = config_fs.shared_spells.clone();
        let spell = Spell::new_with_names(
            class_token,
            &shared_spells,
            &config_fs.scrolls,
            &config_fs.names,
            (0, 0),
            None,
        )?
        .ok_or_else(|| {
            GrimoireCssError::InvalidInput(format!(
                "Could not parse '{class_token}' as a spell or scroll invocation"
            ))
        })?;

        let expanded_spells = spell.expanded_spellings().collect::<Result<Vec<_>, _>>()?;

        // The same CSS as a build without --optimize.
        let optimizer = LightningCssOptimizer::plain();
        let builder = CssBuilder::new(
            &optimizer,
            &config_fs.variables,
            &config_fs.custom_animations,
        )?
        .with_names(&config_fs.names)?
        .with_tokens(&config_fs.tokens)?
        .with_css_tokens(&config_fs.css_tokens)?;
        let css = builder.combine_spells_to_optimized_css_string(&[spell])?;

        Ok(ExplainClassTokenResult {
            class_token: class_token.to_string(),
            expanded_spells,
            css,
        })
    }

    pub fn config_summary(current_dir: &Path) -> Result<ConfigSummary, GrimoireCssError> {
        let config_fs = Self::load_config(current_dir)?;
        let config_path = Filesystem::get_config_path(current_dir)?;
        let config_dir = config_path.parent().unwrap_or(current_dir);

        let mut projects = Vec::new();
        for project in &config_fs.projects {
            let mut input_paths = Vec::new();
            for pattern in &project.input_paths {
                for path in resolve_pattern(current_dir, pattern, project.exclude_implicit_inputs)?
                {
                    input_paths.push(if Path::new(pattern).is_relative() {
                        Self::to_rel(current_dir, &path)
                    } else {
                        path.to_string_lossy().into_owned()
                    });
                }
            }
            projects.push(ConfigProjectSummary {
                name: project.project_name.clone(),
                input_paths,
                output_dir_path: project.output_dir_path.clone(),
                single_output_file_name: project.single_output_file_name.clone(),
            });
        }

        let mut scrolls = config_fs
            .scrolls
            .as_ref()
            .map(|m| m.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        scrolls.sort();

        let variables = config_fs
            .variables
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|(name, value)| GrimoireVariableDefinition::config(name, value))
            .chain(GrimoireVariableDefinition::css(&config_fs.css_tokens))
            .collect::<Vec<_>>();

        let shared_spells = Self::sorted_set(config_fs.shared_spells.clone());

        let mut custom_animations = config_fs
            .custom_animations
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        custom_animations.sort();

        let css_custom_properties =
            Self::sorted_set(Self::defined_css_custom_properties(&config_fs));

        let external_scroll_files = external_config_files(config_dir, ".scrolls.json")?
            .into_iter()
            .map(|p| Self::to_rel(current_dir, &p))
            .collect::<Vec<_>>();
        let external_variable_files = external_config_files(config_dir, ".variables.json")?
            .into_iter()
            .map(|p| Self::to_rel(current_dir, &p))
            .collect::<Vec<_>>();

        let named = |names: &std::collections::BTreeMap<String, String>| {
            names
                .iter()
                .map(|(name, value)| {
                    GrimoireVariableDefinition::config(name.clone(), value.clone())
                })
                .collect::<Vec<_>>()
        };

        Ok(ConfigSummary {
            areas: named(&config_fs.names.areas),
            clauses: named(&config_fs.names.clauses),
            tokens: config_fs.tokens.to_json(),
            config_path: Self::to_rel(current_dir, &config_path),
            projects,
            scrolls,
            variables,
            shared_spells,
            custom_animations,
            css_custom_properties,
            external_scroll_files,
            external_variable_files,
        })
    }

    pub fn index(current_dir: &Path, top: usize) -> Result<IndexResult, GrimoireCssError> {
        let mut session = AnalysisSession::one_shot(current_dir)?;
        let snapshot = session.snapshot(&crate::Cancellation::default())?;
        Self::index_snapshot(&snapshot, top)
    }

    pub fn index_snapshot(
        snapshot: &AnalysisSnapshot,
        top: usize,
    ) -> Result<IndexResult, GrimoireCssError> {
        let current_dir = snapshot.root.as_path();
        let config_fs = snapshot.config.as_ref();

        let mut scroll_references: Vec<ScrollReference> = Vec::new();
        let mut errors: Vec<IndexError> = Vec::new();
        let mut token_occurrences: usize = 0;

        let mut expanded_spell_counts: HashMap<String, u64> = HashMap::new();
        let mut css_variables_read: HashSet<String> = HashSet::new();
        let mut css_variables_written: HashSet<String> = HashSet::new();

        let file_list: Vec<_> = snapshot
            .project_files()
            .map(|(path, _)| path.clone())
            .collect();

        for file_path in &file_list {
            let view = match &snapshot.files[file_path].view {
                Ok(view) => view,
                Err(message) => {
                    errors.push(IndexError {
                        file: Self::to_rel(current_dir, file_path),
                        byte_offset: 0,
                        byte_len: 0,
                        message: message.clone(),
                    });
                    continue;
                }
            };

            for item in view.occurrences() {
                let token = item.token.to_owned();
                let (byte_offset, byte_len) = item.byte_span;
                token_occurrences += 1;

                let (line, column) = (
                    item.range.start.line as usize + 1,
                    item.range.start.byte_column as usize + 1,
                );
                let occurrence = TokenOccurrence {
                    token: token.clone(),
                    file: Self::to_rel(current_dir, file_path),
                    byte_offset,
                    byte_len,
                    line,
                    column,
                };

                let parsed = Spell::new_with_names(
                    &token,
                    &config_fs.shared_spells,
                    &config_fs.scrolls,
                    &config_fs.names,
                    (byte_offset, byte_len),
                    None,
                );

                let spell = match parsed {
                    Ok(Some(s)) => s,
                    Ok(None) => continue,
                    Err(e) => {
                        errors.push(IndexError {
                            file: occurrence.file.clone(),
                            byte_offset,
                            byte_len,
                            message: e.to_string(),
                        });
                        continue;
                    }
                };

                if spell.scroll_spells.is_some() {
                    // Expanded property spells retain their named scroll invocation. A
                    // declaration group expands in the same way but names no scroll.
                    let scroll_name = spell.component().to_string();
                    if !scroll_name.is_empty() && !spell.is_declaration_group() {
                        let arity = if spell.component_target().is_empty() {
                            0
                        } else {
                            spell.component_target().split('_').count()
                        };

                        scroll_references.push(ScrollReference {
                            scroll: scroll_name,
                            arity,
                            occurrence: occurrence.clone(),
                        });
                    }

                    // Validate the entire invocation before publishing any of
                    // its counts or variable usage to the index.
                    let expanded = match spell.expanded_spellings().collect::<Result<Vec<_>, _>>() {
                        Ok(expanded) => expanded,
                        Err(
                            error @ (GrimoireCssError::InvalidInput(_)
                            | GrimoireCssError::InvalidSpellFormat { .. }),
                        ) => {
                            errors.push(IndexError {
                                file: occurrence.file.clone(),
                                byte_offset,
                                byte_len,
                                message: format!("Scroll '{token}': {error}"),
                            });
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    for expanded in expanded {
                        Self::collect_css_variable_usage(
                            &expanded,
                            &mut css_variables_read,
                            &mut css_variables_written,
                        );
                        *expanded_spell_counts.entry(expanded).or_default() += 1;
                    }
                } else {
                    Self::collect_css_variable_usage(
                        &spell.raw_spell,
                        &mut css_variables_read,
                        &mut css_variables_written,
                    );
                    *expanded_spell_counts
                        .entry(spell.raw_spell.clone())
                        .or_default() += 1;
                }
            }
        }

        let mut top_expanded_spells = Self::top_counts(expanded_spell_counts, top);
        // Stable output for same counts.
        top_expanded_spells
            .sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.spell.cmp(&b.spell)));

        Ok(IndexResult {
            files_scanned: file_list.len(),
            token_occurrences,
            scroll_references,
            top_expanded_spells,
            css_variables_read: Self::sorted_set(css_variables_read),
            css_variables_written: Self::sorted_set(css_variables_written),
            errors,
        })
    }

    /// Find DRY candidates: sets of spells/scrolls that appear together in regular `class`/`className`
    /// attributes multiple times (order-insensitive).
    ///
    /// This is intended as IDE tooling: it helps you extract a shared scroll for repeated clusters.
    pub fn dry_candidates(
        current_dir: &Path,
        min_support: usize,
        min_items: usize,
    ) -> Result<DryCandidatesResult, GrimoireCssError> {
        let mut session = AnalysisSession::one_shot(current_dir)?;
        let snapshot = session.snapshot(&crate::Cancellation::default())?;
        Self::dry_candidates_snapshot(&snapshot, min_support, min_items)
    }

    /// The color and length literals of the sources, counted by value.
    ///
    /// A literal is what the token mode reads as one; the level of the mode does not
    /// matter, its lists `also` and `except` do. Both lists are sorted by the count from the
    /// largest, then by the value.
    pub fn repeated_values(
        current_dir: &Path,
        min_uses: usize,
    ) -> Result<RepeatedValuesResult, GrimoireCssError> {
        let mut session = AnalysisSession::one_shot(current_dir)?;
        let snapshot = session.snapshot(&crate::Cancellation::default())?;
        let current_dir = snapshot.root.as_path();
        let config_fs = snapshot.config.as_ref();
        let declared = crate::core::variable_reference::Declared {
            variables: config_fs.variables.as_deref().unwrap_or_default(),
            css: &config_fs.css_tokens,
        };
        // Each distinct token is parsed once; each occurrence counts.
        let mut literals_of: HashMap<&str, Vec<(LiteralKind, String)>> = HashMap::new();
        let mut found: HashMap<(LiteralKind, String), Vec<TokenOccurrence>> = HashMap::new();
        for (file_path, entry) in snapshot.project_files() {
            let Ok(view) = entry.as_ref() else {
                continue;
            };
            for item in view.occurrences() {
                let literals = literals_of.entry(item.token).or_insert_with(|| {
                    Spell::new_with_names(
                        item.token,
                        &config_fs.shared_spells,
                        &config_fs.scrolls,
                        &config_fs.names,
                        item.byte_span,
                        None,
                    )
                    .ok()
                    .flatten()
                    .map(|spell| spell_literals(&spell, &config_fs.tokens))
                    .unwrap_or_default()
                });
                for literal in literals.iter() {
                    found
                        .entry(literal.clone())
                        .or_default()
                        .push(TokenOccurrence {
                            token: item.token.to_string(),
                            file: Self::to_rel(current_dir, file_path),
                            byte_offset: item.byte_span.0,
                            byte_len: item.byte_span.1,
                            line: item.range.start.line as usize + 1,
                            column: item.range.start.byte_column as usize + 1,
                        });
                }
            }
        }
        let mut repeated = Vec::new();
        let mut use_variable = Vec::new();
        for ((kind, value), occurrences) in found {
            let tokens = tokens_with_value(declared, &value)
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>();
            let item = RepeatedValue {
                kind: match kind {
                    LiteralKind::Color => "color",
                    LiteralKind::Length => "length",
                },
                count: occurrences.len(),
                value,
                occurrences,
                tokens,
            };
            if !item.tokens.is_empty() {
                use_variable.push(item);
            } else if item.count >= min_uses {
                repeated.push(item);
            }
        }
        for list in [&mut repeated, &mut use_variable] {
            list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
        }
        Ok(RepeatedValuesResult {
            repeated,
            use_variable,
        })
    }

    pub fn dry_candidates_snapshot(
        snapshot: &AnalysisSnapshot,
        min_support: usize,
        min_items: usize,
    ) -> Result<DryCandidatesResult, GrimoireCssError> {
        Self::dry_candidates_inner(snapshot, min_support, min_items, None)
    }
    pub fn dry_candidates_snapshot_cancellable(
        snapshot: &AnalysisSnapshot,
        min_support: usize,
        min_items: usize,
        cancel: &crate::Cancellation,
    ) -> Result<DryCandidatesResult, GrimoireCssError> {
        Self::dry_candidates_inner(snapshot, min_support, min_items, Some(cancel))
    }
    fn dry_candidates_inner(
        snapshot: &AnalysisSnapshot,
        min_support: usize,
        min_items: usize,
        cancel: Option<&crate::Cancellation>,
    ) -> Result<DryCandidatesResult, GrimoireCssError> {
        let current_dir = snapshot.root.as_path();
        let config_fs = snapshot.config.as_ref();

        let file_list: Vec<_> = snapshot.project_files().map(|(path, _)| path).collect();

        // Mining borrows the accepted index; only returned DTOs own token text.
        struct SourceGroup<'a> {
            file: &'a Path,
            line: usize,
            column: usize,
            tokens: Vec<&'a str>,
        }
        let mut occurrences: Vec<SourceGroup<'_>> = Vec::new();
        for &file_path in &file_list {
            if let Some(cancel) = cancel {
                cancel.control().check()?;
            }
            let Ok(view) = &snapshot.files[file_path].view else {
                continue;
            };
            for g in view.groups() {
                // Keep only tokens that parse as Grimoire spells/scroll invocations.
                let mut norm = Vec::new();
                let mut first_position = None;
                for item in g.tokens() {
                    let token = item.token;
                    if token.is_empty() {
                        continue;
                    }
                    let parsed = Spell::new_with_names(
                        token,
                        &config_fs.shared_spells,
                        &config_fs.scrolls,
                        &config_fs.names,
                        item.byte_span,
                        None,
                    )?;
                    if parsed.is_some() {
                        first_position.get_or_insert(item.range.start);
                        norm.push(token);
                    }
                }
                if norm.len() < min_items {
                    continue;
                }
                // Keep source coordinates before sorting/de-duplicating the set.
                norm.sort();
                norm.dedup();
                if norm.len() < min_items {
                    continue;
                }
                let first = first_position.expect("selected group occurrence");
                occurrences.push(SourceGroup {
                    file: file_path,
                    line: first.line as usize + 1,
                    column: first.byte_column as usize + 1,
                    tokens: norm,
                });
            }
        }

        // Equal token sets have equal intersections. Mine each distinct set pair
        // once, then expand support back to every original source occurrence.
        let mut grouped: HashMap<&[&str], Vec<usize>> = HashMap::new();
        for (index, occurrence) in occurrences.iter().enumerate() {
            grouped.entry(&occurrence.tokens).or_default().push(index);
        }
        let mut groups: Vec<_> = grouped.into_iter().collect();
        groups.sort_by(|a, b| a.0.cmp(b.0));
        let mut candidate_support: HashMap<String, (Vec<&str>, HashSet<usize>)> = HashMap::new();
        for (i, (tokens, sources)) in groups.iter().enumerate() {
            if let Some(cancel) = cancel {
                cancel.control().check()?;
            }
            // A set can intersect with itself only if two real groups have it.
            if sources.len() >= 2 {
                candidate_support
                    .entry(tokens.join("\u{1f}"))
                    .or_insert_with(|| (tokens.to_vec(), HashSet::new()));
            }
            for (j, (other, _)) in groups.iter().enumerate().skip(i + 1) {
                if (j - i) & 63 == 0
                    && let Some(cancel) = cancel
                {
                    cancel.control().check()?;
                }
                let inter = intersect_sorted(tokens, other);
                if inter.len() >= min_items {
                    candidate_support
                        .entry(inter.join("\u{1f}"))
                        .or_insert_with(|| (inter, HashSet::new()));
                }
            }
        }
        for (tokens, support) in candidate_support.values_mut() {
            for (index, (original, sources)) in groups.iter().enumerate() {
                if index & 63 == 0
                    && let Some(cancel) = cancel
                {
                    cancel.control().check()?;
                }
                if is_subset(tokens, original) {
                    support.extend(sources.iter().copied());
                }
            }
        }

        let mut candidates: Vec<(Vec<&str>, Vec<usize>)> = candidate_support
            .into_values()
            .filter_map(|(tokens, support)| {
                if support.len() >= min_support {
                    let mut v: Vec<usize> = support.into_iter().collect();
                    v.sort();
                    Some((tokens, v))
                } else {
                    None
                }
            })
            .collect();

        // Prune redundant candidates: drop strict subsets with identical support.
        candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.0.len()));
        let mut kept: Vec<(Vec<&str>, Vec<usize>)> = Vec::new();
        'outer: for (toks, supp) in candidates {
            for (kt, ks) in &kept {
                if ks == &supp && is_subset(&toks, kt) {
                    continue 'outer;
                }
            }
            kept.push((toks, supp));
        }

        let mut out: Vec<DryCandidate> = Vec::new();
        for (tokens, support) in kept {
            let occs = support
                .iter()
                .map(|&i| {
                    let source = &occurrences[i];
                    DryOccurrence {
                        file: Self::to_rel(current_dir, source.file),
                        line: source.line,
                        column: source.column,
                        tokens: source
                            .tokens
                            .iter()
                            .map(|token| (*token).to_owned())
                            .collect(),
                    }
                })
                .collect::<Vec<_>>();
            out.push(DryCandidate {
                support: occs.len(),
                tokens: tokens.into_iter().map(str::to_owned).collect(),
                occurrences: occs,
            });
        }

        // Prefer bigger clusters first. Equal ones keep the order of their spells.
        out.sort_by(|a, b| {
            b.tokens
                .len()
                .cmp(&a.tokens.len())
                .then_with(|| b.support.cmp(&a.support))
                .then_with(|| a.tokens.cmp(&b.tokens))
        });

        Ok(DryCandidatesResult {
            files_scanned: file_list.len(),
            class_occurrences: occurrences.len(),
            candidates: out,
        })
    }

    pub fn refs_scroll(
        current_dir: &Path,
        scroll_name: &str,
    ) -> Result<Vec<ScrollReference>, GrimoireCssError> {
        let mut index = Self::index(current_dir, 0)?;
        index.scroll_references.retain(|r| r.scroll == scroll_name);
        Ok(index.scroll_references)
    }

    pub fn refs_scroll_snapshot(
        snapshot: &AnalysisSnapshot,
        scroll_name: &str,
    ) -> Result<Vec<ScrollReference>, GrimoireCssError> {
        let mut index = Self::index_snapshot(snapshot, 0)?;
        index
            .scroll_references
            .retain(|reference| reference.scroll == scroll_name);
        Ok(index.scroll_references)
    }

    pub fn refs_spell(
        current_dir: &Path,
        raw_spell: &str,
    ) -> Result<Vec<SpellReference>, GrimoireCssError> {
        let mut session = AnalysisSession::one_shot(current_dir)?;
        let snapshot = session.snapshot(&crate::Cancellation::default())?;
        Self::refs_spell_snapshot(&snapshot, raw_spell)
    }

    pub fn refs_spell_snapshot(
        snapshot: &AnalysisSnapshot,
        raw_spell: &str,
    ) -> Result<Vec<SpellReference>, GrimoireCssError> {
        let current_dir = snapshot.root.as_path();
        let config_fs = snapshot.config.as_ref();

        let file_list: Vec<_> = snapshot
            .project_files()
            .map(|(path, _)| path.clone())
            .collect();

        let mut refs: Vec<SpellReference> = Vec::new();

        for file_path in &file_list {
            let view = snapshot.files[file_path]
                .view
                .as_ref()
                .map_err(|message| GrimoireCssError::InvalidInput(message.clone()))?;

            for item in view.occurrences() {
                let token = item.token.to_owned();
                let (byte_offset, byte_len) = item.byte_span;
                let parsed = Spell::new_with_names(
                    &token,
                    &config_fs.shared_spells,
                    &config_fs.scrolls,
                    &config_fs.names,
                    (byte_offset, byte_len),
                    None,
                );

                let spell = match parsed {
                    Ok(Some(s)) => s,
                    _ => continue,
                };

                let (line, column) = (
                    item.range.start.line as usize + 1,
                    item.range.start.byte_column as usize + 1,
                );
                let occurrence = TokenOccurrence {
                    token: token.clone(),
                    file: Self::to_rel(current_dir, file_path),
                    byte_offset,
                    byte_len,
                    line,
                    column,
                };

                if spell.scroll_spells.is_some() {
                    for expanded in spell.expanded_spellings() {
                        if expanded? == raw_spell {
                            refs.push(SpellReference {
                                spell: raw_spell.to_string(),
                                occurrence: occurrence.clone(),
                            });
                        }
                    }
                } else if spell.raw_spell == raw_spell {
                    refs.push(SpellReference {
                        spell: raw_spell.to_string(),
                        occurrence,
                    });
                }
            }
        }

        Ok(refs)
    }

    pub fn spell_count(current_dir: &Path, raw_spell: &str) -> Result<u64, GrimoireCssError> {
        Ok(Self::refs_spell(current_dir, raw_spell)?.len() as u64)
    }

    pub fn stats_spells(
        current_dir: &Path,
        top: usize,
    ) -> Result<Vec<SpellFrequency>, GrimoireCssError> {
        let index = Self::index(current_dir, top)?;
        Ok(index.top_expanded_spells)
    }

    pub fn refs_variable(
        current_dir: &Path,
        variable: &str,
    ) -> Result<Vec<VariableReference>, GrimoireCssError> {
        let mut session = AnalysisSession::one_shot(current_dir)?;
        let snapshot = session.snapshot(&crate::Cancellation::default())?;
        Self::refs_variable_snapshot(&snapshot, variable)
    }

    pub fn refs_variable_snapshot(
        snapshot: &AnalysisSnapshot,
        variable: &str,
    ) -> Result<Vec<VariableReference>, GrimoireCssError> {
        let current_dir = snapshot.root.as_path();
        let config_fs = snapshot.config.as_ref();

        let variable = if variable.starts_with("--") {
            variable.to_string()
        } else {
            format!("--{variable}")
        };

        let file_list: Vec<_> = snapshot
            .project_files()
            .map(|(path, _)| path.clone())
            .collect();

        let mut refs: Vec<VariableReference> = Vec::new();

        // Project files: scan token candidates and expand named scrolls.
        for file_path in &file_list {
            let view = snapshot.files[file_path]
                .view
                .as_ref()
                .map_err(|message| GrimoireCssError::InvalidInput(message.clone()))?;

            for item in view.occurrences() {
                let token = item.token.to_owned();
                let (byte_offset, byte_len) = item.byte_span;
                let parsed = Spell::new_with_names(
                    &token,
                    &config_fs.shared_spells,
                    &config_fs.scrolls,
                    &config_fs.names,
                    (byte_offset, byte_len),
                    None,
                );

                let spell = match parsed {
                    Ok(Some(s)) => s,
                    _ => continue,
                };

                let (line, column) = (
                    item.range.start.line as usize + 1,
                    item.range.start.byte_column as usize + 1,
                );
                let occurrence = TokenOccurrence {
                    token: token.clone(),
                    file: Self::to_rel(current_dir, file_path),
                    byte_offset,
                    byte_len,
                    line,
                    column,
                };

                let expanded = spell.expanded_spellings();

                for raw_spell in expanded {
                    let raw_spell = raw_spell?;
                    let mut reads = Vec::new();
                    let mut writes = Vec::new();
                    Self::extract_css_variable_usage(&raw_spell, &mut reads, &mut writes);

                    if reads.iter().any(|v| v == &variable) {
                        refs.push(VariableReference {
                            variable: variable.clone(),
                            kind: "read".to_string(),
                            spell: raw_spell.to_string(),
                            occurrence: occurrence.clone(),
                        });
                    }
                    if writes.iter().any(|v| v == &variable) {
                        refs.push(VariableReference {
                            variable: variable.clone(),
                            kind: "write".to_string(),
                            spell: raw_spell.to_string(),
                            occurrence: occurrence.clone(),
                        });
                    }
                }
            }
        }

        // Scroll config files: scan raw scroll spell strings in JSON.
        for file_path in Self::scroll_config_files(current_dir) {
            let content = fs::read_to_string(&file_path)?;
            let line_index = LineIndex::new(&content);
            let json: serde_json::Value = serde_json::from_str(&content).map_err(|e| {
                GrimoireCssError::InvalidInput(format!(
                    "Failed to parse JSON in {}: {e}",
                    Self::to_rel(current_dir, &file_path)
                ))
            })?;

            let mut search_from: usize = 0;

            let Some(scrolls) = json.get("scrolls").and_then(|v| v.as_array()) else {
                continue;
            };

            for scroll in scrolls {
                // base spells
                if let Some(spells) = scroll.get("spells").and_then(|v| v.as_array()) {
                    for s in spells.iter().filter_map(|v| v.as_str()) {
                        Self::push_css_var_ref_if_match(
                            current_dir,
                            &file_path,
                            &content,
                            &line_index,
                            &variable,
                            s,
                            &mut search_from,
                            &mut refs,
                        )?;
                    }
                }

                // overloads: spellsByArgs
                if let Some(obj) = scroll.get("spellsByArgs").and_then(|v| v.as_object()) {
                    for (_k, arr) in obj {
                        let Some(spells) = arr.as_array() else {
                            continue;
                        };
                        for s in spells.iter().filter_map(|v| v.as_str()) {
                            Self::push_css_var_ref_if_match(
                                current_dir,
                                &file_path,
                                &content,
                                &line_index,
                                &variable,
                                s,
                                &mut search_from,
                                &mut refs,
                            )?;
                        }
                    }
                }
            }
        }

        Ok(refs)
    }

    #[allow(clippy::too_many_arguments)]
    fn push_css_var_ref_if_match(
        current_dir: &Path,
        file_path: &Path,
        content: &str,
        line_index: &LineIndex,
        variable: &str,
        raw_spell: &str,
        search_from: &mut usize,
        out: &mut Vec<VariableReference>,
    ) -> Result<(), GrimoireCssError> {
        let mut reads = Vec::new();
        let mut writes = Vec::new();
        Self::extract_css_variable_usage(raw_spell, &mut reads, &mut writes);

        let matched_reads = reads
            .into_iter()
            .filter(|v| v == variable)
            .collect::<Vec<_>>();
        let matched_writes = writes
            .into_iter()
            .filter(|v| v == variable)
            .collect::<Vec<_>>();

        if matched_reads.is_empty() && matched_writes.is_empty() {
            return Ok(());
        }

        // Find a stable byte range by locating the JSON string literal.
        let json_string = serde_json::to_string(raw_spell).map_err(|e| {
            GrimoireCssError::InvalidInput(format!(
                "Failed to encode JSON string for spell in {}: {e}",
                Self::to_rel(current_dir, file_path)
            ))
        })?;

        let mut found = None;
        if *search_from < content.len()
            && let Some(rel) = content[*search_from..].find(&json_string)
        {
            found = Some(*search_from + rel);
        }
        if found.is_none() {
            found = content.find(&json_string);
        }

        let Some(byte_offset) = found else {
            // Fallback: location unknown.
            for v in matched_reads {
                out.push(VariableReference {
                    variable: v,
                    kind: "read".to_string(),
                    spell: raw_spell.to_string(),
                    occurrence: TokenOccurrence {
                        token: raw_spell.to_string(),
                        file: Self::to_rel(current_dir, file_path),
                        byte_offset: 0,
                        byte_len: 0,
                        line: 1,
                        column: 1,
                    },
                });
            }
            for v in matched_writes {
                out.push(VariableReference {
                    variable: v,
                    kind: "write".to_string(),
                    spell: raw_spell.to_string(),
                    occurrence: TokenOccurrence {
                        token: raw_spell.to_string(),
                        file: Self::to_rel(current_dir, file_path),
                        byte_offset: 0,
                        byte_len: 0,
                        line: 1,
                        column: 1,
                    },
                });
            }
            return Ok(());
        };

        *search_from = byte_offset + json_string.len();
        let byte_len = json_string.len();
        let (line, column) = line_index.line_col(byte_offset);
        let occurrence = TokenOccurrence {
            token: raw_spell.to_string(),
            file: Self::to_rel(current_dir, file_path),
            byte_offset,
            byte_len,
            line,
            column,
        };

        for v in matched_reads {
            out.push(VariableReference {
                variable: v,
                kind: "read".to_string(),
                spell: raw_spell.to_string(),
                occurrence: occurrence.clone(),
            });
        }
        for v in matched_writes {
            out.push(VariableReference {
                variable: v,
                kind: "write".to_string(),
                spell: raw_spell.to_string(),
                occurrence: occurrence.clone(),
            });
        }

        Ok(())
    }

    pub fn list_grimoire_variables(
        current_dir: &Path,
    ) -> Result<Vec<GrimoireVariableDefinition>, GrimoireCssError> {
        let config_fs = Self::load_config(current_dir)?;
        let mut out = config_fs
            .variables
            .unwrap_or_default()
            .into_iter()
            .map(|(name, value)| GrimoireVariableDefinition::config(name, value))
            .chain(GrimoireVariableDefinition::css(&config_fs.css_tokens))
            .collect::<Vec<_>>();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub fn refs_grimoire_variable(
        current_dir: &Path,
        variable: &str,
    ) -> Result<Vec<GrimoireVariableReference>, GrimoireCssError> {
        let mut session = AnalysisSession::one_shot(current_dir)?;
        let snapshot = session.snapshot(&crate::Cancellation::default())?;
        Self::refs_grimoire_variable_snapshot(&snapshot, variable)
    }

    pub fn refs_grimoire_variable_snapshot(
        snapshot: &AnalysisSnapshot,
        variable: &str,
    ) -> Result<Vec<GrimoireVariableReference>, GrimoireCssError> {
        let current_dir = snapshot.root.as_path();
        let config_fs = snapshot.config.as_ref();

        let file_list: Vec<_> = snapshot
            .project_files()
            .map(|(path, _)| path.clone())
            .collect();

        let needle = format!("${variable}");
        let mut refs: Vec<GrimoireVariableReference> = Vec::new();

        for file_path in &file_list {
            let view = snapshot.files[file_path]
                .view
                .as_ref()
                .map_err(|message| GrimoireCssError::InvalidInput(message.clone()))?;

            for item in view.occurrences() {
                let token = item.token.to_owned();
                let (byte_offset, byte_len) = item.byte_span;
                let parsed = Spell::new_with_names(
                    &token,
                    &config_fs.shared_spells,
                    &config_fs.scrolls,
                    &config_fs.names,
                    (byte_offset, byte_len),
                    None,
                );

                let spell = match parsed {
                    Ok(Some(s)) => s,
                    _ => continue,
                };

                let (line, column) = (
                    item.range.start.line as usize + 1,
                    item.range.start.byte_column as usize + 1,
                );
                let occurrence = TokenOccurrence {
                    token: token.clone(),
                    file: Self::to_rel(current_dir, file_path),
                    byte_offset,
                    byte_len,
                    line,
                    column,
                };

                let expanded = spell.expanded_spellings();

                for raw_spell in expanded {
                    let raw_spell = raw_spell?;
                    if raw_spell.contains(&needle) {
                        refs.push(GrimoireVariableReference {
                            variable: variable.to_string(),
                            spell: raw_spell.to_string(),
                            occurrence: occurrence.clone(),
                        });
                    }
                }
            }
        }

        // Also scan raw scroll definitions (grimoire.config.json and grimoire.*.scrolls.json)
        // for occurrences inside scroll spell strings.
        for file_path in Self::scroll_config_files(current_dir) {
            let content = fs::read_to_string(&file_path)?;
            let line_index = LineIndex::new(&content);
            let json: serde_json::Value = serde_json::from_str(&content).map_err(|e| {
                GrimoireCssError::InvalidInput(format!(
                    "Failed to parse JSON in {}: {e}",
                    Self::to_rel(current_dir, &file_path)
                ))
            })?;

            let mut search_from: usize = 0;

            let Some(scrolls) = json.get("scrolls").and_then(|v| v.as_array()) else {
                continue;
            };

            for scroll in scrolls {
                // base spells
                if let Some(spells) = scroll.get("spells").and_then(|v| v.as_array()) {
                    for s in spells.iter().filter_map(|v| v.as_str()) {
                        Self::push_gvar_ref_if_match(
                            current_dir,
                            &file_path,
                            &content,
                            &line_index,
                            variable,
                            &needle,
                            s,
                            &mut search_from,
                            &mut refs,
                        )?;
                    }
                }

                // overloads: spellsByArgs
                if let Some(obj) = scroll.get("spellsByArgs").and_then(|v| v.as_object()) {
                    for (_k, arr) in obj {
                        let Some(spells) = arr.as_array() else {
                            continue;
                        };
                        for s in spells.iter().filter_map(|v| v.as_str()) {
                            Self::push_gvar_ref_if_match(
                                current_dir,
                                &file_path,
                                &content,
                                &line_index,
                                variable,
                                &needle,
                                s,
                                &mut search_from,
                                &mut refs,
                            )?;
                        }
                    }
                }
            }
        }

        Ok(refs)
    }

    fn scroll_config_files(current_dir: &Path) -> Vec<PathBuf> {
        let config_dir = current_dir.join("grimoire").join("config");
        if !config_dir.exists() {
            return Vec::new();
        }

        let mut out = Vec::new();
        let main = config_dir.join("grimoire.config.json");
        if main.is_file() {
            out.push(main);
        }

        let pattern = config_dir
            .join("grimoire.*.scrolls.json")
            .to_string_lossy()
            .to_string();
        if let Ok(entries) = glob(&pattern) {
            for p in entries.flatten() {
                if p.is_file() {
                    out.push(p);
                }
            }
        }

        out.sort();
        out.dedup();
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn push_gvar_ref_if_match(
        current_dir: &Path,
        file_path: &Path,
        content: &str,
        line_index: &LineIndex,
        variable: &str,
        needle: &str,
        raw_spell: &str,
        search_from: &mut usize,
        out: &mut Vec<GrimoireVariableReference>,
    ) -> Result<(), GrimoireCssError> {
        if !raw_spell.contains(needle) {
            return Ok(());
        }

        // Find a stable byte range by locating the JSON string literal.
        let json_string = serde_json::to_string(raw_spell).map_err(|e| {
            GrimoireCssError::InvalidInput(format!(
                "Failed to encode JSON string for spell in {}: {e}",
                Self::to_rel(current_dir, file_path)
            ))
        })?;

        let mut found = None;
        if *search_from < content.len()
            && let Some(rel) = content[*search_from..].find(&json_string)
        {
            found = Some(*search_from + rel);
        }
        if found.is_none() {
            found = content.find(&json_string);
        }

        let Some(byte_offset) = found else {
            // If we can't locate it precisely, still return a reference without location.
            out.push(GrimoireVariableReference {
                variable: variable.to_string(),
                spell: raw_spell.to_string(),
                occurrence: TokenOccurrence {
                    token: raw_spell.to_string(),
                    file: Self::to_rel(current_dir, file_path),
                    byte_offset: 0,
                    byte_len: 0,
                    line: 1,
                    column: 1,
                },
            });
            return Ok(());
        };

        *search_from = byte_offset + json_string.len();

        let byte_len = json_string.len();
        let (line, column) = line_index.line_col(byte_offset);

        out.push(GrimoireVariableReference {
            variable: variable.to_string(),
            spell: raw_spell.to_string(),
            occurrence: TokenOccurrence {
                token: raw_spell.to_string(),
                file: Self::to_rel(current_dir, file_path),
                byte_offset,
                byte_len,
                line,
                column,
            },
        });

        Ok(())
    }

    pub fn lint(current_dir: &Path) -> Result<LintResult, GrimoireCssError> {
        let mut session = AnalysisSession::one_shot(current_dir)?;
        let snapshot = session.snapshot(&crate::Cancellation::default())?;
        Self::lint_snapshot(&snapshot)
    }

    pub fn lint_snapshot(snapshot: &AnalysisSnapshot) -> Result<LintResult, GrimoireCssError> {
        let current_dir = snapshot.root.as_path();
        let config_fs = snapshot.config.as_ref();
        let index = Self::index_snapshot(snapshot, 200)?;
        let _config_path = Filesystem::get_config_path(current_dir)?;

        let mut errors: Vec<LintMessage> = Vec::new();
        let mut warnings: Vec<LintMessage> = Vec::new();
        let notes: Vec<LintMessage> = Vec::new();

        if let Some(first) = index.errors.first() {
            let path = current_dir.join(&first.file);
            let occurrence = snapshot.document(&path).ok().flatten().and_then(|view| {
                let item = view
                    .occurrences()
                    .find(|item| item.byte_span == (first.byte_offset, first.byte_len))?;
                let (line, column) = (
                    item.range.start.line as usize + 1,
                    item.range.start.byte_column as usize + 1,
                );
                Some(TokenOccurrence {
                    token: item.token.to_string(),
                    file: first.file.clone(),
                    byte_offset: first.byte_offset,
                    byte_len: first.byte_len,
                    line,
                    column,
                })
            });

            errors.push(LintMessage {
                level: "error".to_string(),
                code: "parse_error".to_string(),
                message: format!(
                    "Encountered {} errors while indexing project files. First error in {}. {}",
                    index.errors.len(),
                    first.file,
                    first.message
                ),
                occurrence,
            });
        }

        if let Some(scrolls) = &config_fs.scrolls {
            // Overload sanity for actual usages.
            for r in &index.scroll_references {
                if r.arity == 0 {
                    continue;
                }
                if let Some(def) = scrolls.get(&r.scroll)
                    && let Some(map) = &def.spells_by_args
                    && !map.is_empty()
                {
                    let key = r.arity.to_string();
                    if !map.contains_key(&key) {
                        errors.push(LintMessage {
                            level: "error".to_string(),
                            code: "missing_overload".to_string(),
                            message: format!(
                                "Scroll '{}' is used with arity {}, but spellsByArgs['{}'] is not defined",
                                r.scroll, r.arity, key
                            ),
                            occurrence: Some(r.occurrence.clone()),
                        });
                    }
                }
            }
        }

        // Static checks of one token, the same for the CLI, LSP and MCP. Each
        // distinct token is checked once. The build reports the same texts; what needs the
        // context of a file (conflicts, class placement, split values, stylesheet links) is
        // reported by `build --dry-run` only.
        struct TokenFindings {
            /// What `Spell::advisory` says: the code and the text of a build warning.
            warning: Option<(&'static str, String)>,
            /// What stops the build and needs no substituted value.
            errors: Vec<(&'static str, String)>,
        }
        let declared = crate::core::variable_reference::Declared {
            variables: config_fs.variables.as_deref().unwrap_or_default(),
            css: &config_fs.css_tokens,
        };
        let check = |token: &str, span: (usize, usize)| {
            let warning = Spell::advisory(token, &config_fs.scrolls, &config_fs.names)
                .map(|advisory| (advisory.code, advisory.message));
            let mut errors = Vec::new();
            let parsed = Spell::new_with_names(
                token,
                &config_fs.shared_spells,
                &config_fs.scrolls,
                &config_fs.names,
                span,
                None,
            );
            // The same order as in the build: the form of the token, then its values.
            let warning = warning.or_else(|| {
                let spell = parsed.as_ref().ok()?.as_ref()?;
                Some((INVALID_VALUE, spell_value_warning(spell, declared)?))
            });
            // The token mode: a warning after the other warnings, or an error.
            let token = parsed
                .as_ref()
                .ok()
                .and_then(Option::as_ref)
                .and_then(|spell| token_finding(spell, &config_fs.tokens, declared));
            let token_error = (config_fs.tokens.level == crate::core::TokenLevel::Error)
                .then(|| token.clone())
                .flatten();
            let warning = warning.or(token.filter(|_| token_error.is_none()));
            if let Ok(Some(spell)) = parsed {
                let leaves = spell
                    .scroll_spells
                    .as_deref()
                    .unwrap_or(std::slice::from_ref(&spell));
                let variable = leaves.iter().find_map(|leaf| {
                    let value = Spell::spaces(leaf.component_target());
                    let custom_property = leaf.component().starts_with("--");
                    let issue = variable_issue(&value, declared, custom_property)?;
                    let (message, help) = variable_issue_text(&issue, declared);
                    Some((issue.code(), format!("{message} {help}")))
                });
                // A value with `$` is checked by the build after substitution.
                let length = leaves.iter().find_map(|leaf| {
                    let value = Spell::spaces(leaf.component_target());
                    if value.contains('$') {
                        return None;
                    }
                    let property = crate::core::component::get_css_property(leaf.component())
                        .unwrap_or(leaf.component());
                    let number = unitless_length(property, &value)?;
                    let (message, help) = unitless_length_text(property, &value, number);
                    Some(("unitless_length", format!("{message} {help}")))
                });
                errors.extend(variable);
                errors.extend(length);
                errors.extend(token_error);
            }
            TokenFindings { warning, errors }
        };
        let mut checked: HashMap<&str, TokenFindings> = HashMap::new();
        for (file_path, entry) in snapshot.project_files() {
            let Ok(view) = entry.as_ref() else {
                continue;
            };
            for item in view.occurrences() {
                let findings = checked
                    .entry(item.token)
                    .or_insert_with(|| check(item.token, item.byte_span));
                if findings.warning.is_none() && findings.errors.is_empty() {
                    continue;
                }
                let occurrence = TokenOccurrence {
                    token: item.token.to_string(),
                    file: Self::to_rel(current_dir, file_path),
                    byte_offset: item.byte_span.0,
                    byte_len: item.byte_span.1,
                    line: item.range.start.line as usize + 1,
                    column: item.range.start.byte_column as usize + 1,
                };
                for (code, message) in &findings.errors {
                    errors.push(LintMessage {
                        level: "error".to_string(),
                        code: code.to_string(),
                        message: message.clone(),
                        occurrence: Some(occurrence.clone()),
                    });
                }
                if let Some((code, message)) = &findings.warning {
                    warnings.push(LintMessage {
                        level: "warning".to_string(),
                        code: code.to_string(),
                        message: message.clone(),
                        occurrence: Some(occurrence),
                    });
                }
            }
        }

        // The token mode for the styles of `shared` and `critical`. The build has no
        // warning for a style of the config, so `lint` is the place that reports the level
        // `warn` for them.
        if !config_fs.tokens.is_off() {
            let shared = config_fs.shared.iter().flatten().map(|item| &item.styles);
            let critical = config_fs.critical.iter().flatten().map(|item| &item.styles);
            let mut seen = HashSet::new();
            for style in shared.chain(critical).flatten().flatten() {
                if !seen.insert(style.as_str()) {
                    continue;
                }
                let parsed = Spell::new_with_names(
                    style,
                    &HashSet::new(),
                    &config_fs.scrolls,
                    &config_fs.names,
                    (0, 0),
                    None,
                );
                let Ok(Some(spell)) = parsed else {
                    continue;
                };
                let Some((code, message)) = token_finding(&spell, &config_fs.tokens, declared)
                else {
                    continue;
                };
                let error = config_fs.tokens.level == crate::core::TokenLevel::Error;
                let list = if error { &mut errors } else { &mut warnings };
                list.push(LintMessage {
                    level: if error { "error" } else { "warning" }.to_string(),
                    code: code.to_string(),
                    message,
                    occurrence: None,
                });
            }
        }

        // Shared styles lint: warn about styles declared in `shared.styles` that are never used
        // in scanned project inputs (these would bloat output CSS).
        if let Some(shared) = &config_fs.shared {
            let used_tokens: HashSet<&str> = snapshot
                .project_files()
                .filter_map(|(_, entry)| entry.as_ref().ok())
                .flat_map(|view| view.occurrences().map(|item| item.token))
                .filter(|token| !token.is_empty())
                .collect();

            let mut unused_shared: Vec<String> = Vec::new();
            for s in shared {
                let Some(styles) = &s.styles else {
                    continue;
                };
                for t in styles {
                    if t.is_empty() {
                        continue;
                    }

                    // Only lint Grimoire tokens/spells.
                    let parsed = Spell::new_with_names(
                        t,
                        &config_fs.shared_spells,
                        &config_fs.scrolls,
                        &config_fs.names,
                        (0, 0),
                        None,
                    );
                    let Ok(Some(_)) = parsed else {
                        continue;
                    };

                    if !used_tokens.contains(t.as_str()) {
                        unused_shared.push(t.clone());
                    }
                }
            }

            unused_shared.sort();
            unused_shared.dedup();

            if !unused_shared.is_empty() {
                warnings.push(LintMessage {
                    level: "warning".to_string(),
                    code: "unused_shared_style".to_string(),
                    message: format!(
                        "{} shared style(s) are configured but never used in scanned project inputs: {}",
                        unused_shared.len(),
                        unused_shared.join(", ")
                    ),
                    occurrence: None,
                });
            }
        }

        // Token lint: variables defined in cssVariables but never referenced.
        let defined_tokens = Self::defined_css_custom_properties(config_fs);
        if !defined_tokens.is_empty() {
            let used_tokens: HashSet<String> = index.css_variables_read.iter().cloned().collect();

            let mut unused_tokens: Vec<String> = defined_tokens
                .iter()
                .filter(|t| !used_tokens.contains(*t))
                .cloned()
                .collect();
            unused_tokens.sort();

            if !unused_tokens.is_empty() {
                warnings.push(LintMessage {
                    level: "warning".to_string(),
                    code: "unused_token".to_string(),
                    message: format!(
                        "{} token(s) are defined in cssVariables but never read via var(--token): {}",
                        unused_tokens.len(),
                        unused_tokens.join(", ")
                    ),
                    occurrence: None,
                });
            }
        }

        Ok(LintResult {
            errors,
            warnings,
            notes,
        })
    }

    fn expand_input_pattern(
        current_dir: &Path,
        pattern: &str,
        exclude_implicit_inputs: bool,
    ) -> Result<Vec<PathBuf>, GrimoireCssError> {
        let mut paths = Vec::new();
        for path in resolve_pattern(current_dir, pattern, exclude_implicit_inputs)? {
            let path: &Path = &path;
            if path.is_dir() {
                // The walk joins the root itself; a pattern must not hold its device prefix.
                let base = if exclude_implicit_inputs {
                    path.strip_prefix(current_dir).unwrap_or(path)
                } else {
                    path
                };
                let mut dir_pattern = literal_pattern(base);
                if !dir_pattern.is_empty() && !dir_pattern.ends_with(std::path::is_separator) {
                    dir_pattern.push(std::path::MAIN_SEPARATOR);
                }
                dir_pattern.push_str("**/*");
                if exclude_implicit_inputs {
                    paths.extend(
                        resolve_pattern(current_dir, &dir_pattern, true)?
                            .into_iter()
                            .map(|path| path.to_path_buf()),
                    );
                } else {
                    paths.extend(Self::glob_paths(&dir_pattern)?);
                }
            } else {
                paths.push(path.to_path_buf());
            }
        }
        Ok(paths)
    }

    fn glob_paths(pattern: &str) -> Result<Vec<PathBuf>, GrimoireCssError> {
        let mut out = Vec::new();
        let entries = glob(pattern).map_err(|e| {
            GrimoireCssError::InvalidInput(format!("Invalid glob pattern '{pattern}': {e}"))
        })?;
        for entry in entries {
            match entry {
                Ok(path) => out.push(path),
                Err(e) => {
                    return Err(GrimoireCssError::InvalidInput(format!(
                        "Failed to expand glob '{pattern}': {e}"
                    )));
                }
            }
        }
        Ok(out)
    }

    fn to_rel(current_dir: &Path, p: &Path) -> String {
        p.strip_prefix(current_dir)
            .unwrap_or(p)
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/")
    }

    fn sorted_set(set: HashSet<String>) -> Vec<String> {
        let mut out: Vec<String> = set.into_iter().collect();
        out.sort();
        out
    }

    fn top_counts(map: HashMap<String, u64>, top: usize) -> Vec<SpellFrequency> {
        if top == 0 {
            return Vec::new();
        }

        let mut items: Vec<(String, u64)> = map.into_iter().collect();
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        items
            .into_iter()
            .take(top)
            .map(|(spell, count)| SpellFrequency { spell, count })
            .collect()
    }

    fn defined_css_custom_properties(config_fs: &ConfigFs) -> HashSet<String> {
        let mut set = HashSet::new();

        if let Some(shared) = &config_fs.shared {
            for s in shared {
                if let Some(props) = &s.css_custom_properties {
                    for p in props {
                        for (k, _) in &p.css_variables {
                            if k.starts_with("--") {
                                set.insert(k.clone());
                            } else {
                                set.insert(format!("--{k}"));
                            }
                        }
                    }
                }
            }
        }
        if let Some(critical) = &config_fs.critical {
            for c in critical {
                if let Some(props) = &c.css_custom_properties {
                    for p in props {
                        for (k, _) in &p.css_variables {
                            if k.starts_with("--") {
                                set.insert(k.clone());
                            } else {
                                set.insert(format!("--{k}"));
                            }
                        }
                    }
                }
            }
        }

        set
    }

    fn collect_css_variable_usage(
        raw_spell: &str,
        reads: &mut HashSet<String>,
        writes: &mut HashSet<String>,
    ) {
        let mut r = Vec::new();
        let mut w = Vec::new();
        Self::extract_css_variable_usage(raw_spell, &mut r, &mut w);
        for v in r {
            reads.insert(v);
        }
        for v in w {
            writes.insert(v);
        }
    }

    fn extract_css_variable_usage(
        raw_spell: &str,
        reads: &mut Vec<String>,
        writes: &mut Vec<String>,
    ) {
        // Writes: spell of the form "--token:value".
        if let Some(name) = Self::extract_css_variable_write(raw_spell) {
            writes.push(name);
        }

        // Reads: occurrences of "var(--token". `--my|_name` is `--my_name`.
        let decoded = raw_spell.replace("|_", "_");
        let bytes = decoded.as_bytes();
        let mut i = 0;
        while i + 6 < bytes.len() {
            // "var(--" is 6 bytes.
            if bytes[i] == b'v'
                && bytes[i + 1] == b'a'
                && bytes[i + 2] == b'r'
                && bytes[i + 3] == b'('
                && bytes[i + 4] == b'-'
                && bytes[i + 5] == b'-'
            {
                let start = i + 4;
                let mut j = start;
                while j < bytes.len() {
                    let c = bytes[j];
                    let ok = c.is_ascii_lowercase()
                        || c.is_ascii_uppercase()
                        || c.is_ascii_digit()
                        || c == b'-'
                        || c == b'_';
                    if !ok {
                        break;
                    }
                    j += 1;
                }
                if j > start {
                    reads.push(String::from_utf8_lossy(&bytes[start..j]).to_string());
                }
                i = j;
                continue;
            }
            i += 1;
        }
    }

    fn extract_css_variable_write(raw_spell: &str) -> Option<String> {
        // Fast path: starts with "--" and contains ':'.
        if !raw_spell.starts_with("--") {
            return None;
        }
        let colon = raw_spell.find(':')?;
        if colon <= 2 {
            return None;
        }
        let name = raw_spell[..colon].replace("|_", "_");
        if name.as_bytes().iter().all(|c| {
            (*c >= b'a' && *c <= b'z')
                || (*c >= b'A' && *c <= b'Z')
                || (*c >= b'0' && *c <= b'9')
                || *c == b'-'
                || *c == b'_'
        }) {
            Some(name)
        } else {
            None
        }
    }
}

fn intersect_sorted<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut j = 0usize;
    while i < a.len() && j < b.len() {
        match a[i].cmp(b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

fn is_subset<T: Ord>(needles: &[T], haystack_sorted: &[T]) -> bool {
    // both sorted
    let mut i = 0usize;
    let mut j = 0usize;
    while i < needles.len() && j < haystack_sorted.len() {
        match needles[i].cmp(&haystack_sorted[j]) {
            std::cmp::Ordering::Less => return false,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
        }
    }
    i == needles.len()
}

struct LineIndex {
    // Byte indices of '\n' characters.
    newlines: Vec<usize>,
}

impl LineIndex {
    fn new(content: &str) -> Self {
        let mut newlines = Vec::new();
        for (i, b) in content.as_bytes().iter().enumerate() {
            if *b == b'\n' {
                newlines.push(i);
            }
        }
        Self { newlines }
    }

    fn line_col(&self, byte_offset: usize) -> (usize, usize) {
        // line: 1-based, column: 1-based
        let line_idx = match self.newlines.binary_search(&byte_offset) {
            Ok(i) => i + 1,
            Err(i) => i,
        };

        let line = line_idx + 1;
        let last_nl = if line_idx == 0 {
            None
        } else {
            self.newlines.get(line_idx - 1).copied()
        };

        let col0 = match last_nl {
            Some(nl) => byte_offset.saturating_sub(nl + 1),
            None => byte_offset,
        };
        (line, col0 + 1)
    }
}

#[cfg(all(test, feature = "mcp"))]
mod mcp_import_transaction_tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn no_replace_publication_cannot_clobber_an_existing_target() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("grimoire.concurrent.scrolls.json");
        atomic_write(&target, b"first writer", false).unwrap();

        assert!(atomic_write(&target, b"second writer", false).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"first writer");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn explicit_replace_publishes_complete_contents_without_temp_files() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("grimoire.import.scrolls.json");
        atomic_write(&target, b"original contents", false).unwrap();

        atomic_write(&target, b"replacement", true).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"replacement");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn concurrent_no_replace_writers_publish_exactly_one_complete_file() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("grimoire.concurrent.scrolls.json");
        let barrier = std::sync::Barrier::new(8);
        let results = std::thread::scope(|scope| {
            let handles = (0..8u8)
                .map(|writer| {
                    let target = &target;
                    let barrier = &barrier;
                    scope.spawn(move || {
                        let bytes = vec![writer; 4096];
                        barrier.wait();
                        (bytes.clone(), atomic_write(target, &bytes, false).is_ok())
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect::<Vec<_>>()
        });

        let winners = results
            .iter()
            .filter(|(_, success)| *success)
            .collect::<Vec<_>>();
        assert_eq!(winners.len(), 1);
        assert_eq!(fs::read(&target).unwrap(), winners[0].0);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn failed_publication_preserves_destination_and_cleans_temp_files() {
        for replace in [false, true] {
            let dir = tempdir().unwrap();
            let target = dir.path().join("grimoire.import.scrolls.json");
            fs::create_dir(&target).unwrap();
            fs::write(target.join("sentinel"), b"keep").unwrap();

            assert!(atomic_write(&target, b"replacement", replace).is_err());
            assert_eq!(fs::read(target.join("sentinel")).unwrap(), b"keep");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn import_permissions_match_regular_file_creation() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        let regular = dir.path().join("regular");
        let target = dir.path().join("grimoire.import.scrolls.json");
        fs::write(&regular, b"regular").unwrap();

        for replace in [false, true] {
            atomic_write(&target, b"import", replace).unwrap();
            assert_eq!(
                fs::metadata(&target).unwrap().permissions().mode(),
                fs::metadata(&regular).unwrap().permissions().mode()
            );
        }
    }

    #[test]
    fn rollback_refuses_to_clobber_a_concurrently_changed_target() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("grimoire.concurrent.scrolls.json");
        fs::write(&target, b"other writer").unwrap();

        assert!(restore_import(&target, Some(b"original"), b"our import").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"other writer");
    }
}
