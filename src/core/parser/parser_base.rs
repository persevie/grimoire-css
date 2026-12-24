//! Collect class names and spells while preserving their byte ranges in the source.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::core::{GrimoireCssError, ScrollDefinition};

/// Extracts class attributes and known spells/scrolls anywhere in source text.
pub struct Parser {
    scroll_names: Arc<HashSet<String>>,
    max_scroll_name_bytes: usize,
}

/// Analyzer-only: one occurrence of a `class` / `className` attribute and the tokens inside it.
#[cfg(feature = "analyzer")]
#[derive(Debug, Clone)]
pub struct RegularClassGroup {
    /// Byte span of the attribute value content (inside quotes/backticks), within the original file.
    #[cfg(feature = "lsp")]
    pub value_span: (usize, usize),
    pub tokens: Vec<(String, (usize, usize))>,
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Parser {
    pub(super) fn registry_names(&self) -> &Arc<HashSet<String>> {
        &self.scroll_names
    }

    pub(super) fn extract(
        &self,
        content: &str,
    ) -> Result<super::scanner::Extraction, GrimoireCssError> {
        super::scanner::scan(content, &self.scroll_names, self.max_scroll_name_bytes)
    }

    pub(super) fn extract_cancellable(
        &self,
        content: &str,
        cancel: &crate::core::cancellation::BuildCancellation,
    ) -> Result<super::scanner::Extraction, GrimoireCssError> {
        super::scanner::scan_cancellable(
            content,
            &self.scroll_names,
            self.max_scroll_name_bytes,
            cancel,
        )
    }

    pub(super) fn scroll_names(&self) -> &HashSet<String> {
        &self.scroll_names
    }

    /// Creates a parser with no configured scroll names.
    pub fn new() -> Self {
        Self {
            scroll_names: Arc::new(HashSet::new()),
            max_scroll_name_bytes: 0,
        }
    }

    /// Register configured (including built-in) scroll names for source discovery.
    pub fn with_scrolls(mut self, scrolls: &Option<HashMap<String, ScrollDefinition>>) -> Self {
        self.scroll_names = Arc::new(
            scrolls
                .as_ref()
                .map(|map| map.keys().cloned().collect())
                .unwrap_or_default(),
        );
        self.max_scroll_name_bytes = self.scroll_names.iter().map(String::len).max().unwrap_or(0);
        self
    }

    /// Collect first raw-token uses in per-source className/class/anywhere order.
    /// A failed scan leaves caller-owned candidates and dedup state unchanged.
    pub fn collect_candidates(
        &self,
        content: &str,
        class_names: &mut Vec<(String, (usize, usize))>,
        seen_class_names: &mut HashSet<String>,
    ) -> Result<(), GrimoireCssError> {
        self.collect_candidates_filtered(content, class_names, seen_class_names, |_, _, problem| {
            Ok(problem.is_none())
        })
    }

    pub(crate) fn collect_candidates_filtered(
        &self,
        content: &str,
        class_names: &mut Vec<(String, (usize, usize))>,
        seen_class_names: &mut HashSet<String>,
        mut accept_ambient: impl FnMut(
            &str,
            (usize, usize),
            Option<String>,
        ) -> Result<bool, GrimoireCssError>,
    ) -> Result<(), GrimoireCssError> {
        let extraction =
            super::scanner::scan(content, &self.scroll_names, self.max_scroll_name_bytes)?;
        for (priority, (start, len)) in extraction.prioritized_candidates() {
            let token = &content[start..start + len];
            if !seen_class_names.contains(token) {
                if priority == 2
                    && !accept_ambient(
                        token,
                        (start, len),
                        super::scanner::problem_of_ambient_token(token, &self.scroll_names),
                    )?
                {
                    continue;
                }
                seen_class_names.insert(token.to_owned());
                class_names.push((token.to_owned(), (start, len)));
            }
        }
        Ok(())
    }

    /// Preserve all occurrences in byte order; identical spans are emitted once.
    #[cfg(feature = "analyzer")]
    pub fn collect_candidates_all(
        &self,
        content: &str,
        class_names: &mut Vec<(String, (usize, usize))>,
    ) -> Result<(), GrimoireCssError> {
        let mut extraction =
            super::scanner::scan(content, &self.scroll_names, self.max_scroll_name_bytes)?;
        extraction.remove_broken_ambient(content, &self.scroll_names);
        let mut seen = HashSet::new();
        let begin = class_names.len();
        for (start, len) in extraction.candidates() {
            if seen.insert((start, len)) {
                class_names.push((content[start..start + len].to_owned(), (start, len)));
            }
        }
        class_names[begin..].sort_by_key(|(_, span)| *span);
        Ok(())
    }

    /// Collect literal class groups, retaining ordinary classes for DRY consumers.
    #[cfg(feature = "analyzer")]
    pub fn collect_regular_class_groups(
        &self,
        content: &str,
        groups: &mut Vec<RegularClassGroup>,
    ) -> Result<(), GrimoireCssError> {
        let extraction =
            super::scanner::scan(content, &self.scroll_names, self.max_scroll_name_bytes)?;
        for group in extraction.groups.into_iter().flatten() {
            groups.push(RegularClassGroup {
                #[cfg(feature = "lsp")]
                value_span: group.value_span,
                tokens: group
                    .tokens
                    .into_iter()
                    .map(|(start, len)| (content[start..start + len].to_owned(), (start, len)))
                    .collect(),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_separators_preserve_tokens_and_original_byte_spans() {
        for separator in [
            ' ', '\t', '\n', '\u{0085}', '\u{00a0}', '\u{2003}', '\u{2028}', '\u{3000}',
        ] {
            for content in [
                format!("🧙 `color:red{separator}width:1px`"),
                format!("🧙 <div class=\"color:red{separator}width:1px\">"),
            ] {
                let mut tokens = Vec::new();
                Parser::new()
                    .collect_candidates(&content, &mut tokens, &mut HashSet::new())
                    .unwrap();
                assert_eq!(
                    tokens
                        .iter()
                        .map(|(token, _)| token.as_str())
                        .collect::<Vec<_>>(),
                    ["color:red", "width:1px"],
                    "{content:?}"
                );
                for (token, (start, length)) in tokens {
                    assert_eq!(&content[start..start + length], token);
                }
            }
        }
    }

    #[test]
    fn registry_replacement_preserves_unicode_prefixes_and_unrelated_properties() {
        fn registry(name: &str) -> Option<HashMap<String, ScrollDefinition>> {
            Some(HashMap::from([(
                name.to_owned(),
                ScrollDefinition {
                    spells: vec!["color:red".into()],
                    spells_by_args: None,
                    declared_property: false,
                },
            )]))
        }
        fn collect(parser: &Parser, content: &str) -> Vec<String> {
            let mut tokens = Vec::new();
            parser
                .collect_candidates(content, &mut tokens, &mut HashSet::new())
                .unwrap();
            tokens.into_iter().map(|(token, _)| token).collect()
        }
        let content = r#""карточка" "{:hover}карточка" "s" "exceptionally_long_scroll" "background-color:red" "--long-variable:x""#;
        let parser = Parser::new().with_scrolls(&registry("s"));
        assert_eq!(
            collect(&parser, content),
            ["s", "background-color:red", "--long-variable:x"]
        );
        let parser = parser.with_scrolls(&registry("карточка"));
        assert_eq!(
            collect(&parser, content),
            [
                "карточка",
                "{:hover}карточка",
                "background-color:red",
                "--long-variable:x"
            ]
        );
        let parser = parser.with_scrolls(&None);
        assert_eq!(
            collect(&parser, content),
            ["background-color:red", "--long-variable:x"]
        );
        let parser = parser.with_scrolls(&registry("exceptionally_long_scroll"));
        assert_eq!(
            collect(&parser, content),
            [
                "exceptionally_long_scroll",
                "background-color:red",
                "--long-variable:x"
            ]
        );
    }

    #[test]
    fn test_collect_class_names() {
        let parser = Parser::new();
        let mut class_names = Vec::new();
        let mut seen_class_names = HashSet::new();

        let content = r#"
            <div class="test1 test2"></div>
            <div className="test3 test4"></div>
            <div class="test1"></div>
        "#;

        parser
            .collect_candidates(content, &mut class_names, &mut seen_class_names)
            .unwrap();

        assert_eq!(class_names.len(), 4);

        let names: Vec<String> = class_names.iter().map(|(n, _)| n.clone()).collect();
        assert!(names.contains(&"test1".to_string()));
        assert!(names.contains(&"test2".to_string()));
        assert!(names.contains(&"test3".to_string()));
        assert!(names.contains(&"test4".to_string()));
    }

    #[test]
    fn test_collect_class_and_classname_attributes() {
        let parser = Parser::new();
        let mut class_names = Vec::new();
        let mut seen_class_names = HashSet::new();

        let content = r#"
            <div class="test1"></div>
            <div className="test2"></div>
            <div class='test3'></div>
            <div className='test4'></div>
            <div class=`test5`></div>
            <div className=`test6`></div>
        "#;

        parser
            .collect_candidates(content, &mut class_names, &mut seen_class_names)
            .unwrap();

        assert_eq!(class_names.len(), 6);
        let names: Vec<String> = class_names.iter().map(|(n, _)| n.clone()).collect();
        for i in 1..=6 {
            assert!(names.contains(&format!("test{i}")));
        }
    }

    #[test]
    fn test_collect_curly_class_and_classname_attributes() {
        let parser = Parser::new();
        let mut class_names = Vec::new();
        let mut seen_class_names = HashSet::new();

        let content = r#"
            <div className={isError ? 'color:red regular-class-error' : 'color:green regular-class-success'}></div>
            <div class={`display:grid state-${state}`}></div>
        "#;

        parser
            .collect_candidates(content, &mut class_names, &mut seen_class_names)
            .unwrap();

        assert_eq!(class_names.len(), 3);

        let names: Vec<String> = class_names.iter().map(|(n, _)| n.clone()).collect();
        assert!(names.contains(&"color:red".to_string()));
        assert!(names.contains(&"color:green".to_string()));
        assert!(names.contains(&"display:grid".to_string()));
    }

    #[test]
    fn unrelated_macro_names_do_not_form_tokens() {
        let parser = Parser::new();
        let mut class_names = Vec::new();
        let mut seen_class_names = HashSet::new();

        let content = r#"
            async fn foo() {
                log::debug!(
                    \"Saved record {} {:?}\",
                    result.rows_affected,
                    result.last_insert_id
                );
            }
        "#;

        parser
            .collect_candidates(content, &mut class_names, &mut seen_class_names)
            .unwrap();

        assert!(class_names.is_empty());
    }

    fn discovered(content: &str) -> Vec<(String, (usize, usize))> {
        let mut tokens = Vec::new();
        Parser::new()
            .with_scrolls(&Some(HashMap::from([
                (
                    "card".into(),
                    ScrollDefinition {
                        spells: vec!["display:flex".into()],
                        spells_by_args: None,
                        declared_property: false,
                    },
                ),
                (
                    "карточка".into(),
                    ScrollDefinition {
                        spells: vec!["display:grid".into()],
                        spells_by_args: None,
                        declared_property: false,
                    },
                ),
            ])))
            .collect_candidates(content, &mut tokens, &mut HashSet::new())
            .unwrap();
        for (token, (start, len)) in &tokens {
            assert_eq!(&content[*start..start + len], token);
        }
        tokens
    }

    #[test]
    fn discovers_static_tokens_in_arbitrary_sources() {
        for source in [
            r#"const styles = ["display:flex", '{:hover}color:red', `card`];"#,
            r#"{"styles":["display:flex","{:hover}color:red","card"]}"#,
            r#"let styles = vec!["display:flex", "{:hover}color:red", "card"];"#,
            r#"<widget styles="display:flex {:hover}color:red card" />"#,
            r#"<div className={clsx("display:flex", {'{:hover}color:red': active}, "card")} />"#,
            r#"const styles={base:"display:flex {:hover}color:red card"};"#,
        ] {
            let names: Vec<_> = discovered(source)
                .into_iter()
                .map(|(token, _)| token)
                .collect();
            assert_eq!(
                names,
                ["display:flex", "{:hover}color:red", "card"],
                "{source}"
            );
        }
    }

    #[test]
    fn retains_nested_values_selectors_prefixes_and_unicode_spans() {
        for token in [
            "md__{:hover_>_p}card:10px_red",
            "{:focus[data-mode='dark']}color:red",
            "{:nth-child(2n+1)}color:red",
            "height:calc(100vh_-_var(--header))",
            "background:linear-gradient(rgb(0,0,0),red)",
            "background-image:url('https://example.com/a;b.svg?x=1&y=2')",
            "content:'привет'",
            "--theme:var(--primary)",
            "--empty:",
            "(min-width:600px)__color:red",
            "color:red/*don't-change*/",
            "{/*\"__={[(*/_p}color:red",
            "width:calc(10px/*)*/_+_2px)",
            "background-image:url(https://example.com/icons/*)",
            "font-family:Inter,sans-serif",
            "карточка",
        ] {
            let quote = if token.contains('"') { '`' } else { '"' };
            let source = format!("// Юникод\nconst styles = {quote}{token}{quote};");
            let tokens = discovered(&source);
            assert_eq!(tokens.len(), 1, "{source}: {tokens:?}");
            assert_eq!(tokens[0].0, token);
        }
    }

    #[test]
    fn ignores_unknown_names_operators_fragments_and_dynamic_values() {
        for source in [
            r#"const enabled=true; let result=42; log::debug!("saved");"#,
            "c==red color: display: height:calc(10px width:var(--size",
            r#"`color:${color}` `padding:${size}px` `background:red${suffix}` f"background:red{suffix}""#,
            r#""https://example.com?color:red" "xcolor=red" "object.color:red" "x=display=flex""#,
            r#""height:10px)" "color:red]" "background:rgb(1,2,3]""#,
        ] {
            assert!(
                discovered(source).is_empty(),
                "{source}: {:?}",
                discovered(source)
            );
        }
    }

    #[test]
    fn deduplicates_across_attributes_and_other_locations() {
        let content = r#"<div class="color:red"></div> const x = "color:red"; "card" "card""#;
        let names: Vec<_> = discovered(content)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names, ["color:red", "card"]);
    }

    #[cfg(feature = "analyzer")]
    #[test]
    fn analyzer_preserves_occurrences_without_rescanning_attributes() {
        let content = r#"<div class="color:red color:red"></div> "color:red""#;
        let mut tokens = Vec::new();
        Parser::new()
            .collect_candidates_all(content, &mut tokens)
            .unwrap();
        assert_eq!(tokens.len(), 3);
        assert_eq!(
            tokens
                .iter()
                .filter(|(token, _)| token == "color:red")
                .count(),
            3
        );
        for (token, (start, len)) in tokens {
            assert_eq!(&content[start..start + len], token);
        }
    }

    #[test]
    fn malformed_input_does_not_hide_later_tokens() {
        let content = format!("{} \"color:red\"", "height:calc(".repeat(64));
        assert_eq!(
            discovered(&content)
                .iter()
                .map(|(token, _)| token.as_str())
                .collect::<Vec<_>>(),
            ["color:red"]
        );
    }

    #[test]
    fn excessive_nesting_is_an_error_and_preserves_caller_state() {
        let content = format!("{} color:red", "height:calc(".repeat(10_000));
        let original = vec![("color:blue".into(), (0, 6))];
        let mut candidates = original.clone();
        let mut seen = HashSet::from(["color:blue".into()]);
        let error = Parser::new()
            .collect_candidates(&content, &mut candidates, &mut seen)
            .unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::ResourceLimit {
                resource: "CSS nesting",
                limit: 128,
                ..
            }
        ));
        assert_eq!(candidates, original);
        assert_eq!(seen, HashSet::from(["color:blue".into()]));
    }

    #[test]
    #[ignore = "manual release-mode throughput benchmark"]
    fn discovery_throughput() {
        use std::{hint::black_box, time::Instant};
        let parser = Parser::new();
        for (label, row) in [
            (
                "strings",
                r#"const styles = ["display:flex", "{:hover}color:red", "height:calc(100vh_-_20px)"];
"#,
            ),
            (
                "attributes",
                "<div class=\"display:flex {:hover}color:red height:calc(100vh_-_20px)\"></div>\n",
            ),
            (
                "unrelated",
                "const result = process(input, options); // ordinary source text\n",
            ),
        ] {
            for size in [256 * 1024, 4 * 1024 * 1024] {
                let source = row.repeat(size / row.len());
                let begin = Instant::now();
                for _ in 0..4 {
                    let mut candidates = Vec::new();
                    parser
                        .collect_candidates(
                            black_box(&source),
                            &mut candidates,
                            &mut HashSet::new(),
                        )
                        .unwrap();
                    assert_eq!(candidates.len(), if label == "unrelated" { 0 } else { 3 });
                    black_box(candidates);
                }
                let seconds = begin.elapsed().as_secs_f64();
                eprintln!(
                    "{label}, {} KiB: {:.1} MiB/s",
                    source.len() / 1024,
                    source.len() as f64 * 4.0 / seconds / 1048576.0
                );
            }
        }
    }

    #[test]
    fn test_spans() {
        let parser = Parser::new();
        let mut class_names = Vec::new();
        let mut seen_class_names = HashSet::new();

        let content = r#"<div class="foo bar"></div>"#;
        //           012345678901234567890123456
        // foo is at 12..15
        // bar is at 16..19

        parser
            .collect_candidates(content, &mut class_names, &mut seen_class_names)
            .unwrap();

        assert_eq!(class_names.len(), 2);

        let foo = class_names.iter().find(|(n, _)| n == "foo").unwrap();
        assert_eq!(foo.1, (12, 3));

        let bar = class_names.iter().find(|(n, _)| n == "bar").unwrap();
        assert_eq!(bar.1, (16, 3));
    }
}
