//! Parse a spell into its optional area and selector clause, property and value.
//! For example, `md__{:hover_>_p}display:none` hides direct child paragraphs
//! when the element is hovered at the `md` breakpoint or above.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock};

use super::{
    GrimoireCssError, ProjectNames, ScrollDefinition,
    component::get_css_property,
    css_comments::chars_without_comments,
    source_file::SourceFile,
    spell_syntax::{self, Issue, IssueKind},
};

pub(crate) const MAX_EXPANDED_PIECES: usize = 100_000;

const VENDOR_PREFIXES: [&str; 4] = ["-webkit-", "-moz-", "-ms-", "-o-"];
const MATH_FUNCTIONS: [&str; 4] = ["calc", "min", "max", "clamp"];
/// At-rules that wrap one rule.
const AT_RULES: [&str; 6] = [
    "media",
    "supports",
    "container",
    "layer",
    "scope",
    "starting-style",
];
/// Variant names of other tools near a property name: `file:` and `fill`.
const FOREIGN_PREFIXES: [&str; 8] = [
    "file", "mark", "last", "open", "dark", "peer", "link", "hide",
];
/// HTML and common SVG tags, for the message about '_' in a clause.
const HTML_TAGS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "bdi",
    "bdo",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "circle",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "defs",
    "del",
    "details",
    "dfn",
    "dialog",
    "div",
    "dl",
    "dt",
    "ellipse",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "g",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "image",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "line",
    "link",
    "main",
    "map",
    "mark",
    "mask",
    "math",
    "menu",
    "meta",
    "meter",
    "nav",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "path",
    "picture",
    "polygon",
    "polyline",
    "pre",
    "progress",
    "q",
    "rect",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "script",
    "search",
    "section",
    "select",
    "slot",
    "small",
    "source",
    "span",
    "stop",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "svg",
    "table",
    "tbody",
    "td",
    "template",
    "text",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "u",
    "ul",
    "use",
    "var",
    "video",
    "wbr",
];

/// One insert, delete or replace turns one name into the other.
pub(crate) fn one_edit_apart(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let prefix = short.iter().zip(long).take_while(|(x, y)| x == y).count();
    if short.len() == long.len() {
        return short[prefix..]
            .iter()
            .skip(1)
            .eq(long[prefix..].iter().skip(1))
            && prefix < short.len();
    }
    short[prefix..] == long[prefix + 1..]
}

/// What the build says about a class that does not stop it, with a stable code for tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Advisory {
    pub code: &'static str,
    pub message: String,
}

impl Advisory {
    fn new(code: &'static str, message: String) -> Self {
        Self { code, message }
    }
}

/// One build's terminal expansion allowance; prefix rewriting transfers a piece.
pub(crate) struct ExpansionBudget {
    stack: Vec<String>,
    used: usize,
    limit: usize,
    rewriting: bool,
}

impl ExpansionBudget {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            stack: Vec::new(),
            used: 0,
            limit: limit.min(MAX_EXPANDED_PIECES),
            rewriting: false,
        }
    }

    pub(crate) fn charge(
        &mut self,
        pieces: usize,
        span: (usize, usize),
        source: &Option<Arc<SourceFile>>,
    ) -> Result<(), GrimoireCssError> {
        let next = self
            .used
            .checked_add(pieces)
            .filter(|&next| next <= self.limit);
        if let Some(next) = next {
            self.used = next;
            return Ok(());
        }
        let error = super::input_limits::exceeded("expanded CSS pieces", self.limit, span);
        Err(match source {
            Some(source) => error.with_source(source.clone()),
            None => error,
        })
    }
}

pub(crate) fn check_scroll_definitions(
    scrolls: &Option<HashMap<String, ScrollDefinition>>,
) -> Result<(), GrimoireCssError> {
    if let Some(scrolls) = scrolls {
        if scrolls.len() > 4096 {
            return Err(super::input_limits::exceeded(
                "config scroll definitions",
                4096,
                (0, 0),
            ));
        }
        let mut count = 0usize;
        for definition in scrolls.values() {
            for length in std::iter::once(definition.spells.len()).chain(
                definition
                    .spells_by_args
                    .iter()
                    .flat_map(|map| map.values().map(Vec::len)),
            ) {
                count = count
                    .checked_add(length)
                    .filter(|&n| n <= 100_000)
                    .ok_or_else(|| {
                        super::input_limits::exceeded("config spells", 100_000, (0, 0))
                    })?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct SpellParts {
    area: std::ops::Range<usize>,
    clause: std::ops::Range<usize>,
    component: std::ops::Range<usize>,
    component_target: std::ops::Range<usize>,
}

/// What a pseudo-class name in a clause means in CSS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PseudoKind {
    PseudoClass,
    PseudoElement,
    Area,
    Unknown,
}

impl PseudoKind {
    fn of(name: &str) -> Self {
        let name = name.split('(').next().unwrap_or("").to_ascii_lowercase();
        if name.starts_with('-') {
            // Vendor-prefixed (`-webkit-autofill`): not listed here.
            return Self::PseudoClass;
        }
        match name.as_str() {
            // Selectors 4/5 and HTML. Names only valid in `@page` (first, left, right) are not.
            "active" | "active-view-transition" | "active-view-transition-type" | "any-link"
            | "autofill" | "blank" | "buffering" | "checked" | "closed" | "current" | "default"
            | "defined" | "dir" | "disabled" | "empty" | "enabled" | "first-child"
            | "first-of-type" | "focus" | "focus-visible" | "focus-within" | "fullscreen"
            | "future" | "has" | "has-slotted" | "heading" | "host" | "host-context" | "hover"
            | "in-range" | "indeterminate" | "interest-source" | "interest-target" | "invalid"
            | "is" | "lang" | "last-child" | "last-of-type" | "link" | "local-link" | "modal"
            | "muted" | "not" | "nth-child" | "nth-col" | "nth-last-child" | "nth-last-col"
            | "nth-last-of-type" | "nth-of-type" | "only-child" | "only-of-type" | "open"
            | "optional" | "out-of-range" | "past" | "paused" | "picture-in-picture"
            | "placeholder-shown" | "playing" | "popover-open" | "read-only" | "read-write"
            | "required" | "root" | "scope" | "seeking" | "stalled" | "state" | "target"
            | "target-after" | "target-before" | "target-current" | "target-within"
            | "unchecked" | "user-invalid" | "user-valid" | "valid" | "visited"
            | "volume-locked" | "where" | "xr-overlay"
            // CSS2 pseudo-elements also accept one ':'.
            | "after" | "before" | "first-letter" | "first-line" => Self::PseudoClass,
            "backdrop" | "checkmark" | "column" | "cue" | "details-content"
            | "file-selector-button" | "grammar-error" | "highlight" | "marker" | "part"
            | "picker" | "picker-icon" | "placeholder" | "scroll-button" | "scroll-marker"
            | "scroll-marker-group" | "selection" | "slotted" | "spelling-error"
            | "target-text" | "view-transition" | "view-transition-group"
            | "view-transition-image-pair" | "view-transition-new" | "view-transition-old" => {
                Self::PseudoElement
            }
            "all" | "print" | "screen" => Self::Area,
            name if built_in_area_width(name).is_some() => Self::Area,
            _ => Self::Unknown,
        }
    }
}

/// The built-in areas and their minimum widths.
pub(crate) const BUILT_IN_AREAS: [(&str, &str); 5] = [
    ("sm", "640px"),
    ("md", "768px"),
    ("lg", "1024px"),
    ("xl", "1280px"),
    ("2xl", "1536px"),
];

/// The minimum width of a built-in area; `None` for another name.
pub(crate) fn built_in_area_width(name: &str) -> Option<&'static str> {
    BUILT_IN_AREAS
        .iter()
        .find_map(|(area, width)| (*area == name).then_some(*width))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ScrollSelectorLayer {
    pub(crate) clause: Arc<str>,
    pub(crate) invocation: Arc<str>,
    next: Option<Arc<ScrollSelectorLayer>>,
}

#[derive(Debug, Clone)]
pub struct Spell {
    pub raw_spell: String,
    pub scroll_spells: Option<Vec<Spell>>,
    pub span: (usize, usize),
    pub source: Option<Arc<SourceFile>>,
    parts: Option<SpellParts>,
    pub(crate) selector_prefixes: Option<Arc<ScrollSelectorLayer>>,
    /// `scroll_spells` are the declarations of this spell, not the spells of a scroll.
    declaration_group: bool,
    /// The area with the area names of the project replaced by their values.
    area_value: Option<Arc<str>>,
    /// The clause that a `$name` reference stands for.
    clause_value: Option<Arc<str>>,
}

impl PartialEq for Spell {
    fn eq(&self, other: &Self) -> bool {
        self.raw_spell == other.raw_spell
            && self.scroll_spells == other.scroll_spells
            && self.selector_prefixes == other.selector_prefixes
    }
}

impl Eq for Spell {}

impl Hash for Spell {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.raw_spell.hash(state);
        self.scroll_spells.hash(state);
        self.selector_prefixes.hash(state);
    }
}

impl Spell {
    /// Structural characters outside quoted text, comments and bracketed groups.
    fn top_level_structure<const PARENTHESES: bool>(
        raw: &str,
    ) -> impl Iterator<Item = (usize, char)> + '_ {
        let (mut depth, mut quote, mut escaped) = (0usize, None, false);
        chars_without_comments(raw).filter(move |&(offset, ch)| {
            if escaped {
                escaped = false;
                return false;
            }
            if let Some(end) = quote {
                if ch == '\\' {
                    escaped = true;
                } else if ch == end {
                    quote = None;
                }
                return false;
            }
            match ch {
                '\\' => escaped = true,
                '|' if raw.as_bytes().get(offset + 1) == Some(&b'_') => escaped = true,
                '\'' | '"' => quote = Some(ch),
                '(' | '[' if PARENTHESES || ch == '[' => {
                    depth += 1;
                    return depth == 1;
                }
                ')' | ']' if PARENTHESES || ch == ']' => {
                    depth = depth.saturating_sub(1);
                }
                _ => return depth == 0,
            }
            matches!(ch, ')' | ']') && depth == 0
        })
    }

    /// Offsets of `area__`, `{clause}` and the rest of a token: the area ends at
    /// the last `__` before the first ':' or '{' outside groups, and the clause is one `{...}` after it.
    fn prefix_ranges(raw: &str) -> (std::ops::Range<usize>, std::ops::Range<usize>, usize) {
        let (mut area_end, mut previous_underscore, mut stop) = (None, None, raw.len());
        for (offset, ch) in Self::top_level_structure::<true>(raw) {
            match ch {
                ':' | '{' => {
                    stop = offset;
                    break;
                }
                '_' if previous_underscore.is_some_and(|previous| previous + 1 == offset) => {
                    area_end = previous_underscore;
                }
                _ => {}
            }
            previous_underscore = (ch == '_').then_some(offset);
        }
        let (area, rest) = match area_end {
            Some(end) => (0..end, end + 2),
            None => (0..0, 0),
        };
        let mut clause = 0..0;
        let mut after = rest;
        if stop >= rest
            && raw[rest..].starts_with('{')
            && let Some(close) = Self::closing_bracket(&raw[rest + 1..], b'{', b'}')
        {
            clause = rest + 1..rest + 1 + close;
            after = rest + close + 2;
        }
        (area, clause, after)
    }

    pub(super) fn media_area_contains_tag_end(raw: &str) -> bool {
        raw.starts_with('(') && raw[Self::prefix_ranges(raw).0].contains('>')
    }

    fn is_plausible_component_name(name: &str) -> bool {
        if name.is_empty() {
            return false;
        }

        // A custom property can spell its underscore as `var(--my|_name)` does.
        let name = if name.starts_with("--") {
            std::borrow::Cow::Owned(name.replace("|_", "_"))
        } else {
            std::borrow::Cow::Borrowed(name)
        };
        // Reject JS/TS operator tokens that may appear in `class={...}`.
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    }

    /// Shared prefix grammar for parsing and source candidate recognition.
    /// Recognize the component without allocating a Spell or expanding a scroll.
    pub(crate) fn candidate_component(raw: &str) -> Option<(&str, Option<&str>)> {
        let start = if Self::has_prefix_syntax(raw) {
            Self::prefix_ranges(raw).2
        } else {
            0
        };
        let rest = &raw[start..];
        let (component, target) = match rest.split_once(':') {
            Some((component, target)) => (component, Some(target)),
            None => (rest, None),
        };
        (target.is_none() || Self::is_plausible_component_name(component))
            .then_some((component, target))
    }

    /// Diagnostic only. The two class tokens remain separate in the source index.
    pub(crate) fn split_selector_correction(head: &str, tail: &str) -> Option<String> {
        let (_, clause_head) = head.split_once('{')?;
        if clause_head.contains('}')
            || !tail.contains('}')
            || head.len() + tail.len() >= super::input_limits::MAX_TOKEN_BYTES
        {
            return None;
        }
        let encoded_space = head
            .strip_suffix('_')
            .is_some_and(|prefix| !prefix.ends_with('|'))
            || tail.starts_with('_');
        let separator = if encoded_space { "" } else { "_" };
        let corrected = format!("{head}{separator}{tail}");
        let (area, clause, after) = Self::prefix_ranges(&corrected);
        if !clause.contains(&head.len()) || (!area.is_empty() && !Self::is_area(&corrected[area])) {
            return None;
        }
        let (property, value) = corrected[after..].split_once(':')?;
        (Self::is_known_property(property) && !value.is_empty()).then_some(corrected)
    }

    fn has_prefix_syntax(raw: &str) -> bool {
        let bytes = raw.as_bytes();
        if matches!(bytes.first(), Some(b'{' | b'(' | b'@')) {
            return true;
        }
        // All markers are ASCII; inspect them without decoding ordinary source
        // words or running a generic substring search for each candidate.
        let mut underscore = false;
        for &byte in bytes {
            match byte {
                b':' => return false,
                b'{' | b'(' => return true,
                b'_' if underscore => return true,
                _ => underscore = byte == b'_',
            }
        }
        false
    }

    /// Whether the name before ':' is a CSS property that needs no declaration.
    pub(crate) fn is_known_property(name: &str) -> bool {
        name.starts_with("--")
            || VENDOR_PREFIXES
                .iter()
                .any(|vendor| name.starts_with(vendor))
            || get_css_property(name).is_some()
    }

    /// Whether the config declares the name as a property.
    fn is_declared_property(
        name: &str,
        scrolls: &Option<HashMap<String, ScrollDefinition>>,
    ) -> bool {
        scrolls
            .as_ref()
            .and_then(|map| map.get(name))
            .is_some_and(|definition| definition.declared_property)
    }

    /// The parts of an area chain: `md__@supports_(display:grid)` has two.
    pub(crate) fn area_parts(area: &str) -> Vec<&str> {
        let (mut parts, mut start, mut previous_underscore) = (Vec::new(), 0, None);
        for (offset, ch) in Self::top_level_structure::<true>(area) {
            if ch == '_' && previous_underscore.is_some_and(|previous| previous + 1 == offset) {
                parts.push(&area[start..offset - 1]);
                start = offset + 1;
                previous_underscore = None;
            } else {
                previous_underscore = (ch == '_').then_some(offset);
            }
        }
        parts.push(&area[start..]);
        parts
    }

    /// Suggest a literal operator for a failed plain media range, without changing how spells parse.
    pub(crate) fn escaped_media_comparison_fix(raw: &str) -> Option<String> {
        if !raw.contains("&gt;") && !raw.contains("&lt;") {
            return None;
        }
        static RANGE: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(concat!(
                r"^\([a-zA-Z0-9.%+-]+_*(?:&gt;|&lt;|[<>])=?_*[a-zA-Z0-9.%+-]+",
                r"(?:_*(?:&gt;|&lt;|[<>])=?_*[a-zA-Z0-9.%+-]+)?\)$",
            ))
            .unwrap()
        });
        let (area, _, _) = Self::prefix_ranges(raw);
        let mut changed = false;
        let parts: Vec<_> = Self::area_parts(&raw[area.clone()])
            .into_iter()
            .map(|part| {
                if part.contains('&') && RANGE.is_match(part) {
                    changed = true;
                    Cow::Owned(part.replace("&gt;", ">").replace("&lt;", "<"))
                } else {
                    Cow::Borrowed(part)
                }
            })
            .collect();
        changed.then(|| parts.join("__") + &raw[area.end..])
    }

    /// The area as authored in a spell token, before decoding spaces.
    pub(super) fn raw_area(raw: &str) -> &str {
        &raw[Self::prefix_ranges(raw).0]
    }

    /// Suggest removing an extra attribute wrapper from a failed selector clause.
    pub(crate) fn bracketed_selector_clause_fix(raw: &str) -> Option<String> {
        let (_, clause, _) = Self::prefix_ranges(raw);
        let wrapped = raw[clause.clone()].strip_prefix('[')?;
        let inner = wrapped.strip_suffix(']')?;
        let supported_selector = inner.starts_with('#')
            || inner.split_once(':').is_some_and(|(tag, pseudo)| {
                tag.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                    && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    && pseudo
                        .get(..4)
                        .is_some_and(|name| name.eq_ignore_ascii_case("has("))
            });
        if !supported_selector
            || Self::closing_bracket(wrapped, b'[', b']') != Some(inner.len())
            || !Self::has_nesting_selector(inner)
        {
            return None;
        }
        Some(format!(
            "{}{inner}{}",
            &raw[..clause.start],
            &raw[clause.end..]
        ))
    }

    /// Whether each part of the area chain is an area: a built-in name, a media query, a media type or an at-rule.
    fn is_area(area: &str) -> bool {
        Self::is_area_of(area, ProjectNames::none())
    }

    /// As `is_area`, and a part can be an area name of the project.
    fn is_area_of(area: &str, names: &ProjectNames) -> bool {
        !area.is_empty()
            && Self::area_parts(area).into_iter().all(|part| {
                !part.is_empty()
                    && (part.starts_with('@')
                        || part.contains("/*")
                        || names.areas.contains_key(part)
                        || Self::unknown_area_word(part).is_none())
            })
    }

    /// The area with each area name of the project replaced by its value; `None` when the area
    /// has no such name. A key `md` replaces the built-in width.
    fn area_value(area: &str, names: &ProjectNames) -> Option<Arc<str>> {
        if names.areas.is_empty() || area.is_empty() {
            return None;
        }
        let parts = Self::area_parts(area);
        if !parts.iter().any(|part| names.areas.contains_key(*part)) {
            return None;
        }
        let values: Vec<&str> = parts
            .into_iter()
            .map(|part| names.areas.get(part).map_or(part, String::as_str))
            .collect();
        Some(Arc::from(values.join("__")))
    }

    /// The clause that a `$name` reference stands for; `Ok(None)` for a clause
    /// without a reference. The error is a code, a message and a help text.
    fn clause_value(
        clause: &str,
        names: &ProjectNames,
    ) -> Result<Option<Arc<str>>, (&'static str, String, String)> {
        let is_reference = |text: &str| {
            text.strip_prefix('$')
                .is_some_and(|rest| rest.starts_with(|ch: char| ch.is_ascii_alphabetic()))
        };
        if !clause.contains('$') {
            return Ok(None);
        }
        if !is_reference(clause) {
            // `{:hover,$dark}`: the text before the name would go between the value and the class.
            if let Some((offset, _)) = Self::top_level_structure::<true>(clause)
                .find(|&(offset, ch)| ch == '$' && is_reference(&clause[offset..]))
            {
                let name: String = clause[offset + 1..]
                    .chars()
                    .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
                    .collect();
                return Err((
                    "clause_name_not_first",
                    format!(
                        "The clause '{{{clause}}}' has the name '${name}' after other text. A clause name is allowed only at the start of a clause."
                    ),
                    format!("Write the name first, for example {{${name}:hover}}."),
                ));
            }
            return Ok(None);
        }
        let name_end = clause[1..]
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-'))
            .map_or(clause.len(), |at| at + 1);
        let (name, rest) = (&clause[1..name_end], &clause[name_end..]);
        let Some(value) = names.clauses.get(name) else {
            let message = format!("Unknown clause name '${name}' in '{{{clause}}}'.");
            let similar = names
                .clauses
                .keys()
                .find(|known| one_edit_apart(known, name));
            let help = if let Some(similar) = similar {
                format!("Did you mean ${similar}?")
            } else if names.clauses.is_empty() {
                format!(
                    "Declare it in \"clauses\" in the config, for example \"clauses\": {{\"{name}\": \"[data-theme=dark]_&\"}}. \
A clause without a name starts with a selector: {{:hover}}, {{_a}}, {{.open_&}}."
                )
            } else {
                let known: Vec<String> = names
                    .clauses
                    .keys()
                    .take(5)
                    .map(|known| format!("${known}"))
                    .collect();
                format!(
                    "The config declares: {}. For all names, run grimoire_css list clauses.",
                    known.join(", ")
                )
            };
            return Err(("unknown_clause_name", message, help));
        };
        if !rest.is_empty() && Self::top_level_parts(value).len() > 1 {
            return Err((
                "clause_name_with_list",
                format!(
                    "The clause '{{{clause}}}' adds '{rest}' to the name '${name}', and the value of '${name}' is a list: '{value}'."
                ),
                format!(
                    "The added text would join only the last selector of the list. Use ${name} alone, or declare a clause name for this selector."
                ),
            ));
        }
        Ok(Some(Arc::from(format!("{value}{rest}"))))
    }

    /// An error about the clause of a spell with a clause name: the first line of the message and
    /// what the name stands for, without a correction built from the value.
    pub(crate) fn with_clause_reference_note(&self, error: GrimoireCssError) -> GrimoireCssError {
        let Some(note) = self.clause_reference_note() else {
            return error;
        };
        match error {
            GrimoireCssError::InvalidSpellFormat {
                message,
                span,
                label,
                source_file,
                ..
            } => GrimoireCssError::InvalidSpellFormat {
                message,
                span,
                label,
                help: Some(note),
                source_file,
            },
            GrimoireCssError::CompileError {
                message,
                span,
                label,
                source_file,
                ..
            } => GrimoireCssError::CompileError {
                message,
                span,
                label,
                help: Some(note),
                source_file,
            },
            GrimoireCssError::InvalidInput(text) => GrimoireCssError::InvalidInput(format!(
                "{}\n{note}",
                text.lines().next().unwrap_or_default()
            )),
            other => other,
        }
    }

    /// A word of CSS media queries: a media type or an operator.
    pub(crate) fn is_media_word(word: &str) -> bool {
        matches!(
            word,
            "all" | "print" | "screen" | "not" | "only" | "and" | "or"
                // Deprecated media types are valid CSS (they never match).
                | "tty" | "tv" | "projection" | "handheld" | "braille" | "embossed"
                | "aural" | "speech"
        )
    }

    /// Checks malformed media and at-rule areas.
    fn check_area(
        spell: &Spell,
        span: (usize, usize),
        source: &Option<Arc<SourceFile>>,
    ) -> Result<(), GrimoireCssError> {
        let area = spell.area();
        if area.contains("/*") {
            return Ok(());
        }
        let raw = &spell.raw_spell;
        let fail = |message: String, help: String| {
            Err(match source {
                Some(src) => GrimoireCssError::InvalidSpellFormat {
                    message,
                    span,
                    label: "Error in this spell".to_string(),
                    help: Some(help),
                    source_file: Some(src.clone()),
                },
                None => GrimoireCssError::InvalidInput(format!("{message}\n{help}")),
            })
        };
        let parts = Self::area_parts(area);
        for (index, part) in parts.iter().copied().enumerate() {
            if let Some(condition) = part.strip_prefix("@(") {
                let message = format!("The area '{part}' starts an at-rule without a name.");
                let mut help =
                    "For a media condition, omit '@'. For an at-rule, write its name after '@'."
                        .to_string();
                if let Some(inner) = condition.strip_suffix(')')
                    && !inner.trim_matches('_').is_empty()
                    && !inner.trim_start_matches('_').starts_with('@')
                    && Self::closing_bracket(condition, b'(', b')') == Some(inner.len())
                {
                    let offset: usize = parts[..index].iter().map(|part| part.len() + 2).sum();
                    help.push_str(&format!(
                        "\nCorrect: {}{}",
                        &raw[..offset],
                        &raw[offset + 1..]
                    ));
                }
                return fail(message, help);
            }
            // `(width>=768px)(width<1024px)__…` is never valid CSS.
            let mut previous_close = None;
            if part.contains(")(")
                && Self::top_level_structure::<true>(part).any(|(offset, ch)| {
                    let adjacent_queries =
                        ch == '(' && previous_close.is_some_and(|previous| previous + 1 == offset);
                    previous_close = (ch == ')').then_some(offset);
                    adjacent_queries
                })
            {
                let fixed = raw.replacen(part, &part.replace(")(", ")_and_("), 1);
                return fail(
                    format!("The area '{part}' has two media queries without 'and'."),
                    format!(
                        "Put '_and_' between two media queries.\nCorrect: {fixed}\n\
For a range of widths, you can also write (768px<=width<1024px)__gap:8px."
                    ),
                );
            }
            if part.starts_with("(@") && part.ends_with(')') {
                let fixed = raw.replacen(part, &part[1..part.len() - 1], 1);
                return fail(
                    format!("The area '{part}' has an at-rule in parentheses."),
                    format!("Correct: {fixed}"),
                );
            }
        }
        Ok(())
    }

    /// The first word outside parentheses and comments that is not a CSS media type
    /// or operator; `None` for built-in areas and plain media queries.
    pub(crate) fn unknown_area_word(area: &str) -> Option<String> {
        if area.is_empty() || built_in_area_width(area).is_some() {
            return None;
        }
        let is_known = Self::is_media_word;
        let (mut depth, mut comment, mut word) = (0usize, false, String::new());
        let mut chars = area.chars().peekable();
        while let Some(c) = chars.next() {
            if comment {
                if c == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    comment = false;
                }
                continue;
            }
            if c == '/' && chars.peek() == Some(&'*') {
                chars.next();
                comment = true;
            } else if c == '(' {
                depth += 1;
            } else if c == ')' {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && !matches!(c, '_' | ',') && !c.is_whitespace() {
                word.push(c.to_ascii_lowercase());
                continue;
            }
            if !word.is_empty() && !is_known(&word) {
                return Some(word);
            }
            word.clear();
        }
        (!word.is_empty() && !is_known(&word)).then_some(word)
    }

    /// Offsets of the separator and the nested value in a top-level `_[area__][{clause}]property:…`.
    /// Quoted text, escapes and `(...)`/`[...]` are skipped.
    fn merged_spell(target: &str) -> Option<(usize, usize)> {
        if !target.contains('_') {
            return None;
        }
        let (mut depth, mut quote, mut escaped) = (0usize, None, false);
        for (index, byte) in target.bytes().enumerate() {
            if escaped {
                escaped = false;
                continue;
            }
            if let Some(end) = quote {
                if byte == end {
                    quote = None;
                }
                continue;
            }
            match byte {
                b'\\' => escaped = true,
                b'\'' | b'"' => quote = Some(byte),
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth = depth.saturating_sub(1),
                b'_' if depth == 0 => {
                    let rest = &target[index + 1..];
                    let (area, _, start) = Self::prefix_ranges(rest);
                    let colon = rest[start..].find(':')?;
                    let name = &rest[start..start + colon];
                    if ((name.len() > 2 && name.starts_with("--"))
                        || get_css_property(name).is_some())
                        && (area.is_empty() || Self::is_area(&rest[area]))
                    {
                        return Some((index, index + 1 + start + colon + 1));
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Replace only recognized spell separators, leaving every prefix and value intact.
    fn separate_merged_spells(
        raw: &str,
        target_range: std::ops::Range<usize>,
        (first_separator, mut value_start): (usize, usize),
    ) -> (&str, String) {
        let start = target_range.start;
        let target = &raw[target_range];
        let mut corrected = raw.to_owned();
        let separator = start + first_separator;
        corrected.replace_range(separator..separator + 1, " ");

        let mut first_nested_end = None;
        while let Some((separator, next_value)) = Self::merged_spell(&target[value_start..]) {
            let split = value_start + separator;
            first_nested_end.get_or_insert(split);
            corrected.replace_range(start + split..start + split + 1, " ");
            value_start += next_value;
        }
        let nested = &target[first_separator + 1..first_nested_end.unwrap_or(target.len())];
        (nested, corrected)
    }

    /// The first '+' or '-' with no space between two operands of a math function: such a value is not valid
    /// CSS. Returns the value with spaces written as '_'. Text in `var(...)` and quotes is skipped.
    fn math_without_spaces(target: &str) -> Option<String> {
        let bytes = target.as_bytes();
        let starts_math = |at: usize| {
            MATH_FUNCTIONS.iter().any(|name| {
                target[..at].ends_with(name)
                    && target[..at - name.len()]
                        .bytes()
                        .next_back()
                        .is_none_or(|b| !b.is_ascii_alphanumeric() && b != b'-')
            })
        };
        if !MATH_FUNCTIONS.iter().any(|name| target.contains(name)) {
            return None;
        }
        let (mut math, mut skipped, mut quote) = (0usize, 0usize, None);
        for (index, &byte) in bytes.iter().enumerate() {
            if let Some(end) = quote {
                if byte == end {
                    quote = None;
                }
                continue;
            }
            match byte {
                b'\'' | b'"' => quote = Some(byte),
                b'(' if skipped > 0 || target[..index].ends_with("var") => skipped += 1,
                b')' if skipped > 0 => skipped -= 1,
                _ if skipped > 0 => {}
                b'(' if math > 0 || (index >= 3 && starts_math(index)) => math += 1,
                b')' if math > 0 => math -= 1,
                b'+' | b'-' if math > 0 && index > 0 && index + 1 < bytes.len() => {
                    let (left, right) = (bytes[index - 1], bytes[index + 1]);
                    let word_start = target[..index]
                        .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '%'))
                        .map_or(0, |at| at + 1);
                    let word = &target[word_start..index];
                    let number_left =
                        word.starts_with(|c: char| c.is_ascii_digit() || c == '.') || left == b')';
                    let exponent = word.strip_suffix(['e', 'E']).is_some_and(|mantissa| {
                        mantissa.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                    });
                    let number_right = right.is_ascii_digit()
                        || right == b'.'
                        || right == b'('
                        || target[index + 1..].starts_with("var(")
                        || target[index + 1..].starts_with("calc(");
                    if number_left && number_right && !exponent {
                        let operator = byte as char;
                        return Some(format!(
                            "{}_{operator}_{}",
                            &target[..index],
                            &target[index + 1..]
                        ));
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn syntax_error(
        fragment: &str,
        kind: IssueKind,
        prefix: bool,
        span: (usize, usize),
        source: &Option<Arc<SourceFile>>,
    ) -> GrimoireCssError {
        let subject = if prefix { "prefix" } else { "value" };
        let detail = match kind {
            IssueKind::UnclosedString => "unclosed quoted string. Add the closing quote.".into(),
            IssueKind::UnexpectedClosing(')') if !prefix => {
                "unexpected ')'. Make the parentheses match, \
for example calc(100%_-_8px)."
                    .into()
            }
            IssueKind::Unclosed('(') if !prefix => "unclosed '('. A space in the class attribute \
splits a spell in two. Write '_' for each space in the value: height:calc(100vh_-_50px)."
                .into(),
            IssueKind::UnexpectedClosing(ch) => {
                format!("unexpected '{ch}'. Make the brackets match.")
            }
            IssueKind::Unclosed(ch) => format!("unclosed '{ch}'. Make the brackets match."),
            IssueKind::UnclosedComment => {
                "unclosed CSS comment. Add */ or remove the comment.".into()
            }
            IssueKind::TrailingEscape => {
                "the spell ends with a backslash. Do not escape characters \
in spells; Grimoire escapes the CSS."
                    .into()
            }
            IssueKind::DynamicValue => "the value is not static ('{' or a template expression). \
Write the complete value in the class."
                .into(),
        };
        let message = format!("Invalid spell {subject} '{fragment}': {detail}");
        if let Some(source) = source {
            GrimoireCssError::CompileError {
                message,
                span,
                label: format!("invalid spell {subject}"),
                help: Some(if prefix {
                    "Make the brackets of the prefix (area__, {clause}) match.".into()
                } else {
                    "A space in the class attribute separates spells. Write '_' for a space inside one value.".into()
                }),
                source_file: Some(source.clone()),
            }
        } else {
            GrimoireCssError::InvalidInput(message)
        }
    }

    /// The spell has several declarations: `color:navy;opacity:0.8`. Its
    /// `scroll_spells` are these declarations, and its component is the first property.
    pub fn is_declaration_group(&self) -> bool {
        self.declaration_group
    }

    /// The parts of a value between `;` outside strings and parentheses.
    pub(crate) fn declarations(target: &str) -> Vec<&str> {
        if !target.contains(';') {
            return vec![target];
        }
        let mut parts = Vec::new();
        let mut start = 0;
        for (offset, ch) in Self::top_level_structure::<true>(target) {
            if ch == ';' {
                parts.push(&target[start..offset]);
                start = offset + 1;
            }
        }
        parts.push(&target[start..]);
        parts
    }

    /// The area that the CSS gets. For an area name of the project, this is its value.
    pub fn area(&self) -> &str {
        if let Some(value) = &self.area_value {
            return value;
        }
        self.parts
            .as_ref()
            .map(|p| &self.raw_spell[p.area.clone()])
            .unwrap_or("")
    }

    /// The clause that the CSS gets. For a `$name` reference, this is its value and the text
    /// after the name.
    pub fn clause(&self) -> &str {
        if let Some(value) = &self.clause_value {
            return value;
        }
        self.parts
            .as_ref()
            .map(|p| &self.raw_spell[p.clause.clone()])
            .unwrap_or("")
    }

    /// The clause as it is written in the token.
    fn written_clause(&self) -> &str {
        self.parts
            .as_ref()
            .map(|p| &self.raw_spell[p.clause.clone()])
            .unwrap_or("")
    }

    /// For a spell with a clause name: what the name stands for. Errors about the clause add
    /// this text, because the token does not show the selector.
    pub(crate) fn clause_reference_note(&self) -> Option<String> {
        self.clause_value.as_ref().map(|value| {
            format!(
                "'{{{}}}' is '{{{value}}}': the name comes from \"clauses\" in the config.",
                self.written_clause()
            )
        })
    }

    pub fn component(&self) -> &str {
        self.parts
            .as_ref()
            .map(|p| &self.raw_spell[p.component.clone()])
            .unwrap_or("")
    }

    pub fn component_target(&self) -> &str {
        self.parts
            .as_ref()
            .map(|p| &self.raw_spell[p.component_target.clone()])
            .unwrap_or("")
    }

    /// Example input: "md__{:hover_>_p}display:none". The project has no area and clause names.
    pub fn new(
        raw_spell: &str,
        shared_spells: &HashSet<String>,
        scrolls: &Option<HashMap<String, ScrollDefinition>>,
        span: (usize, usize),
        source: Option<Arc<SourceFile>>,
    ) -> Result<Option<Self>, GrimoireCssError> {
        Self::new_with_names(
            raw_spell,
            shared_spells,
            scrolls,
            ProjectNames::none(),
            span,
            source,
        )
    }

    /// As [`Spell::new`], with the area and clause names of the project:
    /// `tablet__gap:8px`, `{$dark}color:white`.
    pub fn new_with_names(
        raw_spell: &str,
        shared_spells: &HashSet<String>,
        scrolls: &Option<HashMap<String, ScrollDefinition>>,
        names: &ProjectNames,
        span: (usize, usize),
        source: Option<Arc<SourceFile>>,
    ) -> Result<Option<Self>, GrimoireCssError> {
        check_scroll_definitions(scrolls)?;
        let mut expansion_stack = ExpansionBudget::new(MAX_EXPANDED_PIECES);
        Self::new_impl(
            raw_spell,
            shared_spells,
            scrolls,
            names,
            span,
            source,
            &mut expansion_stack,
        )
    }

    pub(super) fn new_impl(
        raw_spell: &str,
        shared_spells: &HashSet<String>,
        scrolls: &Option<HashMap<String, ScrollDefinition>>,
        names: &ProjectNames,
        span: (usize, usize),
        source: Option<Arc<SourceFile>>,
        expansion_stack: &mut ExpansionBudget,
    ) -> Result<Option<Self>, GrimoireCssError> {
        if let Some(source) = &source
            && let Some(content) = source.content()
        {
            super::input_limits::check_source_bytes(content.len())
                .map_err(|error| error.with_source(source.clone()))?;
        }
        let syntax_issue =
            spell_syntax::inspect(raw_spell, span).map_err(|error| match &source {
                Some(source) => error.with_source(source.clone()),
                None => error,
            })?;
        let raw = raw_spell;
        // `class="a b type="checkbox"`: the next quote closed the class attribute.
        if let Some(name) = raw.strip_suffix('=')
            && Self::is_html_attribute(name)
        {
            let message = format!(
                "'{raw}' is an HTML attribute, not a spell. The class attribute before it has no closing quote."
            );
            let help =
                format!("Close the class attribute before {raw}.\nCorrect: class=\"…\" {raw}\"…\"");
            return Err(match &source {
                Some(src) => GrimoireCssError::InvalidSpellFormat {
                    message,
                    span,
                    label: "The class attribute ends here".to_string(),
                    help: Some(help),
                    source_file: Some(src.clone()),
                },
                None => GrimoireCssError::InvalidInput(format!("{message}\n{help}")),
            });
        }

        let (area_range, clause_range, rest) = Self::prefix_ranges(raw);
        let colon = raw[rest..].find(':').map(|at| rest + at);
        let component_range = rest..colon.unwrap_or(raw.len());
        let component_target_range = colon.map_or(raw.len()..raw.len(), |at| {
            at + 1..if raw.ends_with(';') {
                raw.len() - 1
            } else {
                raw.len()
            }
        });
        let component = &raw[component_range.clone()];
        let target = &raw[component_target_range.clone()];
        // `block__color:red`: the part before `__` is not an area, so this is an ordinary class.
        let has_area = area_range.is_empty() || Self::is_area_of(&raw[area_range.clone()], names);
        let scroll_definition = Self::check_raw_scroll_spells(component, scrolls)
            .filter(|definition| !definition.declared_property && has_area);

        let is_property = colon.is_some()
            && has_area
            && Self::is_plausible_component_name(component)
            && (Self::is_known_property(component)
                || Self::is_declared_property(component, scrolls));
        // A name that is not a property is a spell only after a clause or an area: `{:hover}colr:red`.
        let is_unknown_with_prefix = colon.is_some()
            && !is_property
            && !component.is_empty()
            && Self::is_plausible_component_name(component)
            && !component.contains("__")
            && !target.contains('{')
            && (!clause_range.is_empty() || Self::is_area_of(&raw[area_range.clone()], names));

        if scroll_definition.is_none() && !is_property && !is_unknown_with_prefix {
            if Self::is_selector_class(raw) {
                return Err(Self::selector_class_error(raw, span, &source));
            }
            if let Some(fixed) = Self::fix_of_state_form(raw) {
                return Err(Self::unknown_form_error(raw, Some(fixed), span, &source));
            }
            // `my_color:red`: a class and a spell without a space.
            if colon.is_some()
                && let Some((class, property)) = component.rsplit_once('_')
                && !class.is_empty()
                && !class.ends_with('_')
                && (property.starts_with("--") || get_css_property(property).is_some())
            {
                let spell_text = format!("{property}:{target}");
                let message = format!(
                    "'{component}' joins the class '{class}' and the spell '{spell_text}'."
                );
                let help = format!(
                    "Put a space between a class and a spell.\nCorrect: class=\"{class} {spell_text}\""
                );
                return Err(match &source {
                    Some(src) => GrimoireCssError::InvalidSpellFormat {
                        message,
                        span,
                        label: "Error in this spell".to_string(),
                        help: Some(help),
                        source_file: Some(src.clone()),
                    },
                    None => GrimoireCssError::InvalidInput(format!("{message}\n{help}")),
                });
            }
            return Ok(None);
        }

        // `color:` and `color::x` make no rule; the summary warns about the first.
        if scroll_definition.is_none()
            && !component.starts_with("--")
            && (target.is_empty() || target.starts_with(':'))
        {
            return Ok(None);
        }

        let mut issue = syntax_issue;
        // A '{' of a joined spell is not a dynamic value: report the joined spells.
        if matches!(&issue, Some(Issue { kind: IssueKind::DynamicValue, offset })
                if *offset >= component_target_range.start)
            && Self::merged_spell(target).is_some()
        {
            issue = None;
        }
        if issue.is_none() && spell_syntax::has_interpolation(target) {
            issue = Some(Issue {
                kind: IssueKind::DynamicValue,
                offset: component_target_range.start,
            });
        }
        if let Some(issue) = issue {
            let prefix = issue.offset < component_target_range.start;
            return Err(Self::syntax_error(
                if prefix { raw } else { target },
                issue.kind,
                prefix,
                span,
                &source,
            ));
        }

        if !expansion_stack.rewriting && scroll_definition.is_none() {
            expansion_stack.charge(1, span, &source)?;
        }

        let parts = SpellParts {
            area: area_range,
            clause: clause_range,
            component: component_range,
            component_target: component_target_range.clone(),
        };
        let mut spell = Spell {
            raw_spell: raw.to_owned(),
            scroll_spells: None,
            span,
            source: source.clone(),
            parts: Some(parts),
            selector_prefixes: None,
            declaration_group: false,
            area_value: None,
            clause_value: None,
        };
        let area_value = Self::area_value(spell.area(), names);
        spell.area_value = area_value;
        let clause_value = Self::clause_value(spell.clause(), names);
        spell.clause_value = clause_value.map_err(|(_, message, help)| match &source {
            Some(src) => GrimoireCssError::InvalidSpellFormat {
                message: message.clone(),
                span,
                label: "Error in this spell".to_string(),
                help: Some(help.clone()),
                source_file: Some(src.clone()),
            },
            None => GrimoireCssError::InvalidInput(format!("{message}\n{help}")),
        })?;

        if let Some(scroll_def) = scroll_definition {
            spell.scroll_spells = Self::parse_scroll(
                spell.component(),
                scroll_def,
                spell.component_target(),
                shared_spells,
                scrolls,
                names,
                span,
                source.clone(),
                expansion_stack,
            )?;
            if spell.scroll_spells.is_none() && !expansion_stack.rewriting {
                expansion_stack.charge(1, span, &source)?;
            }
        } else {
            let fail = |message: String, help: String| {
                Err(match &source {
                    Some(src) => GrimoireCssError::InvalidSpellFormat {
                        message,
                        span,
                        label: "Error in this spell".to_string(),
                        help: Some(help),
                        source_file: Some(src.clone()),
                    },
                    None => GrimoireCssError::InvalidInput(format!("{message}\n{help}")),
                })
            };
            // Borrowed from `raw`, so that the declarations can be stored in `spell`.
            let property = component;
            let declarations = Self::declarations(target);
            if declarations.len() > 1 {
                // `color:navy;opacity:0.8`: each declaration is a spell of its own with the class,
                // the area and the clause of this spell, as the spells of a scroll are.
                let mut leaves = Vec::with_capacity(declarations.len());
                for (index, declaration) in declarations.iter().enumerate() {
                    if declaration.is_empty() {
                        return fail(
                            format!("'{raw}' has nothing between two ';'."),
                            "Write one ';' between two property:value parts: color:navy;opacity:0.8"
                                .to_string(),
                        );
                    }
                    let text = match index {
                        0 => format!("{property}:{declaration}"),
                        _ => (*declaration).to_string(),
                    };
                    let name = text.split_once(':').map_or(text.as_str(), |(name, _)| name);
                    if Self::check_raw_scroll_spells(name, scrolls)
                        .is_some_and(|definition| !definition.declared_property)
                    {
                        return fail(
                            format!("'{name}' in '{raw}' is a scroll, not property:value."),
                            format!(
                                "After ';' write property:value. Write the scroll as a separate class: class=\"… {name}\""
                            ),
                        );
                    }
                    let leaf = Self::new_impl(
                        &text,
                        shared_spells,
                        scrolls,
                        names,
                        span,
                        source.clone(),
                        expansion_stack,
                    )?;
                    match leaf {
                        Some(leaf)
                            if leaf.scroll_spells.is_none()
                                && leaf.area().is_empty()
                                && leaf.clause().is_empty() =>
                        {
                            leaves.push(leaf);
                        }
                        Some(_) => {
                            return fail(
                                format!("'{text}' in '{raw}' has its own area or clause."),
                                "Write the area and the clause one time, before the first property: md__{:hover}color:navy;opacity:0.8".to_string(),
                            );
                        }
                        None => {
                            let hint = text
                                .split_once(':')
                                .and_then(|(name, value)| {
                                    Self::similar_property(name)
                                        .map(|known| format!(" Did you mean {known}:{value}?"))
                                })
                                .unwrap_or_default();
                            return fail(
                                format!("'{text}' in '{raw}' is not property:value.{hint}"),
                                "After ';' write property:value with a CSS property name: color:navy;opacity:0.8".to_string(),
                            );
                        }
                    }
                }
                spell.scroll_spells = Some(leaves);
                spell.declaration_group = true;
            } else if let Some(first) = Self::merged_spell(spell.component_target()) {
                let (nested, corrected) =
                    Self::separate_merged_spells(raw, component_target_range, first);
                return fail(
                    format!(
                        "The value of '{property}' contains another spell, '{nested}'. An underscore joins these spells."
                    ),
                    format!(
                        "Put a space between spells. Write '_' only for a space inside one value.\n\
Correct: {corrected}\n\nSpell: '{raw}'"
                    ),
                );
            }
            if !spell.declaration_group
                && let Some(fixed) = Self::math_without_spaces(spell.component_target())
            {
                let operator = if fixed.contains("_+_") { '+' } else { '-' };
                return fail(
                    format!(
                        "The value of '{property}' has '{operator}' without spaces, and a browser drops it. '{operator}' needs a space on each side."
                    ),
                    format!(
                        "Write '_' for each space.\nCorrect: {}{property}:{fixed}",
                        &raw[..spell.parts.as_ref().map_or(0, |p| p.component.start)]
                    ),
                );
            }
        }

        Self::check_area(&spell, span, &source)?;
        Self::check_clause(&spell, span, &source)
            .map_err(|error| spell.with_clause_reference_note(error))?;
        Ok(Some(spell))
    }

    /// `{a}color:red` would write `.ca`, another class.
    fn check_clause(
        spell: &Spell,
        span: (usize, usize),
        source: &Option<Arc<SourceFile>>,
    ) -> Result<(), GrimoireCssError> {
        let clause = spell.clause();
        if clause.is_empty() {
            return Ok(());
        }
        // `{{:hover}}color:red` has the clause in two pairs of braces.
        if let Some(inner) = clause
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
        {
            let raw = &spell.raw_spell;
            let fixed = raw.replacen(&format!("{{{clause}}}"), &format!("{{{inner}}}"), 1);
            let message = format!("The clause '{{{clause}}}' has two pairs of braces.");
            let help = format!("Write one pair of braces.\nCorrect: {fixed}");
            return Err(match source {
                Some(src) => GrimoireCssError::InvalidSpellFormat {
                    message,
                    span,
                    label: "Error in this spell".to_string(),
                    help: Some(help),
                    source_file: Some(src.clone()),
                },
                None => GrimoireCssError::InvalidInput(format!("{message}\n{help}")),
            });
        }
        for part in Self::top_level_parts(clause) {
            if Self::has_nesting_selector(part) {
                continue;
            }
            if part.starts_with(|c: char| c.is_alphanumeric() || c == '-' || !c.is_ascii()) {
                let raw = &spell.raw_spell;
                let name = part
                    .split(|c: char| !(c.is_alphanumeric() || c == '-'))
                    .next()
                    .unwrap_or(part);
                let is_pseudo = PseudoKind::of(name) == PseudoKind::PseudoClass
                    && !HTML_TAGS.contains(&name.to_ascii_lowercase().as_str());
                let start = if is_pseudo { ":" } else { "_" };
                let fixed = raw.replacen(
                    &format!("{{{clause}}}"),
                    &format!(
                        "{{{}}}",
                        clause.replacen(part, &format!("{start}{part}"), 1)
                    ),
                    1,
                );
                let message = format!(
                    "The clause '{{{clause}}}' starts with a name, so it joins the class: the selector matches nothing."
                );
                let help = if is_pseudo {
                    format!(
                        "'{name}' is a pseudo-class. Use ':' to test the element with the spell.\n\
If that element has the state, use this form.\nCorrect: {fixed}\n\
For a condition on an ancestor, put its selector before '&'.\n\
For example, {{details[open]_&}}color:navy tests the enclosing details."
                    )
                } else {
                    format!(
                        "The clause comes right after the class. For a descendant, start it with '_'.\nCorrect: {fixed}"
                    )
                };
                return Err(match source {
                    Some(src) => GrimoireCssError::InvalidSpellFormat {
                        message,
                        span,
                        label: "Error in this spell".to_string(),
                        help: Some(help),
                        source_file: Some(src.clone()),
                    },
                    None => GrimoireCssError::InvalidInput(format!("{message}\n{help}")),
                });
            }
        }
        Ok(())
    }

    /// The parts of a clause between commas outside `(...)`, `[...]` and quotes.
    pub(crate) fn top_level_parts(clause: &str) -> Vec<&str> {
        if !clause.contains(',') {
            return vec![clause];
        }
        let (mut parts, mut start) = (Vec::new(), 0);
        for (index, ch) in Self::top_level_structure::<true>(clause) {
            if ch == ',' {
                parts.push(&clause[start..index]);
                start = index + 1;
            }
        }
        parts.push(&clause[start..]);
        parts
    }

    /// Byte offsets of structural `&`, including inside selector functions.
    pub(crate) fn nesting_selector_offsets(clause: &str) -> impl Iterator<Item = usize> + '_ {
        Self::top_level_structure::<false>(clause)
            .filter_map(|(offset, ch)| (ch == '&').then_some(offset))
    }

    pub(crate) fn has_nesting_selector(clause: &str) -> bool {
        clause.contains('&') && Self::nesting_selector_offsets(clause).next().is_some()
    }

    /// '_' is a space and '|_' is an underscore, with no other exceptions.
    pub(crate) fn spaces(text: &str) -> String {
        if !text.contains('_') {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '|' if chars.peek() == Some(&'_') => {
                    chars.next();
                    out.push('_');
                }
                '_' => out.push(' '),
                _ => out.push(ch),
            }
        }
        out
    }

    /// Arguments of a scroll: '_' separates them, and '|_' stays in one argument.
    fn scroll_arguments(target: &str) -> Vec<&str> {
        let (mut parts, mut start) = (Vec::new(), 0);
        let bytes = target.as_bytes();
        for (index, &byte) in bytes.iter().enumerate() {
            if byte == b'_' && (index == 0 || bytes[index - 1] != b'|') {
                parts.push(&target[start..index]);
                start = index + 1;
            }
        }
        parts.push(&target[start..]);
        parts
    }

    /// `hover:color:red`, `md:color:red`, `md:hover:color:red`: one fix exists.
    fn fix_of_state_form(raw: &str) -> Option<String> {
        if raw.contains('{') || raw.starts_with('[') {
            return None;
        }
        let mut parts = Vec::new();
        let (mut depth, mut start) = (0usize, 0);
        for (index, byte) in raw.bytes().enumerate() {
            match byte {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth = depth.saturating_sub(1),
                b':' if depth == 0 => {
                    parts.push(&raw[start..index]);
                    start = index + 1;
                }
                _ => {}
            }
        }
        let value = &raw[start..];
        let (property, heads) = parts.split_last()?;
        // `hover:md__color:red`: the area stands before the property.
        let (written_area, property) = property.rsplit_once("__").unwrap_or(("", property));
        if heads.is_empty() || !Self::is_known_property(property) || value.is_empty() {
            return None;
        }
        let mut area = String::new();
        if !written_area.is_empty() {
            if !Self::is_area(written_area) {
                return None;
            }
            area.push_str(written_area);
            area.push_str("__");
        }
        let mut clause = String::new();
        for head in heads {
            match PseudoKind::of(head) {
                PseudoKind::Area => {
                    area.push_str(head);
                    area.push_str("__");
                }
                PseudoKind::PseudoClass => {
                    clause.push(':');
                    clause.push_str(head);
                }
                PseudoKind::PseudoElement => {
                    clause.push_str("::");
                    clause.push_str(head);
                }
                PseudoKind::Unknown => return None,
            }
        }
        let clause = if clause.is_empty() {
            String::new()
        } else {
            format!("{{{clause}}}")
        };
        Some(format!("{area}{clause}{property}:{value}"))
    }

    /// Why a token outside a class attribute would not build, or `None`. The caller excludes scrolls.
    /// Values with `$` or a Grimoire function depend on the config, so the build checks them.
    pub(crate) fn problem_outside_class(raw: &str) -> Option<String> {
        // `{$dark}color:white`: the name is in the config, which this check does not have. The
        // build checks the token with its settings.
        if Self::clause_value(&raw[Self::prefix_ranges(raw).1], ProjectNames::none())
            .is_err_and(|(code, _, _)| code == "unknown_clause_name")
        {
            return None;
        }
        let spell = match Self::new(raw, &HashSet::new(), &None, (0, raw.len()), None) {
            Ok(spell) => spell,
            Err(error) => {
                return Some(format!(
                    "'{raw}' is outside a class attribute and does not build, so the build ignores it. {}",
                    error.to_string().lines().next().unwrap_or_default()
                ));
            }
        }?;
        let (name, value) = (spell.component(), spell.component_target());
        if name == "g-anim" || Self::target_uses_grimoire_syntax(value) {
            return None;
        }
        let css = format!(".x{{{}:{}}}", name.replace("|_", "_"), Self::spaces(value));
        lightningcss::stylesheet::StyleSheet::parse(
            &css,
            lightningcss::stylesheet::ParserOptions::default(),
        )
        .err()
        .map(|_| {
            format!(
                "'{raw}' is outside a class attribute and makes CSS that is not valid, so the build ignores it."
            )
        })
    }

    fn target_uses_grimoire_syntax(value: &str) -> bool {
        value.contains('$')
            || value.contains("mrs(")
            || value.contains("mfs(")
            || value.contains("g-")
    }

    pub(crate) fn ambient_needs_generation(
        raw: &str,
        scrolls: &Option<HashMap<String, ScrollDefinition>>,
    ) -> bool {
        Self::has_prefix_syntax(raw)
            || raw.split_once(':').map_or_else(
                || Self::check_raw_scroll_spells(raw, scrolls).is_some(),
                |(name, value)| {
                    Self::check_raw_scroll_spells(name, scrolls).is_some()
                        || matches!(name, "g-anim" | "animation" | "animation-name")
                        || Self::target_uses_grimoire_syntax(value)
                },
            )
    }

    /// What the build says about a token that does not stop it. `None` for
    /// ordinary classes and spells without a question. Called for each unique class of a build.
    pub(crate) fn advisory(
        raw: &str,
        scrolls: &Option<HashMap<String, ScrollDefinition>>,
        names: &ProjectNames,
    ) -> Option<Advisory> {
        if !raw.contains(':') {
            return None;
        }
        let (area_range, clause_range, rest) = Self::prefix_ranges(raw);
        let (component, target) = raw[rest..].split_once(':')?;
        let area = &raw[area_range];
        // The advice is about the selector, so a clause name gives its value. A wrong
        // name stops the build with its own error.
        let clause_value = Self::clause_value(&raw[clause_range.clone()], names)
            .ok()
            .flatten();
        let clause = clause_value.as_deref().unwrap_or(&raw[clause_range]);
        if let Some(message) = Self::misplaced_prefix_advisory(raw, component, names) {
            return Some(Advisory::new("misplaced_prefix", message));
        }
        if Self::check_raw_scroll_spells(component, scrolls).is_some()
            && !Self::is_declared_property(component, scrolls)
        {
            return Self::clause_advisory(clause)
                .or_else(|| Self::pseudo_class_advisory(clause, &raw[rest..]))
                .or_else(|| Self::at_rule_advisory(area));
        }
        let plausible = Self::is_plausible_component_name(component);
        let known = plausible
            && (Self::is_known_property(component)
                || Self::is_declared_property(component, scrolls));
        if known {
            if !area.is_empty() && !Self::is_area_of(area, names) {
                let fixed = Self::fix_of_state_area(area, &raw[rest..]);
                let project_areas = if names.areas.is_empty() {
                    String::new()
                } else {
                    let known: Vec<&str> = names.areas.keys().map(String::as_str).collect();
                    format!(", an area of the project ({})", known.join(", "))
                };
                return Some(match fixed {
                    Some(fixed) => Advisory::new(
                        "state_as_area",
                        format!(
                            "'{area}' is a state, not an area, so the build ignores this class. Write {fixed}."
                        ),
                    ),
                    None => Advisory::new(
                        "not_an_area",
                        format!(
                            "'{area}' is not an area, so the build ignores this class. Use a built-in area (sm, md, lg, xl, 2xl){project_areas}, a media query in parentheses or an at-rule."
                        ),
                    ),
                });
            }
            if target.is_empty() && !component.starts_with("--") {
                return Some(Advisory::new(
                    "empty_value",
                    format!(
                        "'{raw}' has no value, so it makes no CSS. A space ends a class: write {component}:value."
                    ),
                ));
            }
            if raw.ends_with(';') {
                return Some(Advisory::new(
                    "trailing_semicolon",
                    format!(
                        "'{raw}' ends with ';'. The build wrote the rule without it. Write ';' only between two property:value parts."
                    ),
                ));
            }
            return Self::clause_advisory(clause)
                .or_else(|| Self::pseudo_class_advisory(clause, &raw[rest..]))
                .or_else(|| Self::at_rule_advisory(area));
        }
        if !plausible {
            return None;
        }
        let similar = Self::similar_property(component);
        let with_prefix = !clause.is_empty() || Self::is_area_of(area, names);
        if with_prefix {
            let hint = similar.map_or(String::new(), |name| format!(" Did you mean {name}?"));
            return Some(Advisory::new(
                "unknown_property",
                format!(
                    "'{component}' is not a known CSS property. The build wrote it as it is.{hint} Declare your own names in \"properties\" in the config."
                ),
            ));
        }
        if !area.is_empty() || target.is_empty() || FOREIGN_PREFIXES.contains(&component) {
            return None;
        }
        similar.map(|name| {
            Advisory::new(
                "similar_property",
                format!("'{raw}' is an ordinary class: '{component}' is not a CSS property. Did you mean {name}:{target}?"),
            )
        })
    }

    /// A known property after text that is not a prefix: `{_a}md__color:red`, `[&:first-child]left:0`,
    /// `[aria-current=page]:color:red`, `enabled:{:hover}color:red`. The build ignores the class.
    fn misplaced_prefix_advisory(
        raw: &str,
        component: &str,
        names: &ProjectNames,
    ) -> Option<String> {
        // `{_a}md__color:red`: the area comes first.
        if let Some(open) = raw
            .starts_with('{')
            .then_some(())
            .and_then(|()| raw.find('}'))
            && let Some((area, property)) = component.rsplit_once("__")
            && Self::is_area_of(area, names)
            && Self::is_known_property(property)
        {
            return Some(format!(
                "The area comes before the clause, so the build ignores this class. Write {area}__{}{property}{}.",
                &raw[..=open],
                &raw[open + 1 + area.len() + 2 + property.len()..],
            ));
        }
        let close = raw.rfind([']', '}'])?;
        let tail = &raw[close + 1..];
        let spelled = tail.strip_prefix(':').unwrap_or(tail);
        let (name, value) = spelled.split_once(':')?;
        // `{:hover}color:red` is a spell; a clause at the start is not what this check is for.
        let starts_as_spell = raw.starts_with('{')
            || (Self::prefix_ranges(raw).0.end > 0 && !Self::prefix_ranges(raw).1.is_empty());
        if starts_as_spell || value.is_empty() || !Self::is_known_property(name) {
            return None;
        }
        let fixed = Self::spell_form_of(raw)
            .map_or_else(|| Self::bracket_form_of(raw, close, name, value), Some);
        Some(format!(
            "'{raw}' is not a spell, so the build ignores it. A spell is area__{{clause}}property:value.{}",
            fixed.map_or(String::new(), |fixed| format!(" Write {fixed}."))
        ))
    }

    /// `md__[data-x]:color:red` to `md__{[data-x]}color:red`.
    fn bracket_form_of(raw: &str, close: usize, name: &str, value: &str) -> Option<String> {
        let open = raw.find('[')?;
        let (area, inner) = (&raw[..open], &raw[open + 1..close]);
        if !(area.is_empty() || area.ends_with("__")) || raw.as_bytes()[close] != b']' {
            return None;
        }
        let clause = if inner.starts_with(':') {
            inner.to_string()
        } else {
            format!("[{inner}]")
        };
        Some(format!("{area}{{{clause}}}{name}:{value}"))
    }

    /// `hover__color:red` to `{:hover}color:red`.
    fn fix_of_state_area(area: &str, rest: &str) -> Option<String> {
        (PseudoKind::of(area) == PseudoKind::PseudoClass).then(|| format!("{{:{area}}}{rest}"))
    }

    /// A name after one ':' in a clause that no browser reads as a pseudo-class.
    fn pseudo_class_advisory(clause: &str, rest: &str) -> Option<Advisory> {
        let bytes = clause.as_bytes();
        let (mut depth, mut quote, mut index) = (0usize, None, 0);
        while index < bytes.len() {
            let byte = bytes[index];
            if let Some(end) = quote {
                if byte == end {
                    quote = None;
                }
            } else {
                match byte {
                    b'\'' | b'"' => quote = Some(byte),
                    b'(' | b'[' => depth += 1,
                    b')' | b']' => depth = depth.saturating_sub(1),
                    b':' if depth == 0 => {
                        if bytes.get(index + 1) == Some(&b':') {
                            index += 2;
                            continue;
                        }
                        let tail = &clause[index + 1..];
                        let name = tail
                            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                            .next()
                            .unwrap_or(tail);
                        match PseudoKind::of(name) {
                            PseudoKind::PseudoClass => {}
                            PseudoKind::PseudoElement => {
                                return Some(Advisory::new(
                                    "pseudo_element_with_one_colon",
                                    format!(
                                        "'{name}' is a pseudo-element, so ':{name}' matches nothing. Write {{::{name}}}{rest}."
                                    ),
                                ));
                            }
                            PseudoKind::Area => {
                                return Some(Advisory::new(
                                    "area_as_pseudo_class",
                                    format!(
                                        "'{name}' is an area, not a pseudo-class, so the selector matches nothing. Write {name}__{rest}."
                                    ),
                                ));
                            }
                            PseudoKind::Unknown if name == "dark" => {
                                return Some(Advisory::new(
                                    "unknown_pseudo_class",
                                    "':dark' is not a CSS pseudo-class, so the selector matches nothing. For a dark theme, use var(--name) in the spell and set the variable in cssVariables, or write (prefers-color-scheme:dark)__."
                                        .to_string(),
                                ));
                            }
                            PseudoKind::Unknown => {
                                return Some(Advisory::new(
                                    "unknown_pseudo_class",
                                    format!(
                                        "':{name}' is not a CSS pseudo-class that the build knows. The build wrote it as it is."
                                    ),
                                ));
                            }
                        }
                    }
                    _ => {}
                }
            }
            index += 1;
        }
        None
    }

    fn at_rule_advisory(area: &str) -> Option<Advisory> {
        Self::area_parts(area).into_iter().find_map(|part| {
            let name = part.strip_prefix('@')?;
            let name = name.split(['_', '(']).next().unwrap_or(name);
            (!AT_RULES.contains(&name)).then(|| {
                Advisory::new(
                    "unknown_at_rule",
                    format!(
                        "'@{name}' is not an at-rule that the build knows. The build wrote it as it is."
                    ),
                )
            })
        })
    }

    fn clause_advisory(clause: &str) -> Option<Advisory> {
        // `{&div}`: the name continues the class.
        let bytes = clause.as_bytes();
        for (index, &byte) in bytes.iter().enumerate() {
            if byte == b'&'
                && bytes
                    .get(index + 1)
                    .is_some_and(|next| next.is_ascii_alphanumeric() || *next == b'-')
            {
                return Some(Advisory::new(
                    "name_after_ampersand",
                    format!(
                        "In '{{{clause}}}', the name after '&' continues the class, so the selector matches nothing. Write the name before '&'."
                    ),
                ));
            }
        }
        // `{.my_class}`: '_' is a space, and `class` is not an HTML tag.
        let (mut depth, mut quote) = (0usize, None);
        for (index, &byte) in bytes.iter().enumerate() {
            if let Some(end) = quote {
                if byte == end {
                    quote = None;
                }
                continue;
            }
            match byte {
                b'\'' | b'"' => quote = Some(byte),
                b'[' => depth += 1,
                b']' => depth = depth.saturating_sub(1),
                b'_' if depth == 0 && (index == 0 || bytes[index - 1] != b'|') => {
                    let name_end = clause[index + 1..]
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                        .map_or(clause.len(), |at| index + 1 + at);
                    let name = &clause[index + 1..name_end];
                    if index > 0
                        && !name.is_empty()
                        && !name.contains('-')
                        && !bytes[index - 1].eq(&b'_')
                        && name != "and"
                        && !HTML_TAGS.contains(&name.to_ascii_lowercase().as_str())
                    {
                        let fixed = format!("{}|_{}", &clause[..index], &clause[index + 1..]);
                        return Some(Advisory::new(
                            "underscore_in_clause",
                            format!(
                                "In '{{{clause}}}', '_' is a space, and '{name}' is not an HTML tag. For an underscore, write {{{fixed}}}."
                            ),
                        ));
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// A property one edit from the name, for messages only. Names shorter than 4 letters are too unspecific.
    fn similar_property(name: &str) -> Option<&'static str> {
        if name.len() < 4 || name.len() > 40 {
            return None;
        }
        super::component::full_property_names()
            .find(|known| known.len().abs_diff(name.len()) <= 1 && one_edit_apart(known, name))
    }

    /// HTML attribute names that are not CSS properties. The list is for the message only.
    fn is_html_attribute(name: &str) -> bool {
        name.starts_with("data-")
            || name.starts_with("aria-")
            || matches!(
                name,
                "action"
                    | "alt"
                    | "class"
                    | "for"
                    | "href"
                    | "id"
                    | "lang"
                    | "method"
                    | "name"
                    | "placeholder"
                    | "rel"
                    | "role"
                    | "src"
                    | "style"
                    | "tabindex"
                    | "target"
                    | "title"
                    | "type"
                    | "value"
            )
    }

    /// A token that is not a spell, with selector text outside its `[...]`, `{...}` and `(...)` groups: '&'
    /// next to '_', '+', '~' or '>', or a combinator written with '_'. Groups hold a clause, an area or a
    /// Tailwind arbitrary variant (`[&_p]:mt-2`); code such as `a&&b` has no combinator.
    fn is_selector_class(raw: &str) -> bool {
        let mut outside = String::with_capacity(raw.len());
        let mut depth = 0usize;
        for c in raw.chars() {
            match c {
                '[' | '{' | '(' => depth += 1,
                ']' | '}' | ')' => depth = depth.saturating_sub(1),
                _ if depth == 0 => outside.push(c),
                _ => {}
            }
        }
        let bytes = outside.as_bytes();
        let near_amp = bytes.iter().enumerate().any(|(i, &b)| {
            b == b'&'
                && [i.checked_sub(1), Some(i + 1)]
                    .into_iter()
                    .flatten()
                    .filter_map(|j| bytes.get(j))
                    .any(|n| matches!(n, b'_' | b'+' | b'~' | b'>'))
        });
        near_amp || ["_+_", "_~_", "_>_"].iter().any(|c| outside.contains(c))
    }

    /// A token in a form that has one spell form.
    fn unknown_form_error(
        raw: &str,
        fixed: Option<String>,
        span: (usize, usize),
        source: &Option<Arc<SourceFile>>,
    ) -> GrimoireCssError {
        let message = format!("'{raw}' is not a spell. The build cannot read this form.");
        let mut help =
            "A spell is area__{clause}property:value. Each prefix is optional, in this order.\n\
{:hover}color:red {::marker}display:none {.card:hover_&}color:red md__gap:8px"
                .to_string();
        if let Some(fixed) = fixed {
            help.push_str(&format!("\nCorrect: {fixed}"));
        }
        match source {
            Some(src) => GrimoireCssError::InvalidSpellFormat {
                message,
                span,
                label: "This is not a spell".to_string(),
                help: Some(help),
                source_file: Some(src.clone()),
            },
            None => GrimoireCssError::InvalidInput(format!("{message}\n{help}")),
        }
    }

    /// The spell form of `[&:x]p:v` (an arbitrary variant of Tailwind): `{:x}p:v`.
    fn spell_form_of(raw: &str) -> Option<String> {
        let rest = raw.strip_prefix("[&")?;
        let close = Self::closing_bracket(rest, b'[', b']')?;
        Some(format!("{{{}}}{}", &rest[..close], &rest[close + 1..]))
    }

    /// The offset of the bracket that closes a group whose opening bracket is just before `text`.
    fn closing_bracket(text: &str, open: u8, close: u8) -> Option<usize> {
        let (mut depth, mut quote, mut escaped) = (1usize, None, false);
        for (index, ch) in chars_without_comments(text) {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            let Ok(byte) = u8::try_from(u32::from(ch)) else {
                continue;
            };
            if let Some(end) = quote {
                if byte == end {
                    quote = None;
                }
            } else if matches!(byte, b'\'' | b'"') {
                quote = Some(byte);
            } else if byte == open {
                depth += 1;
            } else if byte == close {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
        }
        None
    }

    fn selector_class_error(
        raw: &str,
        span: (usize, usize),
        source: &Option<Arc<SourceFile>>,
    ) -> GrimoireCssError {
        let message = format!(
            "'{raw}' is not a spell. Grimoire has no selector classes: the spells after it apply always."
        );
        let help = "A class is a spell (property:value) or a plain class name. There is no other syntax.\n\
For a CSS rule with several properties, join them with ';' in one spell.\n\
A spell can use the state of another element. Put the spell on the element that changes, and write & for it.\n\
Example, on the label: {#a:checked_+_&}background-color:white;color:black\n\
Or put the spell on the element with the state: {:checked_+_.label}background-color:white"
            .to_string();
        match source {
            Some(src) => GrimoireCssError::InvalidSpellFormat {
                message,
                span,
                label: "This class is not a spell".to_string(),
                help: Some(help),
                source_file: Some(src.clone()),
            },
            None => GrimoireCssError::InvalidInput(format!("{message}\n{help}")),
        }
    }

    fn check_raw_scroll_spells<'a>(
        scroll_name: &str,
        scrolls: &'a Option<HashMap<String, ScrollDefinition>>,
    ) -> Option<&'a ScrollDefinition> {
        scrolls.as_ref()?.get(scroll_name)
    }

    #[allow(clippy::too_many_arguments)]
    fn parse_scroll(
        scroll_name: &str,
        scroll_def: &ScrollDefinition,
        component_target: &str,
        shared_spells: &HashSet<String>,
        scrolls: &Option<HashMap<String, ScrollDefinition>>,
        names: &ProjectNames,
        span: (usize, usize),
        source: Option<Arc<SourceFile>>,
        expansion_stack: &mut ExpansionBudget,
    ) -> Result<Option<Vec<Spell>>, GrimoireCssError> {
        let key = if component_target.is_empty() {
            scroll_name.to_string()
        } else {
            format!("{scroll_name}:{component_target}")
        };

        if let Some(start) = expansion_stack.stack.iter().position(|k| k == &key) {
            let mut cycle = expansion_stack.stack[start..].to_vec();
            cycle.push(key.clone());
            let message = format!("Cycle detected in scroll expansion: {}", cycle.join(" -> "));

            if let Some(src) = &source {
                return Err(GrimoireCssError::InvalidSpellFormat {
                    message,
                    span,
                    label: "Error in this spell".to_string(),
                    help: Some(
                        "Fix the scroll definitions so they don't reference each other in a cycle."
                            .to_string(),
                    ),
                    source_file: Some(src.clone()),
                });
            }

            return Err(GrimoireCssError::InvalidInput(message));
        }

        if expansion_stack.stack.len() >= super::input_limits::MAX_SCROLL_DEPTH {
            let error = super::input_limits::exceeded(
                "scroll expansion depth",
                super::input_limits::MAX_SCROLL_DEPTH,
                span,
            );
            return Err(match &source {
                Some(source) => error.with_source(source.clone()),
                None => error,
            });
        }
        expansion_stack.stack.push(key);
        let result: Result<Option<Vec<Spell>>, GrimoireCssError> = (|| {
            let scroll_variables: Vec<&str> = if component_target.is_empty() {
                Vec::new()
            } else {
                Self::scroll_arguments(component_target)
            };
            let count_of_variables = scroll_variables.len();

            // Select overload by argument count if present.
            let overload_key = count_of_variables.to_string();
            let overload_spells_opt = scroll_def
                .spells_by_args
                .as_ref()
                .and_then(|m| m.get(&overload_key));

            // If spellsByArgs exists but no matching arity is defined:
            // - for 0 args: treat it as "no overload" and compile base spells only
            // - for N>0: keep strictness (likely a user mistake / unsupported arity)
            if count_of_variables > 0
                && let Some(map) = &scroll_def.spells_by_args
                && !map.is_empty()
                && overload_spells_opt.is_none()
            {
                let mut available: Vec<_> = map.keys().cloned().collect();
                available.sort();
                let message = format!(
                    "No overload for scroll '{scroll_name}' with {count_of_variables} arguments"
                );

                if let Some(src) = &source {
                    return Err(GrimoireCssError::InvalidSpellFormat {
                        message,
                        span,
                        label: "Error in this spell".to_string(),
                        help: Some(format!(
                            "Define spellsByArgs['{count_of_variables}'] for this scroll, or pass one of the supported arities: {}",
                            available.join(", ")
                        )),
                        source_file: Some(src.clone()),
                    });
                } else {
                    return Err(GrimoireCssError::InvalidInput(message));
                }
            }

            // Build selected spells: base + overload.
            let mut selected: Vec<&String> = scroll_def.spells.iter().collect();
            if let Some(overload_spells) = overload_spells_opt {
                selected.extend(overload_spells.iter());
            }

            if selected.is_empty() {
                return Ok(None);
            }

            // Keep strictness: the provided arg count must match what the selected spells require.
            let expected_arity = Self::infer_expected_scroll_arity(&selected);
            if expected_arity != count_of_variables {
                let message = format!(
                    "The scroll '{scroll_name}' needs {expected_arity} argument(s), but the spell gives {count_of_variables}.",
                );

                if let Some(src) = &source {
                    return Err(GrimoireCssError::InvalidSpellFormat {
                        message,
                        span,
                        label: "Error in this spell".to_string(),
                        help: Some(if expected_arity == 0 {
                            format!(
                                "This scroll has no '$'. Write only its name: class=\"{scroll_name}\""
                            )
                        } else {
                            "Give each argument in order. Separate the arguments with '_': card:arg1_arg2_arg3."
                                .to_string()
                        }),
                        source_file: Some(src.clone()),
                    });
                } else {
                    return Err(GrimoireCssError::InvalidInput(message));
                }
            }

            let mut sequential_index: usize = 0;
            let mut spells = Vec::with_capacity(selected.len());

            for raw_spell in selected {
                super::input_limits::check_token_bytes(raw_spell.len(), span).map_err(|error| {
                    match &source {
                        Some(source) => error.with_source(source.clone()),
                        None => error,
                    }
                })?;
                let places = Self::argument_places(raw_spell);
                if !places.is_empty() {
                    // Each place takes an argument: `$` the next one, `$N` the Nth one.
                    let mut variabled_raw_spell = String::with_capacity(raw_spell.len());
                    let mut copied = 0;
                    for (placeholder_pos, digits_len) in places {
                        let explicit_index = if digits_len == 0 {
                            None
                        } else {
                            raw_spell[placeholder_pos + 1..placeholder_pos + 1 + digits_len]
                                .parse::<usize>()
                                .ok()
                        };
                        let arg_index_0_based = if let Some(one_based) = explicit_index {
                            if one_based == 0 {
                                let message = format!(
                                    "Invalid placeholder '$0' in scroll '{scroll_name}' (arguments are 1-based: $1, $2, ...)"
                                );
                                if let Some(src) = &source {
                                    return Err(GrimoireCssError::InvalidSpellFormat {
                                        message,
                                        span,
                                        label: "Error in this spell".to_string(),
                                        help: Some("Use $1 for the first argument.".to_string()),
                                        source_file: Some(src.clone()),
                                    });
                                }
                                return Err(GrimoireCssError::InvalidInput(message));
                            }
                            one_based - 1
                        } else {
                            let idx = sequential_index;
                            sequential_index += 1;
                            idx
                        };
                        if arg_index_0_based >= scroll_variables.len() {
                            let message = format!(
                                "Scroll '{scroll_name}' references argument {} but only {count_of_variables} were provided",
                                arg_index_0_based + 1
                            );
                            if let Some(src) = &source {
                                return Err(GrimoireCssError::InvalidSpellFormat {
                                    message,
                                    span,
                                    label: "Error in this spell".to_string(),
                                    help: Some(
                                        "Pass enough arguments separated by '_' (underscores), or fix the scroll definition placeholders."
                                            .to_string(),
                                    ),
                                    source_file: Some(src.clone()),
                                });
                            }
                            return Err(GrimoireCssError::InvalidInput(message));
                        }
                        variabled_raw_spell.push_str(&raw_spell[copied..placeholder_pos]);
                        variabled_raw_spell.push_str(scroll_variables[arg_index_0_based]);
                        copied = placeholder_pos + 1 + digits_len;
                    }
                    variabled_raw_spell.push_str(&raw_spell[copied..]);
                    super::input_limits::check_token_bytes(variabled_raw_spell.len(), span)
                        .map_err(|error| match &source {
                            Some(source) => error.with_source(source.clone()),
                            None => error,
                        })?;

                    let spell = Spell::new_impl(
                        &variabled_raw_spell,
                        shared_spells,
                        scrolls,
                        names,
                        span,
                        source.clone(),
                        expansion_stack,
                    )?
                    .ok_or_else(|| {
                        Self::not_a_spell_in_scroll(scroll_name, raw_spell, span, &source)
                    })?;
                    Self::push_flattened_spell(
                        spell,
                        &mut spells,
                        shared_spells,
                        scrolls,
                        names,
                        span,
                        source.clone(),
                        expansion_stack,
                    )?;
                } else {
                    let spell = Spell::new_impl(
                        raw_spell,
                        shared_spells,
                        scrolls,
                        names,
                        span,
                        source.clone(),
                        expansion_stack,
                    )?
                    .ok_or_else(|| {
                        Self::not_a_spell_in_scroll(scroll_name, raw_spell, span, &source)
                    })?;
                    Self::push_flattened_spell(
                        spell,
                        &mut spells,
                        shared_spells,
                        scrolls,
                        names,
                        span,
                        source.clone(),
                        expansion_stack,
                    )?;
                }
            }

            if spells.is_empty() {
                Ok(None)
            } else {
                Ok(Some(spells))
            }
        })();

        // Pop our key before returning.
        expansion_stack.stack.pop();
        result
    }

    /// An element of a scroll is always a spell. A scroll has no plain classes for
    /// the build to skip, so text that is not a spell stops the build.
    fn not_a_spell_in_scroll(
        scroll_name: &str,
        raw: &str,
        span: (usize, usize),
        source: &Option<Arc<SourceFile>>,
    ) -> GrimoireCssError {
        let message = format!("'{raw}' in the scroll '{scroll_name}' is not a spell.");
        let mut help = "A scroll can hold only spells: property:value.\n\
A state goes in the clause. Example: {:nth-child(even)}background-color:#f2f4f8\n\
A pseudo-element too. Example: {::marker}color:red"
            .to_string();
        if let Some(fixed) = Self::fix_of_state_form(raw) {
            help.push_str(&format!("\nCorrect: {fixed}"));
        }
        match source {
            Some(src) => GrimoireCssError::InvalidSpellFormat {
                message,
                span,
                label: "This spell uses the scroll".to_string(),
                help: Some(help),
                source_file: Some(src.clone()),
            },
            None => GrimoireCssError::InvalidInput(format!("{message}\n{help}")),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_flattened_spell(
        mut spell: Spell,
        out: &mut Vec<Spell>,
        shared_spells: &HashSet<String>,
        scrolls: &Option<HashMap<String, ScrollDefinition>>,
        names: &ProjectNames,
        span: (usize, usize),
        source: Option<Arc<SourceFile>>,
        expansion_stack: &mut ExpansionBudget,
    ) -> Result<(), GrimoireCssError> {
        let Some(children) = spell.scroll_spells.take() else {
            out.push(spell);
            return Ok(());
        };
        // The flattened batch size is known. Geometric growth at every nested
        // scroll otherwise repeatedly allocates and copies large Spell buffers.
        if children.len() > out.capacity() {
            out.try_reserve_exact(children.len()).map_err(|error| {
                GrimoireCssError::RuntimeError(format!(
                    "Scroll expansion allocation failed: {error}"
                ))
            })?;
        }
        let area = spell.area().to_string();
        let clause: Arc<str> = Arc::from(spell.clause());
        let invocation: Arc<str> = Arc::from(spell.component());
        debug_assert!(spell.selector_prefixes.is_none());
        let mut previous_tail: Option<Option<Arc<ScrollSelectorLayer>>> = None;
        let mut previous_prefix = None;
        for mut inner in children {
            debug_assert!(inner.scroll_spells.is_none());
            let tail = inner.selector_prefixes.take();
            let same_tail =
                previous_tail
                    .as_ref()
                    .is_some_and(|previous| match (previous, &tail) {
                        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                        (None, None) => true,
                        _ => false,
                    });
            let prefixes = if same_tail {
                previous_prefix.clone()
            } else {
                previous_tail = Some(tail.clone());
                // Empty clauses are identity layers, but retain the definition chain.
                let prefix = Some(Arc::new(ScrollSelectorLayer {
                    clause: clause.clone(),
                    invocation: invocation.clone(),
                    next: tail,
                }));
                previous_prefix = prefix.clone();
                prefix
            };
            if area.is_empty() {
                inner.selector_prefixes = prefixes;
                out.push(inner);
                continue;
            }
            let bytes = area
                .len()
                .checked_add(2)
                .and_then(|n| n.checked_add(inner.raw_spell.len()))
                .ok_or_else(|| {
                    super::input_limits::exceeded(
                        "token bytes",
                        super::input_limits::MAX_TOKEN_BYTES,
                        span,
                    )
                })?;
            super::input_limits::check_token_bytes(bytes, span).map_err(|error| match &source {
                Some(source) => error.with_source(source.clone()),
                None => error,
            })?;
            let combined = format!("{area}__{}", inner.raw_spell);
            let was_rewriting = expansion_stack.rewriting;
            expansion_stack.rewriting = true;
            let reparsed = Self::new_impl(
                &combined,
                shared_spells,
                scrolls,
                names,
                span,
                source.clone(),
                expansion_stack,
            );
            expansion_stack.rewriting = was_rewriting;
            if let Some(mut reparsed) = reparsed? {
                debug_assert!(reparsed.scroll_spells.is_none());
                reparsed.selector_prefixes = prefixes;
                out.push(reparsed);
            }
        }
        Ok(())
    }

    pub(crate) fn selector_layers(&self) -> impl Iterator<Item = &ScrollSelectorLayer> {
        std::iter::successors(self.selector_prefixes.as_deref(), |layer| {
            layer.next.as_deref()
        })
    }

    /// Stream analyzer keys with one shared selector cache. Source positions remain
    /// on the original invocation and are never inferred from this display spelling.
    #[cfg(feature = "analyzer")]
    pub(crate) fn expanded_spellings(
        &self,
    ) -> impl Iterator<Item = Result<String, GrimoireCssError>> + '_ {
        let leaves = self
            .scroll_spells
            .as_deref()
            .unwrap_or(std::slice::from_ref(self));
        let mut cache = super::selector_composition::SelectorCache::new("&".into());
        let mut validation_cache = super::selector_composition::SelectorCache::new("&".into());
        leaves.iter().map(move |leaf| {
            // Display keys stay definition-relative, but a prefixed invocation
            // must obey the same composition contract as compilation.
            if self.scroll_spells.is_some() && !self.clause().is_empty() {
                let identity = leaf
                    .selector_prefixes
                    .as_ref()
                    .map_or(0, |p| Arc::as_ptr(p) as usize);
                validation_cache.render(
                    identity,
                    leaf.clause(),
                    std::iter::once(self.clause())
                        .chain(leaf.selector_layers().map(|s| s.clause.as_ref()))
                        .chain(std::iter::once(leaf.clause())),
                )?;
            }
            if leaf.selector_layers().all(|layer| layer.clause.is_empty()) {
                return Ok(leaf.raw_spell.clone());
            }
            let identity = leaf
                .selector_prefixes
                .as_ref()
                .map_or(0, |p| Arc::as_ptr(p) as usize);
            let layers = leaf
                .selector_layers()
                .map(|s| s.clause.as_ref())
                .chain(std::iter::once(leaf.clause()));
            let clause = cache.render(identity, leaf.clause(), layers)?;
            let encoded_bytes = clause.chars().try_fold(0usize, |n, ch| {
                n.checked_add(if ch == '_' { 2 } else { ch.len_utf8() })
                    .ok_or_else(|| {
                        super::input_limits::exceeded(
                            "token bytes",
                            super::input_limits::MAX_TOKEN_BYTES,
                            leaf.span,
                        )
                    })
            })?;
            let start = leaf.parts.as_ref().map_or(0, |p| p.component.start);
            let area = leaf.area();
            let area_bytes = if area.is_empty() { 0 } else { area.len() + 2 };
            super::input_limits::check_token_bytes(
                area_bytes + encoded_bytes + 2 + leaf.raw_spell[start..].len(),
                leaf.span,
            )?;
            let encoded = clause.replace('_', "|_").replace(' ', "_");
            Ok(format!(
                "{}{{{encoded}}}{}",
                if area.is_empty() {
                    String::new()
                } else {
                    format!("{area}__")
                },
                &leaf.raw_spell[start..]
            ))
        })
    }

    /// The places of arguments in a scroll spell: `$` or `$N` at the start of the value or after
    /// `_`, `(` or `,`. `$brand` is a config variable, not an argument; the CSS generator replaces it.
    /// Each place is the byte offset of `$` and the number of its digits.
    fn argument_places(raw_spell: &str) -> Vec<(usize, usize)> {
        let Some((_, Some(value))) = Self::candidate_component(raw_spell) else {
            return Vec::new();
        };
        let start = raw_spell.len() - value.len();
        let bytes = value.as_bytes();
        let mut places = Vec::new();
        for (index, &byte) in bytes.iter().enumerate() {
            let after_boundary = index == 0
                || match bytes[index - 1] {
                    b'(' | b',' => true,
                    b'_' => index < 2 || bytes[index - 2] != b'|',
                    _ => false,
                };
            if byte != b'$'
                || !after_boundary
                || bytes.get(index + 1).is_some_and(u8::is_ascii_alphabetic)
            {
                continue;
            }
            let digits_len = bytes[index + 1..]
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            places.push((start + index, digits_len));
        }
        places
    }

    /// Infer expected arity from the argument places in the selected scroll spells.
    ///
    /// - Each `$` consumes one sequential argument.
    /// - Each `$N` requires at least `N` arguments.
    fn infer_expected_scroll_arity(spells: &[&String]) -> usize {
        let mut sequential = 0usize;
        let mut max_explicit = 0usize;

        for s in spells {
            for (pos, digits_len) in Self::argument_places(s) {
                if digits_len == 0 {
                    sequential += 1;
                } else if let Ok(n) = s[pos + 1..pos + 1 + digits_len].parse::<usize>() {
                    max_explicit = max_explicit.max(n);
                }
            }
        }

        sequential.max(max_explicit)
    }

    pub fn generate_spells_from_classes(
        css_classes: Vec<(String, (usize, usize))>,
        shared_spells: &HashSet<String>,
        scrolls: &Option<HashMap<String, ScrollDefinition>>,
        source: Option<Arc<SourceFile>>,
    ) -> Result<Vec<Spell>, GrimoireCssError> {
        let mut budget = ExpansionBudget::new(MAX_EXPANDED_PIECES);
        Self::generate_spells_with_budget(
            css_classes,
            shared_spells,
            scrolls,
            ProjectNames::none(),
            source,
            &mut budget,
        )
    }

    pub(crate) fn generate_spells_with_budget(
        css_classes: Vec<(String, (usize, usize))>,
        shared_spells: &HashSet<String>,
        scrolls: &Option<HashMap<String, ScrollDefinition>>,
        names: &ProjectNames,
        source: Option<Arc<SourceFile>>,
        budget: &mut ExpansionBudget,
    ) -> Result<Vec<Spell>, GrimoireCssError> {
        Self::generate_spells_with_costs(
            css_classes,
            shared_spells,
            scrolls,
            names,
            source,
            budget,
            None,
        )
    }

    pub(crate) fn generate_spells_with_costs(
        css_classes: Vec<(String, (usize, usize))>,
        shared_spells: &HashSet<String>,
        scrolls: &Option<HashMap<String, ScrollDefinition>>,
        names: &ProjectNames,
        source: Option<Arc<SourceFile>>,
        budget: &mut ExpansionBudget,
        mut costs: Option<&mut Vec<usize>>,
    ) -> Result<Vec<Spell>, GrimoireCssError> {
        check_scroll_definitions(scrolls)?;
        let before = budget.used;
        let result = (|| {
            let mut spells = Vec::new();
            for (cs, span) in css_classes {
                let start = budget.used;
                if !shared_spells.contains(&cs)
                    && let Some(spell) = Self::new_impl(
                        &cs,
                        shared_spells,
                        scrolls,
                        names,
                        span,
                        source.clone(),
                        budget,
                    )?
                {
                    spells.push(spell);
                    if let Some(costs) = costs.as_deref_mut() {
                        costs.push(budget.used - start);
                    }
                }
            }
            Ok(spells)
        })();
        if result.is_err() {
            budget.used = before;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wide_nested_scrolls_share_their_ordered_selector_layers() {
        let scrolls = Some(HashMap::from([
            (
                "leaf".into(),
                ScrollDefinition {
                    spells: vec!["color:red".into(), "width:1px".into()],
                    spells_by_args: None,
                    declared_property: false,
                },
            ),
            (
                "inner".into(),
                ScrollDefinition {
                    spells: vec!["{:hover}leaf".into()],
                    spells_by_args: None,
                    declared_property: false,
                },
            ),
            (
                "outer".into(),
                ScrollDefinition {
                    spells: vec!["md__{:focus}inner".into()],
                    spells_by_args: None,
                    declared_property: false,
                },
            ),
        ]));
        let spell = Spell::new("outer", &HashSet::new(), &scrolls, (13, 5), None)
            .unwrap()
            .unwrap();
        let children = spell.scroll_spells.as_ref().unwrap();
        assert_eq!(children.len(), 2);
        assert!(Arc::ptr_eq(
            children[0].selector_prefixes.as_ref().unwrap(),
            children[1].selector_prefixes.as_ref().unwrap()
        ));
        assert_eq!(
            children[0]
                .selector_layers()
                .map(|layer| layer.clause.as_ref())
                .collect::<Vec<_>>(),
            [":focus", ":hover"]
        );
        assert_eq!(children[0].area(), "md");
        assert_eq!(children[0].span, (13, 5));
    }

    #[test]
    fn expanded_piece_budget_is_shared_across_batches_and_prefix_rewrites() {
        let source =
            Arc::new(SourceFile::new(None, "input".into(), "outer color:blue".into()).unwrap());
        let scrolls = Some(HashMap::from([
            (
                "inner".into(),
                ScrollDefinition {
                    spells: vec!["color:red".into(), "width:1px".into()],
                    spells_by_args: None,
                    declared_property: false,
                },
            ),
            (
                "outer".into(),
                ScrollDefinition {
                    spells: vec!["{:hover}inner".into(), "height:2px".into()],
                    spells_by_args: None,
                    declared_property: false,
                },
            ),
        ]));
        let mut budget = super::ExpansionBudget::new(3);
        let spells = Spell::generate_spells_with_budget(
            vec![("outer".into(), (0, 5))],
            &HashSet::new(),
            &scrolls,
            ProjectNames::none(),
            Some(source.clone()),
            &mut budget,
        )
        .unwrap();
        assert_eq!(budget.used, 3);
        let children = spells[0].scroll_spells.as_ref().unwrap();
        assert_eq!(children.len(), 3);
        assert_eq!(
            children[0]
                .selector_prefixes
                .as_ref()
                .unwrap()
                .clause
                .as_ref(),
            ":hover"
        );
        assert_eq!(
            children[1]
                .selector_prefixes
                .as_ref()
                .unwrap()
                .clause
                .as_ref(),
            ":hover"
        );
        let error = Spell::generate_spells_with_budget(
            vec![("color:blue".into(), (6, 6))],
            &HashSet::new(),
            &scrolls,
            ProjectNames::none(),
            Some(source.clone()),
            &mut budget,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::ResourceLimit {
                resource: "expanded CSS pieces",
                limit: 3,
                span: (6, 6),
                ..
            }
        ));
        assert!(Arc::ptr_eq(error.source().unwrap(), &source));
        assert_eq!(
            budget.used, 3,
            "rejected batch refunds only its attempted work"
        );
        let mut smaller = super::ExpansionBudget::new(2);
        assert!(
            Spell::generate_spells_with_budget(
                vec![("outer".into(), (0, 5))],
                &HashSet::new(),
                &scrolls,
                ProjectNames::none(),
                None,
                &mut smaller
            )
            .is_err()
        );
        assert_eq!(smaller.used, 0);
    }

    #[test]
    fn branching_scroll_accepts_default_exact_piece_limit_and_rejects_next_leaf() {
        let mut scrolls = Some(HashMap::from([
            (
                "leaf".into(),
                ScrollDefinition {
                    spells: vec!["color:red".into(); 100],
                    spells_by_args: None,
                    declared_property: false,
                },
            ),
            (
                "branch".into(),
                ScrollDefinition {
                    spells: vec!["leaf".into(); 1000],
                    spells_by_args: None,
                    declared_property: false,
                },
            ),
        ]));
        let exact = Spell::new("branch", &HashSet::new(), &scrolls, (0, 6), None)
            .unwrap()
            .unwrap();
        assert_eq!(exact.scroll_spells.as_ref().unwrap().len(), 100_000);
        drop(exact);
        scrolls
            .as_mut()
            .unwrap()
            .get_mut("branch")
            .unwrap()
            .spells
            .push("color:blue".into());
        assert!(matches!(
            Spell::new("branch", &HashSet::new(), &scrolls, (0, 6), None),
            Err(GrimoireCssError::ResourceLimit {
                resource: "expanded CSS pieces",
                limit: 100_000,
                ..
            })
        ));
    }

    #[test]
    fn borrowed_definition_and_overload_counts_are_checked_before_expansion() {
        let mut scrolls = Some(
            (0..4096)
                .map(|n| (format!("s{n}"), ScrollDefinition::default()))
                .collect::<HashMap<_, _>>(),
        );
        assert!(super::check_scroll_definitions(&scrolls).is_ok());
        scrolls
            .as_mut()
            .unwrap()
            .insert("extra".into(), ScrollDefinition::default());
        assert!(matches!(
            super::check_scroll_definitions(&scrolls),
            Err(GrimoireCssError::ResourceLimit {
                resource: "config scroll definitions",
                limit: 4096,
                ..
            })
        ));
        let definition = ScrollDefinition {
            spells: vec!["color:red".into(); 99_999],
            spells_by_args: Some(HashMap::from([("1".into(), vec!["width:$1".into()])])),
            declared_property: false,
        };
        let mut scrolls = Some(HashMap::from([("many".into(), definition)]));
        assert!(super::check_scroll_definitions(&scrolls).is_ok());
        scrolls
            .as_mut()
            .unwrap()
            .get_mut("many")
            .unwrap()
            .spells
            .push("color:blue".into());
        assert!(matches!(
            super::check_scroll_definitions(&scrolls),
            Err(GrimoireCssError::ResourceLimit {
                resource: "config spells",
                limit: 100_000,
                ..
            })
        ));
    }

    #[test]
    fn explicit_resource_error_preserves_supplied_span_and_snapshot() {
        let raw = format!("width:{}1px{}", "calc(".repeat(129), ")".repeat(129));
        let source = std::sync::Arc::new(
            SourceFile::new(None, "memory".into(), format!("// 🧙 {raw}")).unwrap(),
        );
        let error = Spell::new(
            &raw,
            &HashSet::new(),
            &None,
            (8, raw.len()),
            Some(source.clone()),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::ResourceLimit {
                resource: "CSS nesting",
                limit: 128,
                span: (8, _),
                ..
            }
        ));
        assert!(std::sync::Arc::ptr_eq(error.source().unwrap(), &source));
    }

    use crate::core::source_file::SourceFile;
    use crate::core::spell::Spell;
    use crate::core::{GrimoireCssError, ProjectNames, ScrollDefinition};
    use std::collections::{HashMap, HashSet};
    use std::sync::Arc;

    #[test]
    fn test_operator_tokens_are_not_spells() {
        let shared_spells: HashSet<String> = HashSet::new();
        let scrolls: Option<HashMap<String, ScrollDefinition>> = None;

        assert!(
            Spell::new("===", &shared_spells, &scrolls, (0, 3), None)
                .unwrap()
                .is_none()
        );
        assert!(
            Spell::new("a<=b", &shared_spells, &scrolls, (0, 4), None)
                .unwrap()
                .is_none()
        );
        assert!(
            Spell::new("foo==bar", &shared_spells, &scrolls, (0, 7), None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn test_plain_scroll_invocation_keeps_all_arguments() {
        let shared_spells = HashSet::new();
        let mut scrolls_map: HashMap<String, ScrollDefinition> = HashMap::new();
        scrolls_map.insert(
            "complex-card".to_string(),
            ScrollDefinition {
                spells: vec![
                    "height:$".to_string(),
                    "color:$".to_string(),
                    "width:$".to_string(),
                ],
                spells_by_args: None,
                declared_property: false,
            },
        );
        let scrolls = Some(scrolls_map);

        let raw = "complex-card:120px_red_100px";
        let spell = Spell::new(raw, &shared_spells, &scrolls, (0, 0), None)
            .expect("parse ok")
            .expect("not None");

        let spells = spell.scroll_spells.as_ref().expect("scroll spells");
        assert_eq!(spells.len(), 3);
        assert_eq!(spells[0].component(), "height");
        assert_eq!(spells[0].component_target(), "120px");
        assert_eq!(spells[1].component(), "color");
        assert_eq!(spells[1].component_target(), "red");
        assert_eq!(spells[2].component(), "width");
        assert_eq!(spells[2].component_target(), "100px");
    }

    #[test]
    fn test_non_grimoire_plain_class_is_ignored() {
        let shared_spells = HashSet::new();
        let scrolls: Option<HashMap<String, ScrollDefinition>> = None;

        // Plain CSS class (no ':') must not be treated as a spell.
        let spell = Spell::new(
            "red",
            &shared_spells,
            &scrolls,
            (12, 3),
            Some(Arc::new(
                SourceFile::new(
                    None,
                    "test".to_string(),
                    "<div class=\"red primary-button\"></div>".to_string(),
                )
                .unwrap(),
            )),
        )
        .expect("parsing must not fail");

        assert!(spell.is_none());
    }

    #[test]
    fn test_scroll_spells_by_args_overload_and_explicit_indices() {
        let shared_spells = HashSet::new();

        let mut scrolls_map: HashMap<String, ScrollDefinition> = HashMap::new();
        scrolls_map.insert(
            "box".to_string(),
            ScrollDefinition {
                spells: vec![
                    "height:var(--box-height)".to_string(),
                    "width:var(--box-width)".to_string(),
                ],
                spells_by_args: Some(HashMap::from([
                    (
                        "0".to_string(),
                        vec![
                            "padding-top:100%".to_string(),
                            "padding-right:100%".to_string(),
                            "padding-bottom:100%".to_string(),
                            "padding-left:100%".to_string(),
                        ],
                    ),
                    (
                        "2".to_string(),
                        vec![
                            "padding-top:$1".to_string(),
                            "padding-bottom:$1".to_string(),
                            "padding-left:$2".to_string(),
                            "padding-right:$2".to_string(),
                        ],
                    ),
                ])),
                declared_property: false,
            },
        );

        let scrolls = Some(scrolls_map);

        let raw = "box:10px_20px";
        let spell = Spell::new(raw, &shared_spells, &scrolls, (0, 0), None)
            .expect("parse ok")
            .expect("not None");
        let spells = spell.scroll_spells.as_ref().expect("scroll spells");
        let raw_spells: Vec<String> = spells.iter().map(|s| s.raw_spell.clone()).collect();

        assert!(raw_spells.contains(&"height:var(--box-height)".to_string()));
        assert!(raw_spells.contains(&"width:var(--box-width)".to_string()));
        assert!(raw_spells.contains(&"padding-top:10px".to_string()));
        assert!(raw_spells.contains(&"padding-bottom:10px".to_string()));
        assert!(raw_spells.contains(&"padding-left:20px".to_string()));
        assert!(raw_spells.contains(&"padding-right:20px".to_string()));

        // 0-args overload via plain scroll invocation without ':'
        let raw0 = "box";
        let spell0 = Spell::new(raw0, &shared_spells, &scrolls, (0, 0), None)
            .expect("parse ok")
            .expect("not None");
        let spells0 = spell0.scroll_spells.as_ref().expect("scroll spells");
        let raw_spells0: Vec<String> = spells0.iter().map(|s| s.raw_spell.clone()).collect();
        assert!(raw_spells0.contains(&"padding-top:100%".to_string()));
    }

    #[test]
    fn test_scroll_spells_by_args_missing_zero_overload_compiles_base_spells() {
        let shared_spells = HashSet::new();

        let mut scrolls_map: HashMap<String, ScrollDefinition> = HashMap::new();
        scrolls_map.insert(
            "box".to_string(),
            ScrollDefinition {
                spells: vec![
                    "height:var(--box-height)".to_string(),
                    "width:var(--box-width)".to_string(),
                ],
                spells_by_args: Some(HashMap::from([(
                    "1".to_string(),
                    vec!["padding-top:$1".to_string()],
                )])),
                declared_property: false,
            },
        );

        let scrolls = Some(scrolls_map);

        // 0-args invocation must not error even without spellsByArgs["0"].
        let raw0 = "box";
        let spell0 = Spell::new(raw0, &shared_spells, &scrolls, (0, 0), None)
            .expect("parse ok")
            .expect("not None");
        let spells0 = spell0.scroll_spells.as_ref().expect("scroll spells");
        let raw_spells0: Vec<String> = spells0.iter().map(|s| s.raw_spell.clone()).collect();

        assert!(raw_spells0.contains(&"height:var(--box-height)".to_string()));
        assert!(raw_spells0.contains(&"width:var(--box-width)".to_string()));
        assert!(!raw_spells0.iter().any(|s| s.starts_with("padding-")));
    }

    #[test]
    fn test_nested_scroll_invocation_inside_scroll_spells_is_flattened() {
        let shared_spells = HashSet::new();

        let mut scrolls_map: HashMap<String, ScrollDefinition> = HashMap::new();
        scrolls_map.insert(
            "box".to_string(),
            ScrollDefinition {
                spells: vec![],
                spells_by_args: Some(HashMap::from([(
                    "2".to_string(),
                    vec![
                        "padding-top:$1".to_string(),
                        "padding-bottom:$1".to_string(),
                        "padding-left:$2".to_string(),
                        "padding-right:$2".to_string(),
                    ],
                )])),
                declared_property: false,
            },
        );
        scrolls_map.insert(
            "wrap".to_string(),
            ScrollDefinition {
                spells: vec!["box:10px_20px".to_string()],
                spells_by_args: None,
                declared_property: false,
            },
        );
        let scrolls = Some(scrolls_map);

        let spell = Spell::new("wrap", &shared_spells, &scrolls, (0, 0), None)
            .expect("parse ok")
            .expect("not None");
        let spells = spell.scroll_spells.as_ref().expect("scroll spells");
        let raw_spells: Vec<String> = spells.iter().map(|s| s.raw_spell.clone()).collect();

        assert!(raw_spells.contains(&"padding-top:10px".to_string()));
        assert!(raw_spells.contains(&"padding-bottom:10px".to_string()));
        assert!(raw_spells.contains(&"padding-left:20px".to_string()));
        assert!(raw_spells.contains(&"padding-right:20px".to_string()));
    }

    #[test]
    fn test_nested_scroll_invocation_preserves_effects_prefix() {
        let shared_spells = HashSet::new();

        let mut scrolls_map: HashMap<String, ScrollDefinition> = HashMap::new();
        scrolls_map.insert(
            "box".to_string(),
            ScrollDefinition {
                spells: vec![],
                spells_by_args: Some(HashMap::from([(
                    "1".to_string(),
                    vec!["padding-top:$1".to_string()],
                )])),
                declared_property: false,
            },
        );
        scrolls_map.insert(
            "hoverWrap".to_string(),
            ScrollDefinition {
                spells: vec!["{:hover}box:4px".to_string()],
                spells_by_args: None,
                declared_property: false,
            },
        );
        let scrolls = Some(scrolls_map);

        let spell = Spell::new("hoverWrap", &shared_spells, &scrolls, (0, 0), None)
            .expect("parse ok")
            .expect("not None");
        let spells = spell.scroll_spells.as_ref().expect("scroll spells");
        assert_eq!(spells.len(), 1);
        assert_eq!(
            spells[0]
                .selector_prefixes
                .as_deref()
                .unwrap()
                .clause
                .as_ref(),
            ":hover"
        );
        assert_eq!(spells[0].component(), "padding-top");
        assert_eq!(spells[0].component_target(), "4px");
    }

    #[test]
    fn test_scroll_cycle_detection_errors() {
        let shared_spells = HashSet::new();

        let mut scrolls_map: HashMap<String, ScrollDefinition> = HashMap::new();
        scrolls_map.insert(
            "a".to_string(),
            ScrollDefinition {
                spells: vec!["b".to_string()],
                spells_by_args: None,
                declared_property: false,
            },
        );
        scrolls_map.insert(
            "b".to_string(),
            ScrollDefinition {
                spells: vec!["a".to_string()],
                spells_by_args: None,
                declared_property: false,
            },
        );
        let scrolls = Some(scrolls_map);

        let err = Spell::new("a", &shared_spells, &scrolls, (0, 0), None).unwrap_err();
        let msg = err.to_string();
        assert!(msg.to_lowercase().contains("cycle"));
    }
}
