use std::{cell::Cell, ops::Range};

use super::{
    GrimoireCssError, MetadataReservation, ScanControl, push_source_metadata,
    source_line_terminator, source_line_terminator_width, source_separator,
};

pub(super) struct TriviaRegion {
    pub(super) start: usize,
    pub(super) payload_end: usize,
    pub(super) end: usize,
}

pub(super) enum Value {
    Quoted(Range<usize>),
    Expression(usize),
    Element(usize),
}

pub(super) enum Item {
    Close {
        end: usize,
        self_closing: bool,
    },
    Attribute {
        name: Range<usize>,
        value: Option<(usize, Value)>,
        next: usize,
    },
    Spread {
        start: usize,
    },
    Invalid(usize),
}

pub(super) fn identifier_start(ch: char) -> bool {
    matches!(ch, '$' | '_') || unicode_id_start::is_id_start(ch)
}

fn search<C: ScanControl>(
    source: &str,
    mut start: usize,
    overlap: usize,
    control: &C,
    find: impl Fn(&str) -> Option<usize>,
) -> Result<Option<usize>, GrimoireCssError> {
    while start < source.len() {
        control.check()?;
        let next = source.floor_char_boundary((start + 64 * 1024).min(source.len()));
        let end = source.ceil_char_boundary((next + overlap).min(source.len()));
        if let Some(offset) = find(&source[start..end]) {
            return Ok(Some(start + offset));
        }
        start = next;
    }
    Ok(None)
}

fn identifier_end<C: ScanControl>(
    source: &str,
    at: usize,
    control: &C,
) -> Result<Option<usize>, GrimoireCssError> {
    let Some(first) = source[at..]
        .chars()
        .next()
        .filter(|&ch| identifier_start(ch))
    else {
        return Ok(None);
    };
    let end = search(source, at + first.len_utf8(), 0, control, |chunk| {
        chunk.find(|ch| {
            !matches!(ch, '-' | '$' | '\u{200c}' | '\u{200d}')
                && !unicode_id_start::is_id_continue(ch)
        })
    })?;
    Ok(Some(end.unwrap_or(source.len())))
}

#[derive(Default)]
struct Search(Cell<Option<(usize, Option<usize>)>>);

impl Search {
    fn covers(&self, offset: usize) -> bool {
        self.0
            .get()
            .is_some_and(|(start, end)| start <= offset && end.is_none_or(|end| offset < end))
    }

    fn find(
        &self,
        start: usize,
        search: impl FnOnce() -> Result<Option<usize>, GrimoireCssError>,
    ) -> Result<Option<usize>, GrimoireCssError> {
        if let Some((from, end)) = self.0.get()
            && start >= from
            && end.is_none_or(|end| start <= end)
        {
            return Ok(end);
        }
        let end = search()?;
        self.0.set(Some((start, end)));
        Ok(end)
    }
}

#[derive(Default)]
pub(super) struct Lookahead {
    block_end: Search,
    line_end: Search,
    quotes: [Search; 2],
}

impl Lookahead {
    pub(super) fn skipped(&self, offset: usize) -> bool {
        self.block_end.covers(offset)
            || self.line_end.covers(offset)
            || self.quotes.iter().any(|search| search.covers(offset))
    }
}

pub(super) struct Reader<'a, C> {
    source: &'a str,
    control: &'a C,
    lookahead: &'a Lookahead,
    capture_trivia: bool,
    pub(super) comments: Vec<TriviaRegion>,
    pub(super) metadata: Option<MetadataReservation>,
    pub(super) scanned: usize,
}

impl<'a, C: ScanControl> Reader<'a, C> {
    pub(super) fn new(
        source: &'a str,
        control: &'a C,
        lookahead: &'a Lookahead,
        capture_trivia: bool,
    ) -> Self {
        Self {
            source,
            control,
            lookahead,
            capture_trivia,
            comments: Vec::new(),
            metadata: None,
            scanned: 0,
        }
    }

    pub(super) fn trivia(&mut self, mut at: usize) -> Result<Option<usize>, GrimoireCssError> {
        loop {
            self.control.check()?;
            at = search(self.source, at, 0, self.control, |chunk| {
                chunk.find(|ch| !source_separator(ch))
            })?
            .unwrap_or(self.source.len());
            let tail = &self.source[at..];
            self.scanned = self.scanned.max(at);
            let (payload_end, end) = if tail.starts_with("/*") {
                let Some(end) = self.lookahead.block_end.find(at + 2, || {
                    search(self.source, at + 2, 1, self.control, |chunk| {
                        chunk.find("*/")
                    })
                })?
                else {
                    self.scanned = self.source.len();
                    return Ok(None);
                };
                (end, end + 2)
            } else if tail.starts_with("//") {
                let end = self
                    .lookahead
                    .line_end
                    .find(at + 2, || {
                        search(self.source, at + 2, 0, self.control, |chunk| {
                            chunk.find(source_line_terminator)
                        })
                    })?
                    .unwrap_or(self.source.len());
                (
                    end,
                    end + source_line_terminator_width(&self.source.as_bytes()[end..]),
                )
            } else {
                return Ok(Some(at));
            };
            if self.capture_trivia {
                push_source_metadata(
                    &mut self.comments,
                    &mut self.metadata,
                    TriviaRegion {
                        start: at,
                        payload_end,
                        end,
                    },
                )?;
            }
            at = end;
        }
    }

    pub(super) fn type_parameter(
        &mut self,
        start: usize,
        end: usize,
        allow_empty: bool,
    ) -> Result<bool, GrimoireCssError> {
        let Some(mut name) = self.trivia(start)? else {
            return Ok(false);
        };
        if name == end {
            return Ok(allow_empty);
        }
        while let Some(name_end) = identifier_end(self.source, name, self.control)? {
            let word = &self.source[name..name_end];
            if word.contains('-') {
                return Ok(false);
            }
            let Some(next) = self.trivia(name_end)? else {
                return Ok(false);
            };
            if next == end {
                return Ok(true);
            }
            if self.source.as_bytes().get(next) == Some(&b'=') {
                return self.type_tail(next + 1, end);
            }
            if !matches!(word, "const" | "in" | "out") {
                if let Some(keyword_end) = identifier_end(self.source, next, self.control)?
                    && &self.source[next..keyword_end] == "extends"
                {
                    return self.type_tail(keyword_end, end);
                }
                return Ok(false);
            }
            name = next;
        }
        Ok(false)
    }

    /// The header walker already proved balanced groups and quoted tokens.
    /// Reject a separate top-level operand instead of accepting any nonempty RHS.
    pub(super) fn type_tail(
        &mut self,
        mut at: usize,
        end: usize,
    ) -> Result<bool, GrimoireCssError> {
        let bytes = self.source.as_bytes();
        let mut groups = 0usize;
        let mut angles = 0usize;
        let mut operand = false;
        let mut member = false;
        let mut nonempty = false;
        let mut checked = at;
        self.control.check()?;
        while at < end {
            if at - checked >= 64 * 1024 {
                self.control.check()?;
                checked = at;
            }
            let ch = self.source[at..].chars().next().unwrap();
            if source_separator(ch)
                || (bytes[at] == b'/'
                    && bytes.get(at + 1).is_some_and(|b| matches!(b, b'/' | b'*')))
            {
                let Some(next) = self.trivia(at)? else {
                    return Ok(false);
                };
                at = next;
                continue;
            }
            nonempty = true;
            let top = groups == 0 && angles == 0;
            if top && let Some(next) = identifier_end(self.source, at, self.control)? {
                let word = &self.source[at..next];
                let infix = operand && !member && matches!(word, "extends" | "is");
                if operand && !infix {
                    return Ok(false);
                }
                operand = member
                    || (!infix
                        && !matches!(
                            word,
                            "keyof"
                                | "typeof"
                                | "readonly"
                                | "unique"
                                | "infer"
                                | "new"
                                | "abstract"
                                | "asserts"
                        ));
                member = false;
                at = next;
                continue;
            }
            match bytes[at] {
                quote @ (b'\'' | b'"' | b'`') => {
                    if top && operand {
                        return Ok(false);
                    }
                    at += 1;
                    let mut escaped = false;
                    while at < end {
                        if at - checked >= 64 * 1024 {
                            self.control.check()?;
                            checked = at;
                        }
                        let byte = bytes[at];
                        at += 1;
                        if escaped {
                            escaped = false;
                        } else if byte == b'\\' {
                            escaped = true;
                        } else if byte == quote {
                            break;
                        }
                    }
                    if top {
                        operand = true;
                    }
                    continue;
                }
                b'(' | b'[' | b'{' => groups += 1,
                b'<' => angles += 1,
                b'>' if at > 0 && bytes[at - 1] == b'=' => {}
                b'>' => angles = angles.saturating_sub(1),
                b')' | b']' | b'}' => groups -= 1,
                b'0'..=b'9' if top => {
                    if operand {
                        return Ok(false);
                    }
                    operand = true;
                    at += 1;
                    while at < end
                        && (bytes[at].is_ascii_alphanumeric() || matches!(bytes[at], b'.' | b'_'))
                    {
                        if at - checked >= 64 * 1024 {
                            self.control.check()?;
                            checked = at;
                        }
                        at += 1;
                    }
                    continue;
                }
                _ if top => {
                    operand = false;
                    member = bytes[at] == b'.';
                }
                _ => {}
            }
            if !top && groups == 0 && angles == 0 {
                operand = true;
            }
            at += ch.len_utf8();
        }
        Ok(nonempty)
    }

    pub(super) fn next(&mut self, at: usize) -> Result<Item, GrimoireCssError> {
        let Some(start) = self.trivia(at)? else {
            return Ok(Item::Invalid(at));
        };
        let bytes = self.source.as_bytes();
        match bytes.get(start) {
            Some(b'>') => {
                return Ok(Item::Close {
                    end: start + 1,
                    self_closing: false,
                });
            }
            Some(b'/') => {
                if let Some(close) = self.trivia(start + 1)?
                    && bytes.get(close) == Some(&b'>')
                {
                    return Ok(Item::Close {
                        end: close + 1,
                        self_closing: true,
                    });
                }
                return Ok(Item::Invalid(start));
            }
            Some(b'{') => {
                // Trivia after the opening brace belongs to the expression.
                let next = self.comments.len();
                let dots = self.trivia(start + 1)?;
                self.comments.truncate(next);
                if dots.is_some_and(|dots| self.source[dots..].starts_with("...")) {
                    return Ok(Item::Spread { start });
                }
                return Ok(Item::Invalid(start));
            }
            _ => {}
        }
        let Some(mut name_end) = identifier_end(self.source, start, self.control)? else {
            return Ok(Item::Invalid(start));
        };
        let Some(mut equals) = self.trivia(name_end)? else {
            return Ok(Item::Invalid(name_end));
        };
        if bytes.get(equals) == Some(&b':') {
            let Some(local) = self.trivia(equals + 1)? else {
                return Ok(Item::Invalid(equals));
            };
            let Some(local_end) = identifier_end(self.source, local, self.control)? else {
                return Ok(Item::Invalid(local));
            };
            name_end = local_end;
            let Some(next) = self.trivia(name_end)? else {
                return Ok(Item::Invalid(name_end));
            };
            equals = next;
        }
        let name = start..name_end;
        if bytes.get(equals) != Some(&b'=') {
            return Ok(Item::Attribute {
                name,
                value: None,
                next: equals,
            });
        }
        let Some(value_start) = self.trivia(equals + 1)? else {
            return Ok(Item::Invalid(equals));
        };
        let (value, next) = match bytes.get(value_start).copied() {
            Some(quote @ (b'"' | b'\'')) => {
                let Some(closing) = self.lookahead.quotes[usize::from(quote == b'"')].find(
                    value_start + 1,
                    || {
                        search(self.source, value_start + 1, 0, self.control, |chunk| {
                            chunk.find(char::from(quote))
                        })
                    },
                )?
                else {
                    self.scanned = self.source.len();
                    return Ok(Item::Invalid(value_start));
                };
                let end = closing + 1;
                self.scanned = self.scanned.max(end);
                (Value::Quoted(value_start..end), end)
            }
            Some(b'{') => (Value::Expression(value_start), value_start),
            Some(b'<') => (Value::Element(value_start), value_start),
            _ => return Ok(Item::Invalid(value_start)),
        };
        Ok(Item::Attribute {
            name,
            value: Some((equals, value)),
            next,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CancelAfterFirst(Cell<bool>);

    impl ScanControl for CancelAfterFirst {
        fn observe(&mut self, _: usize, _: usize) -> Result<(), GrimoireCssError> {
            self.check()
        }

        fn check(&self) -> Result<(), GrimoireCssError> {
            if self.0.replace(true) {
                Err(GrimoireCssError::Cancelled)
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn delimiter_search_handles_utf8_and_stops_at_a_cancellation_checkpoint() {
        let source = format!("é{}*/", "x".repeat(64 * 1024 - 3));
        assert_eq!(
            search(&source, 0, 1, &(), |chunk| chunk.find("*/")).unwrap(),
            Some(64 * 1024 - 1),
        );
        let cancel = CancelAfterFirst(Cell::new(false));
        assert!(matches!(
            search(&source, 0, 0, &cancel, |chunk| chunk.find("*/")),
            Err(GrimoireCssError::Cancelled),
        ));
    }

    #[test]
    fn type_tail_checks_cancellation_in_long_opaque_payloads() {
        for source in [
            format!("{{{}}}", "é".repeat(64 * 1024)),
            format!("\"{}\"", "é".repeat(64 * 1024)),
            "1".repeat(128 * 1024),
        ] {
            let cancel = CancelAfterFirst(Cell::new(false));
            let lookahead = Lookahead::default();
            let mut reader = Reader::new(&source, &cancel, &lookahead, false);
            assert!(matches!(
                reader.type_tail(0, source.len()),
                Err(GrimoireCssError::Cancelled)
            ));
        }
    }
}
