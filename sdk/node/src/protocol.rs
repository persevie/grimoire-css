use grimoire_css_lib::{
  BuildReport, CssTokens, GrimoireCssError, MemorySettings, SessionDiagnostic,
  config::{ProjectNames, ScrollDefinition, TokenPolicy, TokenPolicyDetailJSON, TokenPolicyJSON},
};
use napi_derive::napi;
use serde::Serialize;
use std::collections::HashMap;

#[napi(object)]
pub struct Pair {
  pub name: String,
  pub value: String,
}
#[napi(object)]
pub struct NativeScroll {
  pub spells: Vec<String>,
  pub spells_by_args: Option<HashMap<String, Vec<String>>>,
}
#[napi(object)]
pub struct NativeSettings {
  pub variables: Vec<Pair>,
  pub scrolls: HashMap<String, NativeScroll>,
  pub custom_animations: HashMap<String, String>,
  pub browserslist: Option<String>,
  /// Area names of the project: `tablet` = `(width>=900px)` makes `tablet__gap:8px` a spell.
  pub areas: HashMap<String, String>,
  /// Clause names of the project: `dark` = `[data-theme=dark]_&` makes `{$dark}color:white` a spell.
  pub clauses: HashMap<String, String>,
  /// The token mode; the string form `"warn"` arrives as `{ level: "warn" }`.
  pub tokens: Option<NativeTokens>,
  /// CSS texts whose `--name: value` declarations are the tokens `$name`.
  pub token_styles: Vec<String>,
}
#[napi(object)]
pub struct NativeTokens {
  pub level: String,
  pub also: Vec<String>,
  pub except: Vec<String>,
}
impl NativeSettings {
  /// Fails with the engine error that names the key `tokens` for a wrong token mode.
  pub fn core(self) -> Result<MemorySettings, GrimoireCssError> {
    let tokens = TokenPolicy::from_json(self.tokens.map(|tokens| {
      TokenPolicyJSON::Detail(TokenPolicyDetailJSON {
        level: tokens.level,
        also: tokens.also,
        except: tokens.except,
      })
    }))?;
    Ok(MemorySettings {
      variables: Some(
        self
          .variables
          .into_iter()
          .map(|p| (p.name, p.value))
          .collect(),
      ),
      scrolls: Some(
        self
          .scrolls
          .into_iter()
          .map(|(name, s)| {
            (
              name,
              ScrollDefinition {
                spells: s.spells,
                spells_by_args: s.spells_by_args,
                declared_property: false,
              },
            )
          })
          .collect(),
      ),
      custom_animations: self.custom_animations,
      browserslist_content: self.browserslist,
      names: ProjectNames {
        areas: self.areas.into_iter().collect(),
        clauses: self.clauses.into_iter().collect(),
      },
      tokens,
      css_tokens: CssTokens::from_styles(self.token_styles.iter().map(String::as_str)),
    })
  }
}
#[napi(object)]
pub struct NativeSource {
  pub id: String,
  pub text: String,
}
#[napi(object)]
pub struct NativeInput {
  pub kind: String,
  pub name: Option<String>,
  pub sources: Option<Vec<NativeSource>>,
  pub settings: Option<NativeSettings>,
  pub id: Option<String>,
  pub text: Option<String>,
  pub version: Option<f64>,
}
#[napi(object)]
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
  pub code: String,
  pub message: String,
  pub input_state: String,
  pub field: Option<String>,
  pub scope: Option<String>,
  pub resource: Option<String>,
  pub limit: Option<f64>,
  pub source_id: Option<String>,
  pub offset: Option<u32>,
  pub length: Option<u32>,
  pub label: Option<String>,
  pub help: Option<String>,
}
impl Failure {
  pub fn new(code: &str, message: impl Into<String>, state: &str) -> Box<Self> {
    Box::new(Self {
      code: code.into(),
      message: message.into(),
      input_state: state.into(),
      field: None,
      scope: None,
      resource: None,
      limit: None,
      source_id: None,
      offset: None,
      length: None,
      label: None,
      help: None,
    })
  }
  pub fn argument(field: &str, message: &str) -> Box<Self> {
    let mut f = Self::new("INVALID_ARGUMENT", message, "unchanged");
    f.field = Some(field.into());
    f
  }
  pub fn busy(scope: &str) -> Box<Self> {
    let mut f = Self::new("SERVER_BUSY", "native admission is busy", "unchanged");
    f.scope = Some(scope.into());
    f
  }
  pub fn closed() -> Box<Self> {
    Self::new("SESSION_CLOSED", "session is closing or closed", "closed")
  }
  pub fn napi(self: Box<Self>) -> napi::Error {
    napi::Error::from_reason(format!(
      "GCSS_SDK:{}",
      serde_json::to_string(&self).expect("failure has only serializable scalar values")
    ))
  }
  pub fn core(
    error: GrimoireCssError,
    settings_phase: bool,
    state: &str,
    source_id: Option<String>,
  ) -> Box<Self> {
    let message = error.to_string();
    let mut f = Self::new(
      match &error {
        GrimoireCssError::ServerBusy => "SERVER_BUSY",
        GrimoireCssError::Cancelled => "CANCELLED",
        GrimoireCssError::ResourceLimit { .. } => "RESOURCE_LIMIT",
        GrimoireCssError::InvalidInput(_) if settings_phase => "INVALID_SETTINGS",
        GrimoireCssError::InvalidSessionOperation(_) | GrimoireCssError::SourceChanged { .. } => {
          "INVALID_SESSION_OPERATION"
        }
        GrimoireCssError::InvalidSpellFormat { .. } | GrimoireCssError::CompileError { .. } => {
          "COMPILE_ERROR"
        }
        GrimoireCssError::OptimizationError(_) => "OPTIMIZATION_ERROR",
        GrimoireCssError::Io(_)
        | GrimoireCssError::OutputConflict { .. }
        | GrimoireCssError::OutputFeedback { .. }
        | GrimoireCssError::ArtifactModified { .. }
        | GrimoireCssError::PublicationRecoveryRequired { .. }
        | GrimoireCssError::ReconciliationRequired
        | GrimoireCssError::Regex(_)
        | GrimoireCssError::Serde(_)
        | GrimoireCssError::InvalidPath(_)
        | GrimoireCssError::GlobPatternError(_)
        | GrimoireCssError::RuntimeError(_)
        | GrimoireCssError::InvalidInput(_) => "INTERNAL_ERROR",
      },
      message,
      state,
    );
    if f.code == "SERVER_BUSY" {
      f.scope = Some("process".into());
    }
    let span = match &error {
      GrimoireCssError::ResourceLimit {
        resource,
        limit,
        span,
        ..
      } => {
        f.resource = Some((*resource).into());
        f.limit = Some(*limit as f64);
        Some(*span)
      }
      GrimoireCssError::InvalidSpellFormat {
        span, label, help, ..
      }
      | GrimoireCssError::CompileError {
        span, label, help, ..
      } => {
        f.label = Some(label.clone());
        f.help = help.clone();
        Some(*span)
      }
      _ => None,
    };
    if let Some(id) = source_id {
      f.source_id = Some(id);
      if let Some((offset, length)) = span {
        f.offset = u32::try_from(offset).ok();
        f.length = u32::try_from(length).ok();
      }
    }
    f
  }
}
#[napi(object)]
pub struct NativeDiagnostic {
  pub code: String,
  pub count: Option<u32>,
  pub message: Option<String>,
}
#[napi(object)]
pub struct NativeOutput {
  pub name: String,
  pub css: String,
  pub snapshot_id: String,
  pub config_generation: String,
  pub changed: bool,
  pub diagnostics: Vec<NativeDiagnostic>,
  pub captured_sources: u32,
  pub extracted_sources: u32,
  pub optimizer_calls: u32,
  pub off_thread: bool,
}
impl NativeOutput {
  pub fn report(report: BuildReport, off_thread: bool) -> Self {
    let output = &report.compiled_outputs[0];
    Self {
      name: output.name.clone(),
      css: output.content.as_str().into(),
      snapshot_id: decimal_id(report.snapshot_id),
      config_generation: decimal_id(report.config_generation),
      changed: !report.changed_artifacts.is_empty(),
      diagnostics: report
        .diagnostics
        .into_iter()
        .map(|d| match d {
          SessionDiagnostic::StaleDocuments(n) => NativeDiagnostic {
            code: "stale_documents".into(),
            count: Some(n as u32),
            message: None,
          },
          SessionDiagnostic::Message(m) => NativeDiagnostic {
            code: "engine_message".into(),
            count: None,
            message: Some(m),
          },
        })
        .collect(),
      captured_sources: report.counters.captured_sources.unwrap_or(0) as u32,
      extracted_sources: report.counters.extracted_sources.unwrap_or(0) as u32,
      optimizer_calls: report.counters.optimizer_calls.unwrap_or(0) as u32,
      off_thread,
    }
  }
}
#[napi(object)]
pub struct NativeReply {
  pub output: Option<NativeOutput>,
  pub error: Option<Failure>,
}
impl NativeReply {
  pub fn ok(output: NativeOutput) -> Self {
    Self {
      output: Some(output),
      error: None,
    }
  }
  pub fn err(error: Box<Failure>) -> Self {
    Self {
      output: None,
      error: Some(*error),
    }
  }
}

pub fn decimal_id(value: u64) -> String {
  value.to_string()
}
