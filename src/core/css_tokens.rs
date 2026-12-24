//! Tokens that a project declares in CSS: `--name` custom properties of the files in
//! `shared.styles` and `critical.styles` and of `cssVariables`.
//!
//! A spell reads such a token as `$name`. The CSS keeps the reference `var(--name)`, so a
//! theme that declares the name again under another selector still works.

use std::{collections::BTreeMap, sync::Arc};

use cssparser::{ParseError, Parser, ParserInput, Token};

use super::GrimoireCssError;

/// The CSS tokens of a project: the name without `--` and the value of each declaration,
/// in the order of the sources.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct CssTokens {
    /// Shared, so that settings with a large table stay small and cheap to copy.
    declared: Arc<BTreeMap<String, Declared>>,
}

/// The values of a name and the source that sets it first, for a message.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct Declared {
    values: Vec<String>,
    source: String,
}

impl CssTokens {
    /// The tokens of CSS texts, in the order of the texts.
    pub fn from_styles<'a>(styles: impl IntoIterator<Item = &'a str>) -> Self {
        let mut tokens = Self::default();
        for css in styles {
            tokens.add_css("the token styles", css);
        }
        tokens
    }

    /// Adds every `--name: value` declaration of a stylesheet, at any nesting.
    /// `source` names the stylesheet in a message.
    pub fn add_css(&mut self, source: &str, css: &str) {
        let mut input = ParserInput::new(css);
        let mut parser = Parser::new(&mut input);
        let mut found = Vec::new();
        collect(&mut parser, false, &mut found);
        for (name, value) in found {
            self.add(source, &name, &value);
        }
    }

    /// Adds one declaration. `name` may have the `--` prefix. A name that `$name` cannot
    /// write (other characters than letters, digits, `-` and `_`, or no letter first) is
    /// not a token.
    pub fn add(&mut self, source: &str, name: &str, value: &str) {
        let name = name.strip_prefix("--").unwrap_or(name);
        let value = without_important(value.trim());
        let writable = name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        if writable && !value.is_empty() {
            Arc::make_mut(&mut self.declared)
                .entry(name.to_string())
                .or_insert_with(|| Declared {
                    values: Vec::new(),
                    source: source.to_string(),
                })
                .values
                .push(value.to_string());
        }
    }

    /// A name has one place: a config variable with the name of a CSS token is an error
    pub fn check_against(&self, variables: &[(String, String)]) -> Result<(), GrimoireCssError> {
        match variables
            .iter()
            .find_map(|(name, _)| Some((name, &self.declared.get(name)?.source)))
        {
            None => Ok(()),
            Some((name, source)) => Err(GrimoireCssError::InvalidInput(format!(
                "Token '{name}' is set in two places: \"variables.{name}\" in the config and --{name} in {source}. '${name}' must have one meaning: remove one of them or rename it."
            ))),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.declared.is_empty()
    }

    /// The values of the declarations of `name`, or `None` when no source declares it.
    pub fn values(&self, name: &str) -> Option<&[String]> {
        self.declared.get(name).map(|found| found.values.as_slice())
    }

    /// The stored name and the values of `name`.
    pub(crate) fn entry(&self, name: &str) -> Option<(&str, &[String])> {
        self.declared
            .get_key_value(name)
            .map(|(name, found)| (name.as_str(), found.values.as_slice()))
    }

    /// Each name with the values of its declarations, sorted by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.declared
            .iter()
            .map(|(name, found)| (name.as_str(), found.values.as_slice()))
    }

    /// The names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.declared.keys().map(String::as_str)
    }
}

/// A builder or a config without CSS tokens.
pub(crate) static NO_CSS_TOKENS: once_cell::sync::Lazy<CssTokens> =
    once_cell::sync::Lazy::new(CssTokens::default);

/// Reads the tokens of one block. A declaration starts a block or follows `;` or a nested
/// block; `inside` is false at the top level of a stylesheet, where no declaration is valid.
fn collect(parser: &mut Parser<'_, '_>, inside: bool, tokens: &mut Vec<(String, String)>) {
    let mut at_start = true;
    loop {
        let token = match parser.next() {
            Ok(token) => token.clone(),
            Err(_) => return,
        };
        match token {
            Token::Ident(name) if inside && at_start && name.starts_with("--") => {
                at_start = false;
                if parser.try_parse(|parser| parser.expect_colon()).is_err() {
                    continue;
                }
                let start = parser.position();
                // A block token is skipped by the next read, so the end of the value is
                // known only after the `;` is read.
                let value = loop {
                    match parser.next_including_whitespace_and_comments() {
                        Ok(Token::Semicolon) => {
                            let text = parser.slice_from(start);
                            break &text[..text.len() - 1];
                        }
                        Err(_) => break parser.slice_from(start),
                        Ok(_) => {}
                    }
                };
                tokens.push((name.to_string(), value.to_string()));
                at_start = true;
            }
            Token::CurlyBracketBlock => {
                let _ = parser.parse_nested_block(|nested| {
                    collect(nested, true, tokens);
                    Ok::<(), ParseError<'_, ()>>(())
                });
                at_start = true;
            }
            Token::Semicolon => at_start = true,
            _ => at_start = false,
        }
    }
}

fn without_important(value: &str) -> &str {
    let Some(bang) = value.rfind('!') else {
        return value;
    };
    match value[bang + 1..].trim().eq_ignore_ascii_case("important") {
        true => value[..bang].trim_end(),
        false => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(css: &str) -> Vec<(String, Vec<String>)> {
        CssTokens::from_styles([css])
            .iter()
            .map(|(name, values)| (name.to_string(), values.to_vec()))
            .collect()
    }

    fn one(name: &str, values: &[&str]) -> (String, Vec<String>) {
        (
            name.to_string(),
            values.iter().map(|value| value.to_string()).collect(),
        )
    }

    #[test]
    fn declarations_are_read_from_rules_of_any_nesting() {
        let css = r#"
            /* --ghost: 1px; */
            :root { --space-2: 8px; --brand:#5759ff ; color: red; --font: "Inter; Display", serif }
            body[theme="light"] { --blue-9: #5759ff; }
            body[theme="dark"] { --blue-9: #6c6eff !important; }
            @media (prefers-color-scheme: dark) { :root { --brand: #8a8cff } }
            @layer base { @supports (display: grid) { .a { --deep: calc(1px + (2 * 3px)); } } }
            .card { padding: var(--space-2); background: url("x;--no: 1.png"); --empty: ; }
        "#;
        assert_eq!(
            tokens(css),
            [
                one("blue-9", &["#5759ff", "#6c6eff"]),
                one("brand", &["#5759ff", "#8a8cff"]),
                one("deep", &["calc(1px + (2 * 3px))"]),
                one("font", &["\"Inter; Display\", serif"]),
                one("space-2", &["8px"]),
            ]
        );
    }

    #[test]
    fn text_that_is_not_a_declaration_gives_no_token() {
        for css in [
            "--top: 1px;",
            "@property --angle { syntax: '<angle>'; inherits: false; initial-value: 0deg }",
            ".a { color: var(--x); width: calc(100% - var(--y)) }",
            ".a { --Ünï: 1px; --1st: 2px; }",
            ".a { content: '--x: 1px;' }",
        ] {
            assert_eq!(tokens(css), [], "{css}");
        }
    }

    #[test]
    fn several_styles_add_their_declarations_in_order() {
        let both = CssTokens::from_styles([":root{--a:1}", ".dark{--a:2;--b:x}"]);
        assert_eq!(both.values("a").unwrap(), ["1", "2"]);
        assert_eq!(both.values("b").unwrap(), ["x"]);
        assert_eq!(both.values("c"), None);
        assert_eq!(both.names().collect::<Vec<_>>(), ["a", "b"]);
    }
}
