//! Errors shared by the compiler, build sessions and command-line tools.

use std::path::PathBuf;
use std::sync::Arc;
use thiserror::Error;

use super::source_file::SourceFile;

/// A failure during configuration, analysis, compilation or publication.
#[derive(Debug, Error)]
pub enum GrimoireCssError {
    #[error("server_busy")]
    ServerBusy,

    #[error("invalid_session_operation: {0}")]
    InvalidSessionOperation(String),

    #[error("reconciliation_required")]
    ReconciliationRequired,

    #[error("cancelled")]
    Cancelled,

    /// IO errors during file operations
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    /// The granted root or prepared input no longer has its recorded identity.
    #[error("source_changed: {}", path.display())]
    SourceChanged { path: PathBuf },

    /// `owners` names the two config entries when both claim the path.
    #[error("output_conflict: {}{}", path.display(), owners_note(owners))]
    OutputConflict {
        path: PathBuf,
        owners: Option<Box<(String, String)>>,
    },

    #[error("output_feedback: {}", path.display())]
    OutputFeedback { path: PathBuf },

    #[error("artifact_modified: {}", path.display())]
    ArtifactModified { path: PathBuf },

    #[error("publication_recovery_required: {recovery:?}")]
    PublicationRecoveryRequired {
        recovery: Arc<super::PublicationRecovery>,
    },

    /// Regular expression parsing or execution errors
    #[error("Regex error: {0}")]
    Regex(#[from] regex::Error),

    /// JSON serialization/deserialization errors
    #[error("Serialization/Deserialization error: {0}")]
    Serde(#[from] serde_json::Error),

    /// A configured safety bound was exceeded. Input is never truncated.
    #[error("resource_limit: {resource} exceeds {limit}")]
    ResourceLimit {
        resource: &'static str,
        limit: usize,
        span: (usize, usize),
        source_file: Option<Arc<SourceFile>>,
    },

    /// Invalid spell format (e.g., malformed spell tokens)
    #[error("Invalid spell format: {message}")]
    InvalidSpellFormat {
        message: String,
        span: (usize, usize),
        label: String,
        help: Option<String>,
        source_file: Option<Arc<SourceFile>>,
    },

    /// General input validation errors
    #[error("Invalid input: {0}")]
    InvalidInput(String),

    /// Invalid file or directory path errors
    #[error("Invalid path: {0}")]
    InvalidPath(String),

    /// Errors in glob pattern syntax or matching
    #[error("Glob pattern error: {0}")]
    GlobPatternError(String),

    /// Runtime errors that don't fit other categories
    #[error("Runtime error: {0}")]
    RuntimeError(String),

    /// CSS Optimization errors (e.g. from LightningCSS)
    #[error("CSS Optimization failed: {0}")]
    OptimizationError(String),

    /// Error with source context for better reporting
    #[error("{message}")]
    CompileError {
        message: String,
        span: (usize, usize),
        label: String,
        help: Option<String>,
        source_file: Option<Arc<SourceFile>>,
    },
}

impl GrimoireCssError {
    /// Plain-text report, as the CLI prints it: code, message, source excerpt and help.
    pub fn report(&self) -> String {
        let diagnostic: crate::infrastructure::GrimoireCssDiagnostic = self.into();
        let mut out = String::new();
        miette::GraphicalReportHandler::new_themed(miette::GraphicalTheme::none())
            .render_report(&mut out, &diagnostic)
            .expect("rendering into a String does not fail");
        out.trim_end().to_owned()
    }

    pub fn with_source(self, source: Arc<SourceFile>) -> Self {
        match self {
            GrimoireCssError::ResourceLimit {
                resource,
                limit,
                span,
                source_file,
            } => GrimoireCssError::ResourceLimit {
                resource,
                limit,
                span,
                source_file: source_file.or(Some(source)),
            },
            GrimoireCssError::InvalidSpellFormat {
                message,
                span,
                label,
                help,
                source_file: existing,
            } => GrimoireCssError::InvalidSpellFormat {
                message,
                span,
                label,
                help,
                source_file: existing.or(Some(source)),
            },
            GrimoireCssError::CompileError {
                message,
                span,
                label,
                help,
                source_file: existing,
            } => GrimoireCssError::CompileError {
                message,
                span,
                label,
                help,
                source_file: existing.or(Some(source)),
            },
            other => other,
        }
    }

    pub fn source(&self) -> Option<&Arc<SourceFile>> {
        match self {
            GrimoireCssError::ResourceLimit { source_file, .. } => source_file.as_ref(),
            GrimoireCssError::InvalidSpellFormat { source_file, .. } => source_file.as_ref(),
            GrimoireCssError::CompileError { source_file, .. } => source_file.as_ref(),
            _ => None,
        }
    }
}

fn owners_note(owners: &Option<Box<(String, String)>>) -> String {
    match owners.as_deref() {
        Some((first, second)) => {
            format!(". Two config entries write this file: {first} and {second}.")
        }
        None => String::new(),
    }
}
