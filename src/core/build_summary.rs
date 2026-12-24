//! Reports generated stylesheets, missing links and conflicting classes in a filesystem build.
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

/// What the build says about one class that does not stop it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpellWarning {
    pub path: PathBuf,
    /// 1-based line and column of the token in its source file; 0 when the file
    /// changed after capture and the position is unknown.
    pub line: usize,
    pub column: usize,
    pub token: String,
    pub message: String,
    /// A stable name of the kind of warning, for tools: `not_an_area`, `empty_value`,
    /// `skipped_token` and others. `lint` uses the same codes.
    pub code: &'static str,
}

/// What one CSS output contains.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutputReport {
    pub path: PathBuf,
    /// Total input uses of standalone spells and scrolls for this output.
    pub spells: usize,
    /// Input uses that invoke a scroll rather than a standalone spell.
    pub scroll_uses: usize,
    /// Number of bytes in the published CSS.
    pub css_bytes: usize,
    /// Lower width bounds of `@media` blocks, in px.
    pub widths: BTreeSet<u32>,
    /// Other `@media` conditions (`print`, `(prefers-reduced-motion:reduce)`), in first-use order.
    pub other_media: Vec<String>,
    /// Other at-rules (`@container (width>=480px)`, `@supports (display:grid)`), in first-use order.
    pub at_rules: Vec<String>,
    /// Pseudo-classes in the selectors (`hover`, `focus-visible`, `checked`), in first-use order.
    pub states: Vec<String>,
}

impl OutputReport {
    /// Adds the facts of one generated rule text: `@media` conditions and pseudo-classes.
    pub(crate) fn add_rule(&mut self, text: &str, min_width: Option<u32>, media: bool) {
        let mut selector = text;
        if media {
            let open = text.find('{').unwrap_or(text.len());
            let head = text[..open].trim();
            match (head.strip_prefix("@media"), min_width) {
                (Some(_), Some(width)) => {
                    self.widths.insert(width);
                }
                (Some(condition), None) => {
                    let condition = condition.trim().to_string();
                    if !condition.is_empty() && !self.other_media.contains(&condition) {
                        self.other_media.push(condition);
                    }
                }
                (None, _) => {
                    if !self.at_rules.iter().any(|known| known == head) {
                        self.at_rules.push(head.to_string());
                    }
                }
            }
            selector = text.get(open + 1..).unwrap_or("");
            // An area chain: the next at-rule of `md__@supports_(display:grid)__…`.
            while selector.trim_start().starts_with('@') {
                let open = selector.find('{').unwrap_or(selector.len());
                let head = selector[..open].trim();
                if !self.at_rules.iter().any(|known| known == head) {
                    self.at_rules.push(head.to_string());
                }
                selector = selector.get(open + 1..).unwrap_or("");
            }
        }
        // The rule body starts at the first `{` that is not escaped (`\{` belongs to a class name).
        let body = selector
            .bytes()
            .enumerate()
            .position(|(i, b)| b == b'{' && (i == 0 || selector.as_bytes()[i - 1] != b'\\'))
            .unwrap_or(selector.len());
        let selector = &selector[..body];
        for state in pseudo_classes(selector) {
            if !self.states.iter().any(|known| known == state) {
                self.states.push(state.to_string());
            }
        }
    }
}

/// Pseudo-classes of a selector: a `:` that is not escaped and not part of `::` starts one.
fn pseudo_classes(selector: &str) -> impl Iterator<Item = &str> {
    let bytes = selector.as_bytes();
    (0..bytes.len()).filter_map(move |i| {
        let escaped = i > 0 && bytes[i - 1] == b'\\';
        let double = (i > 0 && bytes[i - 1] == b':') || bytes.get(i + 1) == Some(&b':');
        if bytes[i] != b':' || escaped || double {
            return None;
        }
        let end = bytes[i + 1..]
            .iter()
            .position(|b| !(b.is_ascii_alphanumeric() || *b == b'-'))
            .map_or(bytes.len(), |n| i + 1 + n);
        (end > i + 1).then(|| &selector[i + 1..end])
    })
}

/// Two spells on one element that set the same property in the same area and state, or one
/// spell or scroll written two or more times in one class attribute: then `first == second`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpellOverride {
    pub path: PathBuf,
    /// 1-based position of the later spell; 0 when the file changed after capture.
    pub line: usize,
    pub column: usize,
    pub first: String,
    pub second: String,
}

/// An HTML input that does not link a CSS file it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlinkedPage {
    pub page: PathBuf,
    pub output: PathBuf,
}

impl UnlinkedPage {
    pub(crate) fn warning(&self, root: &Path) -> String {
        let href = href(&self.page, &self.output);
        format!(
            "{} does not link {}. Add <link rel=\"stylesheet\" href=\"{href}\"> to its <head>.",
            relative(&self.page, root),
            relative(&self.output, root)
        )
    }
}

/// Summary of one filesystem build (`build`, `build_with`, CLI `build`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildSummary {
    /// Project output files in publication order (shared and critical outputs excluded).
    pub outputs: Vec<PathBuf>,
    /// Spell uses compiled into the project outputs.
    pub spell_uses: usize,
    /// What each project output contains, in the order of `outputs`.
    pub output_reports: Vec<OutputReport>,
    /// Names of projects with input files but no spells (e.g. another framework's classes).
    pub projects_without_spells: Vec<(String, usize)>,
    /// Names of projects with one output file and no matched input file.
    pub projects_without_inputs: Vec<String>,
    /// Classes that the build wrote or ignored, and that deserve a look.
    pub spell_warnings: Vec<SpellWarning>,
    /// Spells that override another spell on the same element: the ones the summary shows.
    pub overrides: Vec<SpellOverride>,
    /// The number of other spells that override another spell on the same element.
    pub more_overrides: usize,
    /// HTML inputs whose links were checked.
    pub pages_checked: usize,
    /// HTML inputs that do not link a CSS file they need.
    pub unlinked_pages: Vec<UnlinkedPage>,
    /// The build ran with `dry_run`: it wrote no file, and `outputs` are the files it would write.
    pub dry_run: bool,
}

pub(crate) const SHOWN_OUTPUTS: usize = 3;

impl BuildSummary {
    /// Human and agent readable lines: one line per output, then the warnings or the line that says
    /// what was checked. Paths are shown relative to `root` when possible.
    pub fn messages(&self, root: &Path) -> Vec<String> {
        let mut messages = Vec::new();
        let (wrote, compiled) = match self.dry_run {
            true => ("Would write", "Would compile"),
            false => ("Wrote", "Compiled"),
        };
        if self.dry_run {
            messages.push("Dry run: no file is written.".to_string());
        }
        if self.outputs.is_empty() {
            messages.push(format!(
                "{wrote} no project output: no input file matches the inputPaths of the projects."
            ));
        } else if self.output_reports.is_empty() {
            // Callers that build the summary without reports (sessions) keep the count line.
            messages.push(format!(
                "{compiled} {} spell use(s) into {}.",
                self.spell_uses,
                self.outputs
                    .iter()
                    .map(|p| relative(p, root))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        } else {
            for report in self.output_reports.iter().take(SHOWN_OUTPUTS) {
                messages.push(describe_output(report, root, wrote));
            }
            let more = self.output_reports.len().saturating_sub(SHOWN_OUTPUTS);
            if more > 0 {
                let reports = &self.output_reports[SHOWN_OUTPUTS..];
                let counts = describe_counts(
                    reports.iter().map(|r| r.spells).sum(),
                    reports.iter().map(|r| r.scroll_uses).sum(),
                    reports.iter().map(|r| r.css_bytes).sum(),
                );
                messages.push(format!("{wrote} {more} more file(s): {counts}."));
            }
        }
        let warnings = self.warnings(root);
        if warnings.is_empty() && !self.outputs.is_empty() {
            messages.push(if self.pages_checked > 0 {
                "Checked: configured HTML inputs link to the CSS outputs. No repeated classes or conflicting properties under identical conditions. \
                 Root-relative stylesheet URLs assume the project root is served at /. \
                 If you copy or move HTML, open the delivered pages and check that their stylesheets load."
                    .to_string()
            } else {
                "Checked: no repeated classes or conflicting properties under identical conditions."
                    .to_string()
            });
        }
        messages.extend(warnings);
        messages
    }

    /// Warnings only. Sessions report these on every build; the status lines would repeat on each edit.
    pub fn warnings(&self, root: &Path) -> Vec<String> {
        let relative = |path: &Path| relative(path, root);
        let mut messages = Vec::new();
        for project in &self.projects_without_inputs {
            messages.push(format!(
                "Project '{project}': no file matches its inputPaths, so its CSS is empty. \
Put the paths of your source files in \"inputPaths\" in grimoire/config/grimoire.config.json, for example [\"*.html\"]."
            ));
        }
        for (project, files) in &self.projects_without_spells {
            messages.push(format!(
                "Project '{project}': found no spells in {files} input file(s), so its CSS is empty. \
Write spells as property:value, for example display:flex. The build ignores other classes, such as Tailwind utilities."
            ));
        }
        messages.extend(self.unlinked_pages.iter().map(|page| page.warning(root)));
        for item in self.overrides.iter().take(SHOWN_OUTPUTS) {
            let place = match item.line {
                0 => relative(&item.path),
                _ => format!("{}:{}:{}", relative(&item.path), item.line, item.column),
            };
            if item.first == item.second {
                messages.push(format!(
                    "{place}: '{}' is in this class attribute two or more times. Remove the repeat. To use one {{…}} for more properties, join them with ';'.",
                    item.first
                ));
                continue;
            }
            messages.push(format!(
                "{place}: '{}' and '{}' set the same property under identical conditions on one element. \
Check cascade priority, including !important. The later CSS rule wins if the other cascade criteria tie. \
Keep the spell that sets the intended value.",
                item.first, item.second
            ));
        }
        let more = self.overrides.len().saturating_sub(SHOWN_OUTPUTS) + self.more_overrides;
        if more > 0 {
            messages.push(format!(
                "{more} more repeated classes or conflicting spell pairs."
            ));
        }
        for item in self.spell_warnings.iter().take(SHOWN_OUTPUTS) {
            let place = match item.line {
                0 => relative(&item.path),
                _ => format!("{}:{}:{}", relative(&item.path), item.line, item.column),
            };
            messages.push(format!("warning: {place}: {}", item.message));
        }
        let more = self.spell_warnings.len().saturating_sub(SHOWN_OUTPUTS);
        if more > 0 {
            messages.push(format!("warning: {more} more class(es) with a warning."));
        }
        messages
    }
}

/// `Wrote dist/styles.css: 158 spells; @media from 768px, 1024px; print; states hover, focus-visible.`
pub(crate) fn describe_output(report: &OutputReport, root: &Path, status: &str) -> String {
    let mut line = format!(
        "{status} {}: {}",
        relative(&report.path, root),
        describe_counts(report.spells, report.scroll_uses, report.css_bytes)
    );
    let mut media: Vec<String> = Vec::new();
    if !report.widths.is_empty() {
        let widths: Vec<_> = report.widths.iter().map(|w| format!("{w}px")).collect();
        media.push(format!("from {}", widths.join(", ")));
    }
    media.extend(report.other_media.iter().cloned());
    if !media.is_empty() {
        line.push_str(&format!("; @media {}", media.join("; ")));
    }
    for at_rule in &report.at_rules {
        line.push_str(&format!("; {at_rule}"));
    }
    if !report.states.is_empty() {
        line.push_str(&format!("; states {}", report.states.join(", ")));
    }
    line.push('.');
    line
}

fn describe_counts(spells: usize, scroll_uses: usize, css_bytes: usize) -> String {
    if scroll_uses == 0 {
        format!("{spells} spells")
    } else {
        let standalone = spells.saturating_sub(scroll_uses);
        format!(
            "{scroll_uses} scroll activation(s), {standalone} standalone spell(s), {css_bytes} CSS bytes"
        )
    }
}

/// The path below `root` with `/` separators on every system, as the config writes it.
fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

/// The `href` that links `output` from `page`: relative to the page's directory, with `/` separators.
fn href(page: &Path, output: &Path) -> String {
    let from: Vec<_> = page
        .parent()
        .unwrap_or(Path::new(""))
        .components()
        .collect();
    let to: Vec<_> = output.components().collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = from[common..].iter().map(|_| "..".to_string()).collect();
    parts.extend(to[common..].iter().filter_map(|c| match c {
        Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
        _ => None,
    }));
    parts.join("/")
}

/// The first stylesheet `href` that points to `output` (a lexical path comparison).
/// Root-relative links (`/dist/a.css`) resolve against `root`; links with a scheme never match.
pub(crate) fn matched_stylesheet_href<'a>(
    page: &Path,
    hrefs: &'a [Box<str>],
    output: &Path,
    root: &Path,
) -> Option<&'a str> {
    hrefs.iter().map(Box::as_ref).find(|href| {
        let href = href.split(['?', '#']).next().unwrap_or("");
        if href.is_empty() || href.contains("://") || href.starts_with("//") {
            return false;
        }
        let base = if href.starts_with('/') {
            root.to_path_buf()
        } else {
            page.parent().unwrap_or(root).to_path_buf()
        };
        normalize(&base.join(href.trim_start_matches('/'))) == normalize(output)
    })
}

pub(crate) fn stylesheet_root_advice(page: &Path, output: &Path, root: &Path) -> Option<String> {
    let output = normalize(output);
    output.parent()?.strip_prefix(root).ok()?.file_name()?;
    let file = output.file_name()?.to_string_lossy();
    Some(format!(
        "{} uses a site-root URL for {}. If the served root changes, rebase links from each delivered page. A page beside the CSS uses href=\"./{file}\".",
        relative(page, root),
        relative(&output, root),
    ))
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_facts_collect_widths_other_media_and_states_but_not_escaped_colons() {
        let mut report = OutputReport::default();
        report.add_rule(r".hover\:color\:red:hover{color:red;}", None, false);
        report.add_rule(
            r"@media (min-width: 768px){.md\_\_x\:1:focus-visible{x:1;}}",
            Some(768),
            true,
        );
        report.add_rule(
            r"@media print{.\{\:checked\_\~\_span\}color\:right:checked ~ span{color:r;}}",
            None,
            true,
        );
        report.add_rule(
            r".\{\:\:placeholder\}color\:g::placeholder{color:g;}",
            None,
            false,
        );
        assert_eq!(report.widths.iter().copied().collect::<Vec<_>>(), [768]);
        assert_eq!(report.other_media, ["print"]);
        assert_eq!(report.states, ["hover", "focus-visible", "checked"]);
    }

    #[test]
    fn hrefs_are_relative_to_the_page_and_links_resolve_lexically() {
        let root = Path::new("/p");
        assert_eq!(
            href(Path::new("/p/index.html"), Path::new("/p/dist/a.css")),
            "dist/a.css"
        );
        assert_eq!(
            href(Path::new("/p/blog/post.html"), Path::new("/p/dist/a.css")),
            "../dist/a.css"
        );
        let page = Path::new("/p/blog/post.html");
        let output = Path::new("/p/dist/a.css");
        assert_eq!(
            matched_stylesheet_href(
                page,
                &["../dist/a.css?v=1".into(), "/dist/a.css".into()],
                output,
                root
            ),
            Some("../dist/a.css?v=1")
        );
        assert_eq!(
            matched_stylesheet_href(page, &["/dist/a.css".into()], output, root),
            Some("/dist/a.css")
        );
        assert_eq!(
            matched_stylesheet_href(
                page,
                &["dist/a.css".into(), "https://x/dist/a.css".into()],
                output,
                root
            ),
            None
        );
    }

    #[test]
    fn a_clean_build_says_what_it_checked_and_a_warning_replaces_that_line() {
        let root = Path::new("/p");
        let mut summary = BuildSummary {
            outputs: vec![root.join("dist/styles.css")],
            spell_uses: 2,
            output_reports: vec![OutputReport {
                path: root.join("dist/styles.css"),
                spells: 2,
                widths: [768, 1024].into(),
                other_media: vec![],
                at_rules: Vec::new(),
                states: vec!["hover".into()],
                ..Default::default()
            }],
            pages_checked: 1,
            ..Default::default()
        };
        assert_eq!(
            summary.messages(root),
            [
                "Wrote dist/styles.css: 2 spells; @media from 768px, 1024px; states hover.",
                "Checked: configured HTML inputs link to the CSS outputs. No repeated classes or conflicting properties under identical conditions. \
                 Root-relative stylesheet URLs assume the project root is served at /. \
                 If you copy or move HTML, open the delivered pages and check that their stylesheets load."
            ]
        );
        summary.unlinked_pages.push(UnlinkedPage {
            page: root.join("index.html"),
            output: root.join("dist/styles.css"),
        });
        let messages = summary.messages(root);
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[1],
            "index.html does not link dist/styles.css. Add <link rel=\"stylesheet\" href=\"dist/styles.css\"> to its <head>."
        );
    }
}
