use super::GrimoireCssError;

/// Validates CSS and transforms it for the configured browser targets.
pub trait CssOptimizer: Sync + Send {
    /// Effective settings for in-process build identity. Return the same value
    /// while settings remain unchanged. None denotes opaque, non-reusable settings.
    /// This hint alone never proves cache equality or cross-version compatibility.
    fn settings_identity(&self) -> Option<String> {
        None
    }

    /// Returns minified CSS or an error if the stylesheet cannot be processed.
    fn optimize(&self, raw_css: &str) -> Result<String, GrimoireCssError>;

    /// Checks the stylesheet without emitting transformed CSS.
    fn validate(&self, raw_css: &str) -> Result<(), GrimoireCssError>;
}
