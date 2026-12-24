//! References to config variables in a spell value: `color:$brand`.
//!
//! The generator substitutes each `$` that a declared name follows. A `$name` that no
//! declared name matches would reach the CSS as text and the browser would drop the
//! declaration, so the build stops instead. The generator and `lint` share this rule.

use super::{GrimoireCssError, css_tokens::CssTokens, spell::one_edit_apart};

/// How many declared names the help lists.
const LISTED_NAMES: usize = 5;

/// CSS units that can follow a variable whose value is a number: `width:$wpx`.
const UNITS: &[&str] = &[
    "px", "em", "rem", "ex", "rex", "ch", "rch", "cap", "rcap", "ic", "ric", "lh", "rlh", "vw",
    "vh", "vi", "vb", "vmin", "vmax", "svw", "svh", "svi", "svb", "svmin", "svmax", "lvw", "lvh",
    "lvi", "lvb", "lvmin", "lvmax", "dvw", "dvh", "dvi", "dvb", "dvmin", "dvmax", "cqw", "cqh",
    "cqi", "cqb", "cqmin", "cqmax", "cm", "mm", "q", "in", "pt", "pc", "deg", "grad", "rad",
    "turn", "s", "ms", "hz", "khz", "dpi", "dpcm", "dppx", "x", "fr",
];

/// What a `$name` can read: the config `variables` and the tokens that the project declares
/// in CSS.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Declared<'a> {
    pub variables: &'a [(String, String)],
    pub css: &'a CssTokens,
}

/// The declaration that a `$name` reads.
#[derive(Debug, Clone, Copy)]
enum Found<'a> {
    /// A config variable and its value.
    Config(&'a str, &'a str),
    /// A CSS token and the values of its declarations.
    Css(&'a str, &'a [String]),
}

impl<'a> Found<'a> {
    fn name(&self) -> &'a str {
        match self {
            Self::Config(name, _) | Self::Css(name, _) => name,
        }
    }

    /// Whether a CSS unit can follow the name: every value is a number.
    fn is_number(&self) -> bool {
        match self {
            Self::Config(_, value) => is_number(value),
            Self::Css(_, values) => values.iter().all(|value| is_number(value)),
        }
    }
}

impl<'a> Declared<'a> {
    /// The config variables alone.
    #[cfg(test)]
    pub(crate) fn config(variables: &'a [(String, String)]) -> Self {
        Self {
            variables,
            css: &crate::core::css_tokens::NO_CSS_TOKENS,
        }
    }

    /// The declaration with exactly this name.
    fn exact(&self, name: &str) -> Option<Found<'a>> {
        self.variables
            .iter()
            .find(|(declared, _)| declared == name)
            .map(|(declared, value)| Found::Config(declared, value))
            .or_else(|| {
                let (declared, values) = self.css.entry(name)?;
                Some(Found::Css(declared, values))
            })
    }

    /// The longest declared name that starts `after`, the text after a `$`.
    fn longest(&self, after: &str) -> Option<Found<'a>> {
        let config = self
            .variables
            .iter()
            .filter(|(name, _)| !name.is_empty() && after.starts_with(name.as_str()))
            .max_by_key(|(name, _)| name.len())
            .map(|(name, value)| Found::Config(name, value));
        let run = name_run(after);
        let css = (1..=run)
            .rev()
            .filter(|end| after.is_char_boundary(*end))
            .find_map(|end| self.css.entry(&after[..end]))
            .map(|(name, values)| Found::Css(name, values));
        match (config, css) {
            (Some(config), Some(css)) if css.name().len() > config.name().len() => Some(css),
            (config, css) => config.or(css),
        }
    }

    /// The names of both kinds, sorted, for a message.
    fn names(&self) -> Vec<&'a str> {
        let mut names = self
            .variables
            .iter()
            .map(|(name, _)| name.as_str())
            .filter(|name| !name.is_empty())
            .chain(self.css.names())
            .collect::<Vec<_>>();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// Each declared name with every value that it has: one for a config variable, one for
    /// each declaration of a CSS token.
    pub(crate) fn values(&self) -> impl Iterator<Item = (&'a str, &'a str)> {
        let config = self
            .variables
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()));
        let css = self
            .css
            .iter()
            .flat_map(|(name, values)| values.iter().map(move |value| (name, value.as_str())));
        config.chain(css)
    }
}

/// The length of the run of name characters at the start of `text`.
fn name_run(text: &str) -> usize {
    text.bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        .count()
}

/// Functions whose result the build computes: their arguments need a value.
fn is_build_function(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("g-") || matches!(name.as_str(), "mfs" | "mrs")
}

/// The build function whose parentheses hold the byte at `at`, if any.
fn build_function(value: &str, at: usize) -> Option<&str> {
    let bytes = value.as_bytes();
    let mut open: Vec<&str> = Vec::new();
    for (index, byte) in bytes[..at].iter().enumerate() {
        match byte {
            b'(' => {
                let start = bytes[..index]
                    .iter()
                    .rposition(|byte| {
                        !(byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                    })
                    .map_or(0, |before| before + 1);
                open.push(&value[start..index]);
            }
            b')' => {
                open.pop();
            }
            _ => {}
        }
    }
    open.into_iter().rev().find(|name| is_build_function(name))
}

/// The CSS unit, or `%`, that follows a name directly: `px` in `px_solid`.
fn unit_after(text: &str) -> Option<&str> {
    let run = text
        .bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'%')
        .count();
    let unit = &text[..run];
    (unit == "%" || is_unit(unit)).then_some(unit)
}

/// A `$` in a spell value that the generator cannot resolve.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum VariableIssue<'a> {
    /// `$name` that the config does not declare. The name has no `$`.
    Unknown(&'a str),
    /// `$` or `$1` in a spell that is not in a scroll definition. The text has the `$`.
    ArgumentOutsideScroll(&'a str),
    /// A CSS token with several declarations in a function that the build computes.
    TokenOfThemes {
        name: &'a str,
        function: &'a str,
        declarations: usize,
    },
    /// Text that is not a unit after a CSS token, or a unit after a token that is not a
    /// number.
    TokenJoin(&'a str),
}

#[cfg(feature = "analyzer")]
impl VariableIssue<'_> {
    /// The `code` of the `lint` message.
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::Unknown(_) => "unknown_variable",
            Self::ArgumentOutsideScroll(_) => "scroll_argument_outside_scroll",
            Self::TokenOfThemes { .. } => "css_token_in_build_function",
            Self::TokenJoin(_) => "css_token_join",
        }
    }
}

/// The first unresolved `$` in `value`, which is a spell value after expanding spaces.
///
/// Literal text is not checked: a quoted string, a `/*…*/` comment and the content of an
/// unquoted `url(…)`. Outside it, `$` and a letter is a variable reference. The generator
/// substitutes the longest declared name that follows `$`. The reference is declared when
/// that name ends the run of name characters, or when the value of the variable is a number
/// and a CSS unit follows the name. A `$` without a letter is a
/// scroll argument; scroll invocations have substituted theirs before this check.
/// In a custom property (`--name`) such a `$` is a valid CSS token and stays: `transmute`
/// writes `$/**/name` there to keep a `$name` of the source CSS as text.
pub(crate) fn variable_issue<'a>(
    value: &'a str,
    declared: Declared<'_>,
    custom_property: bool,
) -> Option<VariableIssue<'a>> {
    let bytes = value.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            quote @ (b'\'' | b'"') => at = after_string(bytes, at + 1, quote),
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at = value[at + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |end| at + 2 + end + 2);
            }
            b'(' if opens_url(bytes, at) => {
                let content = at
                    + 1
                    + bytes[at + 1..]
                        .iter()
                        .take_while(|byte| byte.is_ascii_whitespace())
                        .count();
                at = match bytes.get(content) {
                    // A quoted URL is an ordinary string.
                    Some(b'\'' | b'"') => content,
                    _ => bytes[content..]
                        .iter()
                        .position(|&byte| byte == b')')
                        .map_or(bytes.len(), |end| content + end + 1),
                };
            }
            b'$' => {
                let after = &value[at + 1..];
                // `$(name)`: the text after `)` joins the value without a check.
                if let Some(name) = joined_name(after) {
                    let Some(found) = declared.exact(name) else {
                        return Some(VariableIssue::Unknown(name));
                    };
                    if let Some(issue) = css_token_issue(value, at, &found, name) {
                        return Some(issue);
                    }
                    // A CSS token outside a build function joins a unit only.
                    let joined = &after[name.len() + 2..];
                    let text = joined
                        .bytes()
                        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'%')
                        .count();
                    if matches!(found, Found::Css(..))
                        && build_function(value, at).is_none()
                        && text > 0
                        && !(found.is_number() && unit_after(joined).is_some())
                    {
                        return Some(VariableIssue::TokenJoin(name));
                    }
                    at += name.len() + 3;
                    continue;
                }
                if !after
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphabetic)
                {
                    if custom_property {
                        at += 1;
                        continue;
                    }
                    let digits = after.bytes().take_while(u8::is_ascii_digit).count();
                    return Some(VariableIssue::ArgumentOutsideScroll(
                        &value[at..at + 1 + digits],
                    ));
                }
                let run = name_run(after);
                let Some(found) = declared.longest(after) else {
                    return Some(VariableIssue::Unknown(&after[..run]));
                };
                let name = &after[..found.name().len()];
                if let Some(issue) = css_token_issue(value, at, &found, name) {
                    return Some(issue);
                }
                let rest = after.get(name.len()..run).unwrap_or_default();
                if !rest.is_empty() && !(found.is_number() && is_unit(rest)) {
                    return Some(VariableIssue::Unknown(&after[..run]));
                }
                at += 1;
            }
            _ => at += 1,
        }
    }
    None
}

/// A CSS token with several declarations where the build needs one value.
fn css_token_issue<'a>(
    value: &'a str,
    at: usize,
    found: &Found<'_>,
    name: &'a str,
) -> Option<VariableIssue<'a>> {
    let Found::Css(_, values) = found else {
        return None;
    };
    let function = build_function(value, at)?;
    (values.len() > 1).then_some(VariableIssue::TokenOfThemes {
        name,
        function,
        declarations: values.len(),
    })
}

/// The name in `(name)` at the start of `after`, which is the text after a `$`.
pub(crate) fn joined_name(after: &str) -> Option<&str> {
    let name = after.strip_prefix('(')?.split_once(')')?.0;
    let is_name = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    is_name.then_some(name)
}

fn is_unit(text: &str) -> bool {
    UNITS.iter().any(|unit| unit.eq_ignore_ascii_case(text))
}

/// A CSS number without an exponent: `8`, `-0.5`, `.25`.
fn is_number(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let all_digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    all_digits(whole) && all_digits(fraction) && !(whole.is_empty() && fraction.is_empty())
}

/// The index after the closing quote of a string whose content starts at `from`.
fn after_string(bytes: &[u8], from: usize, quote: u8) -> usize {
    let mut at = from;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            byte if byte == quote => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

/// The `(` at `open` follows the function name `url`.
fn opens_url(bytes: &[u8], open: usize) -> bool {
    open >= 3
        && bytes[open - 3..open].eq_ignore_ascii_case(b"url")
        && !open.checked_sub(4).is_some_and(|before| {
            bytes[before].is_ascii_alphanumeric() || matches!(bytes[before], b'-' | b'_')
        })
}

/// The message and the help for an undeclared variable.
fn unknown_variable_text(name: &str, declared: Declared<'_>) -> (String, String) {
    let names = declared.names();

    let advice = if let Some(near) = names.iter().find(|near| one_edit_apart(name, near)) {
        format!("Did you mean '${near}'?")
    } else if names.is_empty() {
        format!(
            "The config declares no variables. Add \"variables\": {{\"{name}\": \"<value>\"}} to the config."
        )
    } else {
        let more = names.len().saturating_sub(LISTED_NAMES);
        let listed = names
            .iter()
            .take(LISTED_NAMES)
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        let rest = match more {
            0 => String::new(),
            _ => format!(" and {more} more"),
        };
        let place = match declared.css.is_empty() {
            true => "The config \"variables\" declares",
            false => "The config \"variables\" and the CSS of the project declare",
        };
        format!("{place} {listed}{rest}. Run grimoire_css list vars for the values.")
    };

    (
        format!("Unknown variable '${name}'."),
        format!("{advice} To write a literal '$', put the text in quotes."),
    )
}

/// The message and the help for an issue.
pub(crate) fn variable_issue_text(
    issue: &VariableIssue<'_>,
    declared: Declared<'_>,
) -> (String, String) {
    match issue {
        VariableIssue::TokenOfThemes {
            name,
            function,
            declarations,
        } => (
            format!(
                "Token '${name}' has {declarations} values in the CSS of the project, so {function} cannot compute a result at build time."
            ),
            format!(
                "Declare the result as its own token in the CSS and write $name, or put the value in \"variables\" in the config. Outside {function}, ${name} stays var(--{name}) and follows the theme."
            ),
        ),
        VariableIssue::TokenJoin(name) => (
            format!(
                "Token '${name}' is declared in CSS, so only a unit can follow it, and only when its value is a number."
            ),
            format!("Write $({name})px for a number, or put a space ('_') after ${name}."),
        ),
        VariableIssue::Unknown(name) => unknown_variable_text(name, declared),
        VariableIssue::ArgumentOutsideScroll(marker) => (
            format!("Scroll argument '{marker}' is outside a scroll."),
            "Use '$' and '$1' only in the \"spells\" of a scroll in the config. \
For a config variable, write $name. To write a literal '$', put the text in quotes."
                .to_string(),
        ),
    }
}

/// The build error for an issue. The caller adds the place of the spell.
pub(crate) fn variable_issue_error(
    issue: &VariableIssue<'_>,
    declared: Declared<'_>,
) -> GrimoireCssError {
    let (message, help) = variable_issue_text(issue, declared);
    GrimoireCssError::CompileError {
        message,
        span: (0, 0),
        label: "This spell reads the variable".to_string(),
        help: Some(help),
        source_file: None,
    }
}

/// The value of a spell with spaces for `_` and each `$name` replaced by its declared value.
///
/// An unknown or misplaced `$` is an error. The generator and the value check
/// read the same text.
pub(crate) fn substitute_variables(
    target: &str,
    declared: Declared<'_>,
    custom_property: bool,
) -> Result<String, GrimoireCssError> {
    let mut result = String::new();

    let formatted_target = crate::core::spell::Spell::spaces(target);

    if !formatted_target.contains('$') {
        return Ok(formatted_target);
    }
    // An unresolved `$` would reach the CSS as text.
    if let Some(issue) = variable_issue(&formatted_target, declared, custom_property) {
        return Err(variable_issue_error(&issue, declared));
    }

    // One pass: each `$` takes the longest declared name that follows it, so `$primary-hover`
    // is not read as `$primary` + "-hover"; a substituted value is not scanned again.
    let value = formatted_target.as_str();
    let mut from = 0;
    while let Some(offset) = value[from..].find('$') {
        let at = from + offset;
        result.push_str(&value[from..at]);
        let after = &value[at + 1..];
        // `$(name)`: the exact name; the text after `)` joins the value.
        let (found, name_end) = match joined_name(after)
            .and_then(|name| Some((declared.exact(name)?, name.len() + 2)))
        {
            Some((found, end)) => (Some(found), end),
            None => {
                let found = declared.longest(after);
                (found, found.map_or(0, |found| found.name().len()))
            }
        };
        let mut next = at + 1 + name_end;
        match found {
            Some(Found::Config(_, text)) => result.push_str(text),
            // The build computes the function, so it reads the one value.
            Some(Found::Css(_, values)) if build_function(value, at).is_some() => {
                result.push_str(&values[0]);
            }
            // The CSS keeps the reference, so a theme can change the value. A unit
            // multiplies the number: `$(w)px` is `calc(var(--w) * 1px)`.
            Some(Found::Css(name, _)) => match unit_after(&value[next..]) {
                Some(unit) => {
                    result.push_str(&format!("calc(var(--{name}) * 1{unit})"));
                    next += unit.len();
                }
                None => result.push_str(&format!("var(--{name})")),
            },
            None => result.push('$'),
        }
        from = next;
    }
    result.push_str(&value[from..]);

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use VariableIssue::{ArgumentOutsideScroll as Marker, Unknown};

    fn declared() -> Vec<(String, String)> {
        [
            ("brand", "#2563eb"),
            ("brand-hover", "#1d4ed8"),
            ("w", "8"),
            ("gap", "4px"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .to_vec()
    }

    #[test]
    fn an_unresolved_dollar_sign_outside_literal_text_is_found() {
        for (value, expected) in [
            ("$nope", Unknown("nope")),
            ("1px solid $no_pe-2 red", Unknown("no_pe-2")),
            ("calc(100% - $nope)", Unknown("nope")),
            ("$brand $nope", Unknown("nope")),
            ("url(a.png) $nope", Unknown("nope")),
            ("curl($nope)", Unknown("nope")),
            ("'a' $nope 'b'", Unknown("nope")),
            ("/* ' */ $nope", Unknown("nope")),
            ("'it\\'s' $nope", Unknown("nope")),
            ("$brandy", Unknown("brandy")),
            ("$brand-x", Unknown("brand-x")),
            ("$brands", Unknown("brands")),
            ("$gappx", Unknown("gappx")),
            ("$w2", Unknown("w2")),
            ("$wide", Unknown("wide")),
            ("$", Marker("$")),
            ("$1 $2", Marker("$1")),
            ("4px $", Marker("$")),
            ("$$brand", Marker("$")),
        ] {
            assert_eq!(
                variable_issue(value, Declared::config(&declared()), false),
                Some(expected),
                "{value}"
            );
        }
    }

    #[test]
    fn declared_names_units_of_numbers_and_literal_text_pass() {
        for value in [
            "$brand",
            "$brand-hover",
            "$brand,$brand-hover",
            "$wpx",
            "$wPX",
            "$w%",
            "$wdvh $wrem",
            "calc($w * 2px)",
            "'$nope'",
            "\"$nope\"",
            "'it\\'s $nope $1'",
            "url($nope.png)",
            "URL( $nope.png )",
            "red/*$nope $*/",
            "red/*$nope",
            "\\$nope",
            "'unclosed $nope",
            "é$brand",
        ] {
            assert_eq!(
                variable_issue(value, Declared::config(&declared()), false),
                None,
                "{value}"
            );
        }
    }

    #[test]
    fn a_quoted_url_is_a_string_and_the_text_after_it_is_checked() {
        assert_eq!(
            variable_issue("url('$a.png') $nope", Declared::config(&[]), false),
            Some(Unknown("nope"))
        );
        assert_eq!(
            variable_issue("url( \"$a.png\" )", Declared::config(&[]), false),
            None
        );
    }

    #[test]
    fn every_reference_is_unknown_without_declared_names() {
        assert_eq!(
            variable_issue("$brand", Declared::config(&[]), false),
            Some(Unknown("brand"))
        );
    }

    #[test]
    fn a_custom_property_keeps_a_dollar_sign_that_is_not_a_reference() {
        for value in ["$", "$1", "$/**/primary", "a $ b"] {
            assert_eq!(
                variable_issue(value, Declared::config(&declared()), true),
                None,
                "{value}"
            );
        }
        assert_eq!(
            variable_issue("$/**/x $nope", Declared::config(&declared()), true),
            Some(Unknown("nope"))
        );
    }

    #[test]
    fn a_name_in_parentheses_joins_the_text_after_it() {
        for value in [
            "$(brand)",
            "$(w)0",
            "$(brand)-x",
            "a-$(w)-b $(brand)d",
            "$(w)$(w)",
        ] {
            assert_eq!(
                variable_issue(value, Declared::config(&declared()), false),
                None,
                "{value}"
            );
        }
        for (value, expected) in [
            ("$(nope)-x", Unknown("nope")),
            ("$(bran)", Unknown("bran")),
            ("$()", Marker("$")),
            ("$(a b)", Marker("$")),
            ("$(brand", Marker("$")),
        ] {
            assert_eq!(
                variable_issue(value, Declared::config(&declared()), false),
                Some(expected),
                "{value}"
            );
        }
        assert_eq!(
            variable_issue("'$(nope)'", Declared::config(&declared()), false),
            None
        );
    }

    #[test]
    fn numbers_are_recognized_without_units_or_exponents() {
        for (text, expected) in [
            ("8", true),
            ("-0.5", true),
            (".25", true),
            ("+3.", true),
            ("", false),
            ("-", false),
            (".", false),
            ("4px", false),
            ("#2563e8", false),
            ("1e3", false),
        ] {
            assert_eq!(is_number(text), expected, "{text}");
        }
    }
}
