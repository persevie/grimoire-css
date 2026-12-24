//! Source-language-independent discovery. Tokens remain exact slices of the input;
//! only known spell components and configured scroll names are admitted.
mod jsx_header;
mod source_proof;
mod source_regex;

use std::collections::{HashMap, HashSet};

use crate::core::{
    GrimoireCssError, component::get_css_property, metadata_budget::MetadataReservation,
    spell::Spell,
};

type Span = (usize, usize);
use super::markup::{
    context::{LiteralContext, LiteralTag},
    find_ascii, find_in_windows, push_source_metadata, uses_quirks_mode_checked,
};
use crate::core::input_limits::{
    Delimiters, MAX_NESTING, MAX_SOURCE_BYTES, MAX_TOKEN_BYTES, exceeded,
};
use source_proof::{HeaderValue, TagProofs, tag_name_end, type_argument_end};
use source_regex::{SourceRegexes, regex_slash};

#[derive(Clone, Copy)]
struct Limits {
    source_bytes: usize,
    token_bytes: usize,
    records: usize,
    nesting: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            source_bytes: MAX_SOURCE_BYTES,
            token_bytes: MAX_TOKEN_BYTES,
            records: 1_000_000,
            nesting: MAX_NESTING,
        }
    }
}

impl Limits {
    fn token(self, bytes: usize, span: Span) -> Result<(), GrimoireCssError> {
        if bytes > self.token_bytes {
            return Err(exceeded("token bytes", self.token_bytes, span));
        }
        Ok(())
    }

    fn record(self, count: usize, span: Span) -> Result<(), GrimoireCssError> {
        if count >= self.records {
            return Err(exceeded("extraction records", self.records, span));
        }
        Ok(())
    }
}

pub(super) struct LiteralGroup {
    pub value_span: Span,
    pub tokens: Vec<Span>,
}

pub(super) struct Extraction {
    // Each spelling is non-overlapping and in source order; index0 is className.
    pub groups: [Vec<LiteralGroup>; 2],
    ambient: Vec<Span>,
}

impl Extraction {
    pub fn prioritized_candidates(&self) -> impl Iterator<Item = (u8, Span)> + '_ {
        self.groups
            .iter()
            .enumerate()
            .flat_map(|(priority, groups)| {
                groups.iter().flat_map(move |group| {
                    group
                        .tokens
                        .iter()
                        .copied()
                        .map(move |span| (priority as u8, span))
                })
            })
            .chain(self.ambient.iter().copied().map(|span| (2, span)))
    }

    pub fn candidates(&self) -> impl Iterator<Item = Span> + '_ {
        self.groups
            .iter()
            .flatten()
            .flat_map(|group| group.tokens.iter().copied())
            .chain(self.ambient.iter().copied())
    }

    fn remove_covered_ambient(&mut self) {
        let mut cursors = [0, 0];
        self.ambient.retain(|&(start, len)| {
            for (groups, cursor) in self.groups.iter().zip(&mut cursors) {
                while *cursor < groups.len()
                    && groups[*cursor].value_span.0 + groups[*cursor].value_span.1 <= start
                {
                    *cursor += 1;
                }
                if groups
                    .get(*cursor)
                    .is_some_and(|group| group.value_span.0 < start + len)
                {
                    return false;
                }
            }
            true
        });
    }

    /// Removes tokens outside a class attribute that would not build. For readers that visit each
    /// occurrence; the index of a build checks each token once while it builds its table of tokens.
    #[cfg(feature = "analyzer")]
    pub fn remove_broken_ambient(&mut self, content: &str, scrolls: &HashSet<String>) {
        self.ambient.retain(|&(start, len)| {
            problem_of_ambient_token(&content[start..start + len], scrolls).is_none()
        });
    }
}

/// The answer depends on the text of the token and on whether it names a scroll.
pub(super) fn problem_of_ambient_token(token: &str, scrolls: &HashSet<String>) -> Option<String> {
    if !token.contains(':')
        || Spell::candidate_component(token).is_some_and(|(name, _)| scrolls.contains(name))
    {
        return None;
    }
    OUTSIDE_CLASS_PROBLEMS.with_borrow_mut(|known| {
        if let Some(problem) = known.get(token) {
            return problem.clone();
        }
        if known.len() == MAX_KNOWN_PROBLEMS {
            known.clear();
        }
        let problem = Spell::problem_outside_class(token);
        known.insert(token.into(), problem.clone());
        problem
    })
}

/// Answers kept between files: most sources repeat the same tokens, and a parse costs more than a lookup.
const MAX_KNOWN_PROBLEMS: usize = 4096;

thread_local! {
    static OUTSIDE_CLASS_PROBLEMS: std::cell::RefCell<HashMap<Box<str>, Option<String>>> =
        std::cell::RefCell::new(HashMap::new());
}

struct OpenGroup {
    quote: char,
    start: usize,
    token_start: Option<usize>,
    tokens: Vec<Span>,
}

impl OpenGroup {
    fn end_token(
        &mut self,
        end: usize,
        records: &mut usize,
        limits: Limits,
    ) -> Result<(), GrimoireCssError> {
        if let Some(start) = self.token_start.take() {
            limits.token(end - start, (start, end - start))?;
            limits.record(*records, (start, end - start))?;
            self.tokens.push((start, end - start));
            *records += 1;
        }
        Ok(())
    }
}

trait ScanControl {
    fn observe(&mut self, offset: usize, width: usize) -> Result<(), GrimoireCssError>;
    fn check(&self) -> Result<(), GrimoireCssError>;
}
impl ScanControl for () {
    #[inline(always)]
    fn observe(&mut self, _: usize, _: usize) -> Result<(), GrimoireCssError> {
        Ok(())
    }
    #[inline(always)]
    fn check(&self) -> Result<(), GrimoireCssError> {
        Ok(())
    }
}
struct CancellableScan<'a> {
    cancel: &'a crate::core::cancellation::BuildCancellation,
    next_check: usize,
}
impl<'a> CancellableScan<'a> {
    fn new(cancel: &'a crate::core::cancellation::BuildCancellation) -> Self {
        Self {
            cancel,
            next_check: 0,
        }
    }
}
impl ScanControl for CancellableScan<'_> {
    #[inline]
    fn observe(&mut self, offset: usize, width: usize) -> Result<(), GrimoireCssError> {
        if offset + width > self.next_check {
            self.cancel.check()?;
            self.next_check = offset + 64 * 1024;
        }
        Ok(())
    }
    fn check(&self) -> Result<(), GrimoireCssError> {
        self.cancel.check()
    }
}

struct GroupTracker<C> {
    open: [Option<OpenGroup>; 2],
    groups: [Vec<LiteralGroup>; 2],
    records: usize,
    observed_through: usize,
    control: C,
}

impl<C: ScanControl> GroupTracker<C> {
    fn new(control: C) -> Self {
        Self {
            open: [None, None],
            groups: [Vec::new(), Vec::new()],
            records: 0,
            observed_through: 0,
            control,
        }
    }

    #[inline]
    fn observe(
        &mut self,
        content: &str,
        offset: usize,
        ch: char,
        limits: Limits,
    ) -> Result<(), GrimoireCssError> {
        // The token walker peeks at a terminating boundary; outer traversal may
        // handle that same scalar next. Attribute state consumes it exactly once.
        if offset < self.observed_through {
            return Ok(());
        }
        self.control.observe(offset, ch.len_utf8())?;
        self.observed_through = offset + ch.len_utf8();
        if ch == 'c' || self.open[0].is_some() || self.open[1].is_some() {
            self.observe_group_state(content, offset, ch, limits)?;
        }
        Ok(())
    }

    /// End, at most `bound`, of a run of inert bytes from `offset` in which no open group can reach
    /// the token limit: the group check fails at `offset + 1 - token_start > token_bytes`.
    fn inert_run_bound(&self, offset: usize, bound: usize, token_bytes: usize) -> usize {
        let first = offset.max(self.observed_through);
        self.open
            .iter()
            .flatten()
            .filter(|group| group.start < bound)
            .fold(bound, |bound, group| {
                bound.min(group.token_start.unwrap_or(first.max(group.start)) + token_bytes)
            })
    }

    /// Observe `start..end` at once. Each byte of the range must change the group state as an
    /// inert byte does: it is not `c`, not a quote, and not whitespace while a group is open, so
    /// it can only start the current token of an open group whose value has started. The caller
    /// keeps every limit out of the range and bounds it to 64 KiB for cancellation.
    fn observe_run(&mut self, start: usize, end: usize) -> Result<(), GrimoireCssError> {
        let first = start.max(self.observed_through);
        if first >= end {
            return Ok(());
        }
        self.control.observe(first, end - first)?;
        self.observed_through = end;
        for group in self.open.iter_mut().flatten() {
            if group.start < end {
                group.token_start.get_or_insert(first.max(group.start));
            }
        }
        Ok(())
    }

    // Keep the group-state body from growing the per-scalar fast wrapper.
    #[inline(never)]
    fn observe_group_state(
        &mut self,
        content: &str,
        offset: usize,
        ch: char,
        limits: Limits,
    ) -> Result<(), GrimoireCssError> {
        for slot in 0..2 {
            let Some(group) = self.open[slot].as_mut() else {
                continue;
            };
            if offset < group.start {
                continue;
            }
            if ch == group.quote || ch.is_whitespace() {
                group.end_token(offset, &mut self.records, limits)?;
            } else {
                let start = *group.token_start.get_or_insert(offset);
                limits.token(
                    offset + ch.len_utf8() - start,
                    (start, offset + ch.len_utf8() - start),
                )?;
            }
            if ch == group.quote {
                let group = self.open[slot].take().unwrap();
                if !group.tokens.is_empty() {
                    self.groups[slot].push(LiteralGroup {
                        value_span: (group.start, offset - group.start),
                        tokens: group.tokens,
                    });
                }
            }
        }
        if ch == 'c' {
            for (slot, head) in ["className=", "class="].iter().enumerate() {
                // `:class="{ 'a:b': on }"` holds code, not a list of classes.
                let bound = offset > 0 && content.as_bytes()[offset - 1] == b':';
                if self.open[slot].is_none() && !bound && content[offset..].starts_with(head) {
                    let quote_offset = offset + head.len();
                    if let Some(quote) = content[quote_offset..]
                        .chars()
                        .next()
                        .filter(|ch| matches!(ch, '\'' | '"' | '`'))
                    {
                        self.open[slot] = Some(OpenGroup {
                            quote,
                            start: quote_offset + 1,
                            token_start: None,
                            tokens: Vec::new(),
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

fn known_candidate(
    token: &str,
    scrolls: &HashSet<String>,
    max_scroll_name_bytes: usize,
    allow_empty: bool,
) -> bool {
    if scrolls.is_empty() && !token.contains(':') {
        return false;
    }
    Spell::candidate_component(token).is_some_and(|(name, target)| {
        ((name.len() <= max_scroll_name_bytes && scrolls.contains(name))
            || (target.is_some() && (name.starts_with("--") || get_css_property(name).is_some())))
            && target.is_none_or(|value| {
                (allow_empty || !value.is_empty() || name.starts_with("--"))
                    && !value.starts_with(':')
                    && !crate::core::spell_syntax::has_interpolation(value)
            })
    })
}

/// Recent answers of `known_candidate` in one scan. The text, the registry and `allow_empty` decide
/// the answer, and the registry is fixed for a scan, so an entry with equal text and `allow_empty`
/// holds the answer. A fixed array: no growth, and a collision only replaces an entry.
struct KnownCandidates<'a> {
    entries: [Option<(&'a str, bool, bool)>; 64],
}

impl<'a> KnownCandidates<'a> {
    fn new() -> Self {
        Self {
            entries: [None; 64],
        }
    }

    #[inline]
    fn check(
        &mut self,
        token: &'a str,
        scrolls: &HashSet<String>,
        max_scroll_name_bytes: usize,
        allow_empty: bool,
    ) -> bool {
        let bytes = token.as_bytes();
        let first = usize::from(bytes.first().copied().unwrap_or(0));
        let last = usize::from(bytes.last().copied().unwrap_or(0));
        let slot = (bytes.len() ^ (first << 2) ^ (last << 4) ^ usize::from(allow_empty)) % 64;
        if let Some((text, empty, answer)) = self.entries[slot]
            && empty == allow_empty
            && text == token
        {
            return answer;
        }
        let answer = known_candidate(token, scrolls, max_scroll_name_bytes, allow_empty);
        self.entries[slot] = Some((token, allow_empty, answer));
        answer
    }
}

/// Bytes that no condition of the token walker names outside a comment and an escape. `c` can
/// start `class=` for the group tracker; `_`, `:`, `{` and `(` mark a candidate.
#[inline(always)]
fn inert_byte(byte: u8) -> bool {
    matches!(byte, b'a'..=b'b' | b'd'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'%' | b'#')
}

// Let the token walker reuse its earlier whitespace check.
#[inline(always)]
fn boundary(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '\'' | '"'
                | '`'
                | ';'
                | ','
                | '('
                | ')'
                | '['
                | ']'
                | '}'
                | '<'
                | '>'
                | '+'
                | '|'
                | '&'
                | '?'
                | '\\'
        )
}

/// Immutable policy, bounded delimiter storage and answers shared by tokens in one scan.
struct TokenScratch<'a> {
    limits: Limits,
    stack: Delimiters,
    known: KnownCandidates<'a>,
    markup_text: bool,
    markup_header: bool,
    source_code: bool,
}

/// Consume only inert non-ASCII bytes; the caller bounds token bytes and cancellation.
#[inline]
fn unicode_run_end(content: &str, start: usize, maximum: usize) -> usize {
    let count = maximum.min(content.len() - start);
    let bytes = &content.as_bytes()[start..start + count];
    // Possible non-ASCII std White_Space leads stay on the scalar path.
    // The whitespace/span contract test enumerates every valid scalar.
    let length = bytes
        .iter()
        .position(|byte| byte.is_ascii() || matches!(*byte, 0xc2 | 0xe1 | 0xe2 | 0xe3))
        .unwrap_or(count);
    let mut end = start + length;
    while !content.is_char_boundary(end) {
        end -= 1;
    }
    end
}

/// Walk forward only: malformed input never triggers repeated searches from each
/// suffix. Balanced CSS functions/selectors keep their punctuation inside tokens.
fn token_end<'a, C: ScanControl>(
    content: &'a str,
    start: usize,
    source_quote: Option<char>,
    scrolls: &HashSet<String>,
    max_scroll_name_bytes: usize,
    groups: &mut GroupTracker<C>,
    scratch: &mut TokenScratch<'a>,
) -> Result<(usize, bool, bool), GrimoireCssError> {
    let limits = scratch.limits;
    let stack = &mut scratch.stack;
    stack.reset();
    let mut quote = None;
    let mut escaped = false;
    let mut comment = None;
    let mut url_depth = None;
    let mut has_colon = false;
    let mut known_component = None;
    let mut saw_candidate_marker = false;
    let mut has_prefix = false;
    let mut valid = true;
    let mut end = start;

    let mut indices = content[start..].char_indices();
    let mut cursor_base = start;
    while let Some((relative, ch)) = indices.next() {
        let offset = cursor_base + relative;
        if comment.is_none() && !escaped && ch.is_ascii() && inert_byte(ch as u8) {
            // An inert byte only feeds group tracking, the token limit and `end`. The run stops
            // before the scalar at which the walked check (`offset - start > limit`) or a group
            // check would fail, so that scalar keeps the per-scalar error and span. A run of at
            // most 64 KiB keeps the cancellation interval.
            let bound = groups
                .inert_run_bound(
                    offset,
                    (start + limits.token_bytes + 1)
                        .min(offset + 64 * 1024)
                        .min(content.len()),
                    limits.token_bytes,
                )
                .max(offset);
            let length = content.as_bytes()[offset..bound]
                .iter()
                .position(|&byte| !inert_byte(byte))
                .unwrap_or(bound - offset);
            if length > 0 {
                let run_end = offset + length;
                groups.observe_run(offset, run_end)?;
                end = run_end;
                cursor_base = run_end;
                indices = content[run_end..].char_indices();
                continue;
            }
        }
        groups.observe(content, offset, ch, limits)?;
        limits.token(offset - start, (start, offset - start))?;
        if ch.is_whitespace() || (ch == '\u{feff}' && scratch.markup_header && !has_colon) {
            break;
        }
        // Every syntax marker below is ASCII. A non-ASCII scalar still consumes
        // an escape; group tracking, whitespace and byte limits stay above.
        if !ch.is_ascii() {
            escaped = false;
            end = offset + ch.len_utf8();
            if groups.open.iter().all(Option::is_none) && end - start < limits.token_bytes {
                groups.control.check()?;
                let maximum = (limits.token_bytes - (end - start)).min(64 * 1024);
                let mut run_end = unicode_run_end(content, end, maximum);
                if scratch.markup_header
                    && !has_colon
                    && let Some(bom) = content[end..run_end].find('\u{feff}')
                {
                    run_end = end + bom;
                }
                if run_end > end {
                    groups.control.observe(end, run_end - end)?;
                    groups.observed_through = run_end;
                    end = run_end;
                    cursor_base = run_end;
                    indices = content[run_end..].char_indices();
                }
            }
            continue;
        }
        saw_candidate_marker |= matches!(ch, '_' | ':' | '{' | '(');
        if ch == '$' && starts_interpolation(content, offset, source_quote) {
            // Return to the source walker without accepting a dynamic token's
            // static prefix as a complete spell.
            valid = false;
            break;
        }
        if let Some(comment_start) = comment {
            if ch == '/' && offset >= comment_start + 3 && content[..offset].ends_with('*') {
                comment = None;
            }
            end = offset + ch.len_utf8();
            continue;
        }
        if escaped {
            escaped = false;
            end = offset + ch.len_utf8();
            continue;
        }
        if let Some(close) = quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == close {
                quote = None;
            }
            end = offset + ch.len_utf8();
            continue;
        }
        if ch == '/' {
            match content.as_bytes().get(offset + 1) {
                Some(b'/' | b'*') if scratch.source_code && !has_colon => break,
                Some(b'*') if url_depth.is_none() => {
                    comment = Some(offset);
                    end = offset + 1;
                    continue;
                }
                _ => {}
            }
        }
        if ch == '\\' && (has_colon || !stack.is_empty()) {
            escaped = true;
            end = offset + 1;
            continue;
        }
        if matches!(ch, '\'' | '"' | '`') {
            if Some(ch) == source_quote || ch == '`' {
                break;
            }
            if (has_colon && !stack.is_empty())
                || stack.last() == Some(&']')
                || (content[start..offset].ends_with(':')
                    && *known_component.get_or_insert_with(|| {
                        scratch.known.check(
                            &content[start..offset],
                            scrolls,
                            max_scroll_name_bytes,
                            true,
                        )
                    }))
            {
                quote = Some(ch);
                end = offset + ch.len_utf8();
                continue;
            }
            break;
        }
        // A dynamically constructed class cannot be inferred statically.
        if ch == '{' && content[start..offset].ends_with(['$', '#']) {
            valid = false;
        }
        if ch == '{' && has_colon && !stack.is_empty() {
            valid = false;
        }
        match ch {
            '<' if !has_colon && !stack.is_empty() && starts_tag(&content[offset + 1..], true) => {
                // A source grouping can precede markup without owning its angle.
                break;
            }
            '/' if scratch.source_code
                && !has_colon
                && !stack.is_empty()
                && offset > start
                && regex_slash(&content[offset..]) =>
            {
                break;
            }
            ':' if stack.is_empty() => {
                has_colon = has_colon
                    || *known_component.get_or_insert_with(|| {
                        scratch.known.check(
                            &content[start..offset + 1],
                            scrolls,
                            max_scroll_name_bytes,
                            true,
                        )
                    });
                has_prefix = true;
            }
            '@' => has_prefix = true,
            '(' if has_colon
                || has_prefix
                || !stack.is_empty()
                || source_quote.is_some()
                || offset == start
                || matches!(
                    &content[start..offset],
                    "nth-child"
                        | "nth-last-child"
                        | "nth-of-type"
                        | "nth-last-of-type"
                        | "not"
                        | "is"
                        | "where"
                        | "has"
                        | "lang"
                        | "dir"
                ) =>
            {
                stack.push(')', (start, offset + ch.len_utf8() - start))?;
                if crate::core::spell_syntax::is_url_function(content, offset) {
                    url_depth = Some(stack.len());
                }
            }
            '[' if has_colon || !stack.is_empty() => {
                stack.push(']', (start, offset + 1 - start))?;
            }
            '{' if scratch.markup_text
                && offset > start
                && stack.is_empty()
                && !has_prefix
                && !has_colon
                && !content[start..offset].ends_with("__") =>
            {
                break;
            }
            '{' if has_colon && stack.is_empty() && valid => {
                if !scratch.known.check(
                    &content[start..offset],
                    scrolls,
                    max_scroll_name_bytes,
                    true,
                ) {
                    break;
                }
                valid = false;
                stack.push('}', (start, offset + 1 - start))?;
            }
            '{' => {
                // Object/block wrappers are not selector prefixes.
                if offset == start
                    && content[offset + 1..]
                        .starts_with(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '`'))
                {
                    break;
                }
                stack.push('}', (start, offset + ch.len_utf8() - start))?;
            }
            ')' | ']' | '}' if !stack.is_empty() => {
                if stack.last() == Some(&ch) {
                    stack.pop();
                } else {
                    valid = false;
                }
                if url_depth.is_some_and(|depth| stack.len() < depth) {
                    url_depth = None;
                }
            }
            ',' if has_colon => {}
            // `class=color:red`: an attribute value without quotes.
            '=' if !has_colon && stack.is_empty() && source_quote.is_none() => break,
            _ if stack.is_empty() && boundary(ch) => {
                if source_quote.is_none()
                    || (ch == '<' && starts_tag(&content[offset + 1..], false))
                {
                    break;
                }
                // Brackets closing a value must balance; never silently truncate a string.
                if matches!(ch, ')' | ']' | '}') {
                    valid = false;
                }
            }
            _ => {}
        }
        end = offset + ch.len_utf8();
    }
    limits.token(end - start, (start, end - start))?;
    Ok((
        end,
        valid && stack.is_empty() && quote.is_none() && comment.is_none() && !escaped,
        saw_candidate_marker,
    ))
}

pub(super) fn scan(
    content: &str,
    scrolls: &HashSet<String>,
    max_scroll_name_bytes: usize,
) -> Result<Extraction, GrimoireCssError> {
    scan_with_limits(content, scrolls, max_scroll_name_bytes, Limits::default())
}

fn scan_with_limits(
    content: &str,
    scrolls: &HashSet<String>,
    max_scroll_name_bytes: usize,
    limits: Limits,
) -> Result<Extraction, GrimoireCssError> {
    scan_with_control(content, scrolls, max_scroll_name_bytes, limits, ())
}

pub(super) fn scan_cancellable(
    content: &str,
    scrolls: &HashSet<String>,
    max_scroll_name_bytes: usize,
    cancel: &crate::core::cancellation::BuildCancellation,
) -> Result<Extraction, GrimoireCssError> {
    scan_with_control(
        content,
        scrolls,
        max_scroll_name_bytes,
        Limits::default(),
        CancellableScan::new(cancel),
    )
}

fn scan_with_control<C: ScanControl>(
    content: &str,
    scrolls: &HashSet<String>,
    max_scroll_name_bytes: usize,
    limits: Limits,
    control: C,
) -> Result<Extraction, GrimoireCssError> {
    control.check()?;
    if content.len() > limits.source_bytes {
        return Err(exceeded(
            "source bytes",
            limits.source_bytes,
            (0, content.len()),
        ));
    }
    assert!(limits.nesting <= MAX_NESTING);
    let mut groups = GroupTracker::new(control);
    let mut ambient = Vec::new();
    let mut offset = 0;
    let mut source_quote = None;
    let mut tag: Option<MarkupTag> = None;
    let mut markup_depth = 0usize;
    let mut jsx_markup_depth = None;
    let mut check = || groups.control.check();
    let foreign_candidate = find_ascii(content, '<', &mut check, |offset| {
        let tail = &content[offset + 1..];
        tag_name_is(tail, b"svg", false) || tag_name_is(tail, b"math", false)
    })?
    .is_some();
    let mut literal_context = if foreign_candidate {
        Some(LiteralContext::new(
            uses_quirks_mode_checked(content, &mut check)?,
            true,
        ))
    } else {
        None
    };
    let mut text_end = 0;
    let mut text_payload_end = 0;
    let mut in_script = false;
    let mut html_script_end = None;
    let mut word_apostrophe = false;
    let mut expressions = SourceExpressions::default();
    let mut template_tail = false;
    let mut style_template_hole = None;
    let mut tag_attribute_end = 0;
    let mut attribute_probe_through = 0;
    let mut spread_probe_through = 0;
    let mut type_probe_through = 0;
    let mut jsx_style_close = None;
    let mut style_close = ClosingTagSearch::new(b"style");
    let mut text_closes = TextCloseSearch::default();
    let mut pending_jsx_value: Option<HeaderValue> = None;
    let mut literal_quotes = LiteralAttributeQuotes::default();
    let mut source_regexes = SourceRegexes::new();
    let mut scratch = TokenScratch {
        limits,
        stack: Delimiters::new(limits.nesting),
        known: KnownCandidates::new(),
        markup_text: false,
        markup_header: false,
        source_code: false,
    };
    while offset < content.len() {
        let content = match html_script_end {
            Some(end) if offset < end => &content[..end],
            Some(end) if offset == end => {
                // HTML ends script data before any inner lexical token.
                source_quote = None;
                word_apostrophe = false;
                tag = None;
                expressions = SourceExpressions::default();
                literal_quotes = LiteralAttributeQuotes::default();
                template_tail = false;
                style_template_hole = None;
                pending_jsx_value = None;
                jsx_style_close = None;
                tag_attribute_end = 0;
                content
            }
            _ => content,
        };
        if offset < text_end && offset >= text_payload_end {
            offset = text_end;
            if let Some(value) = pending_jsx_value
                && offset <= value.start
            {
                if let Some(comment) = tag
                    .and_then(|parent| expressions.tag_proofs.cached_header(parent.start))
                    .and_then(|header| header.next_comment(offset, value.start))
                {
                    offset = comment.start;
                    continue;
                }
                pending_jsx_value = None;
                if !value.opaque
                    && let Some(header) = expressions.regex_header(tag)
                {
                    source_regexes.header_value(
                        content,
                        header,
                        value.start,
                        markup_depth == 0 || in_script || offset < expressions.end,
                        &groups.control,
                    )?;
                }
                offset = expressions.enter_header_value(
                    value,
                    &mut tag,
                    markup_depth,
                    jsx_markup_depth,
                )?;
                tag_attribute_end = offset;
            }
            continue;
        }
        let ch = content[offset..].chars().next().unwrap();
        groups.observe(content, offset, ch, limits)?;
        if ch == '/'
            && offset >= text_end
            && offset >= tag_attribute_end
            && source_quote.is_none()
            && let Some(parent) = tag
            && parent.outer_quote.is_none()
            && matches!(content.as_bytes().get(offset + 1), Some(b'/' | b'*'))
            && let Some(header) =
                expressions
                    .tag_proofs
                    .header(content, parent.start, &groups.control)?
            && (parent.jsx || header.jsx)
            && let Some(comment) = header.comment(offset)
        {
            tag = Some(parent.confirm_jsx(content));
            text_payload_end = comment.payload_end;
            text_end = comment.end;
            offset += 2;
            continue;
        }
        if ch == '/'
            && offset >= text_end
            && offset >= tag_attribute_end
            && tag.is_none()
            && source_quote.is_none()
            && (markup_depth == 0 || in_script || offset < expressions.end)
        {
            if let Some((payload_end, end)) = source_comment_end(content, offset, &groups.control)?
            {
                text_payload_end = payload_end;
                text_end = end;
                if offset >= expressions.end
                    && can_skip_plain_payload(
                        &content[offset + 2..payload_end],
                        scrolls,
                        &groups,
                        limits.token_bytes,
                    )
                {
                    groups.control.observe(offset, end - offset)?;
                    offset = end;
                } else {
                    offset += 2;
                }
                continue;
            }
            if regex_slash(&content[offset..])
                && let Some(close) = source_regexes.close(content, offset, &groups.control)?
            {
                text_payload_end = close;
                text_end = close + 1;
                offset += 1;
                continue;
            }
        }
        if ch == '}'
            && offset == expressions.end
            && let Some(continuation) = expressions.at_close.take()
        {
            word_apostrophe = false;
            match continuation {
                BraceContinuation::Template { resume_style } => {
                    source_quote = Some('`');
                    template_tail = true;
                    if resume_style {
                        offset = skip_style_block(
                            content,
                            offset + 1,
                            source_quote,
                            false,
                            &mut style_close,
                            &mut groups.control,
                        )?;
                        style_template_hole =
                            starts_interpolation(content, offset, source_quote).then_some(offset);
                        continue;
                    }
                }
                BraceContinuation::Attribute(parent) => {
                    tag = Some(parent);
                    tag_attribute_end = offset + 1;
                    source_quote = None;
                    template_tail = false;
                }
            }
            offset += 1;
            continue;
        }
        if ch == '$'
            && expressions.type_parent_end.is_none()
            && (tag.is_none() || offset < tag_attribute_end)
            && offset >= expressions.probed_through
            && starts_interpolation(content, offset, source_quote)
        {
            let in_tag_expression = offset < tag_attribute_end;
            let text = if in_tag_expression {
                &content[..tag_attribute_end]
            } else {
                content
            };
            let probe = BraceProbe::source(!in_tag_expression);
            let probe_end = expressions.probe(text, offset + 2, probe, &groups.control)?;
            let resume_style = style_template_hole.take() == Some(offset);
            if expressions.set(
                probe_end,
                markup_depth,
                Some(BraceContinuation::Template { resume_style }),
            )? {
                source_quote = None;
                word_apostrophe = false;
                template_tail = false;
                groups.observe(content, offset + 1, '{', limits)?;
                offset += 2;
                continue;
            }
        }
        if ch.is_ascii_whitespace()
            || (matches!(ch, '\u{2028}' | '\u{2029}') && tag.is_none() && source_quote.is_some())
            || (ch == '\u{feff}'
                && tag.is_some()
                && source_quote.is_none()
                && offset >= tag_attribute_end
                && offset >= text_end)
        {
            template_tail = false;
            if source_line_terminator(ch)
                && source_quote != Some('`')
                && tag.is_none()
                && !source_line_continues(content, offset, ch)
            {
                source_quote = None;
                word_apostrophe = false;
            }
            if matches!(ch, ' ' | '\t')
                && offset >= text_end
                && groups.open.iter().all(Option::is_none)
            {
                // Each further space or tab would take this branch again and change nothing
                // but group observation. `content` already ends at a script end ahead. Line
                // terminators stay on the scalar path: they can end a source quote. A run of
                // at most 64 KiB keeps the cancellation interval.
                let run_start = offset + 1;
                let run_end = run_start
                    + content.as_bytes()[run_start..]
                        .iter()
                        .take(64 * 1024)
                        .take_while(|&&byte| matches!(byte, b' ' | b'\t'))
                        .count();
                groups.observe_run(run_start, run_end)?;
                offset = run_end;
                continue;
            }
            offset += ch.len_utf8();
            continue;
        }
        if matches!(ch, '\'' | '"' | '`')
            && offset >= text_end
            && literal_quotes.allows(tag, offset)
        {
            let in_tag_expression = offset < tag_attribute_end;
            if source_quote.is_some()
                && (in_tag_expression
                    || (tag.is_none()
                        && (markup_depth == 0
                            || in_script
                            || offset < expressions.end
                            || ch == '`')))
                && backslash_escaped(&content[..offset])
            {
                offset += 1;
                continue;
            }
            let closes_outer_tag = !in_tag_expression
                && tag.is_some_and(|tag| tag.outer_quote == Some(ch))
                && !backslash_escaped(&content[..offset]);
            if closes_outer_tag || source_quote == Some(ch) {
                if closes_outer_tag {
                    // A source literal can end before an incomplete tag.
                    tag = None;
                }
                source_quote = None;
                template_tail = false;
                if ch == '`'
                    && expressions.type_parent_end.is_none()
                    && (tag.is_none() || in_tag_expression)
                    && expressions.inside_nested_template()
                {
                    let text = if in_tag_expression {
                        &content[..tag_attribute_end]
                    } else {
                        content
                    };
                    expressions.resume(
                        text,
                        offset + 1,
                        NestedSource::Template,
                        markup_depth,
                        !in_tag_expression,
                        &groups.control,
                    )?;
                }
            } else if source_quote.is_none() {
                source_quote = Some(ch);
                word_apostrophe =
                    tag.is_none() && ch == '\'' && is_word_apostrophe(content, offset);
            }
            offset += ch.len_utf8();
            continue;
        }
        if ch == '<'
            && offset >= text_end
            && offset >= tag_attribute_end
            && !literal_quotes.owns_interior(tag, offset)
            && (tag.is_none() || source_quote.is_none())
            && (offset >= expressions.end || source_quote.is_some())
        {
            let source_owns_angle = source_quote.is_some()
                && (markup_depth == 0
                    || in_script
                    || offset < expressions.end
                    || (source_quote == Some('`') && expressions.inside_nested_template()))
                && !word_apostrophe;
            if tag.is_none()
                && !in_script
                && jsx_markup_depth.is_none()
                && content.as_bytes().get(offset + 1) == Some(&b'!')
                && !source_owns_angle
                && let Some(region) = super::markup::text_region_checked(
                    &content[offset..],
                    literal_context
                        .as_ref()
                        .is_some_and(LiteralContext::allows_cdata),
                    || groups.control.check(),
                )?
            {
                source_quote = None;
                word_apostrophe = false;
                template_tail = false;
                source_regexes.trivia(
                    content,
                    offset..offset + region.end,
                    markup_depth == 0 || offset < expressions.end,
                    &groups.control,
                )?;
                text_payload_end = offset + region.payload_end;
                text_end = offset + region.end;
                let payload = &content[offset + region.start..text_payload_end];
                if offset >= expressions.end
                    && can_skip_plain_payload(payload, scrolls, &groups, limits.token_bytes)
                {
                    groups.control.observe(offset, region.end)?;
                    offset = text_end;
                } else {
                    offset += region.start;
                }
                continue;
            }
            if offset >= type_probe_through
                && let Some(parent) = tag
                && parent.outer_quote.is_none()
                && content.as_bytes().get(parent.start + 1) != Some(&b'/')
            {
                let (name_end, valid_name) = tag_name_end(content, parent.start, &groups.control)?;
                if valid_name
                    && name_end > parent.start + 1
                    && name_end <= offset
                    && content[name_end..offset]
                        .trim_matches(source_separator)
                        .is_empty()
                {
                    let bytes = content.as_bytes();
                    let (end, complete) = type_argument_end(bytes, offset, &groups.control)?;
                    type_probe_through = end;
                    if complete
                        && can_follow_type_arguments(
                            content,
                            end + 1,
                            &mut spread_probe_through,
                            &groups.control,
                        )?
                    {
                        tag = Some(parent.confirm_jsx(content));
                        tag_attribute_end = end + 1;
                        expressions.open_type_arguments(end);
                        offset += 1;
                        continue;
                    }
                }
            }
            let rest = &content[offset + 1..];
            let jsx_markup = jsx_markup_depth.is_some()
                || expressions.in_markup()
                || !expressions.header_values.is_empty();
            let literal_tag = starts_tag(rest, false);
            let extended_tag = !literal_tag && source_quote.is_none() && starts_tag(rest, true);
            let ordinary_angle_candidate = literal_tag || extended_tag || rest.starts_with('{');
            if (ordinary_angle_candidate
                || rest.starts_with(source_separator)
                || rest.starts_with("/*")
                || rest.starts_with("//"))
                && tag.is_none()
                && source_quote.is_none()
                && (markup_depth == 0 || in_script)
                && offset >= type_probe_through
                && let Some(end) = source_regexes.declaration_types(
                    content,
                    offset,
                    !ordinary_angle_candidate,
                    &mut type_probe_through,
                    &groups.control,
                )?
            {
                expressions.open_type_arguments(end);
                offset += 1;
                continue;
            }
            let jsx_candidate = extended_tag
                && (jsx_markup
                    || (tag.is_none()
                        && expressions.tag_proofs.header_has_spread(
                            content,
                            offset,
                            &groups.control,
                        )?));
            let typed_candidate = extended_tag && !jsx_candidate && tag.is_none() && {
                let (end, valid_name) = tag_name_end(content, offset, &groups.control)?;
                valid_name
                    && content[end..]
                        .trim_start_matches(source_separator)
                        .starts_with('<')
            };
            if literal_tag || jsx_candidate || typed_candidate {
                let kind = markup_tag_kind(rest, false);
                if kind == TagKind::ScriptEnd && html_script_end.is_some_and(|end| offset != end) {
                    // A double-escaped script end is still source payload.
                    offset += 1;
                    continue;
                }
                let outer_quote = match tag {
                    Some(tag) => tag.outer_quote,
                    None if in_script && kind == TagKind::ScriptEnd => None,
                    None if source_owns_angle => source_quote,
                    None => None,
                };
                let jsx = outer_quote.is_none()
                    && (jsx_markup
                        || jsx_candidate
                        || rest.starts_with('>')
                        || jsx_style_close == Some(offset));
                tag = Some(MarkupTag {
                    kind: if jsx {
                        markup_tag_kind(rest, true)
                    } else {
                        kind
                    },
                    outer_quote,
                    start: offset,
                    jsx,
                });
                tag_attribute_end = 0;
                source_quote = None;
                word_apostrophe = false;
                template_tail = false;
            }
        } else if ch == '>' && offset >= text_end && expressions.close_type_arguments(offset) {
            // Quotes discovered inside a type span cannot own any part of
            // the attribute list that follows its closing angle.
            source_quote = None;
            word_apostrophe = false;
            template_tail = false;
            offset += 1;
            continue;
        } else if ch == '>'
            && offset >= text_end
            && offset >= tag_attribute_end
            && source_quote.is_none()
            && let Some(MarkupTag {
                kind,
                outer_quote,
                jsx,
                start: tag_start,
            }) = tag.take()
        {
            source_quote = outer_quote;
            let expression_self_closing = tag_attribute_end != 0
                && content[tag_attribute_end..offset]
                    .trim_matches(|ch| attribute_separator(ch, jsx))
                    == "/";
            tag_attribute_end = 0;
            let self_closing = if jsx
                && let Some(header) = expressions.tag_proofs.cached_header(tag_start)
                && header.end == offset + 1
            {
                header.self_closing
            } else {
                expression_self_closing || ends_self_closing(&content[..offset], jsx)
            };
            if !jsx && outer_quote.is_none() {
                expressions
                    .tag_proofs
                    .closed_literal_header(tag_start, offset + 1);
            }
            let mut foreign = false;
            if !jsx
                && outer_quote.is_none()
                && (!in_script || kind == TagKind::ScriptEnd)
                && let Some(context) = &mut literal_context
            {
                let body = &content[tag_start + 1..offset];
                let literal = LiteralTag::from_body(body, self_closing);
                foreign = !context.advance(&literal, || groups.control.check())?;
            }
            let kind = if foreign {
                match kind {
                    TagKind::ScriptStart => TagKind::Open,
                    TagKind::ScriptEnd if !in_script => TagKind::Close,
                    other => other,
                }
            } else {
                kind
            };
            let code_before = markup_depth == 0 || in_script || offset < expressions.end;
            let header_end = offset + 1;
            let literal_html = !jsx && !foreign && !in_script && outer_quote.is_none();
            let html_script = literal_html && kind == TagKind::ScriptStart;
            if html_script {
                let mut check = || groups.control.check();
                let tail = super::markup::script_end(&content[header_end..], &mut check)?;
                let end = if !tail.is_empty()
                    && super::markup::header_quotes(&tail[1..], &mut check, |_, _| Ok(()))?
                        .is_some()
                {
                    content.len() - tail.len()
                } else {
                    content.len()
                };
                html_script_end = Some(end);
            }
            // Text mode needs literal HTML outside a source expression, a valid header and a closing tag.
            let html_text = if literal_html && kind == TagKind::Open && offset >= expressions.end {
                match text_element(content, tag_start, offset) {
                    Some(element) => {
                        text_closes.end(content, header_end, element, &groups.control)?
                    }
                    None => None,
                }
            } else {
                None
            };
            if let Some(end) = html_text {
                text_end = end;
                text_payload_end = end;
            }
            let mut skip_to = None;
            if kind == TagKind::Style
                && (!self_closing || (!jsx && !foreign))
                && style_opens_block(content, tag_start, offset)
            {
                skip_to = Some(
                    if jsx
                        && let Some(end) = expressions.tag_proofs.jsx_style_end(
                            content,
                            header_end,
                            &groups.control,
                        )?
                    {
                        jsx_style_close = Some(end);
                        end
                    } else {
                        skip_style_block(
                            content,
                            header_end,
                            outer_quote,
                            foreign,
                            &mut style_close,
                            &mut groups.control,
                        )?
                    },
                );
            }
            if outer_quote.is_none() {
                source_regexes.markup(
                    content,
                    tag_start..skip_to.unwrap_or(header_end),
                    code_before,
                    html_script || (kind == TagKind::ScriptStart && !self_closing && !in_script),
                    &groups.control,
                )?;
            }
            if let Some(end) = skip_to {
                style_template_hole =
                    starts_interpolation(content, end, outer_quote).then_some(end);
                offset = end;
                continue;
            }
            if outer_quote.is_none() {
                match kind {
                    TagKind::Open if (!self_closing || html_text.is_some()) && !in_script => {
                        markup_depth += 1;
                        if jsx {
                            jsx_markup_depth.get_or_insert(markup_depth);
                        }
                    }
                    TagKind::Close if !in_script => {
                        if jsx_markup_depth == Some(markup_depth) {
                            jsx_markup_depth = None;
                        }
                        markup_depth = markup_depth.saturating_sub(1);
                    }
                    TagKind::ScriptStart if !self_closing || html_script => in_script = true,
                    TagKind::ScriptEnd => {
                        in_script = false;
                        html_script_end = None;
                    }
                    _ => {}
                }
                if let Some(value) = expressions.leave_header_value(offset + 1) {
                    tag = Some(value.parent);
                    tag_attribute_end = offset + 1;
                    markup_depth = value.markup_depth;
                    jsx_markup_depth = value.jsx_markup_depth;
                } else if !in_script && !expressions.suspended.is_empty() {
                    expressions.resume(
                        content,
                        offset + 1,
                        NestedSource::Markup,
                        markup_depth,
                        true,
                        &groups.control,
                    )?;
                }
            }
        } else if offset >= tag_attribute_end
            && offset >= text_end
            && source_quote.is_none()
            && let Some(mut parent) = tag
            && (ch == '='
                || (ch == '{'
                    && jsx_spread_at(
                        content,
                        offset + 1,
                        &mut spread_probe_through,
                        &groups.control,
                    )?
                    && (parent.jsx
                        || (parent.outer_quote.is_none()
                            && expressions.tag_proofs.header_has_spread(
                                content,
                                parent.start,
                                &groups.control,
                            )?))))
        {
            let mut style_attribute =
                ch == '=' && is_style_attribute(&content[..offset], tag_attribute_end, parent.jsx);
            if ch == '='
                && parent.outer_quote.is_none()
                && (parent.jsx
                    || jsx_header_assignment_candidate(
                        content,
                        offset,
                        tag_attribute_end,
                        style_attribute,
                    ))
                && let Some(header) =
                    expressions
                        .tag_proofs
                        .header(content, parent.start, &groups.control)?
                && (parent.jsx || header.jsx)
            {
                parent = parent.confirm_jsx(content);
                tag = Some(parent);
                style_attribute = false;
                if let Some(value) = header.value(offset) {
                    if let Some(comment) = header.next_comment(offset + 1, value.start) {
                        pending_jsx_value = Some(value);
                        offset = comment.start;
                    } else {
                        if !value.opaque
                            && let Some(header) = expressions.regex_header(tag)
                        {
                            source_regexes.header_value(
                                content,
                                header,
                                value.start,
                                markup_depth == 0 || in_script || offset < expressions.end,
                                &groups.control,
                            )?;
                        }
                        offset = expressions.enter_header_value(
                            value,
                            &mut tag,
                            markup_depth,
                            jsx_markup_depth,
                        )?;
                        tag_attribute_end = offset;
                    }
                    continue;
                }
            }
            let tail = if ch == '=' {
                content[offset + 1..].trim_start_matches(|ch| attribute_separator(ch, parent.jsx))
            } else {
                &content[offset..]
            };
            let start = content.len() - tail.len();
            if start >= attribute_probe_through && tail.starts_with('{') {
                let discover = !style_attribute && parent.outer_quote.is_none();
                let boundary = if let Some(quote) = parent.outer_quote {
                    expressions.probe(
                        content,
                        start + 1,
                        BraceProbe::QuotedAttribute(quote),
                        &groups.control,
                    )?
                } else if style_attribute {
                    expressions
                        .tag_proofs
                        .braced_value(content, start + 1, &groups.control)?
                } else {
                    let probe = BraceProbe::source(true);
                    expressions.probe(content, start + 1, probe, &groups.control)?
                };
                match boundary {
                    BraceEnd::Boundary(end) => attribute_probe_through = end,
                    BraceEnd::Closed(end) if !discover => {
                        tag_attribute_end = end + 1;
                        if style_attribute {
                            offset = end + 1;
                            continue;
                        }
                    }
                    _ => {
                        // The braces contain source code, which can open its
                        // own tags before continuing this attribute list.
                        // An accepted spread is JSX evidence even at the top
                        // level. A named braced value can still be literal HTML.
                        if ch == '{' && !parent.jsx {
                            parent = parent.confirm_jsx(content);
                        }
                        if let Some(header) = expressions.regex_header(Some(parent)) {
                            source_regexes.header_value(
                                content,
                                header,
                                start + 1,
                                markup_depth == 0 || in_script || offset < expressions.end,
                                &groups.control,
                            )?;
                        }
                        expressions.set(
                            boundary,
                            markup_depth,
                            Some(BraceContinuation::Attribute(parent)),
                        )?;
                        tag_attribute_end = 0;
                        word_apostrophe = false;
                        template_tail = false;
                        groups.observe(content, start, '{', limits)?;
                        offset = start + 1;
                        tag = None;
                        continue;
                    }
                }
            }
            if style_attribute {
                if !parent.jsx && parent.outer_quote.is_none() {
                    literal_quotes.prove(content, parent.start, &groups.control)?;
                    if literal_quotes.end == 0 {
                        tag = None;
                        offset += 1;
                        continue;
                    }
                }
                offset = skip_style_value(
                    content,
                    offset + 1,
                    start,
                    parent.outer_quote,
                    &mut groups.control,
                )?;
                continue;
            }
        }
        let markup_text = tag.is_none() && markup_depth != 0 && !in_script && offset >= text_end;
        if ch == '{' && markup_text && offset >= expressions.probed_through {
            let probe = BraceProbe::source(true);
            let probe_end = expressions.probe(content, offset + 1, probe, &groups.control)?;
            let continues_spell = if let BraceEnd::Closed(close) = probe_end {
                // A braced selector immediately followed by a spell component
                // stays one token, including in markup text.
                let suffix = &content[close + 1..];
                let head = suffix
                    .find(|ch| matches!(ch, ':' | '{') || (boundary(ch) && ch != '|'))
                    .unwrap_or(suffix.len());
                let component = &suffix[..head];
                scrolls.contains(component)
                    || (suffix.as_bytes().get(head) == Some(&b':')
                        && Spell::is_known_property(component))
            } else {
                false
            };
            if continues_spell {
                expressions.probed_through = probe_end.offset() + 1;
            } else if expressions.set(probe_end, markup_depth, None)? {
                source_quote = None;
                word_apostrophe = false;
                offset += 1;
                continue;
            }
        }
        if boundary(ch) && ch != '(' {
            if template_tail && ch.is_whitespace() {
                template_tail = false;
            }
            offset += ch.len_utf8();
            continue;
        }
        scratch.markup_text = markup_text && (source_quote.is_none() || offset >= expressions.end);
        scratch.markup_header = tag.is_some()
            && source_quote.is_none()
            && offset >= tag_attribute_end
            && offset >= text_end;
        scratch.source_code = tag.is_none()
            && source_quote.is_none()
            && (markup_depth == 0 || in_script || offset < expressions.end)
            && offset >= text_end;
        let token_content = expressions.token_content(content, offset);
        let token_content = if offset < text_end {
            &token_content[..token_content.len().min(text_payload_end)]
        } else {
            token_content
        };
        let (end, valid, saw_candidate_marker) = token_end(
            token_content,
            offset,
            source_quote,
            scrolls,
            max_scroll_name_bytes,
            &mut groups,
            &mut scratch,
        )?;
        if end == offset {
            offset += ch.len_utf8();
            continue;
        }
        if valid
            && !template_tail
            && (saw_candidate_marker || end - offset <= max_scroll_name_bytes)
            && scratch
                .known
                .check(&content[offset..end], scrolls, max_scroll_name_bytes, false)
            // The bare custom-property head of `--x: 1` is CSS.
            && (source_quote.is_some() || !content[offset..end].ends_with(':'))
        {
            limits.record(ambient.len(), (offset, end - offset))?;
            ambient.push((offset, end - offset));
        }
        offset = end;
    }
    let mut result = Extraction {
        groups: groups.groups,
        ambient,
    };
    result.remove_covered_ambient();
    let retained = result.ambient.len()
        + result
            .groups
            .iter()
            .flatten()
            .map(|group| group.tokens.len())
            .sum::<usize>();
    if retained > limits.records {
        return Err(exceeded(
            "extraction records",
            limits.records,
            (0, content.len()),
        ));
    }
    groups.control.check()?;
    Ok(result)
}

fn can_skip_plain_payload<C: ScanControl>(
    payload: &str,
    scrolls: &HashSet<String>,
    groups: &GroupTracker<C>,
    max_token_bytes: usize,
) -> bool {
    payload.len() <= max_token_bytes
        && groups.open.iter().all(Option::is_none)
        && scrolls.len() <= 1
        && !payload.contains([':', 'c', '(', '[', '{'])
        && !scrolls.iter().any(|name| payload.contains(name))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TagKind {
    Open,
    Close,
    Void,
    Style,
    StyleEnd,
    ScriptStart,
    ScriptEnd,
}

#[derive(Clone, Copy)]
struct MarkupTag {
    kind: TagKind,
    outer_quote: Option<char>,
    start: usize,
    jsx: bool,
}

impl MarkupTag {
    fn confirm_jsx(mut self, content: &str) -> Self {
        self.kind = markup_tag_kind(&content[self.start + 1..], true);
        self.jsx = true;
        self
    }
}

#[derive(Default)]
struct LiteralAttributeQuotes {
    tag_start: usize,
    end: usize,
    exhausted_from: Option<usize>,
    quotes: Vec<usize>,
    metadata: Option<MetadataReservation>,
}

impl LiteralAttributeQuotes {
    fn prove<C: ScanControl>(
        &mut self,
        source: &str,
        start: usize,
        control: &C,
    ) -> Result<(), GrimoireCssError> {
        if (self.end != 0 && self.tag_start == start)
            || self.exhausted_from.is_some_and(|offset| start >= offset)
        {
            return Ok(());
        }
        control.check()?;
        let body = start + 1;
        self.quotes.clear();
        let end = super::markup::header_quotes(
            &source[body..],
            || control.check(),
            |open, close| {
                push_source_metadata(&mut self.quotes, &mut self.metadata, body + open)?;
                push_source_metadata(&mut self.quotes, &mut self.metadata, body + close)
            },
        )?;
        if let Some(end) = end {
            self.tag_start = start;
            self.end = body + end.angle;
        } else {
            self.end = 0;
            self.exhausted_from = Some(start);
        }
        Ok(())
    }

    fn owns_interior(&self, tag: Option<MarkupTag>, offset: usize) -> bool {
        offset < self.end && tag.is_some_and(|tag| tag.start == self.tag_start)
    }

    fn allows(&self, tag: Option<MarkupTag>, offset: usize) -> bool {
        !self.owns_interior(tag, offset) || self.quotes.binary_search(&offset).is_ok()
    }
}

#[inline]
fn jsx_header_assignment_candidate(
    content: &str,
    equals: usize,
    after_expression: usize,
    html_style: bool,
) -> bool {
    let before = content[..equals].trim_ascii_end();
    let maybe_style = html_style
        || before.ends_with("style")
        || before
            .as_bytes()
            .last()
            .is_some_and(|byte| !byte.is_ascii());
    if maybe_style
        && (html_style != is_style_attribute(&content[..equals], after_expression, true)
            || before
                .strip_suffix("style")
                .is_some_and(|prefix| prefix.trim_end_matches(source_separator).ends_with(':')))
    {
        return true;
    }
    let tail = &content[equals + 1..];
    if tail.as_bytes().first().is_some_and(|byte| {
        matches!(byte, b'/' | b'<') || byte.is_ascii_whitespace() || !byte.is_ascii()
    }) {
        let raw = tail.trim_ascii_start();
        let jsx = raw.trim_start_matches(source_separator);
        return jsx.starts_with('<')
            || jsx.starts_with("/*")
            || jsx.starts_with("//")
            || (html_style && raw.len() != jsx.len());
    }
    false
}

fn is_style_attribute(prefix: &str, after_expression: usize, jsx: bool) -> bool {
    let separator = |ch| attribute_separator(ch, jsx);
    let head = prefix.trim_end_matches(separator);
    head.len() > 5
        && if jsx {
            head.as_bytes().ends_with(b"style")
        } else {
            head.as_bytes()[head.len() - 5..].eq_ignore_ascii_case(b"style")
        }
        && (head[..head.len() - 5].ends_with(|ch| separator(ch) || matches!(ch, '\'' | '"'))
            || head.len() - 5 == after_expression)
}

pub(super) fn ends_self_closing(prefix: &str, jsx: bool) -> bool {
    let separator = |ch| attribute_separator(ch, jsx);
    let prefix = if jsx {
        prefix.trim_end_matches(separator)
    } else {
        prefix
    };
    let Some(before_slash) = prefix.strip_suffix('/') else {
        return false;
    };
    if before_slash.ends_with(['\'', '"']) {
        return true;
    }
    // A slash can start or continue an unquoted value. Whitespace after
    // '=' is still before the value, even when the slash is its only byte.
    let tail = before_slash
        .rsplit(|ch| separator(ch) || ch == '<')
        .next()
        .unwrap_or_default();
    !tail.contains('=')
        && !before_slash[..before_slash.len() - tail.len()]
            .trim_end_matches(separator)
            .ends_with('=')
}

fn starts_tag(rest: &str, jsx: bool) -> bool {
    let name = rest.strip_prefix('/').unwrap_or(rest);
    name.as_bytes().first().is_some_and(|&byte| {
        byte == b'>'
            || byte.is_ascii_alphabetic()
            || (jsx
                && (matches!(byte, b'_' | b'$')
                    || (!byte.is_ascii() && name.starts_with(jsx_header::identifier_start))))
    })
}

fn can_follow_type_arguments<C: ScanControl>(
    content: &str,
    start: usize,
    spread_probe_through: &mut usize,
    control: &C,
) -> Result<bool, GrimoireCssError> {
    let tail = &content[start..];
    let Some(first) = tail.chars().next() else {
        return Ok(false);
    };
    if source_separator(first) || matches!(first, '>' | '/') {
        return Ok(true);
    }
    if first == '{' {
        return jsx_spread_at(content, start + 1, spread_probe_through, control);
    }
    if !jsx_header::identifier_start(first) {
        return Ok(false);
    }
    Ok(tail
        .trim_start_matches(|ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '$' | '-' | ':'))
        .starts_with(|ch: char| source_separator(ch) || matches!(ch, '=' | '>' | '/' | '{')))
}

fn source_separator(ch: char) -> bool {
    // ECMAScript WhiteSpace and LineTerminator. U+0085 is Unicode
    // White_Space but is not an ECMAScript separator.
    ch == '\u{feff}' || (ch != '\u{85}' && ch.is_whitespace())
}

fn attribute_separator(ch: char, jsx: bool) -> bool {
    if jsx {
        source_separator(ch)
    } else {
        ch.is_ascii_whitespace()
    }
}

fn source_comment_end<C: ScanControl>(
    content: &str,
    slash: usize,
    control: &C,
) -> Result<Option<(usize, usize)>, GrimoireCssError> {
    let terminator = match content.as_bytes().get(slash + 1) {
        Some(b'/') => None,
        Some(b'*') => Some("*/"),
        _ => return Ok(None),
    };
    let start = slash + 2;
    let found = find_in_windows(
        &content[start..],
        &mut || control.check(),
        |chunk, offset| {
            if let Some(marker) = terminator {
                // Include one preceding byte so a closing pair can straddle windows.
                let left = start + offset;
                let overlap = usize::from(offset != 0 && content.as_bytes()[left - 1] == b'*');
                let found = content[left - overlap..left + chunk.len()].find(marker)?;
                Some(found + 1 - overlap)
            } else {
                chunk.find(source_line_terminator)
            }
        },
    )?;
    Ok(Some(match (found, terminator) {
        (Some(relative), Some(_)) => (start + relative - 1, start + relative + 1),
        (Some(relative), None) => (start + relative, start + relative),
        (None, _) => (content.len(), content.len()),
    }))
}

fn source_line_terminator(ch: char) -> bool {
    matches!(ch, '\r' | '\n' | '\u{2028}' | '\u{2029}')
}

fn source_line_terminator_width(bytes: &[u8]) -> usize {
    match bytes {
        [b'\r' | b'\n', ..] => 1,
        [0xe2, 0x80, 0xa8 | 0xa9, ..] => 3,
        _ => 0,
    }
}

fn jsx_spread_at<C: ScanControl>(
    content: &str,
    start: usize,
    probed_through: &mut usize,
    control: &C,
) -> Result<bool, GrimoireCssError> {
    if start < *probed_through {
        return Ok(false);
    }
    let mut tail = content[start..].trim_start_matches(source_separator);
    while let Some(comment) = tail.strip_prefix("/*").or_else(|| tail.strip_prefix("//")) {
        control.check()?;
        tail = if tail.starts_with("/*") {
            comment.split_once("*/").map_or("", |(_, rest)| rest)
        } else {
            comment
                .find(source_line_terminator)
                .map_or("", |end| &comment[end..])
        }
        .trim_start_matches(source_separator);
    }
    if tail.starts_with("...") {
        Ok(true)
    } else {
        *probed_through = content.len() - tail.len();
        Ok(false)
    }
}

enum BraceEnd {
    Closed(usize),
    Boundary(usize),
    Nested {
        offset: usize,
        state: ExpressionState,
        source: NestedSource,
    },
}

impl BraceEnd {
    fn offset(&self) -> usize {
        match *self {
            Self::Closed(offset) | Self::Boundary(offset) | Self::Nested { offset, .. } => offset,
        }
    }
}

enum BraceProbe {
    QuotedAttribute(char),
    Source {
        markup: bool,
        state: ExpressionState,
    },
}

impl BraceProbe {
    fn source(markup: bool) -> Self {
        Self::Source {
            markup,
            state: ExpressionState::new(),
        }
    }
}

struct ExpressionState {
    braces: usize,
    prior: PriorToken,
    parens: usize,
    brackets: usize,
    root_statements: bool,
    line_break: bool,
    paren_tails: Vec<(usize, PriorToken)>,
    blocks: Vec<StatementBlock>,
    classes: Vec<PendingClass>,
    delimiter_metadata: Option<MetadataReservation>,
}

struct StatementBlock {
    brace: usize,
    parens: usize,
    brackets: usize,
    close: BlockEnd,
}

struct PendingClass {
    depth: [usize; 3],
    first_word: usize,
    close: BlockEnd,
}

#[derive(Clone, Copy)]
enum BlockEnd {
    Statement,
    Value,
}

impl ExpressionState {
    fn new() -> Self {
        Self {
            braces: 1,
            prior: PriorToken::Operator,
            parens: 0,
            brackets: 0,
            root_statements: false,
            line_break: false,
            paren_tails: Vec::new(),
            blocks: Vec::new(),
            classes: Vec::new(),
            delimiter_metadata: None,
        }
    }

    fn statements() -> Self {
        Self {
            prior: PriorToken::Statement,
            root_statements: true,
            ..Self::new()
        }
    }

    fn statements_here(&self) -> bool {
        if let Some(block) = self.blocks.last() {
            self.braces == block.brace
                && self.parens == block.parens
                && self.brackets == block.brackets
        } else {
            self.root_statements && self.braces == 1 && self.parens == 0 && self.brackets == 0
        }
    }

    fn depth(&self) -> [usize; 3] {
        [self.braces, self.parens, self.brackets]
    }

    fn expect_class(&mut self, first_word: usize, close: BlockEnd) -> Result<(), GrimoireCssError> {
        let depth = self.depth();
        push_source_metadata(
            &mut self.classes,
            &mut self.delimiter_metadata,
            PendingClass {
                depth,
                first_word,
                close,
            },
        )
    }

    fn class_body(&mut self) -> Option<BlockEnd> {
        if self
            .classes
            .last()
            .is_some_and(|class| class.depth == self.depth())
        {
            self.classes.pop().map(|class| class.close)
        } else {
            None
        }
    }

    fn leave_depth(&mut self) {
        let depth = self.depth();
        while self.classes.last().is_some_and(|class| {
            class
                .depth
                .into_iter()
                .zip(depth)
                .any(|(expected, now)| expected > now)
        }) {
            self.classes.pop();
        }
    }

    fn after_nested_value(mut self) -> Self {
        self.prior = PriorToken::Value;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NestedSource {
    Markup,
    Template,
}

#[derive(Clone, Copy)]
enum BraceContinuation {
    Template { resume_style: bool },
    Attribute(MarkupTag),
}

struct JsxValueContinuation {
    parent: MarkupTag,
    end: usize,
    markup_depth: usize,
    jsx_markup_depth: Option<usize>,
}

struct SuspendedExpression {
    start: usize,
    markup_depth: usize,
    state: ExpressionState,
    source: NestedSource,
    continuation: Option<BraceContinuation>,
}

#[derive(Default)]
struct SourceExpressions {
    end: usize,
    probed_through: usize,
    at_close: Option<BraceContinuation>,
    type_parent_end: Option<usize>,
    suspended: Vec<SuspendedExpression>,
    header_values: Vec<JsxValueContinuation>,
    metadata: Option<MetadataReservation>,
    tag_proofs: TagProofs,
}

impl SourceExpressions {
    fn open_type_arguments(&mut self, end: usize) {
        self.type_parent_end = Some(self.end);
        self.end = end;
    }

    fn close_type_arguments(&mut self, offset: usize) -> bool {
        if offset == self.end
            && let Some(parent) = self.type_parent_end.take()
        {
            self.end = parent;
            true
        } else {
            false
        }
    }

    fn probe<C: ScanControl>(
        &mut self,
        content: &str,
        start: usize,
        probe: BraceProbe,
        control: &C,
    ) -> Result<BraceEnd, GrimoireCssError> {
        expression_close(content, start, probe, Some(&mut self.tag_proofs), control)
    }

    fn set(
        &mut self,
        boundary: BraceEnd,
        markup_depth: usize,
        continuation: Option<BraceContinuation>,
    ) -> Result<bool, GrimoireCssError> {
        let offset = boundary.offset();
        self.probed_through = offset + usize::from(matches!(boundary, BraceEnd::Closed(_)));
        self.at_close = None;
        self.end = match boundary {
            BraceEnd::Closed(end) => {
                self.at_close = continuation;
                end
            }
            BraceEnd::Nested { state, source, .. } => {
                push_source_metadata(
                    &mut self.suspended,
                    &mut self.metadata,
                    SuspendedExpression {
                        start: offset,
                        markup_depth,
                        state,
                        source,
                        continuation,
                    },
                )?;
                offset
            }
            BraceEnd::Boundary(_) => return Ok(false),
        };
        Ok(true)
    }

    fn resume<C: ScanControl>(
        &mut self,
        content: &str,
        start: usize,
        source: NestedSource,
        markup_depth: usize,
        markup: bool,
        control: &C,
    ) -> Result<(), GrimoireCssError> {
        // A mismatched closing tag can leave its parent expression incomplete.
        while self.suspended.last().is_some_and(|frame| {
            source == NestedSource::Markup
                && frame.source == NestedSource::Markup
                && frame.markup_depth > markup_depth
        }) {
            self.suspended.pop();
        }
        if let Some(frame) = self.suspended.last()
            && frame.source == source
            && frame.markup_depth == markup_depth
            && frame.start < start
        {
            let frame = self.suspended.pop().unwrap();
            let probe = BraceProbe::Source {
                markup,
                state: frame.state,
            };
            let boundary = self.probe(content, start, probe, control)?;
            self.set(boundary, markup_depth, frame.continuation)?;
        }
        Ok(())
    }

    fn regex_header(&self, tag: Option<MarkupTag>) -> Option<std::ops::Range<usize>> {
        let tag = tag.filter(|tag| tag.jsx && tag.outer_quote.is_none())?;
        let header = self.tag_proofs.cached_header(tag.start)?;
        Some(tag.start..header.end)
    }

    fn enter_header_value(
        &mut self,
        value: HeaderValue,
        tag: &mut Option<MarkupTag>,
        markup_depth: usize,
        jsx_markup_depth: Option<usize>,
    ) -> Result<usize, GrimoireCssError> {
        if value.opaque {
            return Ok(value.end);
        }
        if let Some(parent) = tag.take() {
            push_source_metadata(
                &mut self.header_values,
                &mut self.metadata,
                JsxValueContinuation {
                    parent,
                    end: value.end,
                    markup_depth,
                    jsx_markup_depth,
                },
            )?;
        }
        Ok(value.start)
    }

    fn leave_header_value(&mut self, offset: usize) -> Option<JsxValueContinuation> {
        if self
            .header_values
            .last()
            .is_some_and(|value| value.end == offset)
        {
            self.header_values.pop()
        } else {
            None
        }
    }

    fn inside_nested_template(&self) -> bool {
        self.suspended
            .last()
            .is_some_and(|frame| frame.source == NestedSource::Template)
    }

    fn in_markup(&self) -> bool {
        self.suspended
            .last()
            .is_some_and(|frame| frame.source == NestedSource::Markup)
    }

    fn token_content<'a>(&self, content: &'a str, offset: usize) -> &'a str {
        if offset < self.end
            && (self.at_close.is_some()
                || self.type_parent_end.is_some()
                || self
                    .suspended
                    .last()
                    .is_some_and(|frame| frame.start == self.end))
        {
            &content[..self.end]
        } else {
            content
        }
    }
}

struct LexicalState {
    expression: ExpressionState,
    quote: Option<u8>,
    comment: Option<u8>,
    escaped: bool,
    comment_open: usize,
    tag_probed_through: usize,
    regex_probe: RegexProbe,
    regex_end: usize,
    token_through: usize,
    next_check: usize,
}

impl LexicalState {
    fn new(expression: ExpressionState, at: usize) -> Self {
        Self {
            expression,
            quote: None,
            comment: None,
            escaped: false,
            comment_open: at,
            tag_probed_through: at,
            regex_probe: RegexProbe::default(),
            regex_end: at,
            token_through: at,
            next_check: at,
        }
    }
}

struct LexicalInput<'a> {
    content: &'a str,
    start: usize,
    end: usize,
    outer_quote: Option<char>,
    markup: bool,
    prose_apostrophes: bool,
}

// Look ahead for the end of a brace wrapper within its enclosing source string.
// The caller uses a failed probe's boundary to avoid visiting its suffix again.
#[inline(never)]
fn expression_close<C: ScanControl>(
    content: &str,
    start: usize,
    probe: BraceProbe,
    tag_proofs: Option<&mut TagProofs>,
    control: &C,
) -> Result<BraceEnd, GrimoireCssError> {
    let (outer_quote, markup, state) = match probe {
        BraceProbe::QuotedAttribute(quote) => (Some(quote), false, ExpressionState::new()),
        BraceProbe::Source { markup, state } => (None, markup, state),
    };
    let input = LexicalInput {
        content,
        start,
        end: content.len(),
        outer_quote,
        markup,
        prose_apostrophes: false,
    };
    let mut lex = LexicalState::new(state, start);
    expression_walk::<false, _>(input, &mut lex, tag_proofs, control, |_, _| {})
}

fn expression_walk<const PREFIX: bool, C: ScanControl>(
    input: LexicalInput<'_>,
    lex: &mut LexicalState,
    mut tag_proofs: Option<&mut TagProofs>,
    control: &C,
    mut regex: impl FnMut(usize, usize),
) -> Result<BraceEnd, GrimoireCssError> {
    let LexicalInput {
        content,
        start,
        end,
        outer_quote,
        markup,
        prose_apostrophes,
    } = input;
    let bytes = content.as_bytes();
    let LexicalState {
        expression: state,
        quote,
        comment,
        escaped,
        comment_open,
        tag_probed_through,
        regex_probe,
        regex_end,
        token_through,
        next_check,
    } = lex;
    for (index, &byte) in bytes[start..end].iter().enumerate() {
        let offset = start + index;
        if offset >= *next_check {
            control.check()?;
            *next_check = offset + 64 * 1024;
        }
        if outer_quote.is_some_and(|quote| byte == quote as u8)
            && !backslash_escaped(&content[..offset])
        {
            return Ok(BraceEnd::Boundary(offset));
        }
        if offset < *regex_end {
            continue;
        }
        if let Some(kind) = *comment {
            let width = source_line_terminator_width(&bytes[offset..]);
            if width != 0 {
                state.line_break = true;
                if kind == b'/' {
                    *comment = None;
                    *token_through = offset + width;
                }
            } else if kind == b'*'
                && byte == b'/'
                && offset > *comment_open
                && bytes[offset - 1] == b'*'
            {
                *comment = None;
            }
        } else if *escaped {
            *escaped = PREFIX && byte == b'\r' && bytes.get(offset + 1) == Some(&b'\n');
        } else if let Some(end) = *quote {
            let line_end = PREFIX && end != b'`' && matches!(byte, b'\r' | b'\n');
            if byte == end || line_end {
                *quote = None;
                state.prior = PriorToken::Value;
                state.line_break = line_end;
            } else if byte == b'\\' {
                *escaped = true;
            }
        } else {
            let after_line = state.line_break;
            if after_line && byte.is_ascii() && !byte.is_ascii_whitespace() {
                state.line_break = false;
            }
            match byte {
                b'\r' | b'\n' => {
                    state.line_break = true;
                    continue;
                }
                b'<' if markup
                    && offset >= *tag_probed_through
                    && starts_tag(&content[offset + 1..], true) =>
                {
                    let closing = bytes.get(offset + 1) == Some(&b'/');
                    if closing || !state.prior.ends_operand(bytes) {
                        let (end, complete) = if let Some(proofs) = tag_proofs.as_deref_mut() {
                            proofs.prove(content, offset, control)?
                        } else {
                            // The structural walker owns this candidate and
                            // proves its complete header before returning.
                            tag_name_end(content, offset, control)?
                        };
                        *tag_probed_through = end;
                        if complete {
                            // Nested markup text has its own quote context.
                            if closing {
                                return Ok(BraceEnd::Boundary(offset));
                            }
                            return Ok(BraceEnd::Nested {
                                offset,
                                state: std::mem::replace(state, ExpressionState::new())
                                    .after_nested_value(),
                                source: NestedSource::Markup,
                            });
                        }
                    }
                }
                b'`' if !PREFIX && outer_quote.is_none() => {
                    return Ok(BraceEnd::Nested {
                        offset,
                        state: std::mem::replace(state, ExpressionState::new())
                            .after_nested_value(),
                        source: NestedSource::Template,
                    });
                }
                b'\''
                    if prose_apostrophes
                        && state.prior.ends_operand(bytes)
                        && is_word_apostrophe(content, offset) =>
                {
                    continue;
                }
                b'\'' | b'"' | b'`' => *quote = Some(byte),
                b'/' => {
                    *comment = bytes
                        .get(offset + 1)
                        .copied()
                        .filter(|byte| matches!(byte, b'/' | b'*'));
                    *comment_open = offset + 2;
                    if comment.is_some() {
                        state.line_break = after_line;
                    }
                    if comment.is_none()
                        && !state.prior.ends_operand(bytes)
                        && let Some(end) = regex_probe.end(bytes, offset, control)?
                    {
                        regex(offset, end);
                        *regex_end = end + 1;
                        state.prior = PriorToken::Value;
                        continue;
                    }
                }
                b'(' => {
                    state.parens += 1;
                    if let Some(tail) = state.prior.after_parentheses(bytes) {
                        push_source_metadata(
                            &mut state.paren_tails,
                            &mut state.delimiter_metadata,
                            (state.parens, tail),
                        )?;
                    }
                }
                b')' => {
                    let depth = state.parens;
                    state.parens = depth.saturating_sub(1);
                    if !state.classes.is_empty() {
                        state.leave_depth();
                    }
                    if state
                        .paren_tails
                        .last()
                        .is_some_and(|(level, _)| *level == depth)
                    {
                        state.prior = state.paren_tails.pop().unwrap().1;
                        continue;
                    }
                }
                b'[' => state.brackets += 1,
                b']' => {
                    state.brackets = state.brackets.saturating_sub(1);
                    if !state.classes.is_empty() {
                        state.leave_depth();
                    }
                }
                b'{' => {
                    let close = state
                        .prior
                        .class_keyword(bytes)
                        .or(match state.prior {
                            PriorToken::BlockBody(close) => Some(close),
                            _ => None,
                        })
                        .or_else(|| state.class_body())
                        .or_else(|| state.prior.block_end(bytes));
                    state.braces += 1;
                    state.prior = if let Some(close) = close {
                        push_source_metadata(
                            &mut state.blocks,
                            &mut state.delimiter_metadata,
                            StatementBlock {
                                brace: state.braces,
                                parens: state.parens,
                                brackets: state.brackets,
                                close,
                            },
                        )?;
                        PriorToken::Statement
                    } else {
                        PriorToken::Operator
                    };
                    continue;
                }
                b'}' => {
                    let depth = state.braces;
                    if !PREFIX || depth > 1 {
                        state.braces -= 1;
                    }
                    if state.braces == 0 {
                        return Ok(BraceEnd::Closed(offset));
                    }
                    if !state.classes.is_empty() {
                        state.leave_depth();
                    }
                    state.prior = if state
                        .blocks
                        .last()
                        .is_some_and(|block| block.brace == depth)
                    {
                        match state.blocks.pop().unwrap().close {
                            BlockEnd::Statement => PriorToken::Statement,
                            BlockEnd::Value => PriorToken::Value,
                        }
                    } else {
                        PriorToken::Value
                    };
                    continue;
                }
                b';' => {
                    let _ = state.class_body();
                    if state.statements_here() {
                        state.prior = PriorToken::Statement;
                        continue;
                    }
                }
                b'=' if bytes.get(offset + 1) == Some(&b'>') => {
                    state.prior = PriorToken::BlockBody(BlockEnd::Value);
                    *token_through = offset + 2;
                    continue;
                }
                _ => {}
            }
            if quote.is_none() && comment.is_none() && offset >= *token_through {
                if byte == b'.' && bytes[offset..].starts_with(b"...") {
                    *token_through = offset + 3;
                    state.prior = PriorToken::Operator;
                } else if matches!(byte, b'+' | b'-') && bytes.get(offset + 1) == Some(&byte) {
                    *token_through = offset + 2;
                    if state.prior.ends_operand(bytes) {
                        state.prior = PriorToken::Value;
                    }
                } else if !byte.is_ascii()
                    && content.is_char_boundary(offset)
                    && let Some(separator) = content[offset..]
                        .chars()
                        .next()
                        .filter(|&ch| source_separator(ch))
                {
                    *token_through = offset + separator.len_utf8();
                    state.line_break = after_line || source_line_terminator(separator);
                } else {
                    if after_line && !byte.is_ascii() && content.is_char_boundary(offset) {
                        state.line_break = false;
                    }
                    let after_statement = after_line && state.statements_here();
                    if let Some(close) = state.prior.observe(bytes, offset, byte, after_statement) {
                        state.expect_class(offset, close)?;
                    }
                }
            }
        }
    }
    Ok(BraceEnd::Boundary(end))
}

#[derive(Clone, Copy, Default)]
struct RegexProbe {
    plain_through: usize,
    synchronized_through: usize,
}

impl RegexProbe {
    fn end<C: ScanControl>(
        &mut self,
        bytes: &[u8],
        slash: usize,
        control: &C,
    ) -> Result<Option<usize>, GrimoireCssError> {
        if slash < self.plain_through {
            return Ok(None);
        }
        let start = slash + 1;
        let (mut class, mut escaped) = (false, false);
        let mut first_bracket = None;
        let mut end = bytes.len();
        for (index, &byte) in bytes[start..].iter().enumerate() {
            if index % (64 * 1024) == 0 {
                control.check()?;
            }
            let offset = start + index;
            if source_line_terminator_width(&bytes[offset..]) != 0 {
                end = offset;
                break;
            }
            if escaped {
                escaped = false;
                continue;
            }
            match byte {
                b'\\' => escaped = true,
                b'[' | b']' => {
                    // A probe begins after a slash, so escape state agrees
                    // with the failed walk. A bracket synchronizes class state.
                    if offset < self.synchronized_through {
                        self.plain_through = offset;
                        return Ok(None);
                    }
                    first_bracket.get_or_insert(offset);
                    class = byte == b'[';
                }
                b'/' if !class => return Ok(Some(offset)),
                _ => {}
            }
        }
        self.plain_through = first_bracket.unwrap_or(end);
        self.synchronized_through = end;
        Ok(None)
    }
}

enum PriorToken {
    Operator,
    Statement,
    Value,
    MemberAccess,
    HeritageMember,
    BlockBody(BlockEnd),
    FunctionName(BlockEnd),
    Word {
        start: usize,
        end: usize,
        qualified: bool,
        heritage_path: bool,
        starts_statement: bool,
        function_head: Option<BlockEnd>,
        follows_for: bool,
    },
}

impl PriorToken {
    fn after_parentheses(&self, bytes: &[u8]) -> Option<Self> {
        if matches!(*self, Self::Word {start, end, qualified: false, follows_for, ..}
            if matches!(&bytes[start..end], b"if" | b"while" | b"for" | b"with" | b"switch" | b"catch")
                || (follows_for && &bytes[start..end] == b"await"))
        {
            Some(Self::Statement)
        } else {
            self.function_keyword(bytes)
                .or(match *self {
                    Self::Word { function_head, .. } => function_head,
                    Self::FunctionName(end) => Some(end),
                    _ => None,
                })
                .map(Self::BlockBody)
        }
    }

    fn function_keyword(&self, bytes: &[u8]) -> Option<BlockEnd> {
        self.body_keyword(bytes, b"function")
    }

    fn class_keyword(&self, bytes: &[u8]) -> Option<BlockEnd> {
        self.body_keyword(bytes, b"class")
    }

    fn body_keyword(&self, bytes: &[u8], word: &[u8]) -> Option<BlockEnd> {
        match *self {
            Self::Word {
                start,
                end,
                qualified: false,
                starts_statement,
                ..
            } if &bytes[start..end] == word => Some(if starts_statement {
                BlockEnd::Statement
            } else {
                BlockEnd::Value
            }),
            _ => None,
        }
    }

    fn block_end(&self, bytes: &[u8]) -> Option<BlockEnd> {
        match *self {
            Self::Statement => Some(BlockEnd::Statement),
            Self::BlockBody(end) => Some(end),
            Self::Word {
                start,
                end,
                qualified: false,
                ..
            } if matches!(
                &bytes[start..end],
                b"else" | b"do" | b"try" | b"catch" | b"finally"
            ) =>
            {
                Some(BlockEnd::Statement)
            }
            _ => None,
        }
    }

    fn statement_prefix(&self, bytes: &[u8]) -> bool {
        matches!(self, Self::Statement)
            || matches!(*self, Self::Word {start, end, qualified: false, starts_statement: true, ..}
                if matches!(&bytes[start..end], b"async" | b"export" | b"default"))
    }

    fn observe(
        &mut self,
        bytes: &[u8],
        offset: usize,
        byte: u8,
        after_statement: bool,
    ) -> Option<BlockEnd> {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || !byte.is_ascii() {
            if let Self::Word { end, .. } = self
                && *end == offset
            {
                *end += 1;
            } else {
                let pending_class = self.class_keyword(bytes);
                let follows_for = byte == b'a'
                    && matches!(*self, Self::Word {start, end, qualified: false, ..}
                        if &bytes[start..end] == b"for");
                *self = Self::Word {
                    start: offset,
                    end: offset + 1,
                    qualified: matches!(self, Self::MemberAccess | Self::HeritageMember),
                    heritage_path: matches!(self, Self::HeritageMember)
                        || matches!(*self, Self::Word { start, end, qualified: false, .. }
                            if &bytes[start..end] == b"extends"),
                    starts_statement: self.statement_prefix(bytes)
                        || (after_statement && self.ends_operand(bytes)),
                    function_head: self.function_keyword(bytes).or(match *self {
                        Self::FunctionName(end) => Some(end),
                        _ => None,
                    }),
                    follows_for,
                };
                return pending_class;
            }
        } else if byte == b'*'
            && let Some(end) = self.function_keyword(bytes)
        {
            *self = Self::FunctionName(end);
        } else if matches!(byte, b')' | b']') {
            *self = Self::Value;
        } else if byte == b'.' {
            if let Self::Word {
                start,
                end,
                qualified: false,
                ..
            } = self
                && *end == offset
                && bytes[*start].is_ascii_digit()
                && bytes[*start..*end]
                    .iter()
                    .all(|byte| byte.is_ascii_digit() || *byte == b'_')
            {
                // Keep the decimal point in the same token, including in
                // `1.`. A following dot can then introduce a member.
                *end += 1;
            } else if matches!(
                self,
                Self::Word {
                    heritage_path: true,
                    ..
                }
            ) {
                *self = Self::HeritageMember;
            } else {
                *self = Self::MemberAccess;
            }
        } else if byte == b'#' {
            *self = Self::MemberAccess;
        } else if !byte.is_ascii_whitespace() && byte != b'!' {
            // '!' can be postfix or prefix. Preserve the role on its left.
            *self = Self::Operator;
        }
        None
    }

    fn ends_operand(&self, bytes: &[u8]) -> bool {
        match *self {
            Self::Operator
            | Self::Statement
            | Self::MemberAccess
            | Self::HeritageMember
            | Self::BlockBody(_)
            | Self::FunctionName(_) => false,
            Self::Value
            | Self::Word {
                qualified: true, ..
            } => true,
            Self::Word {
                start,
                end,
                qualified: false,
                ..
            } => !matches!(
                &bytes[start..end],
                b"return"
                    | b"throw"
                    | b"yield"
                    | b"await"
                    | b"case"
                    | b"typeof"
                    | b"void"
                    | b"delete"
                    | b"new"
                    | b"extends"
                    | b"in"
                    | b"of"
                    | b"instanceof"
                    | b"else"
            ),
        }
    }
}

fn markup_tag_kind(rest: &str, jsx: bool) -> TagKind {
    if let Some(name) = rest.strip_prefix('/') {
        return if tag_name_is(name, b"style", jsx) {
            TagKind::StyleEnd
        } else if tag_name_is(name, b"script", jsx) {
            TagKind::ScriptEnd
        } else {
            TagKind::Close
        };
    }
    if tag_name_is(rest, b"style", jsx) {
        return TagKind::Style;
    }
    if tag_name_is(rest, b"script", jsx) {
        return TagKind::ScriptStart;
    }
    const VOID: &[&[u8]] = &[
        b"area", b"base", b"br", b"col", b"embed", b"hr", b"img", b"input", b"link", b"meta",
        b"param", b"source", b"track", b"wbr",
    ];
    if VOID.iter().any(|name| tag_name_is(rest, name, jsx)) {
        TagKind::Void
    } else {
        TagKind::Open
    }
}

fn backslash_escaped(prefix: &str) -> bool {
    prefix
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'\\')
        .count()
        % 2
        == 1
}

fn is_word_apostrophe(content: &str, offset: usize) -> bool {
    content[..offset].ends_with(char::is_alphabetic)
        && content[offset + 1..]
            .starts_with(|next: char| next.is_alphabetic() || next.is_whitespace())
}

fn source_line_continues(content: &str, newline: usize, ch: char) -> bool {
    let prefix = &content[..newline];
    let prefix = if ch == '\n' {
        prefix.strip_suffix('\r').unwrap_or(prefix)
    } else {
        prefix
    };
    backslash_escaped(prefix)
}

fn starts_interpolation(content: &str, dollar: usize, source_quote: Option<char>) -> bool {
    source_quote == Some('`')
        && content.as_bytes().get(dollar + 1) == Some(&b'{')
        && !backslash_escaped(&content[..dollar])
}

/// HTML text elements other than `script` and `style`. `plaintext` has no closing tag, so it is never
/// proven and is not listed.
const TEXT_ELEMENTS: [&[u8]; 7] = [
    b"title",
    b"textarea",
    b"xmp",
    b"iframe",
    b"noembed",
    b"noframes",
    b"noscript",
];

/// The text element that `<…>` at `start..header_end` opens, if its header is valid: a list of
/// well-formed attributes without a self-closing `/`, and an attribute after a name or a closing bracket.
fn text_element(content: &str, start: usize, header_end: usize) -> Option<usize> {
    let element = TEXT_ELEMENTS
        .iter()
        .position(|name| tag_name_is(&content[start + 1..], name, false))?;
    let header = &content[start + 1 + TEXT_ELEMENTS[element].len()..header_end];
    let (attributes, self_closing) = attribute_list(header)?;
    (!self_closing && (attributes > 0 || !after_operand(content, start))).then_some(element)
}

/// Closing tags of HTML text elements. The text of the element is text, so its quotes are not source
/// strings and the search is over bytes. One search per element name keeps a scan linear.
#[derive(Default)]
struct TextCloseSearch {
    closes: [Option<ClosingTagSearch>; TEXT_ELEMENTS.len()],
}

impl TextCloseSearch {
    /// The end of the element's text, or `None` when no closing tag proves the element.
    fn end<C: ScanControl>(
        &mut self,
        content: &str,
        header_end: usize,
        element: usize,
        control: &C,
    ) -> Result<Option<usize>, GrimoireCssError> {
        let Some(close) = self.closes[element]
            .get_or_insert_with(|| ClosingTagSearch::new(TEXT_ELEMENTS[element]))
            .next(content, header_end, &mut || control.check())?
        else {
            return Ok(None);
        };
        // A closing tag with an unfinished header continues the text to the end of the file, as in HTML.
        if super::markup::header_quotes(&content[close + 1..], || control.check(), |_, _| Ok(()))?
            .is_some()
        {
            Ok(Some(close))
        } else {
            Ok(Some(content.len()))
        }
    }
}

/// The next closing tag `</name` of a scan. Many unclosed elements reuse one search, so a scan stays linear.
struct ClosingTagSearch {
    name: &'static [u8],
    /// `(searched_from, found)`: no `</name` lies in `searched_from..found` (or after it, when `found` is `None`).
    known: Option<(usize, Option<usize>)>,
}

impl ClosingTagSearch {
    const fn new(name: &'static [u8]) -> Self {
        Self { name, known: None }
    }

    fn next(
        &mut self,
        content: &str,
        start: usize,
        check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
    ) -> Result<Option<usize>, GrimoireCssError> {
        if let Some((from, found)) = self.known
            && from <= start
            && found.is_none_or(|close| close >= start)
        {
            return Ok(found);
        }
        let found = super::markup::find_ascii(&content[start..], '<', check, |at| {
            content[start + at + 1..]
                .strip_prefix('/')
                .is_some_and(|tail| tag_name_is(tail, self.name, false))
        })?
        .map(|at| start + at);
        self.known = Some((start, found));
        Ok(found)
    }
}

// CSS bodies are skipped without waking the token or class-group walkers.
#[inline(never)]
fn skip_style_block<C: ScanControl>(
    content: &str,
    start: usize,
    source_quote: Option<char>,
    foreign: bool,
    close: &mut ClosingTagSearch,
    control: &mut C,
) -> Result<usize, GrimoireCssError> {
    // A block that never closes is not proven CSS: the rest of the file stays a source of spells.
    if source_quote.is_none()
        && close
            .next(content, start, &mut || control.check())?
            .is_none()
    {
        return Ok(start);
    }
    let mut escaped = false;
    let mut text_end = start;
    let bytes = content.as_bytes();
    for (index, byte) in bytes[start..].iter().copied().enumerate() {
        let offset = start + index;
        if let Some(quote) = source_quote
            && !escaped
            && (byte == quote as u8
                || (quote == b'`' as char && bytes[offset..].starts_with(b"${"))
                || (quote != b'`' as char && source_line_terminator_width(&bytes[offset..]) != 0))
        {
            return Ok(offset);
        }
        if offset >= text_end && byte == b'<' {
            if tag_name_is(&content[offset + 1..], b"/style", false) {
                if source_quote.is_none()
                    && super::markup::header_quotes(
                        &content[offset + 1..],
                        || control.check(),
                        |_, _| Ok(()),
                    )?
                    .is_none()
                {
                    return Ok(content.len());
                }
                return Ok(offset);
            }
            if foreign
                && let Some(region) =
                    super::markup::text_region_checked(&content[offset..], true, || {
                        control.check()
                    })?
            {
                text_end = offset + region.end;
            }
        }
        escaped = source_quote.is_some()
            && if escaped {
                byte == b'\r' && bytes.get(offset + 1) == Some(&b'\n')
            } else {
                byte == b'\\'
            };
        control.observe(offset, 1)?;
    }
    Ok(start)
}

/// Whether `<style …>` at `start..header_end` opens a CSS block. Two general rules, not a list of
/// examples. The header is a list of well-formed attributes, as in `<style media="print">`; `<style && b >` is not
/// one. After a name or a closing bracket, as in `Array<style>` or `a<style`, the `<` is a type argument or a
/// comparison unless the header has an attribute, which a type argument never has (`text<style id="a">`).
fn style_opens_block(content: &str, start: usize, header_end: usize) -> bool {
    let header = &content[start + 1..header_end];
    let Some(rest) = header.get("style".len()..) else {
        return false;
    };
    let after_operand = after_operand(content, start);
    // An expression value (`{…}`) belongs to JSX, whose header has its own proof.
    if rest.contains('{') {
        return !after_operand;
    }
    attribute_list(rest).is_some_and(|(attributes, _)| attributes > 0 || !after_operand)
}

/// Whether the `<` at `start` follows a name or a closing bracket, as in `Array<style>` or `f(x)<title>`.
fn after_operand(content: &str, start: usize) -> bool {
    content[..start]
        .chars()
        .next_back()
        .is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '$' | ')' | ']'))
}

/// The attribute count of a tag header after its name, and whether it ends with a self-closing `/`; `None` when
/// the header is not a list of well-formed attributes.
fn attribute_list(mut rest: &str) -> Option<(usize, bool)> {
    let mut attributes = 0;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return Some((attributes, false));
        }
        if rest == "/" {
            return Some((attributes, true));
        }
        attributes += 1;
        let name_end = rest
            .find(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '-' | '_' | ':' | '.' | '@')))
            .unwrap_or(rest.len());
        let name = &rest[..name_end];
        if !name.starts_with(|ch: char| ch.is_alphabetic() || matches!(ch, '_' | ':' | '@')) {
            return None;
        }
        rest = rest[name_end..].trim_start();
        let Some(value) = rest.strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        rest = match value.chars().next() {
            Some(quote @ ('"' | '\'')) => &value[value[1..].find(quote)? + 2..],
            Some(_) => {
                let end = value
                    .find(|ch: char| {
                        ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | '`')
                    })
                    .unwrap_or(value.len());
                if end == 0 {
                    return None;
                }
                &value[end..]
            }
            None => return None,
        };
    }
}

#[inline(never)]
fn skip_style_value<C: ScanControl>(
    content: &str,
    after_equals: usize,
    mut value_start: usize,
    outer_quote: Option<char>,
    control: &mut C,
) -> Result<usize, GrimoireCssError> {
    let bytes = content.as_bytes();
    for (index, ch) in content[after_equals..value_start].char_indices() {
        control.observe(after_equals + index, ch.len_utf8())?;
    }
    let first = bytes.get(value_start).copied();
    let outer_quote = outer_quote.map(|quote| quote as u8);
    if outer_quote.is_some() && outer_quote == first {
        return Ok(value_start);
    }
    let quote = if first == Some(b'\\')
        && outer_quote.is_some_and(|outer| {
            matches!(outer, b'\'' | b'"') && bytes.get(value_start + 1) == Some(&outer)
        }) {
        // The escaped quote delimits the HTML attribute within the source
        // literal. Keep the source bytes intact and observe both bytes.
        control.observe(value_start, 1)?;
        value_start += 1;
        outer_quote
    } else {
        first.filter(|byte| matches!(byte, b'\'' | b'"'))
    };
    if quote.is_some() {
        control.observe(value_start, 1)?;
        value_start += 1;
    }
    for (index, byte) in bytes[value_start..].iter().copied().enumerate() {
        let offset = value_start + index;
        if outer_quote == Some(byte) && !backslash_escaped(&content[..offset]) {
            return Ok(offset);
        }
        if let Some(quote) = quote {
            control.observe(offset, 1)?;
            if byte == quote {
                return Ok(offset + 1);
            }
        } else {
            if byte == b'>' || byte.is_ascii_whitespace() {
                return Ok(offset);
            }
            control.observe(offset, 1)?;
        }
    }
    Ok(content.len())
}

fn tag_name_is(rest: &str, name: &[u8], jsx: bool) -> bool {
    rest.as_bytes().get(..name.len()).is_some_and(|head| {
        if jsx {
            head == name
        } else {
            head.eq_ignore_ascii_case(name)
        }
    }) && rest.as_bytes().get(name.len()).is_some_and(|&next| {
        matches!(next, b'>' | b'/')
            || next.is_ascii_whitespace()
            || (jsx
                && (next == b'\x0b'
                    || (!next.is_ascii() && rest[name.len()..].starts_with(source_separator))))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(content: &str, scrolls: &HashSet<String>) -> Result<Extraction, GrimoireCssError> {
        super::scan(
            content,
            scrolls,
            scrolls.iter().map(String::len).max().unwrap_or(0),
        )
    }

    fn scan_with_limits(
        content: &str,
        scrolls: &HashSet<String>,
        limits: Limits,
    ) -> Result<Extraction, GrimoireCssError> {
        super::scan_with_limits(
            content,
            scrolls,
            scrolls.iter().map(String::len).max().unwrap_or(0),
            limits,
        )
    }

    fn tokens(content: &str, extraction: &Extraction) -> Vec<String> {
        extraction
            .candidates()
            .map(|(start, len)| content[start..start + len].to_owned())
            .collect()
    }

    #[test]
    fn remembered_spell_answers_equal_direct_answers() {
        let scrolls: HashSet<String> = ["btn".to_string(), "card".to_string()].into();
        let mut texts: Vec<String> = [
            "color:red",
            "color:",
            "--x:",
            "btn",
            "btn:",
            "card",
            "nope:",
            "md:",
            "x",
            "",
            "(width>=48rem)__display:none",
            "hover:color:red",
            "color::red",
            "color:${x}",
        ]
        .map(String::from)
        .to_vec();
        for index in 0..300 {
            texts.push(format!("width:{index}px"));
            texts.push(format!("width{index}:x"));
            texts.push(format!("--v{index}:"));
        }
        let mut known = KnownCandidates::new();
        for _ in 0..3 {
            for text in &texts {
                for allow_empty in [true, false] {
                    assert_eq!(
                        known.check(text, &scrolls, 4, allow_empty),
                        known_candidate(text, &scrolls, 4, allow_empty),
                        "{text:?} {allow_empty}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_spell_head_without_a_value_stays_out_after_its_colon_was_tested() {
        // The walker tests `color:` with an empty value allowed at its colon; the final test of
        // the token does not allow an empty value.
        let extraction = scan("\"color:\" 'color:' \"color:\"", &HashSet::new()).unwrap();
        assert_eq!(extraction.candidates().count(), 0);
    }

    #[test]
    fn literal_css_exclusion_preserves_surrounding_byte_spans() {
        let source = r#"<p class="gap:1px">Été "hello</p><style title="</style>">a { top:0 }</style><p style="color:red" class="width:2px">height:3px</p>"#;
        let extraction = scan(source, &HashSet::new()).unwrap();
        let expected = ["gap:1px", "width:2px", "height:3px"]
            .map(|spell| (source.find(spell).unwrap(), spell.len()));
        assert_eq!(extraction.candidates().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn nested_rejected_wrappers_do_not_reprobe_the_same_suffix() {
        use std::cell::Cell;

        struct Checks<'a>(&'a Cell<usize>);
        impl ScanControl for Checks<'_> {
            fn observe(&mut self, _: usize, _: usize) -> Result<(), GrimoireCssError> {
                Ok(())
            }

            fn check(&self) -> Result<(), GrimoireCssError> {
                self.0.set(self.0.get() + 1);
                Ok(())
            }
        }

        let depth = 4096;
        let source = format!(
            "<div>{}{}</div>",
            "{ ".repeat(depth),
            "}color:red ".repeat(depth)
        );
        let checks = Cell::new(0);
        let extraction = super::scan_with_control(
            &source,
            &HashSet::new(),
            0,
            Limits::default(),
            Checks(&checks),
        )
        .unwrap();
        assert_eq!(extraction.candidates().count(), depth);
        // The entire wrapper fits in a 64 KiB check interval. One check per
        // nested opener would expose the repeated suffix walks.
        assert!(checks.get() <= 4, "{} cancellation checks", checks.get());
    }

    #[test]
    fn duplicate_unquoted_style_reuses_the_complete_literal_header() {
        use std::cell::Cell;

        struct Checks<'a>(&'a Cell<usize>);
        impl ScanControl for Checks<'_> {
            fn observe(&mut self, _: usize, _: usize) -> Result<(), GrimoireCssError> {
                Ok(())
            }

            fn check(&self) -> Result<(), GrimoireCssError> {
                self.0.set(self.0.get() + 1);
                Ok(())
            }
        }

        let source = format!("<x{}> <p class=gap:8px></p>", " style={a".repeat(4096));
        let checks = Cell::new(0);
        let extraction = super::scan_with_control(
            &source,
            &HashSet::new(),
            0,
            Limits::default(),
            Checks(&checks),
        )
        .unwrap();
        assert_eq!(tokens(&source, &extraction), ["gap:8px"]);
        assert!(checks.get() <= 16, "{} cancellation checks", checks.get());
    }

    #[test]
    fn recovered_literal_header_does_not_restart_at_embedded_openers() {
        use std::cell::Cell;

        struct Checks<'a>(&'a Cell<usize>);
        impl ScanControl for Checks<'_> {
            fn observe(&mut self, _: usize, _: usize) -> Result<(), GrimoireCssError> {
                Ok(())
            }

            fn check(&self) -> Result<(), GrimoireCssError> {
                self.0.set(self.0.get() + 1);
                Ok(())
            }
        }

        let source = format!(
            "<x {}>\n<p class=gap:8px></p>",
            "<x style={{x ".repeat(4096)
        );
        let checks = Cell::new(0);
        let extraction = super::scan_with_control(
            &source,
            &HashSet::new(),
            0,
            Limits::default(),
            Checks(&checks),
        )
        .unwrap();
        assert_eq!(tokens(&source, &extraction), ["gap:8px"]);
        assert!(checks.get() <= 16, "{} cancellation checks", checks.get());
    }

    #[test]
    fn cancellation_from_another_thread_stops_both_loops_within_64k() {
        use crate::core::cancellation::BuildCancellation;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };
        use std::time::Duration;
        struct Handshake<'a> {
            actual: CancellableScan<'a>,
            reached: mpsc::SyncSender<()>,
            cancelled: mpsc::Receiver<()>,
            progress: Arc<AtomicUsize>,
            signalled: bool,
        }
        impl ScanControl for Handshake<'_> {
            fn observe(&mut self, offset: usize, width: usize) -> Result<(), GrimoireCssError> {
                self.progress.store(offset, Ordering::Release);
                if !self.signalled
                    && self.actual.next_check > 0
                    && offset + width > self.actual.next_check
                {
                    self.signalled = true;
                    self.reached.send(()).unwrap();
                    self.cancelled.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                self.actual.observe(offset, width)
            }
            fn check(&self) -> Result<(), GrimoireCssError> {
                self.actual.check()
            }
        }
        for content in [
            " ".repeat(128 * 1024 + 10),
            format!(" {} color:red", "x".repeat(65536)),
            "é ".repeat(30000),
            "жя ".repeat(20000),
            format!(" {} color:red", "ж".repeat(32768)),
            format!("class=\"{}\"", "color:red ".repeat(13000)),
        ] {
            let cancel = BuildCancellation::default();
            let worker_cancel = cancel.clone();
            let progress = Arc::new(AtomicUsize::new(0));
            let (reached, request) = mpsc::sync_channel(0);
            let (done, cancelled) = mpsc::sync_channel(0);
            let worker = std::thread::spawn(move || {
                request.recv_timeout(Duration::from_secs(5)).unwrap();
                worker_cancel.cancel();
                done.send(()).unwrap();
            });
            let control = Handshake {
                actual: CancellableScan::new(&cancel),
                reached,
                cancelled,
                progress: progress.clone(),
                signalled: false,
            };
            let result =
                super::scan_with_control(&content, &HashSet::new(), 0, Limits::default(), control);
            worker.join().unwrap();
            assert!(matches!(result, Err(GrimoireCssError::Cancelled)));
            let bytes = progress.load(Ordering::Acquire);
            assert!(
                bytes > 0 && bytes <= 65536,
                "processed past cancellation bound: {bytes}"
            );
        }
    }

    #[test]
    fn controlled_scanner_preserves_plain_spans_and_limit_errors() {
        use crate::core::cancellation::BuildCancellation;
        let scrolls = HashSet::from(["card".to_owned()]);
        for text in [
            "🧙 card color:red className='color:blue card' class=\"width:10px\"".to_owned(),
            "/* color:red */ class=`card {:hover}color:blue`".to_owned(),
            "class='color:red]'".to_owned(),
            format!("width:{}", "a".repeat(65536)),
            "".to_owned(),
        ] {
            let ordinary = super::scan(&text, &scrolls, 4);
            let controlled =
                super::scan_cancellable(&text, &scrolls, 4, &BuildCancellation::default());
            match (ordinary, controlled) {
                (Ok(a), Ok(b)) => assert_eq!(
                    a.prioritized_candidates().collect::<Vec<_>>(),
                    b.prioritized_candidates().collect::<Vec<_>>()
                ),
                (Err(a), Err(b)) => assert_eq!(a.to_string(), b.to_string()),
                _ => panic!("scanner control changed extraction outcome"),
            }
        }
        let cancelled = BuildCancellation::default();
        cancelled.cancel();
        assert!(matches!(
            super::scan_cancellable("", &scrolls, 4, &cancelled),
            Err(GrimoireCssError::Cancelled)
        ));
    }

    #[test]
    fn overlapping_spellings_preserve_priority_and_ordinary_classes() {
        let text = r#"<div class="plain className='color:red' tail"></div> "color:blue""#;
        let result = scan(text, &HashSet::new()).unwrap();
        assert_eq!(
            tokens(text, &result),
            [
                "color:red",
                "plain",
                "className='color:red'",
                "tail",
                "color:blue"
            ]
        );
        assert_eq!(result.groups[0].len(), 1);
        assert_eq!(result.groups[1].len(), 1);
        assert_eq!(result.ambient.len(), 1);
        for group in result.groups.iter().flatten() {
            assert_eq!(
                &text[group.value_span.0 - 1..group.value_span.0],
                &text[group.value_span.0 + group.value_span.1
                    ..group.value_span.0 + group.value_span.1 + 1]
            );
        }
    }

    #[test]
    fn textual_heads_need_exact_equals_and_complete_matching_quote() {
        for (text, explicit, count) in [
            ("myclass='color:red'", true, 1),
            ("class = 'color:red'", false, 1),
            ("class=\"color:red", false, 1),
            ("class=`color:red\nplain`", true, 1),
        ] {
            let result = scan(text, &HashSet::new()).unwrap();
            assert_eq!(!result.groups[1].is_empty(), explicit, "{text}");
            assert_eq!(
                tokens(text, &result)
                    .iter()
                    .filter(|token| *token == "color:red")
                    .count(),
                count,
                "{text}"
            );
        }
        let text = "class=\"one class='two' three\"";
        let result = scan(text, &HashSet::new()).unwrap();
        assert_eq!(result.groups[1].len(), 1);
        assert_eq!(tokens(text, &result), ["one", "class='two'", "three"]);
    }

    #[test]
    fn source_comment_text_and_dynamic_values_keep_distinct_meanings() {
        let text =
            "// \"color:red\"\n\"background:red{color:blue}\" \"width:calc(1px\" \"color:green\"";
        let result = scan(text, &HashSet::new()).unwrap();
        assert_eq!(tokens(text, &result), ["color:red", "color:green"]);
    }

    #[test]
    fn non_ascii_dispatch_keeps_escapes_and_ascii_boundaries() {
        for token in [
            r#"content:'\é'"#,
            r#"content:f(\é)"#,
            r#"color:red/*é*/"#,
            "content:'é'",
        ] {
            let text = format!("🧙\n\"{token}\"");
            let result = scan(&text, &HashSet::new()).unwrap();
            assert_eq!(result.ambient, [(6, token.len())], "{token}");
            assert!(result.groups.iter().all(Vec::is_empty));
        }
    }

    #[test]
    fn non_ascii_dispatch_keeps_unicode_whitespace_spans() {
        let text = "🧙\n\"color:red\u{a0}color:blue\u{2003}color:green\u{3000}color:black\"";
        let result = scan(text, &HashSet::new()).unwrap();
        assert_eq!(result.ambient, [(6, 9), (17, 10), (30, 11), (44, 11)]);
        assert_eq!(
            tokens(text, &result),
            ["color:red", "color:blue", "color:green", "color:black"]
        );
    }

    #[test]
    fn token_byte_limit_is_exact_and_counts_utf8_bytes() {
        for value in ["a".repeat(65532), "é".repeat(32766)] {
            let token = format!("--x:{value}");
            let text = format!("\"{token}\"");
            let result = scan(&text, &HashSet::new()).unwrap();
            assert_eq!(tokens(&text, &result), [token]);
            let too_long = format!("\"--x:{value}é\"");
            assert!(matches!(
                scan(&too_long, &HashSet::new()),
                Err(GrimoireCssError::ResourceLimit {
                    resource: "token bytes",
                    limit: 65536,
                    ..
                })
            ));
        }
    }

    #[test]
    fn nesting_limit_ignores_css_quotes_comments_and_url_punctuation() {
        for depth in [127, 128, 129] {
            let text = format!(
                "\"width:{}1px{}\"",
                "calc(".repeat(depth),
                ")".repeat(depth)
            );
            let result = scan(&text, &HashSet::new());
            if depth <= 128 {
                assert_eq!(tokens(&text, &result.unwrap()).len(), 1);
            } else {
                assert!(matches!(
                    result,
                    Err(GrimoireCssError::ResourceLimit {
                        resource: "CSS nesting",
                        limit: 128,
                        ..
                    })
                ));
            }
        }
        for text in [
            format!("\"content:'{}'\"", "(".repeat(129)),
            format!("\"width:calc(1px/*{}*/_+_2px)\"", "(".repeat(129)),
            format!("\"--x:myurl(1px/*{}*/)\"", "(".repeat(129)),
            "\"background-image:url(https://example.test/icons/*)\"".into(),
        ] {
            assert_eq!(
                tokens(&text, &scan(&text, &HashSet::new()).unwrap()).len(),
                1,
                "{text}"
            );
        }
    }

    #[test]
    fn source_and_record_limits_reject_before_adding_more_data() {
        let limits = Limits {
            source_bytes: 9,
            ..Limits::default()
        };
        assert!(scan_with_limits("color:red", &HashSet::new(), limits).is_ok());
        assert!(matches!(
            scan_with_limits("color:red ", &HashSet::new(), limits),
            Err(GrimoireCssError::ResourceLimit {
                resource: "source bytes",
                limit: 9,
                ..
            })
        ));

        let limits = Limits {
            records: 2,
            ..Limits::default()
        };
        for text in ["\"color:red color:blue\"", "class=\"color:red color:blue\""] {
            assert_eq!(
                tokens(
                    text,
                    &scan_with_limits(text, &HashSet::new(), limits).unwrap()
                )
                .len(),
                2
            );
        }
        for text in [
            "\"color:red color:blue color:green\"",
            "class=\"one two three\"",
            "\"color:red\" class=\"one two\"",
        ] {
            assert!(
                matches!(
                    scan_with_limits(text, &HashSet::new(), limits),
                    Err(GrimoireCssError::ResourceLimit {
                        resource: "extraction records",
                        limit: 2,
                        ..
                    })
                ),
                "{text}"
            );
        }
    }

    #[test]
    fn mismatched_closers_do_not_erase_opened_frames() {
        let text = format!(
            "class=\"width:{}1px{}/*x*/\"",
            "calc(]".repeat(129),
            ")".repeat(129)
        );
        assert!(matches!(
            scan(&text, &HashSet::new()),
            Err(GrimoireCssError::ResourceLimit {
                resource: "CSS nesting",
                limit: 128,
                ..
            })
        ));
    }
    #[test]
    fn unicode_bulk_preserves_every_standard_whitespace_and_byte_span() {
        for separator in (0..=0x10ffff)
            .filter_map(char::from_u32)
            .filter(|ch| ch.is_whitespace())
        {
            let content = format!("`width:12pxж{separator}height:13px`");
            let extraction = scan(&content, &HashSet::new()).unwrap();
            assert_eq!(
                tokens(&content, &extraction),
                vec!["width:12pxж", "height:13px"],
                "U+{:04X}",
                separator as u32
            );
            assert_eq!(
                extraction.candidates().collect::<Vec<_>>(),
                vec![(1, 12), (13 + separator.len_utf8(), 11)]
            );
        }
    }
    #[test]
    fn unicode_bulk_keeps_exact_token_byte_limit_error() {
        let content = format!("{} \"width:12px\"", "ж".repeat(MAX_TOKEN_BYTES / 2));
        let extraction = scan(&content, &HashSet::new()).unwrap();
        assert_eq!(tokens(&content, &extraction), vec!["width:12px"]);
        for extra in [1, 2] {
            let content = "ж".repeat(MAX_TOKEN_BYTES / 2 + extra);
            let Err(GrimoireCssError::ResourceLimit { span, .. }) = scan(&content, &HashSet::new())
            else {
                panic!("expected token limit")
            };
            assert_eq!(span, (0, MAX_TOKEN_BYTES + 2));
        }
    }
    #[test]
    fn unicode_bulk_keeps_quotes_comments_escape_and_scroll() {
        let names = HashSet::from(["карта".to_owned()]);
        for content in [
            r"width:calc(\кириллица)",
            "width:calc(/*кириллица*/1px)",
            "width:attr('кириллица')",
            "карта",
        ] {
            let source = format!("\"{content}\"");
            let extraction = scan(&source, &names).unwrap();
            assert_eq!(tokens(&source, &extraction), vec![content]);
        }
    }

    #[test]
    fn candidate_shape_hint_keeps_prefixed_scroll() {
        let names = HashSet::from(["card".to_owned()]);
        let content = "\"{:hover}card md__card\"";
        let extraction = scan(content, &names).unwrap();
        assert_eq!(
            tokens(content, &extraction),
            vec!["{:hover}card", "md__card"]
        );
    }
    #[test]
    fn candidate_shape_hint_keeps_unicode_and_literal_ordinary_groups() {
        let names = HashSet::from(["card".to_owned(), "карта".to_owned()]);
        let content = "unrelated-word-longer карта class='ordinary-unknown'";
        let extraction = scan(content, &names).unwrap();
        assert_eq!(
            tokens(content, &extraction),
            vec!["ordinary-unknown", "карта"]
        );
    }

    fn inert_word(length: usize) -> String {
        "ab9Z-.%#".chars().cycle().take(length).collect()
    }

    #[test]
    fn inert_bytes_keep_each_token_limit_and_its_span() {
        let limit = 16;
        let limits = Limits {
            token_bytes: limit,
            ..Limits::default()
        };
        // (text before the token, head of the token, text after it, token in a class group)
        let contexts = [
            ("", "", "", false),
            ("x ", "", " y", false),
            ("\"", "", "\"", false),
            ("'", "_", "'", false),
            ("<p class=\"", "", "\">x</p>", true),
            ("<p class=\"one ", "", " two\">x</p>", true),
            ("<p class=\"", "md_", "\">x</p>", true),
        ];
        for (before, head, after, grouped) in contexts {
            for length in [limit - 1, limit, limit + 1, limit + 2, 3 * limit] {
                let token = format!("{head}{}", inert_word(length - head.len()));
                let text = format!("{before}{token}{after}");
                let start = before.len();
                match scan_with_limits(&text, &HashSet::new(), limits) {
                    Ok(extraction) => {
                        assert!(token.len() <= limit, "{text}");
                        if grouped {
                            assert!(
                                extraction.groups[1]
                                    .iter()
                                    .any(|group| group.tokens.contains(&(start, token.len()))),
                                "{text}"
                            );
                        }
                    }
                    Err(GrimoireCssError::ResourceLimit {
                        resource: "token bytes",
                        limit: 16,
                        span,
                        ..
                    }) => {
                        assert!(token.len() > limit, "{text}");
                        assert_eq!(span, (start, limit + 1), "{text}");
                    }
                    Err(other) => panic!("{text}: {other}"),
                }
            }
        }
    }

    #[test]
    fn a_class_attribute_after_inert_bytes_opens_its_group() {
        for (text, slot) in [
            ("<p data-ab9=\"x-1.5%\" class=\"one two\">x</p>", 1),
            ("<p id=\"ab\" className=\"one two\" />", 0),
            ("<p title=ab-9 class=\"one two\">x</p>", 1),
            // The `c` is inside a token: the walker, not the outer loop, reaches it.
            ("<p data-class=\"one two\">x</p>", 1),
            ("<p data-ab9className=\"one two\">x</p>", 0),
        ] {
            let extraction = scan(text, &HashSet::new()).unwrap();
            let tokens: Vec<&str> = extraction.groups[slot]
                .iter()
                .flat_map(|group| group.tokens.iter())
                .map(|&(start, length)| &text[start..start + length])
                .collect();
            assert_eq!(tokens, vec!["one", "two"], "{text}");
        }
    }

    #[test]
    fn cancellable_scan_refuses_a_long_inert_token_at_the_limit() {
        let cancel = crate::core::cancellation::BuildCancellation::default();
        for (before, after) in [("", ""), ("\"", "\""), ("<p class=\"", "\">")] {
            let text = format!("{before}{}{after}", inert_word(MAX_TOKEN_BYTES));
            assert!(super::scan_cancellable(&text, &HashSet::new(), 0, &cancel).is_ok());
            for extra in [1, 2, 64 * 1024] {
                let text = format!("{before}{}{after}", inert_word(MAX_TOKEN_BYTES + extra));
                let Err(GrimoireCssError::ResourceLimit {
                    resource: "token bytes",
                    span,
                    ..
                }) = super::scan_cancellable(&text, &HashSet::new(), 0, &cancel)
                else {
                    panic!("expected the token limit")
                };
                assert_eq!(span, (before.len(), MAX_TOKEN_BYTES + 1));
            }
        }
    }

    fn extracted_texts<'a>(content: &'a str, extraction: &Extraction) -> Vec<(u8, &'a str)> {
        extraction
            .prioritized_candidates()
            .map(|(priority, (start, length))| (priority, &content[start..start + length]))
            .collect()
    }

    #[test]
    fn runs_of_spaces_and_tabs_extract_as_one_space() {
        let names = HashSet::from(["card".to_owned()]);
        let places = [
            "<div class=\"card wide-unknown\">x</div>{}<p class=\"color:red\">y</p>",
            "<p{}class=\"color:red gap:1px\"{}id=\"x\">t</p>",
            "<script>let a = \"color:red\";{}</script><p class=\"card\">x</p>",
            "<p class=\"color:red\">x</p> card{}",
            "const a = 'color:red';{}const b = \"card gap:2px\";{}",
        ];
        for place in places {
            let single = place.replace("{}", " ");
            let expected = extracted_texts(&single, &scan(&single, &names).unwrap());
            assert!(!expected.is_empty(), "{single}");
            for run in [
                "  ".to_owned(),
                "\t".to_owned(),
                "\t\t".to_owned(),
                " \t ".to_owned(),
                " ".repeat(4096),
                "\t".repeat(4096),
                " ".repeat(64 * 1024 + 3),
            ] {
                let text = place.replace("{}", &run);
                let extraction = scan(&text, &names).unwrap();
                assert_eq!(
                    extracted_texts(&text, &extraction),
                    expected,
                    "{place} {}",
                    run.len()
                );
            }
        }
    }

    #[test]
    fn a_line_terminator_after_spaces_still_ends_a_source_quote() {
        for run in ["", " ", "  \t ", &" ".repeat(4096)] {
            // The newline ends the unterminated string, so `)` ends the spell.
            let text = format!("'a{run}\ncolor:red)");
            let extraction = scan(&text, &HashSet::new()).unwrap();
            assert_eq!(
                tokens(&text, &extraction),
                vec!["color:red"],
                "{}",
                run.len()
            );
        }
    }

    #[test]
    fn unmatched_previous_token_cannot_poison_following_token() {
        let content = "( \"width:12px\"";
        let extraction = scan(content, &HashSet::new()).unwrap();
        assert_eq!(tokens(content, &extraction), vec!["width:12px"]);
    }

    #[test]
    fn unicode_bulk_exact_all_utf8_alignments() {
        let content = "xж€🙂".repeat(5);
        for maximum in 0..=content.len() + 2 {
            let limits = Limits {
                token_bytes: maximum,
                ..Limits::default()
            };
            let result = scan_with_limits(&content, &HashSet::new(), limits);
            if content.len() <= maximum {
                assert!(result.is_ok());
            } else {
                let expected = content
                    .char_indices()
                    .map(|(offset, _)| offset)
                    .chain(std::iter::once(content.len()))
                    .find(|&offset| offset > maximum)
                    .unwrap();
                let Err(GrimoireCssError::ResourceLimit { span, .. }) = result else {
                    panic!("expected byte limit")
                };
                assert_eq!(span, (0, expected));
            }
        }
        let content = format!("x{}", "🙂".repeat(20000));
        let Err(GrimoireCssError::ResourceLimit { span, .. }) = scan(&content, &HashSet::new())
        else {
            panic!("expected byte limit")
        };
        assert_eq!(span, (0, MAX_TOKEN_BYTES + 1));
    }
}
