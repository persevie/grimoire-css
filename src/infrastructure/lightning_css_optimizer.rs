//! CSS output through the LightningCSS engine.
//!
//! Plain mode (the default build) checks that the generated CSS parses and writes it unchanged. Optimize mode
//! (`build --optimize` or `"optimize": true`) minifies and rewrites it for browser targets: the project's
//! `.browserslistrc` when it exists, otherwise fixed modern targets. The engine never creates `.browserslistrc`.

use lightningcss::{
    stylesheet::{MinifyOptions, ParserOptions, StyleSheet},
    targets::{Browsers, Targets},
};
use std::path::Path;

use crate::core::{
    CssOptimizer, GrimoireCssError,
    source_store::{DirectorySelection, SourceRole, SourceStore},
};

/// Targets of `--optimize` without a `.browserslistrc`: the browsers that Tailwind CSS v4 supports
/// (Safari 16.4, Chrome 111, Firefox 128), so modern features such as `system-ui` stay as written.
const MODERN_TARGETS: Browsers = Browsers {
    android: None,
    chrome: Some(111 << 16),
    edge: None,
    firefox: Some(128 << 16),
    ie: None,
    ios_saf: Some((16 << 16) | (4 << 8)),
    opera: None,
    safari: Some((16 << 16) | (4 << 8)),
    samsung: None,
};

enum Mode {
    /// Check that the CSS parses; write it as generated.
    Plain,
    /// Minify and rewrite for the targets.
    Optimize {
        targets: Targets,
        printer_minify: bool,
    },
}

/// CSS output through LightningCSS: plain (checked, unchanged) or optimized for browser targets.
pub struct LightningCssOptimizer {
    mode: Mode,
}

impl LightningCssOptimizer {
    /// Plain mode: the default build, `explain` and the analyzer.
    pub fn plain() -> Self {
        Self { mode: Mode::Plain }
    }

    fn from_content(
        browserslist_content: &str,
        printer_minify: bool,
    ) -> Result<Self, GrimoireCssError> {
        let browsers = Browsers::from_browserslist(browserslist_content.lines()).map_err(|e| {
            GrimoireCssError::InvalidInput(format!("Failed to parse browserslist: {e}"))
        })?;
        Ok(Self::with_browsers(browsers, printer_minify))
    }

    fn with_browsers(browsers: Option<Browsers>, printer_minify: bool) -> Self {
        Self {
            mode: Mode::Optimize {
                targets: Targets {
                    browsers,
                    include: Default::default(),
                    exclude: Default::default(),
                },
                printer_minify,
            },
        }
    }

    /// The optimizer of a disk build. Without `optimize` it is plain and reads no file. With `optimize` it
    /// reads `.browserslistrc` when it exists, or records its absence (a later file is a settings change)
    /// and uses the modern targets.
    pub(crate) fn for_build(
        current_dir: &Path,
        store: &SourceStore,
        optimize: bool,
    ) -> Result<Self, GrimoireCssError> {
        if !optimize {
            return Ok(Self::plain());
        }
        let path = current_dir.join(".browserslistrc");
        if path.try_exists()? {
            let (_, source) = store.capture(&path, SourceRole::Browserslist)?;
            return Self::from_content(
                source.content().expect("captured browserslist").as_str(),
                true,
            );
        }
        let entries = store.directory_entries(current_dir)?;
        store.observe_directory(current_dir, DirectorySelection::Browserslist, &entries)?;
        Ok(Self::with_browsers(Some(MODERN_TARGETS), true))
    }

    /// Optimize mode with explicit browserslist queries (in-memory builds and sessions).
    pub fn new_from(browserslist_content: &str) -> Result<Self, GrimoireCssError> {
        Self::from_content(browserslist_content, true)
    }
}

impl CssOptimizer for LightningCssOptimizer {
    fn settings_identity(&self) -> Option<String> {
        Some(match &self.mode {
            Mode::Plain => "lightningcss;plain;parser=default".to_string(),
            Mode::Optimize {
                targets,
                printer_minify,
            } => format!(
                "lightningcss;targets={targets:?};printer_minify={printer_minify};parser=default;unused_symbols=empty;printer=default"
            ),
        })
    }

    /// Returns the CSS to write: unchanged after a parse check in plain mode, minified and rewritten for the
    /// targets in optimize mode.
    fn optimize(&self, raw_css: &str) -> Result<String, GrimoireCssError> {
        let Mode::Optimize {
            targets,
            printer_minify,
        } = &self.mode
        else {
            self.validate(raw_css)?;
            return Ok(raw_css.to_string());
        };
        crate::core::css_parser_stack::run(raw_css, || {
            let mut stylesheet =
                StyleSheet::parse(raw_css, ParserOptions::default()).map_err(|e| {
                    GrimoireCssError::OptimizationError(format!("Failed to parse CSS: {e}"))
                })?;

            stylesheet
                .minify(MinifyOptions {
                    targets: *targets,
                    unused_symbols: Default::default(),
                })
                .map_err(|e| {
                    GrimoireCssError::OptimizationError(format!("Failed to minify CSS: {e}"))
                })?;

            stylesheet
                .to_css(lightningcss::printer::PrinterOptions {
                    minify: *printer_minify,
                    ..Default::default()
                })
                .map(|res| res.code)
                .map_err(|e| {
                    GrimoireCssError::OptimizationError(format!("Failed to generate CSS: {e}"))
                })
        })
    }

    fn validate(&self, raw_css: &str) -> Result<(), GrimoireCssError> {
        crate::core::css_parser_stack::run(raw_css, || {
            StyleSheet::parse(raw_css, ParserOptions::default())
                .map(|_| ())
                .map_err(|e| {
                    GrimoireCssError::OptimizationError(format!("Failed to parse CSS: {e}"))
                })
        })
    }
}
