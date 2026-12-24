//! Check color and length literals before variable substitution. Both `$name`
//! and `var(--name)` reference tokens, while `#1d4ed8` and `13px` are literals.

use super::{
    component::get_css_property,
    config::{TokenLevel, TokenPolicy},
    spell::Spell,
    variable_reference::Declared,
};

pub(crate) const TOKEN_COLOR: &str = "token_color";
pub(crate) const TOKEN_LENGTH: &str = "token_length";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LiteralKind {
    Color,
    Length,
}

/// A color or a length that is written in a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Literal<'a> {
    pub kind: LiteralKind,
    pub text: &'a str,
}

/// Functions that make a color. A name that starts with `g-` is a color function of
/// the engine.
const COLOR_FUNCTIONS: &[&str] = &[
    "rgb",
    "rgba",
    "hsl",
    "hsla",
    "hwb",
    "lab",
    "lch",
    "oklab",
    "oklch",
    "color",
    "color-mix",
];

/// Functions in which a length is checked as at the top level.
const MATH_FUNCTIONS: &[&str] = &["calc", "min", "max", "clamp", "mfs", "mrs"];

/// The length units of CSS.
const LENGTH_UNITS: &[&str] = &[
    "px", "em", "rem", "ex", "ch", "cap", "ic", "lh", "rlh", "cm", "mm", "q", "in", "pt", "pc",
    "vw", "vh", "vi", "vb", "vmin", "vmax", "svw", "svh", "svi", "svb", "svmin", "svmax", "lvw",
    "lvh", "lvi", "lvb", "lvmin", "lvmax", "dvw", "dvh", "dvi", "dvb", "dvmin", "dvmax", "cqw",
    "cqh", "cqi", "cqb", "cqmin", "cqmax",
];

/// The named colors of CSS Color 4, sorted.
const NAMED_COLORS: &[&str] = &[
    "aliceblue",
    "antiquewhite",
    "aqua",
    "aquamarine",
    "azure",
    "beige",
    "bisque",
    "black",
    "blanchedalmond",
    "blue",
    "blueviolet",
    "brown",
    "burlywood",
    "cadetblue",
    "chartreuse",
    "chocolate",
    "coral",
    "cornflowerblue",
    "cornsilk",
    "crimson",
    "cyan",
    "darkblue",
    "darkcyan",
    "darkgoldenrod",
    "darkgray",
    "darkgreen",
    "darkgrey",
    "darkkhaki",
    "darkmagenta",
    "darkolivegreen",
    "darkorange",
    "darkorchid",
    "darkred",
    "darksalmon",
    "darkseagreen",
    "darkslateblue",
    "darkslategray",
    "darkslategrey",
    "darkturquoise",
    "darkviolet",
    "deeppink",
    "deepskyblue",
    "dimgray",
    "dimgrey",
    "dodgerblue",
    "firebrick",
    "floralwhite",
    "forestgreen",
    "fuchsia",
    "gainsboro",
    "ghostwhite",
    "gold",
    "goldenrod",
    "gray",
    "green",
    "greenyellow",
    "grey",
    "honeydew",
    "hotpink",
    "indianred",
    "indigo",
    "ivory",
    "khaki",
    "lavender",
    "lavenderblush",
    "lawngreen",
    "lemonchiffon",
    "lightblue",
    "lightcoral",
    "lightcyan",
    "lightgoldenrodyellow",
    "lightgray",
    "lightgreen",
    "lightgrey",
    "lightpink",
    "lightsalmon",
    "lightseagreen",
    "lightskyblue",
    "lightslategray",
    "lightslategrey",
    "lightsteelblue",
    "lightyellow",
    "lime",
    "limegreen",
    "linen",
    "magenta",
    "maroon",
    "mediumaquamarine",
    "mediumblue",
    "mediumorchid",
    "mediumpurple",
    "mediumseagreen",
    "mediumslateblue",
    "mediumspringgreen",
    "mediumturquoise",
    "mediumvioletred",
    "midnightblue",
    "mintcream",
    "mistyrose",
    "moccasin",
    "navajowhite",
    "navy",
    "oldlace",
    "olive",
    "olivedrab",
    "orange",
    "orangered",
    "orchid",
    "palegoldenrod",
    "palegreen",
    "paleturquoise",
    "palevioletred",
    "papayawhip",
    "peachpuff",
    "peru",
    "pink",
    "plum",
    "powderblue",
    "purple",
    "rebeccapurple",
    "red",
    "rosybrown",
    "royalblue",
    "saddlebrown",
    "salmon",
    "sandybrown",
    "seagreen",
    "seashell",
    "sienna",
    "silver",
    "skyblue",
    "slateblue",
    "slategray",
    "slategrey",
    "snow",
    "springgreen",
    "steelblue",
    "tan",
    "teal",
    "thistle",
    "tomato",
    "turquoise",
    "violet",
    "wheat",
    "white",
    "whitesmoke",
    "yellow",
    "yellowgreen",
];

/// The first literal of `spell` that the policy does not allow: the code and the message.
///
/// A scroll and a group of properties are checked by their leaves, so an argument of a scroll
/// is checked by the property that takes it.
pub(crate) fn token_finding(
    spell: &Spell,
    policy: &TokenPolicy,
    variables: Declared<'_>,
) -> Option<(&'static str, String)> {
    if policy.level == TokenLevel::Off {
        return None;
    }
    spell
        .scroll_spells
        .as_deref()
        .unwrap_or(std::slice::from_ref(spell))
        .iter()
        .find_map(|leaf| leaf_finding(leaf.component(), leaf.component_target(), policy, variables))
}

/// The literals of one property and value that the lists of `policy` do not exclude, with
/// the full property name. The level of the policy is not read.
fn leaf_literals<'a>(
    component: &'a str,
    value: &'a str,
    policy: &TokenPolicy,
) -> Option<(&'a str, Vec<Literal<'a>>)> {
    // A custom property declares a value, as `cssVariables` does.
    if component.starts_with("--") {
        return None;
    }
    let property = get_css_property(component).unwrap_or(component);
    if TokenPolicy::lists(&policy.except, property) {
        return None;
    }
    let lengths = takes_token_length(property) || TokenPolicy::lists(&policy.also, property);
    Some((property, literals(property, value, lengths)))
}

/// Each color and length literal of `spell` with its text for a comparison: the kind and the
/// normalized text. A repeated literal is a value that could be a token.
#[cfg(feature = "analyzer")]
pub(crate) fn spell_literals(spell: &Spell, policy: &TokenPolicy) -> Vec<(LiteralKind, String)> {
    spell
        .scroll_spells
        .as_deref()
        .unwrap_or(std::slice::from_ref(spell))
        .iter()
        .flat_map(|leaf| {
            let value = Spell::spaces(leaf.component_target());
            leaf_literals(leaf.component(), &value, policy)
                .map(|(_, found)| {
                    found
                        .into_iter()
                        .map(|literal| (literal.kind, normalized(literal.text)))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .collect()
}

/// The names of the tokens that have the value `wanted`, which is normalized; sorted.
pub(crate) fn tokens_with_value<'a>(variables: Declared<'a>, wanted: &str) -> Vec<&'a str> {
    let mut names = variables
        .values()
        .filter(|(_, value)| normalized(value) == wanted)
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    names
}

fn leaf_finding(
    component: &str,
    target: &str,
    policy: &TokenPolicy,
    variables: Declared<'_>,
) -> Option<(&'static str, String)> {
    let value = Spell::spaces(target);
    let (property, found) = leaf_literals(component, &value, policy)?;
    let literal = found.into_iter().next()?;
    let (code, kind) = match literal.kind {
        LiteralKind::Color => (TOKEN_COLOR, "Color"),
        LiteralKind::Length => (TOKEN_LENGTH, "Length"),
    };
    let wanted = normalized(literal.text);
    // In a theme and in a scale, several names often share a value: one name
    // is the advice, two or three are a choice, more are noise.
    let names = tokens_with_value(variables, &wanted);
    let advice = match names.as_slice() {
        [name] => format!("Use ${name}."),
        [_, _] | [_, _, _] => format!(
            "Use one of {}.",
            names
                .iter()
                .map(|name| format!("${name}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => "Use a token: $name or var(--name); grimoire_css list vars prints the declared ones."
            .to_string(),
    };
    Some((
        code,
        format!(
            "{kind} {} in '{property}:{target}' is not a token. {advice}",
            literal.text
        ),
    ))
}

/// The color and length literals of a value in their order.
///
/// `value` has spaces, not `_`. Lengths are collected when `lengths` is true. A string and
/// `url()` are not read. `$name`, `var(--name)` and a color function with one of them are
/// tokens.
pub(crate) fn literals<'a>(property: &str, value: &'a str, lengths: bool) -> Vec<Literal<'a>> {
    let mut found = Vec::new();
    collect(value, takes_named_color(property), lengths, &mut found);
    found
}

/// The properties whose lengths the mode checks without `also`.
pub(crate) fn takes_token_length(property: &str) -> bool {
    property.starts_with("padding")
        || property.starts_with("margin")
        || matches!(
            property,
            "gap" | "row-gap" | "column-gap" | "font-size" | "border-radius"
        )
        || (property.starts_with("border-") && property.ends_with("-radius"))
}

/// The properties in which a color name is read as a color.
fn takes_named_color(property: &str) -> bool {
    property.contains("color")
        || property.starts_with("border")
        || matches!(
            property,
            "background"
                | "outline"
                | "box-shadow"
                | "text-shadow"
                | "fill"
                | "stroke"
                | "text-decoration"
                | "column-rule"
        )
}

fn collect<'a>(text: &'a str, named: bool, lengths: bool, found: &mut Vec<Literal<'a>>) {
    for word in words(text) {
        if word.starts_with(['$', '!', '"', '\'']) {
            continue;
        }
        if let Some(open) = word.find('(') {
            let name = word[..open].to_ascii_lowercase();
            let arguments = word[open + 1..]
                .strip_suffix(')')
                .unwrap_or(&word[open + 1..]);
            if matches!(name.as_str(), "url" | "var") {
                continue;
            }
            if COLOR_FUNCTIONS.contains(&name.as_str()) || name.starts_with("g-") {
                if !arguments.contains('$') && !arguments.contains("var(--") {
                    found.push(Literal {
                        kind: LiteralKind::Color,
                        text: word,
                    });
                }
                continue;
            }
            let math = MATH_FUNCTIONS.contains(&name.as_str());
            collect(arguments, named, lengths && math, found);
            continue;
        }
        if is_hex_color(word) || (named && is_named_color(word)) {
            found.push(Literal {
                kind: LiteralKind::Color,
                text: word,
            });
        } else if lengths && is_length_literal(word) {
            found.push(Literal {
                kind: LiteralKind::Length,
                text: word,
            });
        }
    }
}

/// The parts of a value: text between spaces, commas and `/` outside parentheses and strings.
fn words(text: &str) -> impl Iterator<Item = &str> {
    let bytes = text.as_bytes();
    let mut position = 0;
    std::iter::from_fn(move || {
        while position < bytes.len() && matches!(bytes[position], b' ' | b'\t' | b',' | b'/') {
            position += 1;
        }
        if position == bytes.len() {
            return None;
        }
        let start = position;
        let mut depth = 0usize;
        let mut quote = None;
        while position < bytes.len() {
            let byte = bytes[position];
            match quote {
                Some(open) if byte == open => quote = None,
                Some(_) => {}
                None => match byte {
                    b'"' | b'\'' => quote = Some(byte),
                    b'(' => depth += 1,
                    b')' => depth = depth.saturating_sub(1),
                    b' ' | b'\t' | b',' | b'/' if depth == 0 => break,
                    _ => {}
                },
            }
            position += 1;
        }
        Some(&text[start..position])
    })
}

fn is_hex_color(word: &str) -> bool {
    word.strip_prefix('#').is_some_and(|digits| {
        matches!(digits.len(), 3 | 4 | 6 | 8) && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn is_named_color(word: &str) -> bool {
    word.len() <= 20
        && NAMED_COLORS
            .binary_search(&word.to_ascii_lowercase().as_str())
            .is_ok()
}

/// A number with a length unit, other than zero and `1px`.
fn is_length_literal(word: &str) -> bool {
    let unsigned = word.strip_prefix(['-', '+']).unwrap_or(word);
    let digits = unsigned
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(unsigned.len());
    let Ok(number) = unsigned[..digits].parse::<f64>() else {
        return false;
    };
    let unit = unsigned[digits..].to_ascii_lowercase();
    LENGTH_UNITS.contains(&unit.as_str()) && number != 0.0 && !(number == 1.0 && unit == "px")
}

/// The text for the comparison with a variable: lower case without spaces; a short
/// hex color gets two digits for each one.
fn normalized(text: &str) -> String {
    let lower: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match lower.strip_prefix('#') {
        Some(digits) if is_hex_color(&lower) && digits.len() < 6 => {
            let mut long = String::from("#");
            for digit in digits.chars() {
                long.push(digit);
                long.push(digit);
            }
            long
        }
        _ => lower,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(property: &str, value: &str) -> Vec<(LiteralKind, &'static str)> {
        let value: &'static str = Box::leak(value.to_string().into_boxed_str());
        literals(property, value, takes_token_length(property))
            .into_iter()
            .map(|literal| (literal.kind, literal.text))
            .collect()
    }

    use LiteralKind::{Color, Length};

    #[test]
    fn color_literals_are_found_in_every_property() {
        assert_eq!(found("color", "#1d4ed8"), [(Color, "#1d4ed8")]);
        assert_eq!(found("color", "#FFF"), [(Color, "#FFF")]);
        assert_eq!(found("color", "#ffff"), [(Color, "#ffff")]);
        assert_eq!(found("color", "#ffffff80"), [(Color, "#ffffff80")]);
        assert_eq!(found("color", "#12345"), []);
        assert_eq!(found("width", "#fff"), [(Color, "#fff")]);
        assert_eq!(
            found("color", "rgb(0 0 0 / 50%)"),
            [(Color, "rgb(0 0 0 / 50%)")]
        );
        assert_eq!(
            found("color", "oklch(60% 0.2 250)"),
            [(Color, "oklch(60% 0.2 250)")]
        );
        assert_eq!(
            found("box-shadow", "0 1px 2px g-rgba(#000 0.25)"),
            [(Color, "g-rgba(#000 0.25)")]
        );
        assert_eq!(found("border", "1px solid #e5e7eb"), [(Color, "#e5e7eb")]);
        assert_eq!(
            found(
                "background-image",
                "linear-gradient(to right,#fff,rgb(0,0,0))"
            ),
            [(Color, "#fff"), (Color, "rgb(0,0,0)")]
        );
    }

    #[test]
    fn a_color_name_is_a_literal_only_where_a_color_is_expected() {
        assert_eq!(found("color", "red"), [(Color, "red")]);
        assert_eq!(found("background", "Navy"), [(Color, "Navy")]);
        assert_eq!(found("border-top", "1px solid tomato"), [(Color, "tomato")]);
        assert_eq!(found("fill", "black"), [(Color, "black")]);
        assert_eq!(found("animation-name", "red"), []);
        assert_eq!(found("grid-area", "tan"), []);
        assert_eq!(found("font-family", "Gold,serif"), []);
    }

    #[test]
    fn tokens_and_allowed_words_are_not_literals() {
        for value in [
            "transparent",
            "currentColor",
            "inherit",
            "initial",
            "unset",
            "revert",
            "revert-layer",
            "none",
            "$brand",
            "$(brand)",
            "var(--brand)",
            "var(--brand,#fff)",
            "g-rgba($shadow 0.25)",
            "color-mix(in srgb,$a,$b)",
            "rgb(var(--rgb) / 50%)",
            "url(#fff)",
            "url(\"a/b#fff.png\")",
            "\"#fff\"",
        ] {
            assert_eq!(found("color", value), [], "{value}");
        }
    }

    #[test]
    fn length_literals_are_found_in_the_listed_properties() {
        assert_eq!(found("padding", "13px"), [(Length, "13px")]);
        assert_eq!(found("padding", "0 1px 100% 2REM"), [(Length, "2REM")]);
        assert_eq!(found("margin-inline", "-4px auto"), [(Length, "-4px")]);
        assert_eq!(found("gap", ".5em"), [(Length, ".5em")]);
        assert_eq!(found("font-size", "14px"), [(Length, "14px")]);
        assert_eq!(
            found("border-radius", "8px / 4px"),
            [(Length, "8px"), (Length, "4px")]
        );
        assert_eq!(found("border-top-left-radius", "8px"), [(Length, "8px")]);
        assert_eq!(found("padding", "calc($space-2 + 3px)"), [(Length, "3px")]);
        assert_eq!(found("font-size", "clamp(14px,2vw,max(20px,1em))").len(), 4);
        assert_eq!(found("font-size", "mfs(16px 24px)").len(), 2);
        for (property, value) in [
            ("padding", "0px"),
            ("padding", "0rem 1px"),
            ("padding", "50%"),
            ("padding", "$space-2 $(space)px"),
            ("gap", "1fr"),
            ("font-size", "1.5"),
            ("font-size", "larger"),
            ("width", "13px"),
            ("border-width", "3px"),
            ("transition-duration", "200ms"),
            ("rotate", "45deg"),
            ("padding", "env(safe-area-inset-top)"),
            ("padding", "translate(13px)"),
        ] {
            assert_eq!(found(property, value), [], "{property}:{value}");
        }
    }

    #[test]
    fn a_literal_is_compared_with_the_variables_after_normalization() {
        assert_eq!(normalized("#FFF"), "#ffffff");
        assert_eq!(normalized("#abcd"), "#aabbccdd");
        assert_eq!(normalized("#1D4ED8"), "#1d4ed8");
        assert_eq!(normalized(" 12PX "), "12px");
        assert_eq!(normalized("rgb(0, 0, 0)"), "rgb(0,0,0)");
    }

    #[test]
    fn the_color_names_are_sorted_for_the_search() {
        assert_eq!(NAMED_COLORS.len(), 148);
        assert!(NAMED_COLORS.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
