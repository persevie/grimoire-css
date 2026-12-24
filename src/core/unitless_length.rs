//! A number without a unit where the property takes a length: `padding:12`.
//!
//! Browsers drop such a declaration. The pinned Lightning CSS reads the number as pixels
//! (`LengthValue::parse`), so `build --optimize` would write `padding:12px` and the release
//! page would differ from the page of the plain build. The build stops instead.

use super::GrimoireCssError;
use cssparser::{Parser, ParserInput, Token};
use lightningcss::{
    properties::{Property, PropertyId},
    stylesheet::ParserOptions,
};

/// SVG properties in which CSS accepts a number as a length in user units. The pinned parser
/// stores a pixel length for them too, and the result has the same meaning.
const NUMBER_IS_A_LENGTH: &[&str] = &["stroke-width", "stroke-dasharray", "stroke-dashoffset"];

/// The first number of `value` that the pinned parser reads as a pixel length of `property`.
///
/// A candidate is a number other than zero without a unit, at every nesting depth. The
/// parser reads it as a length when the typed declaration stays the same after `px` is
/// added to that number. No list of properties is needed: the rule observes the parser
/// that also performs `--optimize`.
pub(crate) fn unitless_length<'a>(property: &str, value: &'a str) -> Option<&'a str> {
    if property.starts_with("--") || NUMBER_IS_A_LENGTH.contains(&property) {
        return None;
    }
    let value = without_important(value);
    unitless_numbers(value)
        .into_iter()
        .find_map(|(start, end)| {
            let with_unit = format!("{}px{}", &value[..end], &value[end..]);
            // Both declarations are parsed here: the parsed type is invariant in its lifetime.
            let written = typed(property, value)?;
            (typed(property, &with_unit)? == written).then(|| &value[start..end])
        })
}

/// The message and the help for a number that has no unit.
pub(crate) fn unitless_length_text(property: &str, value: &str, number: &str) -> (String, String) {
    (
        format!("Number {number} has no unit in '{property}:{value}'."),
        format!(
            "Browsers ignore a length without a unit, so the property has no effect. \
Write {number}px or use another unit."
        ),
    )
}

/// The build error for a number that has no unit. The caller adds the place of the spell.
pub(crate) fn unitless_length_error(property: &str, value: &str, number: &str) -> GrimoireCssError {
    let (message, help) = unitless_length_text(property, value, number);
    GrimoireCssError::CompileError {
        message,
        span: (0, 0),
        label: "This spell sets a length".to_string(),
        help: Some(help),
        source_file: None,
    }
}

/// The value without a final `!important`.
fn without_important(value: &str) -> &str {
    let trimmed = value.trim_end();
    let Some(bang) = trimmed.rfind('!') else {
        return value;
    };
    match trimmed[bang + 1..].trim().eq_ignore_ascii_case("important") {
        true => trimmed[..bang].trim_end(),
        false => value,
    }
}

/// The typed declaration, or `None` when the parser keeps the value as raw tokens.
fn typed<'i>(property: &'i str, value: &'i str) -> Option<Property<'i>> {
    let parsed =
        Property::parse_string(PropertyId::from(property), value, ParserOptions::default());
    match parsed {
        Ok(Property::Unparsed(_) | Property::Custom(_)) | Err(_) => None,
        Ok(property) => Some(property),
    }
}

/// Byte ranges of the numbers other than zero without a unit, at every nesting depth.
fn unitless_numbers(value: &str) -> Vec<(usize, usize)> {
    fn collect(parser: &mut Parser<'_, '_>, found: &mut Vec<(usize, usize)>) {
        loop {
            // Whitespace and comments are tokens here, so `start` is the start of the number.
            let start = parser.position();
            let Ok(token) = parser.next_including_whitespace_and_comments() else {
                return;
            };
            match token {
                Token::Number { value, .. } if *value != 0.0 => {
                    found.push((start.byte_index(), parser.position().byte_index()));
                }
                Token::Function(_)
                | Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock => {
                    let _ = parser.parse_nested_block(|nested| {
                        collect(nested, found);
                        Ok::<(), cssparser::ParseError<'_, ()>>(())
                    });
                }
                _ => {}
            }
        }
    }
    if !value.bytes().any(|byte| byte.is_ascii_digit()) {
        return Vec::new();
    }
    let mut input = ParserInput::new(value);
    let mut parser = Parser::new(&mut input);
    let mut found = Vec::new();
    collect(&mut parser, &mut found);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_that_the_parser_reads_as_a_length_is_found() {
        for (property, value, number) in [
            ("padding", "12", "12"),
            ("padding", "4px 8", "8"),
            ("margin", "-4", "-4"),
            ("margin", "0 auto 1.5", "1.5"),
            ("width", "10", "10"),
            ("font-size", "16", "16"),
            ("gap", "8 !important", "8"),
            ("border", "1 solid red", "1"),
            ("box-shadow", "0 2 4px red", "2"),
            ("flex", "1 1 200", "200"),
            ("transform", "translateX(10)", "10"),
            ("grid-template-columns", "repeat(3, 100)", "100"),
            ("top", "/* note */ 5", "5"),
        ] {
            assert_eq!(
                unitless_length(property, value),
                Some(number),
                "{property}:{value}"
            );
        }
    }

    #[test]
    fn valid_numbers_zero_and_raw_values_are_not_found() {
        for (property, value) in [
            ("padding", "12px"),
            ("padding", "0"),
            ("margin", "0 auto"),
            ("line-height", "1.5"),
            ("line-height", "20"),
            ("flex", "1"),
            ("flex", "1 1 0"),
            ("flex-grow", "2"),
            ("z-index", "10"),
            ("opacity", "0.5"),
            ("font-weight", "700"),
            ("order", "2"),
            ("aspect-ratio", "16/9"),
            ("grid-row", "2"),
            ("grid-area", "1/2/3/4"),
            ("scale", "1.1"),
            ("columns", "2"),
            ("tab-size", "4"),
            ("stroke-width", "2"),
            ("stroke-dasharray", "4 2"),
            ("stroke-dashoffset", "10"),
            ("stroke-miterlimit", "4"),
            ("border-image-width", "2"),
            ("border-image-outset", "2"),
            ("border-image-slice", "30"),
            ("border-image", "url(a.png) 30 / 2 / 1 round"),
            ("zoom", "2"),
            ("font-size-adjust", "0.5"),
            ("column-count", "3"),
            ("orphans", "2"),
            ("animation-iteration-count", "3"),
            ("counter-increment", "item 2"),
            ("grid-column", "1 / span 2"),
            ("flex", "2 1 auto"),
            ("scale", "1 2"),
            ("font", "italic 700 12px/2 serif"),
            ("fill-opacity", "0.5"),
            ("transform", "scale(1.5)"),
            ("grid-template-columns", "repeat(2, 1fr)"),
            ("width", "calc(2 * 8px)"),
            ("width", "var(--w, 12)"),
            ("transition", "opacity 0.2s cubic-bezier(0.4, 0, 0.2, 1)"),
            ("font", "12px/1.5 serif"),
            ("content", "'12'"),
            ("--gap", "12"),
            ("my-own-property", "12"),
        ] {
            assert_eq!(unitless_length(property, value), None, "{property}:{value}");
        }
    }

    /// List properties for which the pinned parser interprets `2`
    /// as `2px`.
    #[test]
    #[ignore = "manual report of properties that accept a unitless length"]
    fn list_properties_that_read_a_number_as_a_length() {
        let found = crate::core::component::get_all_components()
            .iter()
            .filter(|property| unitless_length(property, "2").is_some())
            .copied()
            .collect::<Vec<_>>();
        println!("{} properties: {}", found.len(), found.join(" "));
    }
}
