use std::{
    collections::{HashMap, HashSet},
    fs::{self},
    ops::Range,
    path::{Path, PathBuf},
};

use crate::{
    GrimoireCssError, Spell,
    core::{CssGenerator, config::ScrollDefinition, css_builder::media_query_min_width},
};
use cssparser::{
    AtRuleParser, BasicParseErrorKind, CowRcStr, DeclarationParser, ParseError, Parser,
    ParserInput, QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, Token,
};
use glob::glob;
use indexmap::{IndexMap, IndexSet};
use lightningcss::{
    media_query::{
        MediaCondition, MediaFeature, MediaFeatureComparison, MediaFeatureId, MediaFeatureName,
        MediaFeatureValue, MediaList, MediaType, Operator, Qualifier,
    },
    properties::{Property, PropertyId},
    rules::{CssRule, CssRuleList},
    selector::{Component, Selector, SelectorList},
    stylesheet::{ParserOptions as LightningParserOptions, StyleSheet as LightningStyleSheet},
    traits::{ParseWithOptions, ToCss},
    values::length::{Length, LengthValue},
    vendor_prefix::VendorPrefix,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransmuteOptions {
    #[serde(default)]
    pub with_oneliner: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transmutation {
    pub scrolls: Vec<TransmutedScroll>,
}

impl Transmutation {
    pub(crate) fn validate_component_scroll_conflicts(
        &self,
        existing_names: &HashSet<String>,
    ) -> Result<(), GrimoireCssError> {
        let definitions = Some(
            existing_names
                .iter()
                .map(String::as_str)
                .chain(self.scrolls.iter().map(|scroll| scroll.name.as_str()))
                .map(|name| (name.to_string(), ScrollDefinition::default()))
                .collect::<HashMap<_, _>>(),
        );
        let shared = HashSet::new();
        for scroll in &self.scrolls {
            for token in &scroll.spells {
                // Empty definitions detect invocations without expanding Scroll bodies.
                if let Ok(Some(spell)) =
                    Spell::new(token, &shared, &definitions, (0, token.len()), None)
                    && definitions
                        .as_ref()
                        .unwrap()
                        .contains_key(spell.component())
                {
                    return Err(conversion_error(format!(
                        "CSS component/Scroll conflict: '{}' in migrated Scroll '{}' would invoke a Scroll instead of a CSS property; rename the conflicting Scroll before migration",
                        spell.component(),
                        scroll.name
                    )));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransmutedScroll {
    pub name: String,
    pub spells: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oneliner: Option<String>,
}

type TransmutedMap = IndexMap<String, IndexSet<String>>;

fn read_and_clean_files(paths: &[PathBuf]) -> Result<String, GrimoireCssError> {
    let total_size: usize = paths
        .iter()
        .filter_map(|path| fs::metadata(path).ok())
        .map(|metadata| metadata.len() as usize)
        .sum();

    let mut all_contents = String::with_capacity(total_size);

    for path in paths {
        let content = fs::read_to_string(path).map_err(|e| {
            GrimoireCssError::Io(std::io::Error::new(
                e.kind(),
                format!("Failed to read '{}': {}", path.display(), e),
            ))
        })?;

        validate_file_urls(&content, path)?;
        all_contents.push_str(&content);
        all_contents.push('\n');
    }

    if all_contents.capacity() > all_contents.len() * 2 {
        all_contents.shrink_to_fit();
    }

    Ok(all_contents)
}

// Scrolls carry no source URL, so relative URLs would lose their base.
fn validate_file_urls(css: &str, path: &Path) -> Result<(), GrimoireCssError> {
    let mut input = ParserInput::new(css);
    check_file_url_tokens(&mut Parser::new(&mut input), false).map_err(|error| {
        let message = match error.kind {
            cssparser::ParseErrorKind::Custom(error) => error.to_string(),
            _ => format!("Cannot inspect CSS URLs: {error:?}"),
        };
        conversion_error(format!("{}: {message}", path.display()))
    })
}

fn check_file_url_tokens<'i, 't>(
    input: &mut Parser<'i, 't>,
    strings_are_urls: bool,
) -> Result<(), ParseError<'i, GrimoireCssError>> {
    loop {
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        match token {
            Token::UnquotedUrl(url) => check_file_url(input, &url)?,
            Token::QuotedString(url) if strings_are_urls => check_file_url(input, &url)?,
            Token::Function(name) => {
                if strings_are_urls && name.eq_ignore_ascii_case("var") {
                    return Err(input.new_custom_error(conversion_error(
                        "Dynamic CSS URL cannot retain its source base; use an explicit absolute or root-relative URL before file migration",
                    )));
                }
                let is_url = name.eq_ignore_ascii_case("url") || name.eq_ignore_ascii_case("src");
                let is_image = ["image", "image-set", "-webkit-image-set"]
                    .iter()
                    .any(|candidate| name.eq_ignore_ascii_case(candidate));
                input.parse_nested_block(|nested| {
                    if is_url {
                        let url = nested.expect_string_cloned().map_err(|_| {
                            nested.new_custom_error(conversion_error(
                                "Dynamic CSS URL cannot retain its source base; use an explicit absolute or root-relative URL before file migration",
                            ))
                        })?;
                        check_file_url(nested, &url)?;
                    }
                    check_file_url_tokens(nested, is_image)
                })?;
            }
            Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                input.parse_nested_block(|nested| check_file_url_tokens(nested, false))?;
            }
            _ => {}
        }
    }
}

fn check_file_url<'i>(
    input: &Parser<'i, '_>,
    url: &str,
) -> Result<(), ParseError<'i, GrimoireCssError>> {
    let value = url.trim_matches(|ch: char| ch.is_ascii_whitespace());
    let has_scheme = value.split_once(':').is_some_and(|(scheme, _)| {
        scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && scheme
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'+' | b'-' | b'.'))
    });
    // Fragment-only URLs have CSS's local-url behavior, independent of this base.
    if value.starts_with('/') || value.starts_with('#') || has_scheme {
        return Ok(());
    }
    Err(input.new_custom_error(conversion_error(format!(
        "Relative CSS URL '{url}' depends on the source stylesheet directory, which Scrolls do not retain; use an absolute or root-relative URL before file migration"
    ))))
}

fn is_css_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{000c}')
}

/// Trailing escaped spaces belong to an identifier, not a whitespace token.
fn trim_css_fragment_end(fragment: &str) -> Result<&str, GrimoireCssError> {
    let mut source = ParserInput::new(fragment);
    let mut input = Parser::new(&mut source);
    let mut end = 0;
    loop {
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token,
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => break,
            Err(error) => return Err(conversion_error(format!("Invalid CSS fragment: {error:?}"))),
        };
        if matches!(token, Token::WhiteSpace(_)) {
            continue;
        }
        if matches!(
            token,
            Token::Function(_)
                | Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock
        ) {
            input
                .parse_nested_block(|nested| {
                    consume_rule_tokens(nested);
                    Ok::<_, ParseError<'_, ()>>(())
                })
                .map_err(|error| conversion_error(format!("Invalid CSS fragment: {error:?}")))?;
        }
        end = input.position().byte_index();
    }
    Ok(&fragment[..end])
}

fn merge_maps(map1: &mut TransmutedMap, map2: TransmutedMap) {
    for (key, values) in map2 {
        let spells = map1.entry(key).or_default();
        for value in values {
            insert_last(spells, value);
        }
    }
}

/// An identical later declaration wins at its later cascade position.
fn insert_last(values: &mut IndexSet<String>, value: String) {
    values.shift_remove(&value);
    values.insert(value);
}

#[derive(Clone, PartialEq, Eq)]
enum CascadeEffect {
    /// A custom property (`--name`) affects only itself.
    Custom(String),
    Properties(PropertySet),
    /// `all`, properties unknown to the parser and flow-relative names without
    /// a physical mapping may affect any standard property.
    Uncertain,
}

/// The standard longhands that one declaration may set.
#[derive(Clone, Default, PartialEq, Eq)]
struct PropertySet {
    /// Canonical, unprefixed longhand names.
    names: Vec<String>,
    /// Physical longhands that a logical longhand in `names` sets for some
    /// writing mode. For one element the mapping of a logical property group
    /// to its physical sides is a bijection, so two sets of targets alone
    /// never overlap.
    physical: Vec<String>,
    /// Name prefixes of families that a shorthand may set or reset entirely.
    families: Vec<&'static str>,
}

impl CascadeEffect {
    fn from_property(property: &Property<'_>) -> Self {
        let id = property.property_id();
        match &id {
            PropertyId::Custom(name) if name.as_ref().starts_with("--") => {
                Self::Custom(name.as_ref().to_string())
            }
            PropertyId::Custom(_) | PropertyId::All => Self::Uncertain,
            _ => {
                let mut set = PropertySet::default();
                if set.insert(&id) {
                    Self::Properties(set)
                } else {
                    Self::Uncertain
                }
            }
        }
    }

    /// Names to compare by equality in the pre-filter.
    fn keys(&self) -> impl Iterator<Item = &str> {
        let (single, set) = match self {
            Self::Custom(name) => (Some(name.as_str()), None),
            Self::Properties(set) => (None, Some(set)),
            Self::Uncertain => (None, None),
        };
        single.into_iter().chain(
            set.into_iter()
                .flat_map(|set| set.names.iter().chain(&set.physical))
                .map(String::as_str),
        )
    }

    /// Whether the effect needs more than name equality to find an overlap.
    fn is_broad(&self) -> bool {
        match self {
            Self::Custom(_) => false,
            Self::Properties(set) => !set.families.is_empty(),
            Self::Uncertain => true,
        }
    }

    fn may_overlap(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Custom(a), Self::Custom(b)) => a == b,
            (Self::Custom(_), _) | (_, Self::Custom(_)) => false,
            (Self::Uncertain, _) | (_, Self::Uncertain) => true,
            (Self::Properties(a), Self::Properties(b)) => a.overlaps(b),
        }
    }
}

impl PropertySet {
    /// Adds the longhands that `id` sets. Returns false when they are unknown.
    fn insert(&mut self, id: &PropertyId<'_>) -> bool {
        let name = canonical_property_name(id.name());
        if let Some((names, families)) = spec_members(name) {
            self.names.extend(names.iter().map(|name| name.to_string()));
            self.families.extend_from_slice(families);
            return true;
        }
        if let Some(longhands) = id.longhands() {
            return longhands.iter().all(|longhand| self.insert(longhand));
        }
        if let Some(physical) = physical_targets(name) {
            self.physical.extend(physical);
        } else if has_unmapped_flow_relative_segment(name) {
            return false;
        }
        self.names.push(name.to_string());
        true
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.names
            .iter()
            .any(|name| other.names.contains(name) || other.physical.contains(name))
            || self.physical.iter().any(|name| other.names.contains(name))
            || self
                .families
                .iter()
                .any(|family| other.is_in_family(family))
            || other
                .families
                .iter()
                .any(|family| self.is_in_family(family))
    }

    fn is_in_family(&self, family: &str) -> bool {
        self.names
            .iter()
            .chain(&self.physical)
            .any(|name| name.starts_with(family))
            || self
                .families
                .iter()
                .any(|own| own.starts_with(family) || family.starts_with(own))
    }
}

/// Maps a parser name (without vendor prefix) to the standard property that
/// browsers treat as the same property.
fn canonical_property_name(name: &str) -> &str {
    match name {
        "word-wrap" => "overflow-wrap",
        "-webkit-mask-composite" => "mask-composite",
        "mask-source-type" => "mask-mode",
        "mask-box-image" => "mask-border",
        "mask-box-image-source" => "mask-border-source",
        "mask-box-image-slice" => "mask-border-slice",
        "mask-box-image-width" => "mask-border-width",
        "mask-box-image-outset" => "mask-border-outset",
        "mask-box-image-repeat" => "mask-border-repeat",
        _ => name,
    }
}

/// Members of properties whose parser longhand list differs from the CSS
/// specification: reset-only subproperties, members the parser omits and
/// parser longhands that the specification defines as shorthands.
fn spec_members(name: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    let members: (&'static [&'static str], &'static [&'static str]) = match name {
        "gap" => (&["row-gap", "column-gap"], &[]),
        "margin" => (
            &["margin-top", "margin-right", "margin-bottom", "margin-left"],
            &[],
        ),
        "padding" => (
            &[
                "padding-top",
                "padding-right",
                "padding-bottom",
                "padding-left",
            ],
            &[],
        ),
        "overflow" => (&["overflow-x", "overflow-y"], &[]),
        "transition" => (
            &[
                "transition-property",
                "transition-duration",
                "transition-timing-function",
                "transition-delay",
                "transition-behavior",
            ],
            &[],
        ),
        "border-top" => (
            &["border-top-width", "border-top-style", "border-top-color"],
            &[],
        ),
        "border-right" => (
            &[
                "border-right-width",
                "border-right-style",
                "border-right-color",
            ],
            &[],
        ),
        "border-bottom" => (
            &[
                "border-bottom-width",
                "border-bottom-style",
                "border-bottom-color",
            ],
            &[],
        ),
        "border-left" => (
            &[
                "border-left-width",
                "border-left-style",
                "border-left-color",
            ],
            &[],
        ),
        "border-color" => (
            &[
                "border-top-color",
                "border-right-color",
                "border-bottom-color",
                "border-left-color",
            ],
            &[],
        ),
        // `border` also resets border-image.
        "border" => (
            &[
                "border-top-width",
                "border-right-width",
                "border-bottom-width",
                "border-left-width",
                "border-top-style",
                "border-right-style",
                "border-bottom-style",
                "border-left-style",
                "border-top-color",
                "border-right-color",
                "border-bottom-color",
                "border-left-color",
            ],
            &["border-image-"],
        ),
        "animation" => (&[], &["animation-"]),
        "background" => (&[], &["background-"]),
        // `font` also resets font-variant-*, font-kerning, font-size-adjust and
        // other font-* longhands that the parser does not list.
        "font" => (&["line-height"], &["font-"]),
        // `mask` also resets mask-border.
        "mask" => (&[], &["mask-"]),
        // The parser omits mask-border-mode.
        "mask-border" => (&[], &["mask-border-"]),
        "text-align" => (&["text-align", "text-align-last"], &[]),
        "mask-position" => (
            &["mask-position", "mask-position-x", "mask-position-y"],
            &[],
        ),
        "animation-range" => (
            &[
                "animation-range",
                "animation-range-start",
                "animation-range-end",
            ],
            &[],
        ),
        "marker" => (&["marker", "marker-start", "marker-mid", "marker-end"], &[]),
        _ => return None,
    };
    Some(members)
}

const PHYSICAL_SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
const FLOW_RELATIVE_SIDES: [&str; 4] = ["block-start", "block-end", "inline-start", "inline-end"];

/// Physical longhands that a logical longhand may set, by logical property group.
fn physical_targets(name: &str) -> Option<Vec<String>> {
    let pair = |a: &str, b: &str| Some(vec![a.to_string(), b.to_string()]);
    match name {
        "block-size" | "inline-size" => return pair("width", "height"),
        "min-block-size" | "min-inline-size" => return pair("min-width", "min-height"),
        "max-block-size" | "max-inline-size" => return pair("max-width", "max-height"),
        "border-start-start-radius"
        | "border-start-end-radius"
        | "border-end-start-radius"
        | "border-end-end-radius" => {
            return Some(
                [
                    "border-top-left-radius",
                    "border-top-right-radius",
                    "border-bottom-right-radius",
                    "border-bottom-left-radius",
                ]
                .map(String::from)
                .to_vec(),
            );
        }
        _ => {}
    }
    if let Some(side) = name.strip_prefix("inset-")
        && FLOW_RELATIVE_SIDES.contains(&side)
    {
        return Some(PHYSICAL_SIDES.map(String::from).to_vec());
    }
    [
        "margin",
        "padding",
        "scroll-margin",
        "scroll-padding",
        "border",
    ]
    .into_iter()
    .find_map(|group| {
        let rest = name.strip_prefix(group)?.strip_prefix('-')?;
        let suffix = FLOW_RELATIVE_SIDES
            .iter()
            .find_map(|side| rest.strip_prefix(side))?;
        if group == "border" && !matches!(suffix, "-width" | "-style" | "-color") {
            return None;
        }
        if group != "border" && !suffix.is_empty() {
            return None;
        }
        Some(
            PHYSICAL_SIDES
                .iter()
                .map(|side| format!("{group}-{side}{suffix}"))
                .collect(),
        )
    })
}

fn declared_longhand(id: &PropertyId<'_>) -> Option<String> {
    let unprefixed = id.prefix() == VendorPrefix::None || id.prefix().is_empty();
    (unprefixed && !id.is_shorthand() && !matches!(id, PropertyId::Custom(_) | PropertyId::All))
        .then(|| canonical_property_name(id.name()).to_string())
}

/// A flow-relative name without a known physical mapping may set any side.
fn has_unmapped_flow_relative_segment(name: &str) -> bool {
    const NON_LOGICAL: [&str; 4] = ["grid-row-", "grid-column-", "animation-range-", "marker-"];
    name.split('-').any(|segment| match segment {
        "block" | "inline" => true,
        "start" | "end" => !NON_LOGICAL.iter().any(|prefix| name.starts_with(prefix)),
        _ => false,
    })
}

#[derive(Clone, PartialEq, Eq)]
struct CascadeDeclaration {
    effect: CascadeEffect,
    /// The canonical name of a declared unprefixed, non-shorthand property.
    longhand: Option<String>,
    css: String,
    important: bool,
}

// Unknown media types can overlap other unknown types. They cannot overlap
// a definite print or screen match. A negated condition is conservatively any.
const MEDIA_PRINT: u8 = 1;
const MEDIA_SCREEN: u8 = 2;
const MEDIA_OTHER: u8 = 4;
const MEDIA_ALL: u8 = MEDIA_PRINT | MEDIA_SCREEN | MEDIA_OTHER;

fn media_types(query: &MediaList<'_>) -> u8 {
    if query.media_queries.is_empty() {
        return MEDIA_ALL;
    }
    query.media_queries.iter().fold(0, |types, query| {
        types
            | match (&query.media_type, &query.qualifier) {
                (_, Some(Qualifier::Not)) | (MediaType::All, _) => MEDIA_ALL,
                (MediaType::Print, _) => MEDIA_PRINT,
                (MediaType::Screen, _) => MEDIA_SCREEN,
                (MediaType::Custom(_), _) => MEDIA_OTHER,
            }
    })
}

#[derive(Clone, Copy)]
struct WidthBounds {
    lower: f32,
    upper: f32,
}

fn viewport_width_bounds(queries: &MediaList<'_>) -> Option<WidthBounds> {
    let [query] = queries.media_queries.as_slice() else {
        return None;
    };
    if query.qualifier == Some(Qualifier::Not) {
        return None;
    }
    match query.condition.as_ref()? {
        MediaCondition::Operation {
            operator: Operator::And,
            conditions,
        } => {
            let mut bounds = conditions.iter().map(width_feature_bounds);
            let first = bounds.next()??;
            bounds.try_fold(first, |current, bound| {
                let bound = bound?;
                Some(WidthBounds {
                    lower: current.lower.max(bound.lower),
                    upper: current.upper.min(bound.upper),
                })
            })
        }
        condition => width_feature_bounds(condition),
    }
}

fn width_feature_bounds(condition: &MediaCondition<'_>) -> Option<WidthBounds> {
    use MediaFeatureComparison::{Equal, GreaterThan, GreaterThanEqual, LessThan, LessThanEqual};
    use MediaFeatureName::Standard;

    let MediaCondition::Feature(feature) = condition else {
        return None;
    };
    let (operator, value) = match feature {
        MediaFeature::Plain {
            name: Standard(MediaFeatureId::Width),
            value,
        } => (Equal, value),
        MediaFeature::Range {
            name: Standard(MediaFeatureId::Width),
            operator,
            value,
        } => (*operator, value),
        _ => return None,
    };
    let MediaFeatureValue::Length(Length::Value(LengthValue::Px(px))) = value else {
        return None;
    };
    if !px.is_finite() || *px < 0.0 || px.fract() != 0.0 {
        return None;
    }
    // Inclusive bounds conservatively cover both strict and inclusive queries.
    let (lower, upper) = match operator {
        Equal => (*px, *px),
        GreaterThan | GreaterThanEqual => (*px, f32::INFINITY),
        LessThan | LessThanEqual => (f32::NEG_INFINITY, *px),
    };
    Some(WidthBounds { lower, upper })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MotionPreference {
    Reduce,
    NoPreference,
}

fn motion_preference(queries: &MediaList<'_>) -> Option<MotionPreference> {
    let [query] = queries.media_queries.as_slice() else {
        return None;
    };
    if query.qualifier == Some(Qualifier::Not) {
        return None;
    }
    match query.condition.as_ref()? {
        MediaCondition::Operation {
            operator: Operator::And,
            conditions,
        } => conditions.iter().find_map(explicit_motion_preference),
        condition => explicit_motion_preference(condition),
    }
}

fn explicit_motion_preference(condition: &MediaCondition<'_>) -> Option<MotionPreference> {
    let MediaCondition::Feature(MediaFeature::Plain {
        name: MediaFeatureName::Standard(MediaFeatureId::PrefersReducedMotion),
        value: MediaFeatureValue::Ident(value),
    }) = condition
    else {
        return None;
    };
    if value.0.eq_ignore_ascii_case("reduce") {
        Some(MotionPreference::Reduce)
    } else if value.0.eq_ignore_ascii_case("no-preference") {
        Some(MotionPreference::NoPreference)
    } else {
        None
    }
}

#[derive(Clone, Copy)]
enum CascadePlacement<'a> {
    Base,
    Media {
        min_width: Option<f32>,
        sortable_header: Option<&'a str>,
        width_bounds: Option<WidthBounds>,
        motion: Option<MotionPreference>,
        block: (u32, u32),
        nested: bool,
        media_types: u8,
    },
    OtherAtRule,
}

impl CascadePlacement<'_> {
    fn media_types(self) -> u8 {
        match self {
            Self::Media { media_types, .. } => media_types,
            _ => MEDIA_ALL,
        }
    }

    fn disjoint_widths(self, other: Self) -> bool {
        match (self, other) {
            (
                Self::Media {
                    width_bounds: Some(a),
                    ..
                },
                Self::Media {
                    width_bounds: Some(b),
                    ..
                },
            ) => a.upper < b.lower || b.upper < a.lower,
            _ => false,
        }
    }

    fn disjoint_motion(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Media { motion: Some(a), .. }, Self::Media { motion: Some(b), .. }) if a != b
        )
    }

    fn inside_at_rule(self) -> Self {
        match self {
            Self::Base => Self::OtherAtRule,
            _ => self,
        }
    }

    fn order_hint(self, later: Self, same_selector_and_longhand: bool) -> &'static str {
        match (self, later) {
            (Self::Media { nested: false, .. }, Self::Base) => {
                " Grimoire emits base rules before media rules. Move the base rule before the media block if the media declaration should win. To keep the base declaration's precedence when both selectors match, give the base selector higher specificity."
            }
            (
                Self::Media {
                    sortable_header: Some(a),
                    nested: false,
                    ..
                },
                Self::Media {
                    sortable_header: Some(b),
                    nested: false,
                    ..
                },
            ) if a == b => {
                " These rules use separate blocks for the same media query. Group them in one block if that preserves the intended cascade."
            }
            (
                Self::Media {
                    width_bounds: Some(_),
                    nested: false,
                    ..
                },
                Self::Media {
                    width_bounds: Some(_),
                    nested: false,
                    ..
                },
            ) if same_selector_and_longhand => {
                " These viewport-width queries can overlap. Remove a declaration only if the other already gives the same value everywhere it applies. For different values, put the declaration that should win in its own rule and repeat the leading class (for example, .card.card instead of .card). Check the result at overlapping widths in a browser."
            }
            _ => "",
        }
    }

    /// Whether a later rule might move before this rule when compiling one scroll.
    fn may_follow(self, later: Self) -> bool {
        match (self, later) {
            (Self::Base, _) | (_, Self::OtherAtRule) => false,
            (Self::OtherAtRule, _) | (_, Self::Base) => true,
            (
                Self::Media {
                    min_width: a,
                    sortable_header: a_header,
                    block: a_block,
                    nested: a_nested,
                    ..
                },
                Self::Media {
                    min_width: b,
                    sortable_header: b_header,
                    block: b_block,
                    nested: b_nested,
                    ..
                },
            ) => {
                if a_block == b_block {
                    return false;
                }
                // Distinct supported headers order identically when the builder
                // compares either headers or complete media rules.
                a_nested
                    || b_nested
                    || match (a, b) {
                        (Some(a), Some(b)) => a > b,
                        (Some(_), None) => false,
                        (None, None) => {
                            !matches!((a_header, b_header), (Some(a), Some(b)) if a < b)
                        }
                        (None, Some(_)) => true,
                    }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum SubjectMatch<'a> {
    Exact(&'a str),
    Suffix(&'a str),
}

impl SubjectMatch<'_> {
    fn is_disjoint(self, other: Self) -> bool {
        match (self, other) {
            (Self::Exact(a), Self::Exact(b)) => !a.eq_ignore_ascii_case(b),
            (Self::Exact(value), Self::Suffix(suffix))
            | (Self::Suffix(suffix), Self::Exact(value)) => !value
                .len()
                .checked_sub(suffix.len())
                .and_then(|start| value.get(start..))
                .is_some_and(|end| end.eq_ignore_ascii_case(suffix)),
            (Self::Suffix(_), Self::Suffix(_)) => false,
        }
    }
}

struct CascadeRule<'a> {
    class: String,
    selector: String,
    subject_attributes: Vec<(&'a str, SubjectMatch<'a>)>,
    specificity: u32,
    line: u32,
    declarations: Vec<CascadeDeclaration>,
    placement: CascadePlacement<'a>,
    layers: Vec<&'a str>,
}

impl<'a> CascadeRule<'a> {
    fn shares_stable_order(&self, other: &Self) -> bool {
        self.class == other.class
            && self.layers == other.layers
            && !self.placement.may_follow(other.placement)
            && !other.placement.may_follow(self.placement)
    }

    fn subject_value(&self, attribute: &str) -> Option<&'a str> {
        self.subject_attributes
            .iter()
            .find_map(|(name, value)| match value {
                SubjectMatch::Exact(value) if *name == attribute => Some(*value),
                _ => None,
            })
    }

    fn subjects_are_disjoint(&self, other: &Self) -> bool {
        self.subject_attributes.iter().any(|(name, value)| {
            other
                .subject_attributes
                .iter()
                .any(|(other_name, other_value)| {
                    name == other_name && value.is_disjoint(*other_value)
                })
        })
    }

    fn order_may_change(&self, later: &Self, layer_order_is_stable: bool) -> bool {
        if self.placement.media_types() & later.placement.media_types() == 0
            || self.placement.disjoint_widths(later.placement)
        {
            return false;
        }
        if self.layers != later.layers {
            // The order of two named layers can depend on which scroll emits
            // their first rules. Layer priority takes precedence over specificity.
            return !layer_order_is_stable && !self.layers.is_empty() && !later.layers.is_empty();
        }
        self.specificity == later.specificity
            && (self.class != later.class || self.placement.may_follow(later.placement))
            && !self.placement.disjoint_motion(later.placement)
    }
}

fn has_competing_declarations(rules: &[CascadeRule<'_>], layer_order_is_stable: bool) -> bool {
    [MEDIA_PRINT, MEDIA_SCREEN, MEDIA_OTHER]
        .into_iter()
        .any(|media| {
            let mut matching = rules
                .iter()
                .filter(|rule| rule.placement.media_types() & media != 0);
            let Some(first) = matching.next() else {
                return false;
            };
            // Different declarations in the same rule do not require a pair
            // check when every rule in this media type has the same sequence.
            if matching
                .clone()
                .all(|rule| rule.declarations == first.declarations)
            {
                return false;
            }
            let matching = std::iter::once(first).chain(matching);
            if !layer_order_is_stable {
                return competing_in_media(matching.flat_map(|rule| &rule.declarations));
            }

            // Within a stable layer order, only rules at the same layer and
            // specificity can require a source-order comparison.
            let mut groups = HashMap::<_, Vec<_>>::new();
            for rule in matching {
                groups
                    .entry((rule.layers.as_slice(), rule.specificity))
                    .or_default()
                    .push(rule);
            }
            groups.values().any(|group| {
                group
                    .iter()
                    .skip(1)
                    .any(|rule| rule.declarations != group[0].declarations)
                    && competing_in_media(group.iter().flat_map(|rule| &rule.declarations))
            })
        })
}

fn competing_in_media<'a>(declarations: impl Iterator<Item = &'a CascadeDeclaration>) -> bool {
    let mut seen = HashMap::new();
    // A family or uncertain effect can conflict with other non-custom
    // declarations only at equal importance and with different serialized CSS.
    // Other overlaps share a name or a physical target, which the map finds.
    let mut non_custom = [(None, false, false); 2];
    for declaration in declarations {
        let css = declaration.css.as_str();
        if !matches!(declaration.effect, CascadeEffect::Custom(_)) {
            let (first, differing, broad) = &mut non_custom[usize::from(declaration.important)];
            *differing |= *first.get_or_insert(css) != css;
            *broad |= declaration.effect.is_broad();
            if *differing && *broad {
                return true;
            }
        }
        for name in declaration.effect.keys() {
            if seen
                .insert((name, declaration.important), css)
                .is_some_and(|previous| previous != css)
            {
                return true;
            }
        }
    }
    false
}

// Scroll compilation can reorder rules; reject order-dependent cascade results.
fn validate_scroll_cascade(
    css: &str,
    transmutation: &Transmutation,
    sortable_media_headers: &SortableMediaHeaders<'_>,
) -> Result<(), GrimoireCssError> {
    if transmutation.scrolls.len() == 1 && !css.contains('@') {
        return Ok(());
    }
    let sheet = LightningStyleSheet::parse(css, LightningParserOptions::default())
        .map_err(|error| conversion_error(format!("Cannot inspect CSS cascade: {error}")))?;
    let names = transmutation
        .scrolls
        .iter()
        .map(|scroll| scroll.name.as_str())
        .collect();
    let mut rules = Vec::new();
    let mut top_level_layers = Some(HashSet::new());
    collect_cascade_rules(
        &sheet.rules,
        &names,
        &mut rules,
        CascadePlacement::Base,
        &[],
        &mut top_level_layers,
        sortable_media_headers,
    )?;
    let single_scroll = transmutation.scrolls.len() == 1;
    let layer_order_is_stable = single_scroll && top_level_layers.is_some();
    if single_scroll
        && rules.windows(2).all(|pair| {
            (layer_order_is_stable || pair[0].layers == pair[1].layers)
                && !pair[0].placement.may_follow(pair[1].placement)
        })
    {
        return Ok(());
    }
    if !has_competing_declarations(&rules, layer_order_is_stable) {
        return Ok(());
    }
    // A common exact attribute partitions targets. Preserve order inside each
    // group and keep the layer stability calculated for the entire stylesheet.
    if let Some((attribute, _)) = rules.first().and_then(|rule| {
        rule.subject_attributes
            .iter()
            .find(|(_, value)| matches!(value, SubjectMatch::Exact(_)))
    }) && let Some(values) = rules
        .iter()
        .map(|rule| rule.subject_value(attribute))
        .collect::<Option<Vec<_>>>()
    {
        let mut groups = IndexMap::<_, Vec<_>>::new();
        for (rule, value) in rules.into_iter().zip(values) {
            groups
                .entry(value.to_ascii_lowercase())
                .or_default()
                .push(rule);
        }
        return groups.values().try_for_each(|group| {
            if group.len() < 2 || !has_competing_declarations(group, layer_order_is_stable) {
                return Ok(());
            }
            validate_cascade_pairs(group, layer_order_is_stable)
        });
    }
    validate_cascade_pairs(&rules, layer_order_is_stable)
}

fn validate_cascade_pairs(
    rules: &[CascadeRule<'_>],
    layer_order_is_stable: bool,
) -> Result<(), GrimoireCssError> {
    let mut remaining = rules;
    while let Some((first, tail)) = remaining.split_first() {
        // All pairs within this run retain their source order. Skip the run as
        // a unit even if a later rule (such as a base rule) can move before it.
        let count = 1 + tail
            .iter()
            .take_while(|rule| first.shares_stable_order(rule))
            .count();
        let (stable_run, later) = remaining.split_at(count);
        for a in stable_run {
            for b in later {
                if !a.order_may_change(b, layer_order_is_stable)
                    || a.declarations == b.declarations
                    || a.subjects_are_disjoint(b)
                {
                    continue;
                }
                for left in &a.declarations {
                    for right in &b.declarations {
                        if left.important == right.important
                            && left.css != right.css
                            && left.effect.may_overlap(&right.effect)
                        {
                            let hint = if a.class == b.class && a.layers == b.layers {
                                let same_selector_and_longhand = a.selector == b.selector
                                    && left.longhand.is_some()
                                    && left.longhand == right.longhand;
                                a.placement
                                    .order_hint(b.placement, same_selector_and_longhand)
                            } else {
                                ""
                            };
                            return Err(conversion_error(format!(
                                "CSS cascade conflict: '{}' (line {}, '{}') and '{}' (line {}, '{}') may depend on source or layer order, which ordinary Scrolls cannot guarantee.{hint} No partial migration was produced. Keep the original CSS file connected through shared.styles, or refactor these rules before converting them to Scrolls",
                                a.selector, a.line, left.css, b.selector, b.line, right.css
                            )));
                        }
                    }
                }
            }
        }
        remaining = later;
    }
    Ok(())
}

// Match order starts at the target compound. Attributes on ancestors cannot
// prove disjoint targets: one element can have both kinds of ancestors.
fn subject_attributes<'a>(selector: &'a Selector<'_>) -> Vec<(&'a str, SubjectMatch<'a>)> {
    let mut attributes = Vec::new();
    for component in selector.iter_raw_match_order() {
        match component {
            Component::Combinator(_) => break,
            Component::PseudoElement(_) => return Vec::new(),
            Component::AttributeInNoNamespace {
                local_name,
                operator,
                value,
                ..
            } => {
                let value = value.0.as_ref();
                let constraint = match cssparser::ToCss::to_css_string(operator).as_str() {
                    "=" => SubjectMatch::Exact(value),
                    "$=" => SubjectMatch::Suffix(value),
                    _ => continue,
                };
                attributes.push((local_name.0.as_ref(), constraint));
            }
            _ => {}
        }
    }
    attributes
}

fn collect_cascade_rules<'a>(
    rules: &'a CssRuleList<'_>,
    names: &HashSet<&str>,
    output: &mut Vec<CascadeRule<'a>>,
    placement: CascadePlacement<'a>,
    layers: &[&'a str],
    top_level_layers: &mut Option<HashSet<&'a str>>,
    sortable_media_headers: &SortableMediaHeaders<'a>,
) -> Result<(), GrimoireCssError> {
    for rule in &rules.0 {
        match rule {
            CssRule::Media(media) => {
                if !layers.is_empty() {
                    // Transmute moves media conditions outside the layer.
                    *top_level_layers = None;
                }
                collect_cascade_rules(
                    &media.rules,
                    names,
                    output,
                    CascadePlacement::Media {
                        min_width: media_query_min_width(&media.query),
                        width_bounds: viewport_width_bounds(&media.query),
                        motion: motion_preference(&media.query),
                        sortable_header: sortable_media_headers
                            .get(&(media.loc.line, media.loc.column))
                            .copied(),
                        block: (media.loc.line, media.loc.column),
                        nested: matches!(placement, CascadePlacement::Media { .. }),
                        media_types: placement.media_types() & media_types(&media.query),
                    },
                    layers,
                    top_level_layers,
                    sortable_media_headers,
                )?;
            }
            CssRule::LayerBlock(layer) => {
                let name = layer.name.as_ref().ok_or_else(|| conversion_error(
                    "Cannot migrate an anonymous @layer to separate Spells. Keep the original CSS connected through shared.styles.",
                ))?;
                if let Some(registered) = top_level_layers
                    && !matches!(
                        (placement, name.0.as_slice()),
                        (CascadePlacement::Base, [name]) if registered.insert(name.as_ref())
                    )
                {
                    // Repeated layers can move to their later occurrence when
                    // identical spells are deduplicated.
                    *top_level_layers = None;
                }
                let mut path = layers.to_vec();
                path.extend(name.0.iter().map(AsRef::as_ref));
                collect_cascade_rules(
                    &layer.rules,
                    names,
                    output,
                    placement.inside_at_rule(),
                    &path,
                    top_level_layers,
                    sortable_media_headers,
                )?;
            }
            CssRule::Supports(supports) => collect_cascade_rules(
                &supports.rules,
                names,
                output,
                placement.inside_at_rule(),
                layers,
                top_level_layers,
                sortable_media_headers,
            )?,
            CssRule::Container(container) => collect_cascade_rules(
                &container.rules,
                names,
                output,
                placement.inside_at_rule(),
                layers,
                top_level_layers,
                sortable_media_headers,
            )?,
            CssRule::Style(style) => {
                let mut declarations = Vec::new();
                for (properties, important) in [
                    (&style.declarations.declarations, false),
                    (&style.declarations.important_declarations, true),
                ] {
                    for property in properties {
                        declarations.push(CascadeDeclaration {
                            effect: CascadeEffect::from_property(property),
                            longhand: declared_longhand(&property.property_id()),
                            css: property
                                .to_css_string(important, Default::default())
                                .map_err(|error| {
                                    conversion_error(format!(
                                        "Cannot inspect CSS declaration: {error}"
                                    ))
                                })?,
                            important,
                        });
                    }
                }
                for selector in &style.selectors.0 {
                    let text = selector
                        .to_css_string(Default::default())
                        .map_err(|error| {
                            conversion_error(format!("Cannot inspect CSS selector: {error}"))
                        })?;
                    let name = {
                        let mut source = ParserInput::new(&text);
                        let mut parser = Parser::new(&mut source);
                        if parser.expect_delim('.').is_err() {
                            continue;
                        }
                        let name = parser.expect_ident_cloned().map_err(|error| {
                            conversion_error(format!("Cannot inspect Scroll name: {error:?}"))
                        })?;
                        name.to_string()
                    };
                    if names.contains(name.as_str()) {
                        output.push(CascadeRule {
                            class: name,
                            selector: text,
                            subject_attributes: subject_attributes(selector),
                            specificity: selector.specificity(),
                            line: style.loc.line + 1,
                            declarations: declarations.clone(),
                            placement,
                            layers: layers.to_vec(),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn push_css_escape(result: &mut String, value: char, followed_by_space: bool) {
    result.push_str(&format!("\\{:06x}", value as u32));
    if followed_by_space {
        // Spell decoding turns '_' into an escape terminator, preserving the next space.
        result.push('_');
    }
}

/// Protect CSS literals from Grimoire substitutions and implicit animation imports.
fn encode_css_fragment(
    fragment: &str,
    protect_dollars: bool,
    protect_animation_names: bool,
) -> Result<String, GrimoireCssError> {
    let mut dollars = HashSet::new();
    let mut strings = HashMap::new();
    let mut names = HashMap::new();
    let mut parser_input = ParserInput::new(fragment);
    collect_fragment_literals(
        &mut Parser::new(&mut parser_input),
        &mut dollars,
        &mut strings,
        &mut names,
        protect_animation_names,
    )
    .map_err(|error| conversion_error(format!("Invalid CSS fragment: {error:?}")))?;
    let mut result = String::with_capacity(fragment.len());
    let mut chars = fragment.char_indices().peekable();
    while let Some((offset, ch)) = chars.next() {
        if let Some((end, name, suffix)) = names.get(&offset) {
            for value in name.chars() {
                result.push_str(&format!("\\{:06x}", value as u32));
            }
            result.push_str(suffix);
            if suffix.is_empty() {
                // Even a six-digit escape would consume the following whitespace.
                result.push_str("/**/");
            }
            while chars.peek().is_some_and(|(position, _)| position < end) {
                chars.next();
            }
            continue;
        }
        if let Some((end, value)) = strings.get(&offset) {
            result.push(ch);
            let mut values = value.chars().peekable();
            while let Some(value) = values.next() {
                // Escape every word of a quoted name to prevent keyframe injection.
                if protect_animation_names {
                    result.push_str(&format!("\\{:06x}", value as u32));
                    continue;
                }
                match value {
                    ' ' => result.push('_'),
                    '_' => result.push_str("|_"),
                    // Escape '(' so string data cannot trigger Grimoire functions.
                    '$' | '(' => push_css_escape(&mut result, value, values.peek() == Some(&' ')),
                    value if value.is_control() || value.is_whitespace() => {
                        push_css_escape(&mut result, value, values.peek() == Some(&' '));
                    }
                    value if value == ch || value == '\\' => {
                        result.push('\\');
                        result.push(value);
                    }
                    value => result.push(value),
                }
            }
            result.push(ch);
            while chars.peek().is_some_and(|(position, _)| position < end) {
                chars.next();
            }
            continue;
        }
        match ch {
            '_' => result.push_str("|_"),
            '$' if protect_dollars && dollars.contains(&offset) => {
                // Preserve the delimiter while blocking ':$' arguments and '$name' variables.
                result.push_str("/**/$/**/");
            }
            '$' if protect_dollars => push_css_escape(
                &mut result,
                ch,
                chars
                    .peek()
                    .is_some_and(|(_, next)| is_css_whitespace(*next)),
            ),
            '\\' => match chars.next() {
                Some((_, '_')) => result.push_str("|_"),
                Some((_, '$')) if protect_dollars => push_css_escape(
                    &mut result,
                    '$',
                    chars
                        .peek()
                        .is_some_and(|(_, next)| is_css_whitespace(*next)),
                ),
                Some((_, next))
                    if next.is_whitespace() && !matches!(next, '\n' | '\r' | '\u{000c}') =>
                {
                    push_css_escape(
                        &mut result,
                        next,
                        chars
                            .peek()
                            .is_some_and(|(_, next)| is_css_whitespace(*next)),
                    );
                }
                Some((_, digit)) if digit.is_ascii_hexdigit() => {
                    result.push('\\');
                    result.push(digit);
                    for _ in 1..6 {
                        match chars.next_if(|(_, next)| next.is_ascii_hexdigit()) {
                            Some((_, digit)) => result.push(digit),
                            None => break,
                        }
                    }
                    // One whitespace ends the escape. It does not separate values.
                    if let Some((_, end)) = chars.next_if(|(_, next)| is_css_whitespace(*next)) {
                        if end == '\r' {
                            chars.next_if(|(_, next)| *next == '\n');
                        }
                        result.push('_');
                    }
                }
                Some((_, next)) => {
                    result.push('\\');
                    result.push(if is_css_whitespace(next) { '_' } else { next });
                }
                None => result.push('\\'),
            },
            ch if is_css_whitespace(ch) => {
                // CSS reads a run of whitespace, such as a line break with its indent, as one space.
                while chars
                    .next_if(|(_, next)| is_css_whitespace(*next))
                    .is_some()
                {}
                result.push('_');
            }
            ch if ch.is_whitespace() => push_css_escape(
                &mut result,
                ch,
                chars
                    .peek()
                    .is_some_and(|(_, next)| is_css_whitespace(*next)),
            ),
            ch => result.push(ch),
        }
    }
    Ok(result)
}

fn encode_area_prelude(prelude: &str) -> Result<String, GrimoireCssError> {
    let mut source = ParserInput::new(prelude);
    let mut input = Parser::new(&mut source);
    let mut normalized = String::new();
    let mut copied_until = 0;
    loop {
        let start = input.position().byte_index();
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token,
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => break,
            Err(error) => return Err(conversion_error(format!("Invalid area prelude: {error:?}"))),
        };
        if matches!(token, Token::WhiteSpace(_)) {
            let end = input.position().byte_index();
            let follows_escape_space = prelude[..start].ends_with(is_css_whitespace);
            if follows_escape_space || end - start > 1 {
                normalized.push_str(&prelude[copied_until..start]);
                if follows_escape_space {
                    // The preceding space belongs to an escape, not this whitespace token.
                    normalized.push_str("/**/");
                }
                normalized.push(' ');
                copied_until = end;
            }
        } else if matches!(
            token,
            Token::Function(_) | Token::ParenthesisBlock | Token::SquareBracketBlock
        ) {
            input
                .parse_nested_block(|nested| {
                    consume_rule_tokens(nested);
                    Ok::<_, ParseError<'_, ()>>(())
                })
                .map_err(|error| conversion_error(format!("Invalid area prelude: {error:?}")))?;
        }
    }
    let prelude = if copied_until == 0 {
        prelude
    } else {
        normalized.push_str(&prelude[copied_until..]);
        &normalized
    };
    let mut encoded = encode_css_fragment(prelude, false, false)?;
    if encoded.ends_with('_') && !encoded.ends_with("|_") {
        // An escape can retain a trailing space. Keep it separate from the area's '__'.
        encoded.push_str("/**/");
    }
    Ok(encoded)
}

fn collect_fragment_literals<'i, 't>(
    input: &mut Parser<'i, 't>,
    offsets: &mut HashSet<usize>,
    strings: &mut HashMap<usize, (usize, String)>,
    names: &mut HashMap<usize, (usize, String, &'static str)>,
    protect_animation_names: bool,
) -> Result<(), ParseError<'i, GrimoireCssError>> {
    loop {
        let start = input.position().byte_index();
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token,
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let string_value = match token {
            Token::QuotedString(value) => Some(value.to_string()),
            _ => None,
        };
        let protected_name = match token {
            // The size-function regex also matches names such as vendor-mfs(...).
            Token::Function(name)
                if name.ends_with("mfs") || name.ends_with("mrs") || name.starts_with("g-") =>
            {
                Some((name.to_string(), "("))
            }
            // Project animation names are unknown here, so protect all identifiers.
            Token::Ident(name) if protect_animation_names => Some((name.to_string(), "")),
            _ => None,
        };
        if matches!(token, Token::Delim('$')) {
            offsets.insert(start);
        }
        let nested = matches!(
            token,
            Token::Function(_)
                | Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock
        );
        if let Some((name, suffix)) = protected_name {
            names.insert(start, (input.position().byte_index(), name, suffix));
        }
        if nested {
            input.parse_nested_block(|nested| {
                collect_fragment_literals(nested, offsets, strings, names, protect_animation_names)
            })?;
        }
        if let Some(value) = string_value {
            strings.insert(start, (input.position().byte_index(), value));
        }
    }
}

fn validate_scroll_name(name: &str, generator: &CssGenerator<'_>) -> Result<(), GrimoireCssError> {
    // Match source discovery, which splits class attributes on Unicode whitespace.
    if !name.split_whitespace().eq([name]) {
        return Err(conversion_error(format!(
            "Unsupported Scroll name {name:?}: the Grimoire source scanner splits this name at whitespace; rename the source class before migration"
        )));
    }
    let invalid = || {
        conversion_error(format!(
            "Unsupported Scroll name '{name}': the engine cannot invoke it as a plain class; rename the source class before migration"
        ))
    };
    let scrolls = Some(HashMap::from([(
        name.to_string(),
        ScrollDefinition::default(),
    )]));
    let spell = Spell::new(name, &HashSet::new(), &scrolls, (0, name.len()), None)
        .map_err(|_| invalid())?
        .ok_or_else(invalid)?;
    if spell.component() != name || !spell.area().is_empty() || !spell.clause().is_empty() {
        return Err(invalid());
    }
    let (selector, _) = generator
        .generate_css_class_name(name, "")
        .map_err(|_| invalid())?;
    let mut input = ParserInput::new(&selector);
    let mut parser = Parser::new(&mut input);
    let selectors =
        SelectorList::parse_with_options(&mut parser, &LightningParserOptions::default())
            .map_err(|_| invalid())?;
    parser.expect_exhausted().map_err(|_| invalid())?;
    if selectors.0.len() != 1 {
        return Err(invalid());
    }
    let mut components = selectors.0[0].iter_raw_match_order();
    if !matches!(components.next(), Some(Component::Class(class)) if class.0.as_ref() == name)
        || components.next().is_some()
    {
        return Err(invalid());
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Parenthesis,
    Square,
    Curly,
}

type SortableMediaHeaders<'i> = HashMap<(u32, u32), &'i str>;

struct DraftFrame<'i> {
    name: &'i str,
    span: Range<usize>,
}

struct DraftFrames<'a, 'i> {
    css: &'i str,
    frames: &'a mut Vec<DraftFrame<'i>>,
}

fn validate_css_syntax<'i>(
    css: &'i str,
    draft: Option<DraftFrames<'_, 'i>>,
    source_path: Option<&Path>,
) -> Result<SortableMediaHeaders<'i>, GrimoireCssError> {
    let mut blocks = Vec::new();
    let mut chars = css.chars().peekable();
    let mut quote = None;
    let mut comment = false;

    while let Some(ch) = chars.next() {
        if comment {
            if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                comment = false;
            }
            continue;
        }
        if let Some(delimiter) = quote {
            match ch {
                '\\' => {
                    if chars.next() == Some('\r') && chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                }
                value if value == delimiter => quote = None,
                '\n' | '\r' => {
                    return Err(GrimoireCssError::InvalidInput(
                        "Malformed CSS contains an unterminated string".into(),
                    ));
                }
                _ => {}
            }
            continue;
        }

        match ch {
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                comment = true;
            }
            '\'' | '"' => quote = Some(ch),
            '\\' => {
                chars.next();
            }
            '(' => blocks.push(BlockKind::Parenthesis),
            '[' => blocks.push(BlockKind::Square),
            '{' => blocks.push(BlockKind::Curly),
            ')' => close_block(&mut blocks, BlockKind::Parenthesis)?,
            ']' => close_block(&mut blocks, BlockKind::Square)?,
            '}' => close_block(&mut blocks, BlockKind::Curly)?,
            _ => {}
        }
    }

    if comment {
        return Err(GrimoireCssError::InvalidInput(
            "Malformed CSS contains an unterminated comment".into(),
        ));
    } else if quote.is_some() {
        return Err(GrimoireCssError::InvalidInput(
            "Malformed CSS contains an unterminated string".into(),
        ));
    } else if !blocks.is_empty() {
        return Err(GrimoireCssError::InvalidInput(
            "Malformed CSS contains an unclosed block".into(),
        ));
    }

    // Validate at-rule grammar that the token-level checks below cannot enforce.
    LightningStyleSheet::parse(css, LightningParserOptions::default()).map_err(|error| {
        let message = match (source_path, error.loc.as_ref()) {
            (Some(path), Some(location)) => format!(
                "Malformed CSS: {} at {}:{}:{}",
                error.kind,
                path.display(),
                location.line + 1,
                location.column
            ),
            (Some(path), None) => format!("Malformed CSS: {} in {}", error.kind, path.display()),
            (None, _) => format!("Malformed CSS: {error}"),
        };
        GrimoireCssError::InvalidInput(message)
    })?;

    let mut input = ParserInput::new(css);
    let mut parser = Parser::new(&mut input);
    let mut headers = SortableMediaHeaders::new();
    validate_stylesheet_rules(&mut parser, Some(&mut headers), draft).map_err(|error| {
        GrimoireCssError::InvalidInput(format!(
            "Malformed CSS at line {}, column {}: {:?}",
            error.location.line, error.location.column, error.kind
        ))
    })?;
    Ok(headers)
}

struct SyntaxRuleParser<'a, 'i> {
    sortable_media_headers: Option<&'a mut SortableMediaHeaders<'i>>,
    draft: Option<DraftFrames<'a, 'i>>,
}

impl<'i> QualifiedRuleParser<'i> for SyntaxRuleParser<'_, 'i> {
    type Prelude = ();
    type QualifiedRule = ();
    type Error = ();

    fn parse_prelude<'t>(
        &mut self,
        input: &mut Parser<'i, 't>,
    ) -> Result<Self::Prelude, ParseError<'i, Self::Error>> {
        validate_selector_list(input)
    }

    fn parse_block<'t>(
        &mut self,
        _prelude: Self::Prelude,
        _start: &cssparser::ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<Self::QualifiedRule, ParseError<'i, Self::Error>> {
        validate_declaration_list(input)
    }
}

struct SyntaxDeclarationParser;

impl<'i> DeclarationParser<'i> for SyntaxDeclarationParser {
    type Declaration = ();
    type Error = ();

    fn parse_value<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
        _declaration_start: &cssparser::ParserState,
    ) -> Result<Self::Declaration, ParseError<'i, Self::Error>> {
        if validate_css_tokens(input)? || (name.starts_with("--") && name.len() > 2) {
            Ok(())
        } else {
            Err(input.new_custom_error(()))
        }
    }
}

impl<'i> AtRuleParser<'i> for SyntaxDeclarationParser {
    type Prelude = ();
    type AtRule = ();
    type Error = ();
}

impl<'i> QualifiedRuleParser<'i> for SyntaxDeclarationParser {
    type Prelude = ();
    type QualifiedRule = ();
    type Error = ();
}

impl<'i> RuleBodyItemParser<'i, (), ()> for SyntaxDeclarationParser {
    fn parse_declarations(&self) -> bool {
        true
    }

    fn parse_qualified(&self) -> bool {
        false
    }
}

struct SyntaxKeyframeParser;

impl<'i> QualifiedRuleParser<'i> for SyntaxKeyframeParser {
    type Prelude = ();
    type QualifiedRule = ();
    type Error = ();

    fn parse_prelude<'t>(
        &mut self,
        input: &mut Parser<'i, 't>,
    ) -> Result<Self::Prelude, ParseError<'i, Self::Error>> {
        if validate_css_tokens(input)? {
            Ok(())
        } else {
            Err(input.new_error(BasicParseErrorKind::QualifiedRuleInvalid))
        }
    }

    fn parse_block<'t>(
        &mut self,
        _prelude: Self::Prelude,
        _start: &cssparser::ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<Self::QualifiedRule, ParseError<'i, Self::Error>> {
        validate_declaration_list(input)
    }
}

impl<'i> AtRuleParser<'i> for SyntaxKeyframeParser {
    type Prelude = ();
    type AtRule = ();
    type Error = ();
}

fn validate_declaration_list<'i, 't>(input: &mut Parser<'i, 't>) -> Result<(), ParseError<'i, ()>> {
    let mut syntax = SyntaxDeclarationParser;
    for declaration in RuleBodyParser::new(input, &mut syntax) {
        declaration.map_err(|(error, _)| error)?;
    }
    Ok(())
}

impl<'i> AtRuleParser<'i> for SyntaxRuleParser<'_, 'i> {
    type Prelude = (CowRcStr<'i>, Option<&'i str>);
    type AtRule = ();
    type Error = ();

    fn parse_prelude<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
    ) -> Result<Self::Prelude, ParseError<'i, Self::Error>> {
        let start = input.position();
        let mut argument = None;
        if name.eq_ignore_ascii_case("media") {
            validate_media_query_list(input)?;
            if self.sortable_media_headers.is_some() {
                argument = literal_sortable_header(input.slice_from(start));
            }
        } else if self.draft.is_some() && name.eq_ignore_ascii_case("keyframes") {
            let animation = input.expect_ident_cloned()?;
            input.expect_exhausted()?;
            let spelling = input.slice_from(start).trim();
            if spelling != animation.as_ref() || !draft_animation_name(spelling) {
                return Err(input.new_custom_error(()));
            }
            argument = Some(spelling);
        } else {
            validate_css_tokens(input)?;
        }
        Ok((name, argument))
    }

    fn rule_without_block(
        &mut self,
        (name, _): Self::Prelude,
        _start: &cssparser::ParserState,
    ) -> Result<Self::AtRule, ()> {
        if name.eq_ignore_ascii_case("media") {
            Err(())
        } else {
            Ok(())
        }
    }

    fn parse_block<'t>(
        &mut self,
        (name, argument): Self::Prelude,
        start: &cssparser::ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<Self::AtRule, ParseError<'i, Self::Error>> {
        if name.eq_ignore_ascii_case("media") {
            if let (Some(headers), Some(header)) = (&mut self.sortable_media_headers, argument) {
                let loc = start.source_location();
                headers.insert((loc.line, loc.column), header);
            }
            validate_stylesheet_rules(input, None, None)
        } else if name.eq_ignore_ascii_case("keyframes")
            || name.eq_ignore_ascii_case("-webkit-keyframes")
        {
            let block = input.position().byte_index();
            validate_keyframe_rules(input)?;
            if let (Some(draft), Some(animation)) = (&mut self.draft, argument) {
                let start = start.position().byte_index();
                let end = input.position().byte_index();
                if !draft.css[start..block].starts_with("@keyframes")
                    || draft.css.as_bytes().get(end) != Some(&b'}')
                {
                    return Err(input.new_custom_error(()));
                }
                draft.frames.push(DraftFrame {
                    name: animation,
                    span: start..end + 1,
                });
            }
            Ok(())
        } else {
            validate_css_tokens(input).map(|_| ())
        }
    }
}

fn validate_stylesheet_rules<'i, 't>(
    parser: &mut Parser<'i, 't>,
    sortable_media_headers: Option<&mut SortableMediaHeaders<'i>>,
    draft: Option<DraftFrames<'_, 'i>>,
) -> Result<(), ParseError<'i, ()>> {
    let mut syntax = SyntaxRuleParser {
        sortable_media_headers,
        draft,
    };
    for rule in StyleSheetParser::new(parser, &mut syntax) {
        rule.map_err(|(error, _)| error)?;
    }
    Ok(())
}

// This restricted prelude roundtrips through area encoding byte for byte.
fn literal_sortable_header(text: &str) -> Option<&str> {
    let header = text.trim_matches(is_css_whitespace);
    if header == "screen" {
        return Some(header);
    }
    let value = header.strip_prefix("(max-width:")?.strip_suffix(')')?;
    let digits = value.trim_matches(' ').strip_suffix("px")?;
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())).then_some(header)
}

fn validate_keyframe_rules<'i, 't>(parser: &mut Parser<'i, 't>) -> Result<(), ParseError<'i, ()>> {
    let mut syntax = SyntaxKeyframeParser;
    for rule in StyleSheetParser::new(parser, &mut syntax) {
        rule.map_err(|(error, _)| error)?;
    }
    Ok(())
}

fn validate_selector_list<'i, 't>(input: &mut Parser<'i, 't>) -> Result<(), ParseError<'i, ()>> {
    let options = LightningParserOptions::default();
    let selectors = match SelectorList::parse_with_options(input, &options) {
        Ok(selectors) => selectors,
        Err(_) => return Err(input.new_error(BasicParseErrorKind::QualifiedRuleInvalid)),
    };
    if selectors.0.iter().any(selector_contains_nesting) {
        return Err(input.new_error(BasicParseErrorKind::QualifiedRuleInvalid));
    }
    input.expect_exhausted().map_err(Into::into)
}

fn selector_contains_nesting(selector: &Selector<'_>) -> bool {
    selector
        .iter_raw_match_order()
        .any(component_contains_nesting)
}

fn component_contains_nesting(component: &Component<'_>) -> bool {
    match component {
        Component::Nesting => true,
        Component::Negation(selectors)
        | Component::Where(selectors)
        | Component::Is(selectors)
        | Component::Has(selectors)
        | Component::Any(_, selectors) => selectors.iter().any(selector_contains_nesting),
        Component::Slotted(selector) => selector_contains_nesting(selector),
        Component::Host(Some(selector)) => selector_contains_nesting(selector),
        Component::NthOf(data) => data.selectors().iter().any(selector_contains_nesting),
        _ => false,
    }
}

fn validate_media_query_list<'i, 't>(input: &mut Parser<'i, 't>) -> Result<(), ParseError<'i, ()>> {
    let options = LightningParserOptions::default();
    let media = MediaList::parse(input, &options)
        .map_err(|_| input.new_error(BasicParseErrorKind::AtRuleBodyInvalid))?;
    if media.media_queries.is_empty() {
        return Err(input.new_error(BasicParseErrorKind::AtRuleBodyInvalid));
    }
    input.expect_exhausted().map_err(Into::into)
}

fn validate_css_tokens<'i, 't>(parser: &mut Parser<'i, 't>) -> Result<bool, ParseError<'i, ()>> {
    let mut meaningful = false;
    loop {
        let nested = match parser.next_including_whitespace_and_comments() {
            Ok(token) if token.is_parse_error() => return Err(parser.new_custom_error(())),
            Ok(token) => {
                meaningful |= !matches!(token, Token::WhiteSpace(_) | Token::Comment(_));
                matches!(
                    token,
                    Token::Function(_)
                        | Token::ParenthesisBlock
                        | Token::SquareBracketBlock
                        | Token::CurlyBracketBlock
                )
            }
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                return Ok(meaningful);
            }
            Err(error) => return Err(error.into()),
        };
        if nested {
            parser.parse_nested_block(|input| validate_css_tokens(input).map(|_| ()))?;
        }
    }
}

fn strip_source_comments(css: &str) -> Result<String, GrimoireCssError> {
    let mut input = ParserInput::new(css);
    let mut parser = Parser::new(&mut input);
    let mut ranges = Vec::new();
    collect_comment_ranges(&mut parser, &mut ranges).map_err(|error| {
        GrimoireCssError::InvalidInput(format!(
            "Malformed CSS at line {}, column {}: {:?}",
            error.location.line, error.location.column, error.kind
        ))
    })?;

    if ranges.is_empty() {
        return Ok(css.to_string());
    }

    let removed_bytes = ranges.iter().map(|(range, _)| range.len()).sum::<usize>();
    let mut cleaned = String::with_capacity(css.len().saturating_sub(removed_bytes));
    let mut cursor = 0;
    for (range, separator) in ranges {
        cleaned.push_str(&css[cursor..range.start]);
        if separator {
            cleaned.push_str("/**/");
        }
        cursor = range.end;
    }
    cleaned.push_str(&css[cursor..]);
    Ok(cleaned)
}

fn collect_comment_ranges<'i, 't>(
    parser: &mut Parser<'i, 't>,
    ranges: &mut Vec<(Range<usize>, bool)>,
) -> Result<(), ParseError<'i, ()>> {
    let mut previous = cssparser::TokenSerializationType::Nothing;
    let mut pending_comment = None;
    loop {
        let start = parser.position().byte_index();
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        if matches!(token, Token::Comment(_)) {
            pending_comment = Some(ranges.len());
            ranges.push((start..parser.position().byte_index(), false));
            continue;
        }
        if let Some(index) = pending_comment.take() {
            // Whitespace would change compound selectors into descendant selectors.
            ranges[index].1 = previous.needs_separator_when_before(token.serialization_type());
        }
        let nested = matches!(
            token,
            Token::Function(_)
                | Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock
        );
        previous = token.serialization_type();
        if nested {
            parser.parse_nested_block(|input| collect_comment_ranges(input, ranges))?;
            previous = Token::CloseParenthesis.serialization_type();
        }
    }
}

fn close_block(blocks: &mut Vec<BlockKind>, expected: BlockKind) -> Result<(), GrimoireCssError> {
    if blocks.pop() == Some(expected) {
        Ok(())
    } else {
        Err(GrimoireCssError::InvalidInput(
            "Malformed CSS contains an unmatched closing delimiter".into(),
        ))
    }
}

struct TransmuteRuleParser {
    /// The media query of the enclosing `@media` rules.
    area: Option<String>,
    /// The text of the other enclosing at-rules, outer first.
    at_rules: Vec<String>,
}

/// At-rules that a spell can write with the same meaning.
const TRANSMUTED_AT_RULES: [&str; 3] = ["container", "supports", "layer"];

fn conversion_error(message: impl Into<String>) -> GrimoireCssError {
    GrimoireCssError::InvalidInput(message.into())
}

fn consume_rule_tokens(input: &mut Parser<'_, '_>) {
    while input.next_including_whitespace_and_comments().is_ok() {}
}

impl<'i> QualifiedRuleParser<'i> for TransmuteRuleParser {
    type Prelude = Vec<(String, String)>;
    type QualifiedRule = TransmutedMap;
    type Error = GrimoireCssError;

    fn parse_prelude<'t>(
        &mut self,
        input: &mut Parser<'i, 't>,
    ) -> Result<Self::Prelude, ParseError<'i, Self::Error>> {
        input.parse_comma_separated(|selector| {
            selector.expect_delim('.').map_err(|_| {
                selector.new_custom_error(conversion_error(
                    "Unsupported selector: migration requires a leading class selector",
                ))
            })?;
            let name = selector.expect_ident_cloned()?.to_string();
            let start = selector.position();
            consume_rule_tokens(selector);
            let suffix = trim_css_fragment_end(selector.slice_from(start))
                .map_err(|error| selector.new_custom_error(error))?
                .to_string();
            Ok((name, suffix))
        })
    }

    fn parse_block<'t>(
        &mut self,
        selectors: Self::Prelude,
        _start: &cssparser::ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<Self::QualifiedRule, ParseError<'i, Self::Error>> {
        let mut declarations = IndexSet::new();
        for item in RuleBodyParser::new(input, &mut TransmuteDeclarationParser) {
            insert_last(&mut declarations, item.map_err(|(error, _)| error)?);
        }
        let mut result = TransmutedMap::new();
        for (name, suffix) in selectors {
            let mut prefix = String::new();
            if let Some(area) = &self.area {
                // Mark literal media types that would otherwise read as a named Grimoire
                // breakpoint or be rejected as an unknown area.
                if crate::core::spell::built_in_area_width(area).is_some()
                    || Spell::unknown_area_word(area).is_some()
                {
                    prefix.push_str("/**/");
                }
                prefix.push_str(
                    &encode_area_prelude(area).map_err(|error| input.new_custom_error(error))?,
                );
                prefix.push_str("__");
            }
            for at_rule in &self.at_rules {
                prefix.push_str(
                    &encode_area_prelude(at_rule).map_err(|error| input.new_custom_error(error))?,
                );
                prefix.push_str("__");
            }
            if !suffix.is_empty() {
                prefix.push('{');
                prefix.push_str(
                    &encode_css_fragment(&suffix, false, false)
                        .map_err(|error| input.new_custom_error(error))?,
                );
                prefix.push('}');
            }
            let spells = result.entry(name).or_default();
            for declaration in &declarations {
                insert_last(spells, format!("{prefix}{declaration}"));
            }
        }
        Ok(result)
    }
}

struct TransmuteDeclarationParser;

impl<'i> DeclarationParser<'i> for TransmuteDeclarationParser {
    type Declaration = String;
    type Error = GrimoireCssError;

    fn parse_value<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
        _declaration_start: &cssparser::ParserState,
    ) -> Result<Self::Declaration, ParseError<'i, Self::Error>> {
        let start = input.position();
        consume_rule_tokens(input);
        let value = trim_css_fragment_end(input.slice_from(start))
            .map_err(|error| input.new_custom_error(error))?
            .trim_start_matches(is_css_whitespace);
        let name = if name.starts_with("--") {
            name.to_string()
        } else {
            name.to_ascii_lowercase()
        };
        if name == "g-anim" || !Spell::is_known_property(&name) {
            return Err(input.new_custom_error(conversion_error(format!(
                "CSS property '{name}' is not a property that a spell can use; keep the original CSS in shared.styles"
            ))));
        }
        if name.starts_with("--") {
            let token = format!("{name}:initial");
            let preserves_name = Spell::new(&token, &HashSet::new(), &None, (0, token.len()), None)
                .ok()
                .flatten()
                .is_some_and(|spell| {
                    spell.component() == name
                        && spell.area().is_empty()
                        && spell.clause().is_empty()
                });
            if !preserves_name {
                return Err(input.new_custom_error(conversion_error(format!(
                    "Unsupported custom property name {name:?}: the Grimoire Spell parser cannot preserve this name; keep the original CSS in shared.styles"
                ))));
            }
        }
        let protect_animation_names = matches!(name.as_str(), "animation" | "animation-name");
        Ok(format!(
            "{name}:{}",
            encode_css_fragment(value, true, protect_animation_names)
                .map_err(|error| input.new_custom_error(error))?
        ))
    }
}

impl<'i> AtRuleParser<'i> for TransmuteDeclarationParser {
    type Prelude = ();
    type AtRule = String;
    type Error = GrimoireCssError;
}
impl<'i> QualifiedRuleParser<'i> for TransmuteDeclarationParser {
    type Prelude = ();
    type QualifiedRule = String;
    type Error = GrimoireCssError;
}
impl<'i> RuleBodyItemParser<'i, String, GrimoireCssError> for TransmuteDeclarationParser {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        false
    }
}

impl<'i> AtRuleParser<'i> for TransmuteRuleParser {
    /// The media query, or the text of another at-rule.
    type Prelude = (Option<String>, Option<String>);
    type AtRule = TransmutedMap;
    type Error = GrimoireCssError;

    fn parse_prelude<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
    ) -> Result<Self::Prelude, ParseError<'i, Self::Error>> {
        let lower = name.to_ascii_lowercase();
        let is_media = lower == "media";
        if !is_media && !TRANSMUTED_AT_RULES.contains(&lower.as_str()) {
            return Err(input.new_custom_error(conversion_error(format!(
                "Unsupported CSS at-rule '@{name}'; no partial migration was produced"
            ))));
        }
        let start = input.position();
        consume_rule_tokens(input);
        let text = trim_css_fragment_end(input.slice_from(start))
            .map_err(|error| input.new_custom_error(error))?
            .trim_start_matches(is_css_whitespace);
        if !is_media {
            return Ok((self.area.clone(), Some(format!("@{lower} {text}"))));
        }
        let area = match &self.area {
            None => text.to_string(),
            Some(parent) => intersect_media_queries(parent, text)
                .map_err(|error| input.new_custom_error(error))?,
        };
        Ok((Some(area), None))
    }

    fn parse_block<'t>(
        &mut self,
        (area, at_rule): Self::Prelude,
        _start: &cssparser::ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<Self::AtRule, ParseError<'i, Self::Error>> {
        let mut at_rules = self.at_rules.clone();
        at_rules.extend(at_rule);
        collect_transmuted_rules(input, area, at_rules)
    }
}

fn intersect_media_queries(parent: &str, child: &str) -> Result<String, GrimoireCssError> {
    let options = LightningParserOptions::default();
    let mut parent_input = ParserInput::new(parent);
    let mut child_input = ParserInput::new(child);
    let parent = MediaList::parse(&mut Parser::new(&mut parent_input), &options)
        .map_err(|error| conversion_error(format!("Invalid parent media query: {error:?}")))?;
    let child = MediaList::parse(&mut Parser::new(&mut child_input), &options)
        .map_err(|error| conversion_error(format!("Invalid nested media query: {error:?}")))?;
    // Media lists are disjunctions: intersect every pair of queries.
    let mut queries = Vec::new();
    for outer in &parent.media_queries {
        for inner in &child.media_queries {
            let mut combined = outer.clone();
            combined.and(inner).map_err(|_| conversion_error(
                "Unsupported intersection of nested media queries; no partial migration was produced"
            ))?;
            queries.push(combined);
        }
    }
    MediaList {
        media_queries: queries,
    }
    .to_css_string(Default::default())
    .map_err(|error| conversion_error(format!("Cannot serialize media query: {error}")))
}

fn collect_transmuted_rules<'i, 't>(
    input: &mut Parser<'i, 't>,
    area: Option<String>,
    at_rules: Vec<String>,
) -> Result<TransmutedMap, ParseError<'i, GrimoireCssError>> {
    let mut result = TransmutedMap::new();
    for rule in StyleSheetParser::new(input, &mut TransmuteRuleParser { area, at_rules }) {
        merge_maps(&mut result, rule.map_err(|(error, _)| error)?);
    }
    Ok(result)
}

fn process_css_into_raw_spells(css_input: &str) -> Result<TransmutedMap, GrimoireCssError> {
    let mut input = ParserInput::new(css_input);
    collect_transmuted_rules(&mut Parser::new(&mut input), None, Vec::new()).map_err(|error| {
        match error.kind {
            cssparser::ParseErrorKind::Custom(error) => error,
            _ => conversion_error(format!("Cannot migrate CSS: {error:?}")),
        }
    })
}

/// Transmutes CSS files matched below an explicit project root.
pub fn transmute_paths(
    root: &Path,
    patterns: &[String],
    options: TransmuteOptions,
) -> Result<Transmutation, GrimoireCssError> {
    if patterns.is_empty() {
        return Err(GrimoireCssError::InvalidInput(
            "No CSS file patterns provided.".into(),
        ));
    }

    let expanded_paths = expand_file_paths(root, patterns)?;
    if expanded_paths.is_empty() {
        return Err(GrimoireCssError::InvalidPath(
            "No files found matching the provided patterns.".into(),
        ));
    }

    let all_css_string = read_and_clean_files(&expanded_paths)?;
    transmute_css(&all_css_string, options)
}

pub(crate) fn draft_animation_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

pub(crate) struct DraftAnimation<'a> {
    pub name: &'a str,
    pub css: &'a str,
}

pub(crate) struct DraftTransmutation<'a> {
    pub scrolls: Transmutation,
    pub animations: Vec<DraftAnimation<'a>>,
}

pub(crate) fn transmute_draft<'a>(
    css: &'a str,
    path: &Path,
) -> Result<DraftTransmutation<'a>, GrimoireCssError> {
    validate_file_urls(css, path)?;
    let mut frames = Vec::new();
    let headers = validate_css_syntax(
        css,
        Some(DraftFrames {
            css,
            frames: &mut frames,
        }),
        Some(path),
    )?;
    let options = TransmuteOptions::default();
    if frames.is_empty() {
        return Ok(DraftTransmutation {
            scrolls: transmute_validated(css, options, &headers)?,
            animations: Vec::new(),
        });
    }

    let mut names = HashSet::new();
    let mut animations = Vec::with_capacity(frames.len());
    let mut styles = String::with_capacity(css.len());
    let mut offset = 0;
    for frame in frames {
        if !names.insert(frame.name.to_ascii_lowercase()) {
            return Err(conversion_error(format!(
                "Duplicate animation filename: {}",
                frame.name
            )));
        }
        styles.push_str(&css[offset..frame.span.start]);
        offset = frame.span.end;
        animations.push(DraftAnimation {
            name: frame.name,
            css: &css[frame.span],
        });
    }
    styles.push_str(&css[offset..]);
    Ok(DraftTransmutation {
        scrolls: transmute_css(&styles, options)?,
        animations,
    })
}

/// Transmutes inline CSS without filesystem access.
pub fn transmute_css(
    css_content: &str,
    options: TransmuteOptions,
) -> Result<Transmutation, GrimoireCssError> {
    let sortable_media_headers = validate_css_syntax(css_content, None, None)?;
    transmute_validated(css_content, options, &sortable_media_headers)
}

fn transmute_validated(
    css_content: &str,
    options: TransmuteOptions,
    sortable_media_headers: &SortableMediaHeaders<'_>,
) -> Result<Transmutation, GrimoireCssError> {
    let css_without_comments = strip_source_comments(css_content)?;
    let processed_css = process_css_into_raw_spells(&css_without_comments)?;

    if processed_css.is_empty() {
        return Err(GrimoireCssError::InvalidInput(
            "There is nothing to transmute.".into(),
        ));
    }

    let mut transmuted = Transmutation {
        scrolls: Vec::with_capacity(processed_css.len()),
    };
    let animations: HashMap<String, String> = HashMap::new();
    let generator = CssGenerator::new(&None, &animations)?;

    for (name, spells) in processed_css {
        if !name.is_empty() && !spells.is_empty() {
            validate_scroll_name(&name, &generator)?;
            let spells = spells.into_iter().collect::<Vec<_>>();
            let oneliner = if options.with_oneliner {
                Some(spells.join(" "))
            } else {
                None
            };

            transmuted.scrolls.push(TransmutedScroll {
                name,
                spells,
                oneliner,
            });
        }
    }

    if transmuted.scrolls.is_empty() {
        return Err(GrimoireCssError::InvalidInput(
            "There is nothing to transmute.".into(),
        ));
    }

    transmuted.validate_component_scroll_conflicts(&HashSet::new())?;
    validate_scroll_cascade(css_content, &transmuted, sortable_media_headers)?;
    Ok(transmuted)
}

fn expand_file_paths(cwd: &Path, patterns: &[String]) -> Result<Vec<PathBuf>, GrimoireCssError> {
    let mut paths = Vec::with_capacity(patterns.len() * 4);
    let canonical_root = fs::canonicalize(cwd).map_err(GrimoireCssError::Io)?;

    for pattern in patterns {
        let input = Path::new(pattern);
        if pattern.is_empty()
            || input.is_absolute()
            || input.components().any(|component| {
                matches!(
                    component,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(GrimoireCssError::InvalidPath(format!(
                "CSS paths must stay below the explicit root: {pattern}"
            )));
        }
        let mut absolute_pattern = crate::core::input_paths::literal_pattern(&canonical_root);
        if !absolute_pattern.ends_with(std::path::MAIN_SEPARATOR) {
            absolute_pattern.push(std::path::MAIN_SEPARATOR);
        }
        absolute_pattern.push_str(pattern);

        for entry_result in glob(&absolute_pattern)
            .map_err(|e| GrimoireCssError::GlobPatternError(e.msg.to_string()))?
        {
            match entry_result {
                Ok(path) if path.is_file() => {
                    let canonical = fs::canonicalize(&path).map_err(GrimoireCssError::Io)?;
                    if !canonical.starts_with(&canonical_root) {
                        return Err(GrimoireCssError::InvalidPath(format!(
                            "CSS path escapes the explicit root: {}",
                            path.display()
                        )));
                    }
                    paths.push(canonical);
                }
                Ok(_) => {}
                Err(e) => return Err(GrimoireCssError::InvalidPath(e.to_string())),
            }
        }
    }

    paths.sort();
    paths.dedup();

    if paths.len() < paths.capacity() / 2 {
        paths.shrink_to_fit();
    }

    Ok(paths)
}
