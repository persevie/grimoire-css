//! Structural proof of JSX tag headers found inside source expressions.
//! The walker stops at the root header's closing angle. Nested headers already
//! proved along the way are reused by the discovery pass.

mod jsx_walk;

use super::jsx_header::{Item, Lookahead, Reader, TriviaRegion, Value};
use crate::core::metadata_budget::PROCESS_METADATA_BUDGET;
use std::collections::HashMap;

use super::{
    BraceEnd, BraceProbe, ExpressionState, GrimoireCssError, MetadataReservation, NestedSource,
    ScanControl, TagKind, ends_self_closing, expression_close, markup_tag_kind,
    push_source_metadata, source_line_terminator_width, source_separator, starts_tag, tag_name_is,
};

#[derive(Default)]
pub(super) struct TagProofs {
    // Ordered by opening offset within the latest verified root header.
    angles: Vec<(usize, usize)>,
    stack: Vec<Scope>,
    covered_through: usize,
    metadata: Option<MetadataReservation>,
    headers: HashMap<usize, Option<HeaderFacts>>,
    header_metadata: Option<MetadataReservation>,
    header_through: usize,
    literal_recovery: Option<usize>,
    header_lookahead: Lookahead,
}

struct HeaderEntry {
    start: usize,
    facts: Option<HeaderFacts>,
}

pub(super) struct HeaderFacts {
    pub(super) jsx: bool,
    pub(super) spread: bool,
    pub(super) end: usize,
    pub(super) self_closing: bool,
    details: Option<Box<HeaderDetails>>,
}

struct HeaderDetails {
    values: Vec<(usize, HeaderValue)>,
    comments: Vec<TriviaRegion>,
    _value_metadata: Option<MetadataReservation>,
    _comment_metadata: Option<MetadataReservation>,
    _storage: MetadataReservation,
}

#[derive(Clone, Copy)]
pub(super) struct HeaderValue {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) opaque: bool,
}

impl HeaderFacts {
    pub(super) fn value(&self, equals: usize) -> Option<HeaderValue> {
        let values = &self.details.as_ref()?.values;
        let index = values
            .binary_search_by_key(&equals, |(offset, _)| *offset)
            .ok()?;
        Some(values[index].1)
    }

    pub(super) fn next_comment(&self, start: usize, end: usize) -> Option<&TriviaRegion> {
        let comments = &self.details.as_ref()?.comments;
        let index = comments.partition_point(|region| region.start < start);
        comments.get(index).filter(|region| region.start < end)
    }

    pub(super) fn comment(&self, start: usize) -> Option<&TriviaRegion> {
        let comments = &self.details.as_ref()?.comments;
        let index = comments
            .binary_search_by_key(&start, |region| region.start)
            .ok()?;
        Some(&comments[index])
    }
}

#[derive(Clone, Copy)]
struct Head {
    index: Option<usize>,
    name_start: usize,
    name_end: usize,
    closing: bool,
    brace_end: usize,
}

impl Head {
    fn name(self, content: &str) -> &str {
        &content[self.name_start..self.name_end]
    }
}

enum Scope {
    Head(Head),
    Text(Head),
    Code(ExpressionState),
    Template,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WalkMode {
    RecordAngles,
    Boundary,
}

impl TagProofs {
    pub(super) fn prove<C: ScanControl>(
        &mut self,
        content: &str,
        start: usize,
        control: &C,
    ) -> Result<(usize, bool), GrimoireCssError> {
        if start < self.covered_through {
            return Ok(self
                .angles
                .binary_search_by_key(&start, |&(opening, _)| opening)
                .map_or((self.covered_through, false), |index| {
                    (self.angles[index].1, true)
                }));
        }
        self.angles.clear();
        self.stack.clear();
        self.covered_through = 0;
        let (cursor, valid_name) = tag_name_end(content, start, control)?;
        if !valid_name {
            return Ok((cursor, false));
        }
        let root = self.new_head(content, start, cursor, true)?;
        let (end, complete) = self.walk(
            content,
            cursor,
            Scope::Head(root),
            WalkMode::RecordAngles,
            control,
        )?;
        if complete {
            self.covered_through = end + 1;
        }
        Ok((end, complete))
    }

    pub(super) fn header_has_spread<C: ScanControl>(
        &mut self,
        content: &str,
        start: usize,
        control: &C,
    ) -> Result<bool, GrimoireCssError> {
        let spread = self
            .header(content, start, control)?
            .is_some_and(|facts| facts.spread);
        Ok(spread)
    }

    pub(super) fn header<C: ScanControl>(
        &mut self,
        content: &str,
        start: usize,
        control: &C,
    ) -> Result<Option<&HeaderFacts>, GrimoireCssError> {
        if !self.headers.contains_key(&start)
            && (start >= self.header_through
                || self
                    .literal_recovery
                    .is_some_and(|fence| start >= fence && self.header_lookahead.skipped(start)))
        {
            if start >= self.header_through {
                self.headers.clear();
                self.literal_recovery = None;
            }
            let window = jsx_walk::read(
                content,
                start,
                &self.headers,
                &self.header_lookahead,
                control,
            )?;
            self.header_through = self.header_through.max(window.end);
            for entry in window.entries {
                self.remember_header(entry.start, entry.facts)?;
            }
            self.remember_header(start, None)?;
        }
        Ok(self.cached_header(start))
    }

    fn remember_header(
        &mut self,
        start: usize,
        facts: Option<HeaderFacts>,
    ) -> Result<(), GrimoireCssError> {
        if self.headers.contains_key(&start) {
            return Ok(());
        }
        if self.headers.len() == self.headers.capacity() {
            let reservation = self
                .header_metadata
                .get_or_insert_with(|| PROCESS_METADATA_BUDGET.reservation());
            // Match the pinned hashbrown allocation bound used by discovery's visited set.
            let bytes = (self.headers.len() + 1)
                .max(4)
                .checked_next_power_of_two()
                .and_then(|buckets| buckets.checked_mul(2))
                .and_then(|buckets| {
                    buckets.checked_mul(size_of::<(usize, Option<HeaderFacts>)>() + 1)
                })
                .and_then(|bytes| bytes.checked_add(16))
                .ok_or_else(|| reservation.overflow())?;
            reservation.grow(bytes)?;
            self.headers.try_reserve(1).map_err(|error| {
                GrimoireCssError::RuntimeError(format!("Source header allocation failed: {error}"))
            })?;
        }
        self.headers.insert(start, facts);
        Ok(())
    }

    pub(super) fn closed_literal_header(&mut self, start: usize, end: usize) {
        if end < self.header_through && self.headers.contains_key(&start) {
            self.literal_recovery = Some(end);
        }
    }

    pub(super) fn cached_header(&self, start: usize) -> Option<&HeaderFacts> {
        self.headers.get(&start)?.as_ref()
    }

    pub(super) fn braced_value<C: ScanControl>(
        &mut self,
        content: &str,
        start: usize,
        control: &C,
    ) -> Result<BraceEnd, GrimoireCssError> {
        self.stack.clear();
        // Discovery skips this entire value. Keep any tag angles already
        // proved for the surrounding header and its other attributes.
        let scope = Scope::Code(ExpressionState::new());
        let (end, complete) = self.walk(content, start, scope, WalkMode::Boundary, control)?;
        Ok(if complete {
            BraceEnd::Closed(end)
        } else {
            BraceEnd::Boundary(end)
        })
    }

    pub(super) fn jsx_style_end<C: ScanControl>(
        &mut self,
        content: &str,
        start: usize,
        control: &C,
    ) -> Result<Option<usize>, GrimoireCssError> {
        let mut cursor = start;
        loop {
            cursor = text_boundary(content, cursor, "style", control)?;
            match content.as_bytes().get(cursor) {
                Some(b'<') => return Ok(Some(cursor)),
                Some(b'{') => {
                    let BraceEnd::Closed(end) = self.braced_value(content, cursor + 1, control)?
                    else {
                        return Ok(None);
                    };
                    cursor = end + 1;
                }
                _ => return Ok(None),
            }
        }
    }

    fn new_head(
        &mut self,
        content: &str,
        start: usize,
        name_end: usize,
        record_angles: bool,
    ) -> Result<Head, GrimoireCssError> {
        let closing = content.as_bytes().get(start + 1) == Some(&b'/');
        let index = record_angles.then_some(self.angles.len());
        if record_angles {
            push_source_metadata(&mut self.angles, &mut self.metadata, (start, 0))?;
        }
        Ok(Head {
            index,
            name_start: start + 1 + usize::from(closing),
            name_end,
            closing,
            brace_end: 0,
        })
    }

    fn save(&mut self, scope: Scope) -> Result<(), GrimoireCssError> {
        push_source_metadata(&mut self.stack, &mut self.metadata, scope)
    }

    fn walk<C: ScanControl>(
        &mut self,
        content: &str,
        mut cursor: usize,
        mut scope: Scope,
        mode: WalkMode,
        control: &C,
    ) -> Result<(usize, bool), GrimoireCssError> {
        let bytes = content.as_bytes();
        let record_angles = mode == WalkMode::RecordAngles;

        while cursor < bytes.len() {
            match scope {
                Scope::Head(head) => {
                    cursor = header_boundary(bytes, cursor, control)?;
                    match bytes.get(cursor) {
                        Some(b'<')
                            if !head.closing
                                && head.name_start < head.name_end
                                && content[head.name_end..cursor]
                                    .trim_matches(source_separator)
                                    .is_empty() =>
                        {
                            let (end, complete) = type_argument_end(bytes, cursor, control)?;
                            if !complete {
                                return Ok((end, false));
                            }
                            cursor = end + 1;
                        }
                        Some(b'{') => {
                            self.save(scope)?;
                            scope = Scope::Code(ExpressionState::new());
                            cursor += 1;
                        }
                        Some(b'>') => {
                            if let Some(index) = head.index {
                                self.angles[index].1 = cursor;
                            }
                            if self.stack.is_empty() {
                                return Ok((cursor, true));
                            }
                            let self_closing = (head.brace_end != 0
                                && content[head.brace_end..cursor].trim_matches(source_separator)
                                    == "/")
                                || ends_self_closing(&content[..cursor], true);
                            let kind = markup_tag_kind(&content[head.name_start..], true);
                            scope = if head.closing || self_closing || kind == TagKind::Void {
                                self.stack.pop().unwrap()
                            } else {
                                Scope::Text(head)
                            };
                            cursor += 1;
                        }
                        _ => return Ok((cursor, false)),
                    }
                }
                Scope::Text(head) => {
                    let name = head.name(content);
                    cursor = text_boundary(content, cursor, name, control)?;
                    if bytes.get(cursor) == Some(&b'{') {
                        self.save(scope)?;
                        scope = Scope::Code(ExpressionState::new());
                        cursor += 1;
                        continue;
                    }
                    if cursor == bytes.len() {
                        return Ok((cursor, false));
                    }
                    let (end, valid_name) = tag_name_end(content, cursor, control)?;
                    if !valid_name {
                        return Ok((end, false));
                    }
                    let child = self.new_head(content, cursor, end, record_angles)?;
                    if child.closing {
                        if child.name(content) != name {
                            return Ok((cursor, false));
                        }
                    } else {
                        self.save(scope)?;
                    }
                    scope = Scope::Head(child);
                    cursor = end;
                }
                Scope::Code(state) => {
                    let probe = BraceProbe::Source {
                        markup: true,
                        state,
                    };
                    match expression_close(content, cursor, probe, None, control)? {
                        BraceEnd::Boundary(end) => return Ok((end, false)),
                        BraceEnd::Closed(end) => {
                            let Some(parent) = self.stack.pop() else {
                                return Ok((end, true));
                            };
                            cursor = end + 1;
                            scope = parent;
                            if let Scope::Head(head) = &mut scope {
                                head.brace_end = cursor;
                            }
                        }
                        BraceEnd::Nested {
                            offset,
                            state,
                            source,
                        } => {
                            self.save(Scope::Code(state))?;
                            match source {
                                NestedSource::Markup => {
                                    let (end, valid_name) = tag_name_end(content, offset, control)?;
                                    if !valid_name {
                                        return Ok((end, false));
                                    }
                                    scope = Scope::Head(self.new_head(
                                        content,
                                        offset,
                                        end,
                                        record_angles,
                                    )?);
                                    cursor = end;
                                }
                                NestedSource::Template => {
                                    scope = Scope::Template;
                                    cursor = offset + 1;
                                }
                            }
                        }
                    }
                }
                Scope::Template => {
                    cursor = template_boundary(bytes, cursor, control)?;
                    match bytes.get(cursor) {
                        Some(b'`') => {
                            scope = self.stack.pop().unwrap();
                            cursor += 1;
                        }
                        Some(b'$') => {
                            self.save(scope)?;
                            scope = Scope::Code(ExpressionState::new());
                            cursor += 2;
                        }
                        _ => return Ok((cursor, false)),
                    }
                }
            }
        }
        Ok((cursor, false))
    }
}

pub(super) fn tag_name_end<C: ScanControl>(
    content: &str,
    start: usize,
    control: &C,
) -> Result<(usize, bool), GrimoireCssError> {
    let bytes = content.as_bytes();
    let closing = bytes.get(start + 1) == Some(&b'/');
    let name = start + 1 + usize::from(closing);
    for (index, &byte) in bytes[name..].iter().enumerate() {
        if index % (64 * 1024) == 0 {
            control.check()?;
        }
        if byte == b'\x0b'
            || (!byte.is_ascii()
                && content.is_char_boundary(name + index)
                && content[name + index..].starts_with(source_separator))
        {
            return Ok((name + index, true));
        }
        if !(byte.is_ascii_alphanumeric()
            || matches!(byte, b'_' | b'$' | b':' | b'.' | b'-')
            || !byte.is_ascii())
        {
            return Ok((
                name + index,
                byte.is_ascii_whitespace()
                    || matches!(byte, b'/' | b'>')
                    || (!closing && index != 0 && byte == b'<'),
            ));
        }
    }
    Ok((bytes.len(), false))
}

/// Prove only the angle boundary of TSX type arguments. Arrows, quoted
/// literals and comments do not contribute closing angles.
pub(super) fn type_argument_end<C: ScanControl>(
    bytes: &[u8],
    start: usize,
    control: &C,
) -> Result<(usize, bool), GrimoireCssError> {
    type_argument_end_with::<false, _>(bytes, start, control, |_| Ok(()))
}

pub(super) fn type_argument_end_with<const LIST: bool, C: ScanControl>(
    bytes: &[u8],
    start: usize,
    control: &C,
    mut parameter_end: impl FnMut(usize) -> Result<(), GrimoireCssError>,
) -> Result<(usize, bool), GrimoireCssError> {
    let mut depth = 1usize;
    let mut quote = None;
    let mut escaped = false;
    let mut comment = None;
    let mut groups = Vec::new();
    let mut group_metadata = None;
    for (index, &byte) in bytes[start + 1..].iter().enumerate() {
        if index % (64 * 1024) == 0 {
            control.check()?;
        }
        let offset = start + 1 + index;
        if let Some((kind, opening)) = comment {
            if (kind == b'/' && source_line_terminator_width(&bytes[offset..]) != 0)
                || (kind == b'*'
                    && offset > opening + 2
                    && byte == b'/'
                    && bytes[offset - 1] == b'*')
            {
                comment = None;
            }
        } else if escaped {
            escaped = false;
        } else if let Some(end) = quote {
            if byte == end {
                quote = None;
            } else if byte == b'\\' {
                escaped = true;
            }
        } else {
            if LIST {
                match byte {
                    b'(' => push_source_metadata(&mut groups, &mut group_metadata, b')')?,
                    b'[' => push_source_metadata(&mut groups, &mut group_metadata, b']')?,
                    b'{' => push_source_metadata(&mut groups, &mut group_metadata, b'}')?,
                    b')' | b']' | b'}' if groups.pop() != Some(byte) => {
                        return Ok((offset, false));
                    }
                    b',' if depth == 1 && groups.is_empty() => parameter_end(offset)?,
                    _ => {}
                }
            }
            match byte {
                b'\'' | b'"' | b'`' => quote = Some(byte),
                b'/' => {
                    comment = bytes
                        .get(offset + 1)
                        .copied()
                        .filter(|next| matches!(next, b'/' | b'*'))
                        .map(|kind| (kind, offset));
                }
                b'<' => depth += 1,
                b'>' if bytes[offset - 1] != b'=' && (!LIST || depth > 1 || groups.is_empty()) => {
                    depth -= 1;
                    if depth == 0 {
                        if LIST {
                            parameter_end(offset)?;
                        }
                        return Ok((offset, index != 0));
                    }
                }
                _ => {}
            }
        }
    }
    Ok((bytes.len(), false))
}

fn header_boundary<C: ScanControl>(
    bytes: &[u8],
    start: usize,
    control: &C,
) -> Result<usize, GrimoireCssError> {
    let mut quote = None;
    for (index, &byte) in bytes[start..].iter().enumerate() {
        if index % (64 * 1024) == 0 {
            control.check()?;
        }
        if let Some(end) = quote {
            if byte == end {
                quote = None;
            }
        } else if matches!(byte, b'\'' | b'"' | b'`') {
            quote = Some(byte);
        } else if matches!(byte, b'<' | b'>' | b'{' | b'}') {
            return Ok(start + index);
        }
    }
    Ok(bytes.len())
}

fn text_boundary<C: ScanControl>(
    content: &str,
    start: usize,
    name: &str,
    control: &C,
) -> Result<usize, GrimoireCssError> {
    let raw = matches!(name, "style" | "script");
    for (index, &byte) in content.as_bytes()[start..].iter().enumerate() {
        if index % (64 * 1024) == 0 {
            control.check()?;
        }
        let offset = start + index;
        if byte == b'{' {
            return Ok(offset);
        }
        if byte == b'<' {
            let rest = &content[offset + 1..];
            let is_tag = if raw {
                rest.strip_prefix('/')
                    .is_some_and(|tail| tag_name_is(tail, name.as_bytes(), true))
            } else {
                starts_tag(rest, true)
            };
            if is_tag {
                return Ok(offset);
            }
        }
    }
    Ok(content.len())
}

fn template_boundary<C: ScanControl>(
    bytes: &[u8],
    start: usize,
    control: &C,
) -> Result<usize, GrimoireCssError> {
    let mut escaped = false;
    for (index, &byte) in bytes[start..].iter().enumerate() {
        if index % (64 * 1024) == 0 {
            control.check()?;
        }
        let offset = start + index;
        if !escaped && (byte == b'`' || (byte == b'$' && bytes.get(offset + 1) == Some(&b'{'))) {
            return Ok(offset);
        }
        escaped = !escaped && byte == b'\\';
    }
    Ok(bytes.len())
}
