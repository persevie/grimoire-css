//! A value that the pinned Lightning CSS does not read as a value of its property.
//!
//! `display:flx` builds and the browser ignores it. The parser of the build knows the grammar
//! of each property, so the build can say it. The parser is behind CSS in known places; the
//! tables below keep the check silent there. Each row comes from a comparison with Chrome.

use super::{
    component::get_css_property,
    spell::{Spell, one_edit_apart},
    variable_reference::{Declared, substitute_variables},
};
use lightningcss::{
    properties::{Property, PropertyId},
    stylesheet::ParserOptions,
};

/// The code of the warning in `build` and `lint`.
pub(crate) const INVALID_VALUE: &str = "invalid_value";

/// Spells that have their own generation and take the name of an animation.
const ANIMATION_SPELLS: &[&str] = &["g-anim", "animation", "anim", "animation-name", "anim-n"];

/// Properties whose current grammar the pinned parser does not have.
const UNCHECKED: &[&str] = &[
    "animation-range",
    "animation-range-end",
    "animation-range-start",
    "color-scheme",
    "font-palette",
    "white-space",
];

/// Words that browsers accept for a property and the pinned parser does not read.
/// A value with such a word is not checked.
const ACCEPTED: &[(&str, &[&str])] = &[
    ("align-self", &["anchor-center"]),
    ("animation-duration", &["auto"]),
    ("box-shadow", &["none"]),
    ("display", &["math"]),
    ("flex", SIZE_WORDS),
    ("flex-basis", SIZE_WORDS),
    ("flex-flow", &["balance"]),
    ("flex-wrap", &["balance"]),
    ("font-size", &["math"]),
    ("grid-auto-flow", &["dense"]),
    ("grid-template-columns", &["subgrid"]),
    ("grid-template-rows", &["subgrid"]),
    ("image-rendering", &["crisp-edges", "pixelated"]),
    ("justify-items", &["legacy"]),
    ("justify-self", &["anchor-center"]),
    ("overflow", &["overlay"]),
    ("overflow-x", &["overlay"]),
    ("overflow-y", &["overlay"]),
    ("place-self", &["anchor-center"]),
    ("resize", &["auto"]),
    ("text-justify", &["distribute"]),
    ("text-shadow", &["none"]),
    ("transform-style", &["preserve-3d"]),
    ("transition", &["allow-discrete", "normal"]),
    ("word-break", &["auto-phrase"]),
];

const SIZE_WORDS: &[&str] = &[
    "content",
    "fit-content",
    "max-content",
    "min-content",
    "stretch",
];

/// Properties in which browsers accept a percentage and the pinned parser does not.
const PERCENTAGE_ACCEPTED: &[&str] = &["letter-spacing", "word-spacing"];

const CSS_WIDE: &[&str] = &["inherit", "initial", "unset", "revert", "revert-layer"];

/// Units for the hint. The parser decides whether a unit fits the property.
const UNITS: &[&str] = &[
    "px", "em", "rem", "%", "vh", "vw", "fr", "ch", "ex", "s", "ms", "deg", "pt", "cm", "mm", "in",
    "pc", "vmin", "vmax", "dvh", "dvw", "svh", "svw", "lvh", "lvw", "cqw", "cqh", "turn", "rad",
];

/// CSS keywords for the hint. The parser decides whether a word fits the property,
/// so a word that is absent only loses a hint.
const KEYWORDS: &[&str] = &[
    "absolute",
    "add",
    "alias",
    "all",
    "all-petite-caps",
    "all-scroll",
    "all-small-caps",
    "alpha",
    "alternate",
    "alternate-reverse",
    "anchor-center",
    "anywhere",
    "auto",
    "auto-phrase",
    "azure",
    "background",
    "backwards",
    "balance",
    "bar",
    "base-select",
    "baseline",
    "beige",
    "bidi-override",
    "bisque",
    "black",
    "blink",
    "block",
    "blue",
    "bold",
    "bolder",
    "border-box",
    "both",
    "bottom",
    "break-all",
    "break-spaces",
    "break-word",
    "brown",
    "button",
    "buttonface",
    "buttontext",
    "canvas",
    "canvastext",
    "capitalize",
    "cell",
    "center",
    "checkbox",
    "circle",
    "clip",
    "clone",
    "col-resize",
    "collapse",
    "color",
    "color-burn",
    "color-dodge",
    "column",
    "column-reverse",
    "condensed",
    "contain",
    "content",
    "content-box",
    "contents",
    "context-menu",
    "copy",
    "coral",
    "cover",
    "crisp-edges",
    "crosshair",
    "currentcolor",
    "dark",
    "darken",
    "dashed",
    "default",
    "dense",
    "difference",
    "distribute",
    "dot",
    "dotted",
    "double",
    "double-circle",
    "ease",
    "ease-in",
    "ease-in-out",
    "ease-out",
    "economy",
    "ellipsis",
    "embed",
    "end",
    "ew-resize",
    "exact",
    "exclude",
    "exclusion",
    "expanded",
    "extra-condensed",
    "extra-expanded",
    "field",
    "fill-box",
    "filled",
    "fit-content",
    "fixed",
    "flat",
    "flex",
    "flex-end",
    "flex-start",
    "flow",
    "flow-root",
    "forwards",
    "from-font",
    "geometricprecision",
    "gold",
    "grab",
    "grabbing",
    "grammar-error",
    "gray",
    "graytext",
    "green",
    "grid",
    "groove",
    "hard-light",
    "help",
    "hidden",
    "highlight",
    "highlighttext",
    "horizontal",
    "hue",
    "indigo",
    "infinite",
    "inline",
    "inline-block",
    "inline-flex",
    "inline-grid",
    "inline-size",
    "inline-table",
    "inset",
    "inside",
    "inter-character",
    "inter-word",
    "intersect",
    "isolate",
    "isolate-override",
    "italic",
    "ivory",
    "justify",
    "keep-all",
    "khaki",
    "large",
    "larger",
    "left",
    "legacy",
    "light",
    "lighten",
    "lighter",
    "line-through",
    "linear",
    "linen",
    "linktext",
    "list-item",
    "listbox",
    "local",
    "loose",
    "lowercase",
    "ltr",
    "luminance",
    "luminosity",
    "manual",
    "maroon",
    "match-source",
    "math",
    "max-content",
    "medium",
    "menulist",
    "menulist-button",
    "meter",
    "middle",
    "min-content",
    "move",
    "multiply",
    "navy",
    "nesw-resize",
    "no-clip",
    "no-drop",
    "no-repeat",
    "none",
    "normal",
    "not-allowed",
    "nowrap",
    "ns-resize",
    "nwse-resize",
    "oblique",
    "olive",
    "open",
    "optimizelegibility",
    "optimizespeed",
    "orange",
    "orchid",
    "outset",
    "outside",
    "over",
    "overlay",
    "overline",
    "padding-box",
    "paused",
    "peru",
    "petite-caps",
    "pink",
    "pixelated",
    "plaintext",
    "plum",
    "plus-lighter",
    "pointer",
    "pre",
    "pre-line",
    "pre-wrap",
    "preserve",
    "preserve-3d",
    "preserve-breaks",
    "progress",
    "progress-bar",
    "purple",
    "radio",
    "rebeccapurple",
    "red",
    "relative",
    "repeat",
    "repeat-x",
    "repeat-y",
    "reverse",
    "ridge",
    "right",
    "round",
    "row",
    "row-resize",
    "row-reverse",
    "rtl",
    "ruby",
    "running",
    "salmon",
    "saturation",
    "screen",
    "scroll",
    "searchfield",
    "self-end",
    "self-start",
    "semi-condensed",
    "semi-expanded",
    "sesame",
    "sienna",
    "silver",
    "size",
    "slice",
    "small",
    "small-caps",
    "smaller",
    "snow",
    "soft-light",
    "solid",
    "space",
    "space-around",
    "space-between",
    "space-evenly",
    "spelling-error",
    "start",
    "static",
    "step-end",
    "step-start",
    "sticky",
    "stretch",
    "strict",
    "stroke-box",
    "sub",
    "subgrid",
    "subtract",
    "super",
    "table",
    "table-caption",
    "table-cell",
    "table-column",
    "table-column-group",
    "table-footer-group",
    "table-header-group",
    "table-row",
    "table-row-group",
    "tan",
    "teal",
    "text",
    "text-bottom",
    "text-top",
    "textarea",
    "textfield",
    "thick",
    "thin",
    "titling-caps",
    "tomato",
    "top",
    "transparent",
    "triangle",
    "ultra-condensed",
    "ultra-expanded",
    "under",
    "underline",
    "unicase",
    "uppercase",
    "vertical",
    "vertical-text",
    "view-box",
    "violet",
    "visible",
    "wait",
    "wavy",
    "wheat",
    "white",
    "wrap",
    "wrap-reverse",
    "x-large",
    "x-small",
    "xx-large",
    "xx-small",
    "xxx-large",
    "zoom-in",
    "zoom-out",
];

/// The warning for the first property and value of `spell` that the parser does not read.
///
/// A scroll and a group of properties are checked by their leaves.
pub(crate) fn spell_value_warning(spell: &Spell, variables: Declared<'_>) -> Option<String> {
    spell
        .scroll_spells
        .as_deref()
        .unwrap_or(std::slice::from_ref(spell))
        .iter()
        .find_map(|leaf| invalid_value(leaf.component(), leaf.component_target(), variables))
}

/// The warning for `component:target`, or `None` when the value is valid or is not checked.
///
/// The value is checked after the variables are substituted. A value with a function
/// is not checked: the parser is behind CSS in functions, and no list can say where.
pub(crate) fn invalid_value(
    component: &str,
    target: &str,
    variables: Declared<'_>,
) -> Option<String> {
    if component.starts_with('-') || target.contains('(') || ANIMATION_SPELLS.contains(&component) {
        return None;
    }
    let property = get_css_property(component).unwrap_or(component);
    if UNCHECKED.contains(&property) || !is_known(property) {
        return None;
    }
    // An unknown variable stops the build with its own error.
    let substituted = substitute_variables(target, variables, false).ok()?;
    let value = without_important(&substituted).trim();
    if value.is_empty() || value.contains('(') || CSS_WIDE.contains(&value) {
        return None;
    }
    if is_accepted(property, value) || is_read(property, value) {
        return None;
    }
    let hint = fixed_value(property, value).map_or(String::new(), |fixed| {
        format!(" Did you mean {property}:{}?", fixed.replace(' ', "_"))
    });
    Some(format!(
        "The value of '{property}:{}' is not valid for {property}, so browsers ignore it.{hint}",
        value.replace(' ', "_")
    ))
}

/// Whether the pinned parser has a grammar for `property`.
fn is_known(property: &str) -> bool {
    !matches!(
        PropertyId::from(property),
        PropertyId::Custom(_) | PropertyId::All
    )
}

/// Whether the pinned parser reads `value` as a value of the known `property`.
fn is_read(property: &str, value: &str) -> bool {
    !matches!(
        Property::parse_string(PropertyId::from(property), value, ParserOptions::default()),
        Ok(Property::Unparsed(_))
    )
}

/// Whether `value` has a form that browsers accept and the pinned parser does not read.
fn is_accepted(property: &str, value: &str) -> bool {
    if PERCENTAGE_ACCEPTED.contains(&property) && value.contains('%') {
        return true;
    }
    // A string is the ellipsis text; the parser reads keywords only.
    if property == "text-overflow" && value.contains(['"', '\'']) {
        return true;
    }
    ACCEPTED
        .iter()
        .find(|(name, _)| *name == property)
        .is_some_and(|(_, words)| parts(value).any(|(_, part)| words.contains(&part)))
}

/// The parts of a value without functions: the text between spaces, commas and `/`.
fn parts(value: &str) -> impl Iterator<Item = (usize, &str)> {
    value
        .split([' ', ',', '/'])
        .filter(|part| !part.is_empty())
        .map(move |part| (part.as_ptr() as usize - value.as_ptr() as usize, part))
}

/// The value with one part replaced by a keyword or a unit one edit away, when the parser
/// reads the result.
fn fixed_value(property: &str, value: &str) -> Option<String> {
    if value.contains(['"', '\'']) {
        return None;
    }
    parts(value).find_map(|(start, part)| {
        let replace = |with: &str| {
            let fixed = format!("{}{with}{}", &value[..start], &value[start + part.len()..]);
            is_read(property, &fixed).then_some(fixed)
        };
        let number = part
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
            .unwrap_or(part.len());
        if number > 0 {
            let unit = &part[number..];
            return UNITS
                .iter()
                .filter(|known| **known != unit && one_edit_apart(known, unit))
                .find_map(|known| replace(&format!("{}{known}", &part[..number])));
        }
        KEYWORDS
            .iter()
            .filter(|known| **known != part && one_edit_apart(known, part))
            .find_map(|known| replace(known))
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn warning(component: &str, target: &str) -> Option<String> {
        invalid_value(component, target, Declared::config(&[]))
    }

    /// One value for each row of the tables: browsers accept it.
    const BEHIND: &[(&str, &str)] = &[
        ("align-self", "anchor-center"),
        ("animation-duration", "auto"),
        ("animation-range", "scroll"),
        ("animation-range-end", "scroll"),
        ("animation-range-start", "scroll"),
        ("box-shadow", "none"),
        ("color-scheme", "sepia"),
        ("display", "math"),
        ("flex", "content"),
        ("flex", "fit-content"),
        ("flex", "max-content"),
        ("flex", "min-content"),
        ("flex", "stretch"),
        ("flex-basis", "content"),
        ("flex-basis", "fit-content"),
        ("flex-basis", "max-content"),
        ("flex-basis", "min-content"),
        ("flex-basis", "stretch"),
        ("flex-flow", "balance"),
        ("flex-wrap", "balance"),
        ("font-palette", "dark"),
        ("font-size", "math"),
        ("grid-auto-flow", "dense"),
        ("grid-template-columns", "subgrid"),
        ("grid-template-rows", "subgrid"),
        ("image-rendering", "crisp-edges"),
        ("image-rendering", "pixelated"),
        ("justify-items", "legacy"),
        ("justify-self", "anchor-center"),
        ("letter-spacing", "1%"),
        ("overflow", "overlay"),
        ("overflow-x", "overlay"),
        ("overflow-y", "overlay"),
        ("place-self", "anchor-center"),
        ("resize", "auto"),
        ("text-justify", "distribute"),
        ("text-overflow", "\"a\""),
        ("text-shadow", "none"),
        ("transform-style", "preserve-3d"),
        ("transition", "opacity allow-discrete"),
        ("transition", "opacity normal"),
        ("white-space", "wrap"),
        ("word-break", "auto-phrase"),
        ("word-spacing", "1%"),
    ];

    #[test]
    fn a_value_that_browsers_accept_and_the_parser_does_not_read_gives_no_warning() {
        for (property, value) in BEHIND {
            assert_eq!(
                warning(property, &value.replace(' ', "_")),
                None,
                "{property}:{value}"
            );
        }
    }

    #[test]
    fn each_row_of_the_tables_is_needed_with_the_pinned_parser() {
        // When the parser starts to read a value, its row must go.
        for (property, value) in BEHIND {
            assert!(is_known(property), "{property}");
            assert!(!is_read(property, value), "{property}:{value} is read now");
        }
        for (property, words) in ACCEPTED {
            for word in *words {
                assert!(
                    BEHIND.iter().any(|(name, value)| name == property
                        && parts(value).any(|(_, part)| part == *word)),
                    "{property}: {word} has no evidence row"
                );
            }
        }
        for property in UNCHECKED.iter().chain(PERCENTAGE_ACCEPTED) {
            assert!(
                BEHIND.iter().any(|(name, _)| name == property),
                "{property}"
            );
        }
    }

    #[test]
    fn an_invalid_value_of_a_known_property_gives_the_warning_and_a_hint() {
        assert_eq!(
            warning("display", "flx").as_deref(),
            Some(
                "The value of 'display:flx' is not valid for display, so browsers ignore it. Did you mean display:flex?"
            )
        );
        assert_eq!(
            warning("width", "10pxx").as_deref(),
            Some(
                "The value of 'width:10pxx' is not valid for width, so browsers ignore it. Did you mean width:10px?"
            )
        );
        assert_eq!(
            warning("color", "notacolor").as_deref(),
            Some("The value of 'color:notacolor' is not valid for color, so browsers ignore it.")
        );
        assert_eq!(
            warning("border", "1px_solidd_red_!important").as_deref(),
            Some(
                "The value of 'border:1px_solidd_red' is not valid for border, so browsers ignore it. Did you mean border:1px_solid_red?"
            )
        );
        assert!(
            warning("grid-auto-flow", "rows")
                .unwrap()
                .ends_with("Did you mean grid-auto-flow:row?")
        );
        assert!(warning("grid-template-areas", "header_main").is_some());
    }

    #[test]
    fn valid_and_unchecked_values_give_no_warning() {
        for (component, target) in [
            ("display", "flex"),
            ("color", "red"),
            ("color", "#1d4ed8"),
            ("color", "currentColor"),
            ("width", "10px"),
            ("width", "100%"),
            ("margin", "0_auto"),
            ("border", "1px_solid_red_!important"),
            ("font-family", "Inter,sans-serif"),
            ("grid-template-areas", "\"header_main\""),
            ("line-height", "1.5"),
            ("display", "inherit"),
            ("color", "unset"),
            ("width", "calc(10px+5px)"),
            ("color", "var(--x)"),
            ("color", "g-rgba(#fff_0.5)"),
            ("--brand", "flx"),
            ("-webkit-line-clamp", "abc"),
            ("text-wrap", "blance"),
            ("my-own-name", "flx"),
            ("animation", "flx"),
            ("anim-n", "flx"),
            ("g-anim", "flx"),
        ] {
            assert_eq!(warning(component, target), None, "{component}:{target}");
        }
    }

    #[test]
    fn a_variable_is_checked_by_its_value() {
        let variables = [
            ("w".to_string(), "10pxx".to_string()),
            ("ok".to_string(), "4px".to_string()),
        ];
        assert!(
            invalid_value("width", "$w", Declared::config(&variables))
                .unwrap()
                .starts_with("The value of 'width:10pxx'")
        );
        assert_eq!(
            invalid_value("width", "$ok", Declared::config(&variables)),
            None
        );
        assert_eq!(
            invalid_value("width", "$nope", Declared::config(&variables)),
            None
        );
    }

    #[test]
    fn the_hint_words_are_sorted_and_unique() {
        assert!(KEYWORDS.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
