use std::path::Path;

use crate::core::{
    GrimoireCssError,
    build_summary::BuildSummary,
    draft::{CONFIG_PATH, PROJECT_CSS, build_draft},
};

pub(super) fn run(args: &[String]) -> Result<(), GrimoireCssError> {
    let (path, variables) = match args {
        [path] if !path.starts_with('-') => (path, None),
        [path, flag, variables] if !path.starts_with('-') && flag == "--variables" => {
            (path, Some(Path::new(variables)))
        }
        _ => {
            return Err(GrimoireCssError::InvalidInput(
                "Usage: grimoire_css draft PATH [--variables PATH]".into(),
            ));
        }
    };
    let report = build_draft(
        &std::env::current_dir()?,
        Path::new(path),
        variables,
        compile,
    )?;
    if let Some(hint) = report.empty_project_hint {
        let status = if report.changed {
            "Draft published."
        } else {
            "Draft outputs unchanged."
        };
        println!(
            "{status} No styles were emitted to {PROJECT_CSS}. {hint} Project config is at {CONFIG_PATH}."
        );
    } else if report.changed {
        println!(
            "Built {} HTML pages into dist/base.css and dist/styles.css. Project config is at {CONFIG_PATH}.",
            report.pages
        );
    } else {
        println!(
            "Draft outputs unchanged for {} HTML pages. Project config is at {CONFIG_PATH}.",
            report.pages
        );
    }
    if let Some(project_output) = report.project_output {
        println!("{project_output}");
    }
    for warning in report.warnings {
        println!("Warning: {warning}");
    }
    Ok(())
}

fn compile(root: &Path) -> Result<(BuildSummary, Vec<String>), GrimoireCssError> {
    let _messages = crate::buffer::MessageScope::new();
    let summary = crate::build(root)?;
    let mut warnings = lint(root)?;
    warnings.extend(summary.unlinked_pages.iter().map(|page| page.warning(root)));
    Ok((summary, warnings))
}

#[cfg(feature = "analyzer")]
fn lint(root: &Path) -> Result<Vec<String>, GrimoireCssError> {
    let report = crate::analyzer::Analyzer::lint(root)?;
    if !report.errors.is_empty() {
        return Err(GrimoireCssError::InvalidInput(
            report
                .errors
                .into_iter()
                .map(|item| item.message)
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    Ok(report
        .warnings
        .into_iter()
        .map(|item| item.message)
        .collect())
}

#[cfg(not(feature = "analyzer"))]
fn lint(_: &Path) -> Result<Vec<String>, GrimoireCssError> {
    Ok(Vec::new())
}
