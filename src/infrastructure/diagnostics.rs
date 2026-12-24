use crate::core::{GrimoireCssError, SourceFile, SourceText};
use miette::{Diagnostic, LabeledSpan, SourceCode};
use std::sync::Arc;
use thiserror::Error;

impl SourceCode for SourceText {
    fn read_span<'a>(
        &'a self,
        span: &miette::SourceSpan,
        before: usize,
        after: usize,
    ) -> Result<Box<dyn miette::SpanContents<'a> + 'a>, miette::MietteError> {
        self.as_str().read_span(span, before, after)
    }
}

impl SourceCode for SourceFile {
    fn read_span<'a>(
        &'a self,
        span: &miette::SourceSpan,
        before: usize,
        after: usize,
    ) -> Result<Box<dyn miette::SpanContents<'a> + 'a>, miette::MietteError> {
        let contents = self
            .content()
            .ok_or(miette::MietteError::OutOfBounds)?
            .read_span(span, before, after)?;
        Ok(Box::new(NamedSpan {
            contents,
            name: self.name(),
        }))
    }
}

/// Borrow the admitted location instead of allocating a second source name.
struct NamedSpan<'a> {
    contents: Box<dyn miette::SpanContents<'a> + 'a>,
    name: &'a str,
}

impl<'a> miette::SpanContents<'a> for NamedSpan<'a> {
    fn data(&self) -> &'a [u8] {
        self.contents.data()
    }
    fn span(&self) -> &miette::SourceSpan {
        self.contents.span()
    }
    fn name(&self) -> Option<&str> {
        Some(self.name)
    }
    fn line(&self) -> usize {
        self.contents.line()
    }
    fn column(&self) -> usize {
        self.contents.column()
    }
    fn line_count(&self) -> usize {
        self.contents.line_count()
    }
    fn language(&self) -> Option<&str> {
        self.contents.language()
    }
}

struct SourceContext<'a>(&'a Option<Arc<SourceFile>>);

impl std::fmt::Display for SourceContext<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(source) = self.0
            && source.content().is_none()
        {
            write!(formatter, " ({})", source.name())?;
        }
        Ok(())
    }
}

fn source_context(source: &Option<Arc<SourceFile>>) -> SourceContext<'_> {
    SourceContext(source)
}

#[derive(Debug, Error)]
pub enum GrimoireCssDiagnostic {
    #[error("server_busy")]
    ServerBusy,
    #[error("invalid_session_operation: {0}")]
    InvalidSessionOperation(String),
    #[error("reconciliation_required")]
    ReconciliationRequired,

    #[error("cancelled")]
    Cancelled,

    #[error("IO error: {0}")]
    Io(String),

    #[error("source_changed: {0}")]
    SourceChanged(String),

    #[error("{message}")]
    OutputConflict {
        message: String,
        help: Option<String>,
    },

    #[error("{0}")]
    OutputFeedback(String),

    #[error("{0}")]
    ArtifactModified(String),

    #[error("{0}")]
    PublicationRecoveryRequired(String),

    #[error("Regex error: {0}")]
    Regex(String),

    #[error("Serialization/Deserialization error: {0}")]
    Serde(String),

    #[error("Invalid input: {0}")]
    InvalidInput(String),

    #[error("Invalid path: {0}")]
    InvalidPath(String),

    #[error("Glob pattern error: {0}")]
    GlobPatternError(String),

    #[error("Runtime error: {0}")]
    RuntimeError(String),

    #[error("CSS Optimization failed: {0}")]
    OptimizationError(String),

    #[error("{message}{context}", context = source_context(.src))]
    ResourceLimit {
        message: String,
        src: Option<Arc<SourceFile>>,
        span: (usize, usize),
        label: String,
    },

    #[error("Invalid spell format: {message}{context}", context = source_context(.src))]
    InvalidSpellFormat {
        message: String,
        src: Option<Arc<SourceFile>>,
        span: (usize, usize),
        label: String,
        help: Option<String>,
    },

    #[error("{message}{context}", context = source_context(.src))]
    CompileError {
        message: String,
        src: Option<Arc<SourceFile>>,
        span: (usize, usize),
        label: String,
        help: Option<String>,
    },
}

impl Diagnostic for GrimoireCssDiagnostic {
    fn code<'a>(&'a self) -> Option<Box<dyn std::fmt::Display + 'a>> {
        match self {
            GrimoireCssDiagnostic::ServerBusy => Some(Box::new("grimoire_css::server_busy")),
            GrimoireCssDiagnostic::InvalidSessionOperation(_) => {
                Some(Box::new("grimoire_css::invalid_session_operation"))
            }
            GrimoireCssDiagnostic::ReconciliationRequired => {
                Some(Box::new("grimoire_css::reconciliation_required"))
            }
            GrimoireCssDiagnostic::Cancelled => Some(Box::new("grimoire_css::cancelled")),
            GrimoireCssDiagnostic::ResourceLimit { .. } => {
                Some(Box::new("grimoire_css::resource_limit"))
            }
            GrimoireCssDiagnostic::Io(_) => Some(Box::new("grimoire_css::io")),
            GrimoireCssDiagnostic::SourceChanged(_) => {
                Some(Box::new("grimoire_css::source_changed"))
            }
            GrimoireCssDiagnostic::OutputConflict { .. } => {
                Some(Box::new("grimoire_css::output_conflict"))
            }
            GrimoireCssDiagnostic::OutputFeedback(_) => {
                Some(Box::new("grimoire_css::output_feedback"))
            }
            GrimoireCssDiagnostic::ArtifactModified(_) => {
                Some(Box::new("grimoire_css::artifact_modified"))
            }
            GrimoireCssDiagnostic::PublicationRecoveryRequired(_) => {
                Some(Box::new("grimoire_css::publication_recovery_required"))
            }
            GrimoireCssDiagnostic::Regex(_) => Some(Box::new("grimoire_css::regex")),
            GrimoireCssDiagnostic::Serde(_) => Some(Box::new("grimoire_css::serde")),
            GrimoireCssDiagnostic::InvalidInput(_) => Some(Box::new("grimoire_css::invalid_input")),
            GrimoireCssDiagnostic::InvalidPath(_) => Some(Box::new("grimoire_css::invalid_path")),
            GrimoireCssDiagnostic::GlobPatternError(_) => {
                Some(Box::new("grimoire_css::glob_pattern"))
            }
            GrimoireCssDiagnostic::RuntimeError(_) => Some(Box::new("grimoire_css::runtime")),
            GrimoireCssDiagnostic::OptimizationError(_) => {
                Some(Box::new("grimoire_css::optimization"))
            }
            GrimoireCssDiagnostic::InvalidSpellFormat { .. } => {
                Some(Box::new("grimoire_css::invalid_spell_format"))
            }
            GrimoireCssDiagnostic::CompileError { .. } => {
                Some(Box::new("grimoire_css::compile_error"))
            }
        }
    }

    fn help<'a>(&'a self) -> Option<Box<dyn std::fmt::Display + 'a>> {
        match self {
            GrimoireCssDiagnostic::InvalidSpellFormat { help, .. }
            | GrimoireCssDiagnostic::CompileError { help, .. }
            | GrimoireCssDiagnostic::OutputConflict { help, .. } => help
                .as_deref()
                .map(|h| Box::new(h) as Box<dyn std::fmt::Display>),
            _ => None,
        }
    }

    fn source_code(&self) -> Option<&dyn SourceCode> {
        match self {
            GrimoireCssDiagnostic::InvalidSpellFormat { src, .. }
            | GrimoireCssDiagnostic::CompileError { src, .. }
            | GrimoireCssDiagnostic::ResourceLimit { src, .. } => src
                .as_ref()
                .filter(|source| source.content().is_some())
                .map(|src| src as &dyn SourceCode),
            _ => None,
        }
    }

    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        match self {
            GrimoireCssDiagnostic::InvalidSpellFormat {
                src: Some(source),
                span,
                label,
                ..
            }
            | GrimoireCssDiagnostic::CompileError {
                src: Some(source),
                span,
                label,
                ..
            }
            | GrimoireCssDiagnostic::ResourceLimit {
                src: Some(source),
                span,
                label,
                ..
            } if source.content().is_some() => Some(Box::new(std::iter::once(
                LabeledSpan::new_primary_with_span(Some(label.clone()), *span),
            ))),
            _ => None,
        }
    }
}

impl From<&GrimoireCssError> for GrimoireCssDiagnostic {
    fn from(value: &GrimoireCssError) -> Self {
        match value {
            GrimoireCssError::ServerBusy => Self::ServerBusy,
            GrimoireCssError::InvalidSessionOperation(message) => {
                Self::InvalidSessionOperation(message.clone())
            }
            GrimoireCssError::ReconciliationRequired => Self::ReconciliationRequired,
            GrimoireCssError::Cancelled => Self::Cancelled,
            GrimoireCssError::ArtifactModified { .. } => Self::ArtifactModified(value.to_string()),
            GrimoireCssError::PublicationRecoveryRequired { .. } => {
                Self::PublicationRecoveryRequired(value.to_string())
            }
            GrimoireCssError::OutputFeedback { .. } => {
                GrimoireCssDiagnostic::OutputFeedback(value.to_string())
            }
            GrimoireCssError::OutputConflict { owners, .. } => GrimoireCssDiagnostic::OutputConflict {
                message: value.to_string(),
                help: owners.as_ref().map(|_| {
                    "Give each entry its own output file. For a shared entry, write a new output \
(for example dist/theme.css) and link it in the HTML."
                        .to_string()
                }),
            },
            GrimoireCssError::ResourceLimit {
                resource,
                limit,
                span,
                source_file,
            } => {
                // Keep admitted path-only metadata, but expose source code only
                // when the original snapshot actually contains captured text.
                let src = source_file.clone();
                let message = value.to_string();
                GrimoireCssDiagnostic::ResourceLimit {
                    message,
                    src,
                    span: *span,
                    label: format!("{resource} limit: {limit}"),
                }
            }
            GrimoireCssError::Io(e) => GrimoireCssDiagnostic::Io(e.to_string()),
            GrimoireCssError::SourceChanged { path } => {
                GrimoireCssDiagnostic::SourceChanged(path.display().to_string())
            }
            GrimoireCssError::Regex(e) => GrimoireCssDiagnostic::Regex(e.to_string()),
            GrimoireCssError::Serde(e) => GrimoireCssDiagnostic::Serde(e.to_string()),
            GrimoireCssError::InvalidInput(msg) => GrimoireCssDiagnostic::InvalidInput(msg.clone()),
            GrimoireCssError::InvalidPath(msg) => GrimoireCssDiagnostic::InvalidPath(msg.clone()),
            GrimoireCssError::GlobPatternError(msg) => {
                GrimoireCssDiagnostic::GlobPatternError(msg.clone())
            }
            GrimoireCssError::RuntimeError(msg) => GrimoireCssDiagnostic::RuntimeError(msg.clone()),
            GrimoireCssError::OptimizationError(msg) => {
                GrimoireCssDiagnostic::OptimizationError(msg.clone())
            }
            GrimoireCssError::InvalidSpellFormat {
                message,
                span,
                label,
                help,
                source_file,
            } => {
                let src = source_file.clone();

                GrimoireCssDiagnostic::InvalidSpellFormat {
                    message: message.clone(),
                    src,
                    span: *span,
                    label: label.clone(),
                    help: help.clone(),
                }
            }
            GrimoireCssError::CompileError {
                message,
                span,
                label,
                help,
                source_file,
            } => {
                let src = source_file.clone();

                GrimoireCssDiagnostic::CompileError {
                    message: message.clone(),
                    src,
                    span: *span,
                    label: label.clone(),
                    help: help.clone(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filesystem_generation_errors_retain_captured_versions_after_path_changes() {
        for single in [true, false] {
            for remove in [true, false] {
                let root = tempfile::tempdir().unwrap();
                std::fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
                std::fs::create_dir(root.path().join("dist")).unwrap();
                std::fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
                let path = root.path().join("input.html");
                let original = "🧙 <p class='color:red]'>";
                std::fs::write(&path, original).unwrap();
                let output = root.path().join("dist/input.css");
                std::fs::write(&output, "preserved").unwrap();
                let mut project = serde_json::json!({
                    "projectName":"main", "inputPaths":["input.html"], "output":"dist/"
                });
                if single {
                    project["output"] = serde_json::json!("dist/input.css");
                }
                std::fs::write(
                    root.path().join("grimoire/config/grimoire.config.json"),
                    serde_json::to_vec(&serde_json::json!({
                        "projects":[project]
                    }))
                    .unwrap(),
                )
                .unwrap();
                let error = crate::build(root.path()).unwrap_err();
                let source = error.source().unwrap();
                assert_eq!(source.path(), Some(path.as_path()));
                assert_eq!(source.content().unwrap().as_str(), original);
                if remove {
                    std::fs::remove_file(&path).unwrap();
                } else {
                    std::fs::write(&path, "replacement-secret-version").unwrap();
                }
                let diagnostic = GrimoireCssDiagnostic::from(&error);
                let mut rendered = String::new();
                miette::GraphicalReportHandler::new()
                    .render_report(&mut rendered, &diagnostic)
                    .unwrap();
                assert!(rendered.contains(original) && rendered.contains("invalid spell"));
                assert!(!rendered.contains("replacement-secret-version"));
                assert_eq!(std::fs::read_to_string(output).unwrap(), "preserved");
            }
        }
    }

    #[test]
    fn uncaptured_diagnostics_never_reload_a_named_path() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("uncaptured.txt");
        // A real different version exists. Rendering metadata must not expose it.
        std::fs::write(&path, "uncaptured-secret-version").unwrap();
        let source =
            Arc::new(SourceFile::new_path_only(Some(path.clone()), "named-input".into()).unwrap());
        let errors = [
            GrimoireCssError::InvalidSpellFormat {
                message: "invalid".into(),
                span: (0, 1),
                label: "input".into(),
                help: None,
                source_file: Some(source.clone()),
            },
            GrimoireCssError::CompileError {
                message: "compile".into(),
                span: (0, 1),
                label: "input".into(),
                help: None,
                source_file: Some(source.clone()),
            },
            GrimoireCssError::ResourceLimit {
                resource: "source bytes",
                limit: 1,
                span: (0, 0),
                source_file: Some(source),
            },
        ];
        for error in errors {
            let diagnostic = GrimoireCssDiagnostic::from(&error);
            assert!(diagnostic.source_code().is_none());
            assert!(diagnostic.labels().is_none());
            let mut rendered = String::new();
            miette::GraphicalReportHandler::new()
                .render_report(&mut rendered, &diagnostic)
                .unwrap();
            assert!(rendered.contains("named-input"));
            assert!(!rendered.contains("uncaptured-secret-version"));
        }
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "uncaptured-secret-version"
        );
    }
}
