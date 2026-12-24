//! Escape spell names for selectors, expand configured values and wrap rules in their media queries.

use crate::core::animations::ANIMATIONS;
use crate::core::component::get_css_property;
use crate::core::css_tokens::{CssTokens, NO_CSS_TOKENS};
use crate::core::spell::Spell;
use crate::core::unitless_length::{unitless_length, unitless_length_error};
use crate::core::variable_reference::{Declared, substitute_variables};
use crate::core::{GrimoireCssError, source_file::SourceText};
use std::sync::Arc;

use super::color_functions;

use color_functions::resolve_color_functions;
use once_cell::sync::OnceCell;
use regex::Regex;
use std::collections::HashMap;
use std::collections::HashSet;

type GeneratedCSS = (String, (String, String), Option<String>);

type MRSRes = (String, [(String, String); 2]);

/// The two actual ownership forms supplied by memory and filesystem configs.
/// Lookup borrows CSS; neither form creates a retained text copy.
pub enum AnimationDefinitions<'a> {
    Memory(&'a HashMap<String, String>),
    Captured(&'a HashMap<String, Arc<SourceText>>),
}

impl<'a> From<&'a HashMap<String, String>> for AnimationDefinitions<'a> {
    fn from(values: &'a HashMap<String, String>) -> Self {
        Self::Memory(values)
    }
}

impl<'a> From<&'a HashMap<String, Arc<SourceText>>> for AnimationDefinitions<'a> {
    fn from(values: &'a HashMap<String, Arc<SourceText>>) -> Self {
        Self::Captured(values)
    }
}

impl AnimationDefinitions<'_> {
    fn get(&self, name: &str) -> Option<&str> {
        match self {
            Self::Memory(values) => values.get(name).map(String::as_str),
            Self::Captured(values) => values.get(name).map(|text| text.as_str()),
        }
    }
}

// Patterns are process constants. Share their compiled programs, but clone into
// each generator so concurrent builds retain independent regex search scratch.
static BASE_CSS_REGEX: OnceCell<Regex> = OnceCell::new();
static MRS_REGEX: OnceCell<Regex> = OnceCell::new();
static UNIT_REGEX: OnceCell<Regex> = OnceCell::new();
static ANIMATION_BLOCK_REGEX: OnceCell<Regex> = OnceCell::new();

/// Core CSS generator that transforms spells into valid CSS.
pub struct CssGenerator<'a> {
    variables: &'a Option<Vec<(String, String)>>,
    /// The tokens that the project declares in CSS.
    css_tokens: &'a CssTokens,
    custom_animations: AnimationDefinitions<'a>,
    base_css_regex: OnceCell<Regex>,
    mrs_regex: OnceCell<Regex>,
    unit_regex: OnceCell<Regex>,
    animation_block_regex: OnceCell<Regex>,
}

#[derive(Debug)]
struct CalculationInfo {
    calculated: String,
    media_queries: Option<[(String, String); 2]>,
}

#[derive(Debug)]
struct Media {
    size: String,
    value: Vec<String>,
}

impl<'a> CssGenerator<'a> {
    pub fn new(
        variables: &'a Option<Vec<(String, String)>>,
        custom_animations: impl Into<AnimationDefinitions<'a>>,
    ) -> Result<Self, GrimoireCssError> {
        Ok(Self {
            variables,
            css_tokens: &NO_CSS_TOKENS,
            custom_animations: custom_animations.into(),
            base_css_regex: OnceCell::new(),
            mrs_regex: OnceCell::new(),
            unit_regex: OnceCell::new(),
            animation_block_regex: OnceCell::new(),
        })
    }

    /// Attach the original spell span and source to generation errors.
    fn create_compile_error(&self, spell: &Spell, error: GrimoireCssError) -> GrimoireCssError {
        if let GrimoireCssError::InvalidSpellFormat { message, help, .. } = error {
            return GrimoireCssError::InvalidSpellFormat {
                message,
                span: spell.span,
                label: "Error in this spell".to_string(),
                help,
                source_file: spell.source.clone(),
            };
        }

        if let GrimoireCssError::CompileError {
            message,
            label,
            help,
            ..
        } = error
        {
            return GrimoireCssError::CompileError {
                message,
                span: spell.span,
                label,
                help,
                source_file: spell.source.clone(),
            };
        }

        if let GrimoireCssError::InvalidInput(msg) = &error
            && msg.starts_with("Unknown animation")
        {
            return GrimoireCssError::CompileError {
                message: format!("Invalid input: {msg}"),
                span: spell.span,
                label: "Error in this spell".to_string(),
                help: Some(
                    "The animation name is not known.\n\
\
Fix options:\n\
- Use a built-in animation name supported by Grimoire CSS\n\
- Or put @keyframes <name> in grimoire/animations/<name>.css\n"
                        .to_string(),
                ),
                source_file: spell.source.clone(),
            };
        }

        let message = error.to_string();

        GrimoireCssError::CompileError {
            message,
            span: spell.span,
            label: "Error in this spell".to_string(),
            help: None,
            source_file: spell.source.clone(),
        }
    }

    /// Sets the tokens that the project declares in CSS.
    pub(crate) fn with_css_tokens(mut self, css_tokens: &'a CssTokens) -> Self {
        self.css_tokens = css_tokens;
        self
    }

    /// What a `$name` of a spell can read: the config variables and the CSS tokens.
    pub(crate) fn declared(&self) -> Declared<'a> {
        Declared {
            variables: self.variables.as_deref().unwrap_or_default(),
            css: self.css_tokens,
        }
    }

    pub fn generate_css(&self, spell: &Spell) -> Result<Option<GeneratedCSS>, GrimoireCssError> {
        self.generate_css_with_selector(spell, None)
    }

    pub(crate) fn generate_css_with_selector(
        &self,
        spell: &Spell,
        selector: Option<String>,
    ) -> Result<Option<GeneratedCSS>, GrimoireCssError> {
        let css_class_name = if let Some(selector) = selector {
            // A composed selector already has the real invocation class. Retain
            // authored diagnostics without constructing a discarded leaf class.
            if spell.raw_spell.contains(' ') || spell.raw_spell.is_empty() {
                self.escape_css_class_name(&spell.raw_spell)
                    .map_err(|e| self.create_compile_error(spell, e))?;
            }
            self.validate_clause(&spell.raw_spell, spell.clause())
                .map_err(|e| {
                    spell.with_clause_reference_note(self.create_compile_error(spell, e))
                })?;
            (selector, String::new())
        } else {
            self.generate_css_class_name(&spell.raw_spell, spell.clause())
                .map_err(|e| {
                    spell.with_clause_reference_note(self.create_compile_error(spell, e))
                })?
        };

        let component_str = spell.component();

        // match component and get css property
        let custom_property = component_str.replace("|_", "_");
        let css_property: Option<&str> = if component_str.starts_with("--") {
            // css custom properties support; `--my|_name` is `--my_name`
            Some(&custom_property)
        } else {
            // A name that is not in the table is written as it is.
            Some(get_css_property(component_str).unwrap_or(component_str))
        };

        match css_property {
            Some(css_property) => {
                // adapt target
                let adapted_target = self
                    .adapt_targets(spell.component_target(), component_str.starts_with("--"))
                    .map_err(|e| self.create_compile_error(spell, e))?;
                // generate base css without any media queries (except for the mrs function)
                let (base_css, additional_css) = self
                    .generate_base_and_additional_css(
                        &adapted_target,
                        &css_class_name.0,
                        css_property,
                    )
                    .map_err(|e| self.create_compile_error(spell, e))?;

                if !spell.area().is_empty() {
                    return Ok(Some((
                        self.wrap_base_css_with_media_query(spell.area(), &base_css),
                        css_class_name,
                        additional_css,
                    )));
                }

                Ok(Some((base_css, css_class_name, additional_css)))
            }
            None => Ok(None),
        }
    }

    /// Nest area conditions from left to right, with the first condition outermost.
    pub fn wrap_base_css_with_media_query(&self, area: &str, base_css: &str) -> String {
        // The first part of a chain is the outer rule.
        crate::core::spell::Spell::area_parts(area)
            .into_iter()
            .rev()
            .fold(base_css.to_string(), |css, part| {
                if let Some(width) = crate::core::spell::built_in_area_width(part) {
                    return self.wrap_size_area(width, &css);
                }
                // An area that starts with '@' is the text of an at-rule.
                if part.starts_with('@') {
                    return format!("{}{{{css}}}", crate::core::spell::Spell::spaces(part));
                }
                format!(
                    "@media {}{{{css}}}",
                    crate::core::spell::Spell::spaces(part)
                )
            })
    }

    fn wrap_size_area(&self, area: &str, base_css: &str) -> String {
        format!("@media (min-width: {area}){{{base_css}}}")
    }

    pub fn generate_css_class_name(
        &self,
        raw_spell: &str,
        raw_clause: &str,
    ) -> Result<(String, String), GrimoireCssError> {
        let clause = self.validate_clause(raw_spell, raw_clause)?;
        let base = format!(".{}", self.escape_css_class_name(raw_spell)?);
        if clause.is_empty() {
            return Ok((base.clone(), base));
        }
        // Each part of a list gets the class: `{:hover,:focus}` is `.c:hover,.c:focus`.
        let selector = crate::core::spell::Spell::top_level_parts(&clause)
            .into_iter()
            .map(|part| Self::attach_class_to_clause(part, &base))
            .collect::<Vec<_>>()
            .join(",");
        Ok((selector, base))
    }

    fn validate_clause(
        &self,
        raw_spell: &str,
        raw_clause: &str,
    ) -> Result<String, GrimoireCssError> {
        // `{:hover_._x}`: '_' is a space, so the class name after '.' is missing.
        if let Some(fixed) = Self::clause_without_space_after_dot(raw_clause) {
            let correct = raw_spell.replacen(raw_clause, &fixed, 1);
            return Err(GrimoireCssError::CompileError {
                message: format!(
                    "The clause '{{{raw_clause}}}' has '._'. '_' is a space, so the class name after '.' is missing."
                ),
                span: (0, 0),
                label: "Error in this spell".to_string(),
                help: Some(format!(
                    "Write the class name directly after '.'.\nCorrect: {correct}"
                )),
                source_file: None,
            });
        }
        let clause = crate::core::spell::Spell::spaces(raw_clause);
        // A pseudo-class written without ':' (`{has(...)}`, `{_hover_>_div}`) would be read
        // as part of the class name or as a descendant type selector and match nothing.
        if let Some((name, colons)) = Self::pseudo_without_colon(&clause) {
            let rest = raw_clause.trim_start_matches('_');
            return Err(GrimoireCssError::CompileError {
                message: format!(
                    "The clause '{{{raw_clause}}}' has the pseudo-class '{name}' without '{colons}'. The selector matches nothing."
                ),
                span: (0, 0),
                label: "Error in this spell".to_string(),
                help: Some(format!(
                    "Correct: {{{colons}{rest}}}\nThe clause comes right after the class. \
{{:hover_>_div}} styles a child div when the element is hovered. {{:checked_~_span}} styles a span after \
a checked input.\n\nSpell: '{raw_spell}'"
                )),
                source_file: None,
            });
        }
        Ok(clause)
    }

    fn attach_class_to_clause(part: &str, base: &str) -> String {
        if !part.contains('&') {
            return format!("{base}{part}");
        }
        let mut positions = crate::core::spell::Spell::nesting_selector_offsets(part).peekable();
        if positions.peek().is_none() {
            return format!("{base}{part}");
        }
        let mut out = String::with_capacity(base.len() + part.len());
        let mut start = 0;
        for offset in positions {
            out.push_str(&part[start..offset]);
            out.push_str(base);
            start = offset + 1;
        }
        out.push_str(&part[start..]);
        out.truncate(out.trim_end().len());
        let leading_whitespace = out.len() - out.trim_start().len();
        out.drain(..leading_whitespace);
        out
    }

    /// A pseudo-class or pseudo-element name at the start of focus text written without
    /// colons, either right after the class or as the first descendant type selector.
    /// None of these names is an HTML element, so `{_p}` or `{_div}` are not affected.
    fn pseudo_without_colon(clause: &str) -> Option<(&str, &'static str)> {
        let start = clause.trim_start_matches(' ');
        let name_end = start
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(start.len());
        let name = &start[..name_end];
        let colons = match name.to_ascii_lowercase().as_str() {
            "active" | "any-link" | "checked" | "default" | "defined" | "disabled" | "empty"
            | "enabled" | "first-child" | "first-of-type" | "focus" | "focus-visible"
            | "focus-within" | "has" | "hover" | "in-range" | "indeterminate" | "invalid"
            | "is" | "last-child" | "last-of-type" | "not" | "nth-child" | "nth-last-child"
            | "nth-last-of-type" | "nth-of-type" | "only-child" | "only-of-type" | "optional"
            | "out-of-range" | "placeholder-shown" | "read-only" | "read-write" | "required"
            | "target" | "valid" | "visited" | "where" => ":",
            "after" | "before" | "marker" | "placeholder" | "selection" => "::",
            _ => return None,
        };
        Some((name, colons))
    }

    /// The focus without each '_' directly after a '.', when it has one outside quotes and `[...]`.
    fn clause_without_space_after_dot(clause: &str) -> Option<String> {
        let (mut brackets, mut quote, mut escaped) = (0usize, None, false);
        let mut fixed = String::with_capacity(clause.len());
        let (mut after_dot, mut found) = (false, false);
        for c in clause.chars() {
            if after_dot && c == '_' {
                found = true;
                continue;
            }
            after_dot = false;
            fixed.push(c);
            if escaped {
                escaped = false;
            } else if let Some(end) = quote {
                if c == '\\' {
                    escaped = true;
                } else if c == end {
                    quote = None;
                }
            } else {
                match c {
                    '\\' => escaped = true,
                    '\'' | '"' => quote = Some(c),
                    '[' => brackets += 1,
                    ']' => brackets = brackets.saturating_sub(1),
                    '.' if brackets == 0 => after_dot = true,
                    _ => {}
                }
            }
        }
        found.then_some(fixed)
    }

    /// Escape the original class token for use in a CSS selector.
    fn escape_css_class_name(&self, class_name: &str) -> Result<String, GrimoireCssError> {
        let mut escaped = String::with_capacity(class_name.len() + 3);
        let leading_hyphen = class_name.starts_with('-');
        for (index, c) in class_name.chars().enumerate() {
            match c {
                // An identifier cannot start with a digit, or with '-' then a digit
                // (e.g. the documented `2xl__` area); escape it as a code point, like CSS.escape.
                '0'..='9' if index == 0 || (index == 1 && leading_hyphen) => {
                    escaped.push_str(&format!("\\{:x} ", c as u32));
                }
                '-' if class_name.len() == 1 => escaped.push_str("\\-"),
                '!' | '"' | '#' | '$' | '%' | '&' | '\'' | '(' | ')' | '*' | '+' | ',' | '.'
                | '/' | ':' | ';' | '<' | '=' | '>' | '?' | '@' | '[' | '\\' | ']' | '^' | '_'
                | '`' | '{' | '|' | '}' | '~' => {
                    escaped.push('\\');
                    escaped.push(c);
                }
                ' ' => {
                    // IMPORTANT:
                    // - In HTML attributes, spaces are class separators, not part of a single class token.
                    // - If a user tries to encode a value that contains spaces (e.g. calc(100vh - 50px)),
                    //   the correct Grimoire convention is to use underscores instead: calc(100vh_-_50px).
                    //
                    // We intentionally return a "context-carrying" error variant here. The outer layer
                    // (generate_css/create_compile_error) will attach the actual source and span.
                    return Err(GrimoireCssError::CompileError {
                        message: "A spell cannot contain a space.".to_string(),
                        span: (0, 0),
                        label: "Error in this spell".to_string(),
                        help: Some(format!(
                            "In a class attribute, a space separates spells. Write '_' for each space in a value:\n\
height:calc(100vh_-_50px)\n\n\
Spell: '{class_name}'"
                        )),
                        source_file: None,
                    });
                }
                _ => escaped.push(c),
            }
        }

        if escaped.is_empty() {
            return Err(GrimoireCssError::CompileError {
                message: format!("Empty spell: '{class_name}'"),
                span: (0, 0),
                label: "Error in this spell".to_string(),
                help: Some(
                    "Remove the empty spell. Look for extra spaces or broken spells in the class attribute."
                        .to_string(),
                ),
                source_file: None,
            });
        }

        Ok(escaped)
    }

    /// Substitute declared variables using the rules for the target property.
    fn adapt_targets(
        &self,
        target: &str,
        custom_property: bool,
    ) -> Result<String, GrimoireCssError> {
        substitute_variables(target, self.declared(), custom_property)
    }

    /// Keep keyframes separate so callers can share them across generated rules.
    fn generate_base_and_additional_css(
        &self,
        adapted_target: &str,
        css_class_name: &str,
        property: &str,
    ) -> Result<(String, Option<String>), GrimoireCssError> {
        match property {
            "g-anim" => self.handle_g_anim(adapted_target, css_class_name),
            "animation" | "anim" => self.handle_animation(adapted_target, css_class_name),
            "animation-name" | "anim-n" => {
                self.handle_animation_name(adapted_target, css_class_name)
            }
            _ => {
                let resolved = resolve_color_functions(adapted_target)?;
                let value = resolved.as_deref().unwrap_or(adapted_target);
                // The optimizer would turn this invalid length into pixels.
                if let Some(number) = unitless_length(property, value) {
                    return Err(unitless_length_error(property, value, number));
                }
                self.handle_generic_css(value, css_class_name, property)
            }
        }
    }

    /// Replace the animation placeholder with the selector, retaining the keyframes separately.
    fn handle_g_anim(
        &self,
        adapted_target: &str,
        css_class_name: &str,
    ) -> Result<(String, Option<String>), GrimoireCssError> {
        if let Some(animation) = self.animation_definition(adapted_target) {
            let (keyframes, class) =
                self.get_keyframe_class_from_animation(animation, adapted_target)?;
            let base_css = class.replace(".GRIMOIRE_CSS_ANIMATION", css_class_name);
            return Ok((base_css, Some(keyframes)));
        }

        Err(GrimoireCssError::InvalidInput(format!(
            "Unknown animation: {}",
            adapted_target
        )))
    }

    fn handle_animation(
        &self,
        adapted_target: &str,
        css_class_name: &str,
    ) -> Result<(String, Option<String>), GrimoireCssError> {
        let additional_css = self.get_additional_css(adapted_target)?;
        let base_css = format!("{css_class_name}{{animation:{adapted_target};}}");
        Ok((base_css, additional_css))
    }

    fn handle_animation_name(
        &self,
        adapted_target: &str,
        css_class_name: &str,
    ) -> Result<(String, Option<String>), GrimoireCssError> {
        let additional_css = self.get_additional_css(adapted_target)?;
        let base_css = format!("{css_class_name}{{animation-name:{adapted_target};}}");
        Ok((base_css, additional_css))
    }

    /// Expand responsive size functions only when the value can contain a function.
    fn handle_generic_css(
        &self,
        adapted_target: &str,
        css_class_name: &str,
        property: &str,
    ) -> Result<(String, Option<String>), GrimoireCssError> {
        let base_css = format!("{css_class_name}{{{property}:{adapted_target};}}");
        // Every function match requires '('; plain values need no compiled matcher.
        // Check the adapted value because variables can introduce a function.
        // Without a Grimoire function or whitespace, matching cannot rewrite the
        // value: the calculation map stays empty and normalization is identical.
        if !adapted_target.contains('(')
            || (!adapted_target.contains("mrs(")
                && !adapted_target.contains("mfs(")
                && !adapted_target.chars().any(char::is_whitespace))
        {
            return Ok((base_css, None));
        }
        let captures = self
            .base_css_regex
            .get_or_try_init(|| {
                BASE_CSS_REGEX
                    .get_or_try_init(|| {
                        Regex::new(r"(\w+)\(([^)]*)\)").map_err(|_| {
                            GrimoireCssError::Regex(regex::Error::Syntax(
                                "Invalid regex pattern".to_string(),
                            ))
                        })
                    })
                    .cloned()
            })?
            .captures_iter(adapted_target)
            .collect::<Vec<_>>();

        if !captures.is_empty() {
            if let Some((base, media)) =
                self.handle_grimoire_functions(adapted_target, captures, property, css_class_name)?
            {
                Ok((
                    format!("{css_class_name}{{{property}:{base};}}{media}"),
                    None,
                ))
            } else {
                Ok((base_css, None))
            }
        } else {
            Ok((base_css, None))
        }
    }

    /// Look up keyframes referenced by the animation value.
    fn get_additional_css(&self, adapted_target: &str) -> Result<Option<String>, GrimoireCssError> {
        // The first name from the left that has a definition gives the keyframes.
        for name in adapted_target.split_whitespace() {
            if let Some(animation) = self.animation_definition(name) {
                let (keyframes, _) = self.get_keyframe_class_from_animation(animation, name)?;
                return Ok(Some(keyframes));
            }
        }

        Ok(None)
    }

    /// A project animation takes precedence over a built-in animation of the same name.
    fn animation_definition(&self, name: &str) -> Option<&str> {
        self.custom_animations
            .get(name)
            .or_else(|| ANIMATIONS.get(name).map(String::as_str))
    }

    /// Expand size functions and preserve the order of their media rules.
    fn handle_grimoire_functions(
        &self,
        target: &str,
        captures: Vec<regex::Captures>,
        property: &str,
        css_class_name: &str,
    ) -> Result<Option<(String, String)>, GrimoireCssError> {
        let mut base = target.to_owned();
        let mut screen_sizes_state: HashSet<String> = HashSet::with_capacity(2);
        let mut calculations_base_count = 0;
        let mut calculation_map: HashMap<String, CalculationInfo> = HashMap::new();
        let mut media: Vec<Media> = Vec::new();

        for capture in captures {
            let function_name = &capture[1];
            let args = &capture[2];

            match function_name {
                "mrs" => {
                    if let Some((base_value, media_queries)) =
                        self.handle_mrs(args, &mut screen_sizes_state)?
                    {
                        let key = format!("mrs_{calculations_base_count}");
                        calculations_base_count += 1;

                        // Add media sizes in the order returned from handle_mrs
                        for (media_size, _) in &media_queries {
                            if !media.iter().any(|m| m.size == *media_size) {
                                media.push(Media {
                                    size: media_size.to_owned(),
                                    value: Vec::new(),
                                });
                            }
                        }

                        calculation_map.insert(
                            key.to_owned(),
                            CalculationInfo {
                                calculated: base_value.to_owned(),
                                media_queries: Some(media_queries),
                            },
                        );

                        base = base.replace(&capture[0], &key);
                    }
                }
                "mfs" => {
                    let clamp_value = self.handle_mfs(args)?;
                    let key = format!("mfs_{calculations_base_count}");
                    calculations_base_count += 1;

                    calculation_map.insert(
                        key.to_owned(),
                        CalculationInfo {
                            calculated: clamp_value,
                            media_queries: None,
                        },
                    );

                    base = base.replace(&capture[0], &key);
                }
                _ => {}
            }
        }

        let parts = base.split_whitespace().collect::<Vec<&str>>();

        // Generate the base CSS, replacing keys with computed values
        let new_base = parts
            .iter()
            .map(|p| {
                calculation_map
                    .get(*p)
                    .map_or(p.to_string(), |info| info.calculated.clone())
            })
            .collect::<Vec<String>>()
            .join(" ");

        // If nothing has changed, return None
        if new_base == target {
            return Ok(None);
        }

        // Generate media queries, if any exist
        if media.is_empty() {
            //  No media queries — return only the base
            Ok(Some((new_base, String::new())))
        } else {
            let mut media_queries_str = String::new();
            for media_item in &mut media {
                let media_value: Vec<String> = parts
                    .iter()
                    .map(|p| {
                        calculation_map.get(*p).map_or(p.to_string(), |info| {
                            if let Some(mq) = &info.media_queries {
                                mq.iter()
                                    .find(|(s, _)| s == &media_item.size)
                                    .map_or(p.to_string(), |(_, value)| value.clone())
                            } else {
                                p.to_string()
                            }
                        })
                    })
                    .collect();

                media_item.value = media_value;

                let values_str = media_item.value.join(" ");
                media_queries_str.push_str(&format!(
                    "@media screen and (min-width: {}) {{{}{{{}: {};}}}}",
                    media_item.size, css_class_name, property, values_str
                ));
            }

            Ok(Some((new_base, media_queries_str)))
        }
    }

    fn handle_mrs(
        &self,
        args: &str,
        screen_sizes_state: &mut HashSet<String>,
    ) -> Result<Option<MRSRes>, GrimoireCssError> {
        let mut parts = args.split(' ');

        let min_size = parts.next().unwrap_or("0px");
        let max_size = parts.next().unwrap_or("0px");
        let min_vw = parts.next();
        let max_vw = parts.next();

        self.make_responsive_size(min_size, max_size, min_vw, max_vw, screen_sizes_state)
    }

    fn handle_mfs(&self, args: &str) -> Result<String, GrimoireCssError> {
        let mut parts = args.split(' ');

        let min_size = parts.next().unwrap_or("0px");
        let max_size = parts.next().unwrap_or("0px");
        let min_vw = parts.next();
        let max_vw = parts.next();

        self.make_fluid_size(min_size, max_size, min_vw, max_vw)
    }

    /// Interpolate between the endpoint sizes and emit rules for the viewport bounds.
    fn make_responsive_size(
        &self,
        min_size: &str,
        max_size: &str,
        min_vw: Option<&str>,
        max_vw: Option<&str>,
        screen_sizes_state: &mut HashSet<String>,
    ) -> Result<Option<MRSRes>, GrimoireCssError> {
        let min_size_value: f64 = self.strip_unit(min_size)?;
        let max_size_value: f64 = self.strip_unit(max_size)?;
        let min_vw_value: f64 = match min_vw {
            Some(i) => self.strip_unit(i)?,
            None => 480.0,
        };
        let max_vw_value: f64 = match max_vw {
            Some(i) => self.strip_unit(i)?,
            None => 1280.0,
        };

        let mrs_regex = self.mrs_regex.get_or_try_init(|| {
            MRS_REGEX
                .get_or_try_init(|| Regex::new(r"[a-zA-Z]+"))
                .cloned()
        })?;
        let min_size_unit = mrs_regex.find(min_size).map_or("", |m| m.as_str());
        let max_size_unit = mrs_regex.find(max_size).map_or("", |m| m.as_str());
        let min_vw_unit = match min_vw {
            Some(i) => mrs_regex.find(i).map_or("", |m| m.as_str()),
            None => "px",
        };
        let max_vw_unit = match max_vw {
            Some(i) => mrs_regex.find(i).map_or("", |m| m.as_str()),
            None => "px",
        };

        let full_min_vw = format!("{min_vw_value}{min_vw_unit}");
        let full_max_vw = format!("{max_vw_value}{max_vw_unit}");

        // update state and handle different screen sizes
        if screen_sizes_state.is_empty() {
            screen_sizes_state.insert(full_min_vw.clone());
            screen_sizes_state.insert(full_max_vw.clone());
        } else if screen_sizes_state.len() == 2
            && (screen_sizes_state.get(&full_min_vw).is_none()
                || screen_sizes_state.get(&full_max_vw).is_none())
        {
            return Err(GrimoireCssError::InvalidInput(
                "Different screen sizes are not allowed in one rule".to_string(),
            ));
        } else if screen_sizes_state.len() != 2 {
            return Err(GrimoireCssError::InvalidInput(format!(
                "Unexpected screen size state: {screen_sizes_state:?}"
            )));
        }

        if min_vw_unit == max_vw_unit
            && min_vw_unit == min_size_unit
            && min_vw_unit == max_size_unit
        {
            let vw_diff = max_vw_value - min_vw_value;
            let size_diff = max_size_value - min_size_value;

            let base = min_size.to_owned();
            let media: [(String, String); 2] = [
                (
                    format!("{min_vw_value}{min_vw_unit}"),
                    format!(
                        "calc({min_size} + {size_diff} * ((100vw - {min_vw_value}{min_vw_unit}) / {vw_diff}))"
                    ),
                ),
                (format!("{max_vw_value}{max_vw_unit}"), max_size.to_string()),
            ];

            Ok(Some((base, media)))
        } else {
            Ok(None)
        }
    }

    /// Express the interpolated size as a bounded CSS `clamp()` value.
    fn make_fluid_size(
        &self,
        min_size: &str,
        max_size: &str,
        min_vw: Option<&str>,
        max_vw: Option<&str>,
    ) -> Result<String, GrimoireCssError> {
        let min_size_value: f64 = self.strip_unit(min_size)?;
        let max_size_value: f64 = self.strip_unit(max_size)?;

        let min_vw_value: f64 = match min_vw {
            Some(i) => self.strip_unit(i)?,
            None => 480.0,
        };
        let max_vw_value: f64 = match max_vw {
            Some(i) => self.strip_unit(i)?,
            None => 1280.0,
        };
        let mrs_regex = self.mrs_regex.get_or_try_init(|| {
            MRS_REGEX
                .get_or_try_init(|| Regex::new(r"[a-zA-Z]+"))
                .cloned()
        })?;
        let min_size_unit = mrs_regex.find(min_size).map_or("", |m| m.as_str());
        let max_size_unit = mrs_regex.find(max_size).map_or("", |m| m.as_str());

        if min_size_unit != max_size_unit {
            return Err(GrimoireCssError::InvalidInput(
                "Units must be consistent".to_string(),
            ));
        }

        if min_vw_value == max_vw_value {
            return Err(GrimoireCssError::InvalidInput(
                "Viewport widths must differ".to_string(),
            ));
        }

        let vw_diff = max_vw_value - min_vw_value;
        let size_diff = max_size_value - min_size_value;

        let slope = size_diff / vw_diff;
        let intercept = min_size_value - (slope * min_vw_value);

        let preferred = format!("{}vw + {}{}", slope * 100.0, intercept, min_size_unit);

        Ok(format!("clamp({min_size}, {preferred}, {max_size})"))
    }

    /// Parse the numeric part of a size for interpolation.
    fn strip_unit(&self, value: &str) -> Result<f64, GrimoireCssError> {
        let unit_regex = self.unit_regex.get_or_try_init(|| {
            UNIT_REGEX
                .get_or_try_init(|| Regex::new(r"(\d+(\.\d+)?)"))
                .cloned()
        })?;
        if let Some(captures) = unit_regex.captures(value) {
            captures[1].parse::<f64>().map_err(|_| {
                GrimoireCssError::InvalidInput(format!("Failed to parse unit from value: {value}"))
            })
        } else {
            Err(GrimoireCssError::InvalidInput(format!(
                "No numeric value found in: {value}"
            )))
        }
    }

    pub fn get_keyframe_class_from_animation(
        &self,
        animation: &str,
        animation_name: &str,
    ) -> Result<(String, String), GrimoireCssError> {
        let mut keyframes = animation.to_string();

        let animation_block_regex = self.animation_block_regex.get_or_try_init(|| {
            ANIMATION_BLOCK_REGEX
                .get_or_try_init(|| Regex::new(r"(?m)(\.GRIMOIRE_CSS_ANIMATION\s*\{[^}]*\})"))
                .cloned()
        })?;
        if let Some(class_block_match) = animation_block_regex.find(&keyframes) {
            let class_block = class_block_match.as_str().to_string();
            keyframes.replace_range(class_block_match.range(), "");

            Ok((keyframes.trim().to_string(), class_block))
        } else if keyframes.contains("@keyframes") {
            // The class block is optional: without it the class sets the animation name.
            let class_block =
                format!(".GRIMOIRE_CSS_ANIMATION {{ animation-name: {animation_name}; }}");
            Ok((keyframes.trim().to_string(), class_block))
        } else {
            Err(GrimoireCssError::InvalidInput(format!(
                "No keyframes found in animation: {animation_name}"
            )))
        }
    }
}
#[cfg(test)]
mod tests {
    use crate::core::{ConfigFs, GrimoireCssError, css_generator::CssGenerator, spell::Spell};

    #[test]
    fn invariant_matchers_keep_parallel_generator_settings_independent() {
        std::thread::scope(|scope| {
            for min in [50, 100, 150, 200] {
                scope.spawn(move || {
                    for _ in 0..4 {
                        let variables = Some(vec![(
                            "size".to_string(),
                            format!("mfs({min}px {}px 400px 800px)", min * 2),
                        )]);
                        let animations = std::collections::HashMap::<String, String>::new();
                        let generator = CssGenerator::new(&variables, &animations).unwrap();
                        let spell = Spell::new(
                            "width:$size",
                            &std::collections::HashSet::new(),
                            &None,
                            (0, 11),
                            None,
                        )
                        .unwrap()
                        .unwrap();
                        let css = generator.generate_css(&spell).unwrap().unwrap().0;
                        assert_eq!(
                            css,
                            format!(
                                r".width\:\$size{{width:clamp({min}px, {}vw + 0px, {}px);}}",
                                f64::from(min) / 4.0,
                                min * 2,
                            )
                        );
                        assert!(
                            generator
                                .handle_generic_css("mfs(10px 20em)", ".x", "width")
                                .is_err()
                        );
                        assert_eq!(
                            generator
                                .handle_generic_css("σ(1px  +  2px)", ".x", "width")
                                .unwrap()
                                .0,
                            ".x{width:σ(1px + 2px);}"
                        );
                    }
                });
            }
        });
    }

    #[test]
    fn test_escape_css_class_name() {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();

        let class_name = "font-size:mrs(14px_16px_380px_800px)";
        let result = generator.escape_css_class_name(class_name);

        assert!(result.is_ok());
        let escaped_name = result.unwrap();

        assert_eq!(escaped_name, r"font-size\:mrs\(14px\_16px\_380px\_800px\)");
    }

    #[test]
    fn class_escaping_keeps_punctuation_and_utf8_bytes() {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();
        assert_eq!(
            generator
                .escape_css_class_name(r##"!"#$%&'()*+,./:;<=>?@[\]^_`{|}~"##)
                .unwrap(),
            r##"\!\"\#\$\%\&\'\(\)\*\+\,\.\/\:\;\<\=\>\?\@\[\\\]\^\_\`\{\|\}\~"##
        );
        assert_eq!(
            generator.escape_css_class_name("A0-zé🧙中_=red").unwrap(),
            r"A0-zé🧙中\_\=red"
        );
    }

    #[test]
    fn class_escaping_makes_leading_digits_valid_identifiers() {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();
        for (raw, expected) in [
            ("2xl__margin:0", r"\32 xl\_\_margin\:0"),
            ("-1x:red", r"-\31 x\:red"),
            ("-", r"\-"),
            ("x2:red", r"x2\:red"),
            ("--v:1", r"--v\:1"),
        ] {
            assert_eq!(
                generator.escape_css_class_name(raw).unwrap(),
                expected,
                "{raw}"
            );
        }
    }

    #[test]
    fn class_escaping_keeps_empty_and_space_diagnostics() {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();
        for (token, expected) in [
            ("", "Empty spell: ''"),
            ("red blue", "A spell cannot contain a space."),
        ] {
            let GrimoireCssError::CompileError {
                message,
                span,
                label,
                help,
                source_file,
            } = generator.escape_css_class_name(token).unwrap_err()
            else {
                panic!("expected existing CompileError")
            };
            assert_eq!(message, expected);
            assert_eq!(span, (0, 0));
            assert_eq!(label, "Error in this spell");
            assert!(help.is_some());
            assert!(source_file.is_none());
        }
    }

    #[test]
    fn test_generate_css_class_name() {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();

        let raw_spell = "md__{:hover_>_p}height:100px";
        let raw_clause = ":hover_>_p";

        let result = generator.generate_css_class_name(raw_spell, raw_clause);

        assert!(result.is_ok());
        let (class_name, base_name) = result.unwrap();

        assert_eq!(
            class_name,
            r".md\_\_\{\:hover\_\>\_p\}height\:100px:hover > p"
        );
        assert_eq!(base_name, r".md\_\_\{\:hover\_\>\_p\}height\:100px");
    }

    #[test]
    fn test_generate_base_and_additional_css_g_anim() -> Result<(), GrimoireCssError> {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();

        let raw_spell = "md__{:hover_>_p}g-anim:bounce-in";
        let raw_clause = ":hover_>_p";
        let adapted_target = "bounce-in";

        let (class_name, _) = generator.generate_css_class_name(raw_spell, raw_clause)?;

        let result =
            generator.generate_base_and_additional_css(adapted_target, &class_name, "g-anim");

        assert!(result.is_ok());
        let (base_css, additional_css) = result.unwrap();

        let expect = r#".md\_\_\{\:hover\_\>\_p\}g-anim\:bounce-in:hover > p {
  animation-duration: 0.75s;
  animation-name: bounce-in;
}"#;

        assert_eq!(base_css, expect);
        assert!(additional_css.is_some());
        assert!(additional_css.unwrap().starts_with("@keyframes bounce-in"));

        Ok(())
    }

    #[test]
    fn test_generate_base_and_additional_css_anim_n() -> Result<(), GrimoireCssError> {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();

        let raw_spell = "md__{:hover_>_p}animation-name:swing";
        let raw_clause = ":hover_>_p";
        let adapted_target = "swing";

        let (class_name, _) = generator.generate_css_class_name(raw_spell, raw_clause)?;

        let result = generator.generate_base_and_additional_css(
            adapted_target,
            &class_name,
            "animation-name",
        );

        assert!(result.is_ok());
        let (base_css, additional_css) = result.unwrap();

        assert_eq!(
            base_css,
            r".md\_\_\{\:hover\_\>\_p\}animation-name\:swing:hover > p{animation-name:swing;}"
        );
        assert!(additional_css.is_some());
        assert!(additional_css.unwrap().starts_with("@keyframes swing"));

        Ok(())
    }

    #[test]
    fn test_generate_base_and_additional_css_animation() -> Result<(), GrimoireCssError> {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();

        let raw_spell = "animation:3s_linear_wobble";
        let raw_clause = String::new();
        let adapted_target = "3s linear wobble";

        let (class_name, _) = generator.generate_css_class_name(raw_spell, &raw_clause)?;

        let result =
            generator.generate_base_and_additional_css(adapted_target, &class_name, "animation");

        assert!(result.is_ok());
        let (base_css, additional_css) = result.unwrap();

        assert_eq!(
            base_css,
            r".animation\:3s\_linear\_wobble{animation:3s linear wobble;}"
        );
        assert!(additional_css.is_some());
        assert!(additional_css.unwrap().starts_with("@keyframes wobble"));

        Ok(())
    }

    #[test]
    fn test_generate_base_and_additional_css_regular_spell() -> Result<(), GrimoireCssError> {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();

        let raw_spell = "d:grid";
        let raw_clause = String::new();
        let adapted_target = "grid";

        let (class_name, _) = generator.generate_css_class_name(raw_spell, &raw_clause)?;

        let result =
            generator.generate_base_and_additional_css(adapted_target, &class_name, "display");

        assert!(result.is_ok());
        let (base_css, additional_css) = result.unwrap();

        assert_eq!(base_css, r".d\:grid{display:grid;}");
        assert!(additional_css.is_none());

        Ok(())
    }

    #[test]
    fn ordinary_functions_preserve_existing_whitespace_semantics() {
        let animations = std::collections::HashMap::<String, String>::new();
        let generator = CssGenerator::new(&None, &animations).unwrap();
        for (value, expected) in [
            ("calc(1px+2px)", "calc(1px+2px)"),
            ("calc(1px  +  2px)", "calc(1px + 2px)"),
            ("σ(1px\u{2003}+\u{2003}2px)", "σ(1px + 2px)"),
            ("☃(1px  +  2px)", "☃(1px  +  2px)"),
        ] {
            assert_eq!(
                generator
                    .handle_generic_css(value, ".value", "width")
                    .unwrap(),
                (format!(".value{{width:{expected};}}"), None),
                "value: {value}"
            );
        }
    }

    #[test]
    fn variable_introduced_function_is_processed_after_an_ordinary_value() {
        let variables = Some(vec![(
            "size".to_string(),
            "mrs(14px 16px 380px 800px)".to_string(),
        )]);
        let animations: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        let generator = CssGenerator::new(&variables, &animations).unwrap();
        let seen = std::collections::HashSet::new();
        let plain = Spell::new("width:10px", &seen, &None, (0, 6), None)
            .unwrap()
            .unwrap();
        assert_eq!(
            generator.generate_css(&plain).unwrap().unwrap().0,
            r".width\:10px{width:10px;}"
        );
        let fluid = Spell::new("width:$size", &seen, &None, (0, 7), None)
            .unwrap()
            .unwrap();
        assert_eq!(
            generator.generate_css(&fluid).unwrap().unwrap().0,
            r".width\:\$size{width:14px;}@media screen and (min-width: 380px) {.width\:\$size{width: calc(14px + 2 * ((100vw - 380px) / 420));}}@media screen and (min-width: 800px) {.width\:\$size{width: 16px;}}"
        );
    }

    #[test]
    fn test_handle_generic_css() {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();

        let adapted_target = "100px";
        let css_class_name = ".test-class";
        let property = "width";

        let result = generator.handle_generic_css(adapted_target, css_class_name, property);

        assert!(result.is_ok());
        let (base_css, additional_css) = result.unwrap();

        assert_eq!(base_css, ".test-class{width:100px;}");
        assert!(additional_css.is_none());
    }

    #[test]
    fn test_wrap_base_css_with_media_query() {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();

        let base_css = ".test-class{width:100px;}";

        let result = generator.wrap_base_css_with_media_query("sm", base_css);

        assert_eq!(
            result,
            "@media (min-width: 640px){.test-class{width:100px;}}"
        );
    }

    #[test]
    fn test_generate_css() {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();

        let shared_spells = std::collections::HashSet::new();
        let scrolls: Option<std::collections::HashMap<String, crate::core::ScrollDefinition>> =
            None;

        let spell = Spell::new(
            "background-color:pink",
            &shared_spells,
            &scrolls,
            (0, 0),
            None,
        )
        .unwrap()
        .unwrap();

        let result = generator.generate_css(&spell);

        assert!(result.is_ok());

        let option_value = result.unwrap();

        assert!(option_value.is_some());

        let (css, _, _) = option_value.unwrap();

        assert_eq!(css, ".background-color\\:pink{background-color:pink;}");

        // --- COMPLEX ---

        let spell_complex = Spell::new(
            "{[data-theme='light']_p}font-size:mrs(14px_16px_380px_800px)",
            &shared_spells,
            &scrolls,
            (0, 0),
            None,
        )
        .unwrap()
        .unwrap();

        let result = generator.generate_css(&spell_complex);

        assert!(result.is_ok());

        let option_value = result.unwrap();

        assert!(option_value.is_some());

        let (css, _, _) = option_value.unwrap();

        assert_eq!(
            css,
            r".\{\[data-theme\=\'light\'\]\_p\}font-size\:mrs\(14px\_16px\_380px\_800px\)[data-theme='light'] p{font-size:14px;}@media screen and (min-width: 380px) {.\{\[data-theme\=\'light\'\]\_p\}font-size\:mrs\(14px\_16px\_380px\_800px\)[data-theme='light'] p{font-size: calc(14px + 2 * ((100vw - 380px) / 420));}}@media screen and (min-width: 800px) {.\{\[data-theme\=\'light\'\]\_p\}font-size\:mrs\(14px\_16px\_380px\_800px\)[data-theme='light'] p{font-size: 16px;}}"
        );
    }

    #[test]
    fn test_make_fluent_size() {
        let config = ConfigFs::default();
        let generator = CssGenerator::new(&config.variables, &config.custom_animations).unwrap();

        // regular case
        let result = generator.make_fluid_size("14px", "16px", Some("380px"), Some("800px"));
        assert!(result.is_ok());

        let clamp_value = result.unwrap();
        assert_eq!(
            clamp_value,
            "clamp(14px, 0.4761904761904762vw + 12.19047619047619px, 16px)"
        );

        // Use the default viewport range when both bounds are absent.
        let result = generator.make_fluid_size("10rem", "20rem", None, None);
        assert!(result.is_ok());

        let clamp_value = result.unwrap();
        assert_eq!(clamp_value, "clamp(10rem, 1.25vw + 4rem, 20rem)");

        // units are not consistent (error)
        let result = generator.make_fluid_size("10px", "20rem", Some("400px"), Some("1200px"));
        assert!(result.is_err());
        if let Err(err) = result {
            assert_eq!(err.to_string(), "Invalid input: Units must be consistent");
        }

        // screen width are not consistent (error)
        let result = generator.make_fluid_size("14px", "16px", Some("400px"), Some("400px"));
        assert!(result.is_err());
        if let Err(err) = result {
            assert_eq!(
                err.to_string(),
                "Invalid input: Viewport widths must differ"
            );
        }
    }
}
