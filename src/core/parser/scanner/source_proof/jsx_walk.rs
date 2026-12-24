use super::*;
use std::ops::Range;

pub(super) struct Window {
    pub(super) end: usize,
    pub(super) entries: Vec<HeaderEntry>,
    _metadata: Option<MetadataReservation>,
}

struct Head<'a, C> {
    index: Option<usize>,
    nested: bool,
    name: Range<usize>,
    closing: bool,
    typed: bool,
    spread: bool,
    reader: Reader<'a, C>,
    values: Vec<(usize, HeaderValue)>,
    value_metadata: Option<MetadataReservation>,
}

impl<C: ScanControl> Head<'_, C> {
    fn value(
        &mut self,
        equals: usize,
        start: usize,
        end: usize,
        opaque: bool,
    ) -> Result<(), GrimoireCssError> {
        if self.index.is_none() {
            return Ok(());
        }
        push_source_metadata(
            &mut self.values,
            &mut self.value_metadata,
            (equals, HeaderValue { start, end, opaque }),
        )
    }

    fn proven(&self) -> bool {
        self.typed || self.spread || self.nested
    }

    fn finish(self, end: usize, self_closing: bool) -> Result<HeaderFacts, GrimoireCssError> {
        let details = if self.values.is_empty() && self.reader.comments.is_empty() {
            None
        } else {
            let mut storage = PROCESS_METADATA_BUDGET.reservation();
            storage.grow(size_of::<HeaderDetails>())?;
            Some(Box::new(HeaderDetails {
                values: self.values,
                comments: self.reader.comments,
                _value_metadata: self.value_metadata,
                _comment_metadata: self.reader.metadata,
                _storage: storage,
            }))
        };
        Ok(HeaderFacts {
            jsx: self.typed || self.spread,
            spread: self.spread,
            end,
            self_closing,
            details,
        })
    }
}

enum State<'a, C> {
    Head(Head<'a, C>),
    Text(Range<usize>),
    Code(ExpressionState),
    Template,
}

struct Pending {
    equals: usize,
    start: usize,
    opaque: bool,
    mute: bool,
}

enum ReturnTo<'a, C> {
    Head(Head<'a, C>, Option<Pending>),
    State(State<'a, C>),
}

struct Walk<'a, C> {
    source: &'a str,
    control: &'a C,
    seen: &'a HashMap<usize, Option<HeaderFacts>>,
    lookahead: &'a Lookahead,
    stack: Vec<ReturnTo<'a, C>>,
    entries: Vec<HeaderEntry>,
    metadata: Option<MetadataReservation>,
    scanned: usize,
    muted: bool,
}

impl<'a, C: ScanControl> Walk<'a, C> {
    fn enter_head(
        &mut self,
        start: usize,
        expected_close: Option<&str>,
        nested: bool,
    ) -> Result<Option<(Head<'a, C>, usize)>, GrimoireCssError> {
        if !self.muted && self.seen.get(&start).is_some_and(Option::is_none) {
            self.scanned = self.scanned.max(start + 1);
            return Ok(None);
        }
        let (name_end, valid) = tag_name_end(self.source, start, self.control)?;
        self.scanned = self.scanned.max(name_end);
        let closing = self.source.as_bytes().get(start + 1) == Some(&b'/');
        let name = start + 1 + usize::from(closing)..name_end;
        if !valid
            || closing != expected_close.is_some()
            || expected_close.is_some_and(|expected| self.source[name.clone()] != *expected)
        {
            return Ok(None);
        }
        let index = if self.muted {
            None
        } else {
            let index = self.entries.len();
            push_source_metadata(
                &mut self.entries,
                &mut self.metadata,
                HeaderEntry { start, facts: None },
            )?;
            Some(index)
        };
        let mut reader = Reader::new(self.source, self.control, self.lookahead, index.is_some());
        let after_name = reader.trivia(name_end)?;
        self.scanned = self.scanned.max(reader.scanned);
        let Some(mut cursor) = after_name else {
            return Ok(None);
        };
        let typed =
            !closing && name.start != name.end && self.source.as_bytes().get(cursor) == Some(&b'<');
        if typed {
            let (end, complete) = type_argument_end(self.source.as_bytes(), cursor, self.control)?;
            self.scanned = self.scanned.max(end + usize::from(complete));
            if !complete {
                return Ok(None);
            }
            cursor = end + 1;
        }
        Ok(Some((
            Head {
                index,
                nested,
                name,
                closing,
                typed,
                spread: false,
                reader,
                values: Vec::new(),
                value_metadata: None,
            },
            cursor,
        )))
    }

    fn suspend(&mut self, state: ReturnTo<'a, C>) -> Result<(), GrimoireCssError> {
        push_source_metadata(&mut self.stack, &mut self.metadata, state)
    }

    fn resume(&mut self, cursor: usize) -> Result<Option<State<'a, C>>, GrimoireCssError> {
        match self.stack.pop() {
            Some(ReturnTo::Head(mut head, pending)) => {
                if let Some(pending) = pending {
                    head.value(pending.equals, pending.start, cursor, pending.opaque)?;
                    if pending.mute {
                        self.muted = false;
                    }
                }
                Ok(Some(State::Head(head)))
            }
            Some(ReturnTo::State(state)) => Ok(Some(state)),
            None => Ok(None),
        }
    }

    fn into_window(self) -> Window {
        Window {
            end: self.scanned,
            entries: self.entries,
            _metadata: self.metadata,
        }
    }
}

pub(super) fn read<C: ScanControl>(
    content: &str,
    start: usize,
    seen: &HashMap<usize, Option<HeaderFacts>>,
    lookahead: &Lookahead,
    control: &C,
) -> Result<Window, GrimoireCssError> {
    let mut walk = Walk {
        source: content,
        control,
        seen,
        lookahead,
        stack: Vec::new(),
        entries: Vec::new(),
        metadata: None,
        scanned: start + 1,
        muted: false,
    };
    let Some((head, mut cursor)) = walk.enter_head(start, None, false)? else {
        return Ok(walk.into_window());
    };
    let mut state = State::Head(head);
    while cursor < content.len() {
        walk.scanned = walk.scanned.max(cursor);
        match state {
            State::Head(mut head) => {
                let item = head.reader.next(cursor)?;
                walk.scanned = walk.scanned.max(head.reader.scanned);
                match item {
                    Item::Close { end, self_closing } => {
                        if head.closing && self_closing {
                            break;
                        }
                        cursor = end;
                        walk.scanned = walk.scanned.max(end);
                        let name = head.name.clone();
                        let closing = head.closing;
                        if let Some(index) = head.index {
                            walk.entries[index].facts = Some(head.finish(end, self_closing)?);
                        }
                        if walk.stack.is_empty() {
                            break;
                        }
                        state = if closing || self_closing {
                            walk.resume(cursor)?.unwrap()
                        } else {
                            State::Text(name)
                        };
                    }
                    Item::Attribute { name, value, next } if !head.closing => {
                        let Some((equals, value)) = value else {
                            cursor = next;
                            state = State::Head(head);
                            continue;
                        };
                        let opaque = &content[name] == "style";
                        match value {
                            Value::Quoted(span) => {
                                cursor = span.end;
                                if opaque {
                                    head.value(equals, span.start, span.end, true)?;
                                }
                                state = State::Head(head);
                            }
                            Value::Expression(at) => {
                                let mut first = Reader::new(content, control, lookahead, false);
                                let opener = first.trivia(at + 1)?;
                                walk.scanned = walk.scanned.max(first.scanned);
                                if opener.is_none_or(|first| content[first..].starts_with("...")) {
                                    break;
                                }
                                cursor = at + 1;
                                let mute = opaque && head.proven() && !walk.muted;
                                walk.muted |= mute;
                                let pending = opaque.then_some(Pending {
                                    equals,
                                    start: at,
                                    opaque,
                                    mute,
                                });
                                walk.suspend(ReturnTo::Head(head, pending))?;
                                state = State::Code(ExpressionState::new());
                            }
                            Value::Element(at) => {
                                let mute = opaque && head.proven() && !walk.muted;
                                walk.muted |= mute;
                                walk.suspend(ReturnTo::Head(
                                    head,
                                    Some(Pending {
                                        equals,
                                        start: at,
                                        opaque,
                                        mute,
                                    }),
                                ))?;
                                let Some((child, next)) = walk.enter_head(at, None, true)? else {
                                    break;
                                };
                                cursor = next;
                                state = State::Head(child);
                            }
                        }
                    }
                    Item::Spread { start } if !head.closing => {
                        head.spread = true;
                        walk.suspend(ReturnTo::Head(head, None))?;
                        cursor = start + 1;
                        state = State::Code(ExpressionState::new());
                    }
                    Item::Invalid(at) => {
                        walk.scanned = walk.scanned.max(at);
                        break;
                    }
                    _ => break,
                }
            }
            State::Text(name) => {
                cursor = text_boundary(content, cursor, &content[name.clone()], control)?;
                walk.scanned = walk.scanned.max(cursor);
                match content.as_bytes().get(cursor) {
                    Some(b'{') => {
                        walk.suspend(ReturnTo::State(State::Text(name)))?;
                        state = State::Code(ExpressionState::new());
                        cursor += 1;
                    }
                    Some(b'<') => {
                        let closing = content.as_bytes().get(cursor + 1) == Some(&b'/');
                        let expected = closing.then(|| &content[name.clone()]);
                        if !closing {
                            walk.suspend(ReturnTo::State(State::Text(name)))?;
                        }
                        let Some((head, next)) = walk.enter_head(cursor, expected, true)? else {
                            break;
                        };
                        cursor = next;
                        state = State::Head(head);
                    }
                    _ => break,
                }
            }
            State::Code(lexical) => {
                let probe = BraceProbe::Source {
                    markup: true,
                    state: lexical,
                };
                match expression_close(content, cursor, probe, None, control)? {
                    BraceEnd::Boundary(end) => {
                        walk.scanned = walk.scanned.max(end);
                        break;
                    }
                    BraceEnd::Closed(end) => {
                        cursor = end + 1;
                        let Some(resumed) = walk.resume(cursor)? else {
                            break;
                        };
                        state = resumed;
                    }
                    BraceEnd::Nested {
                        offset,
                        state: lexical,
                        source,
                    } => {
                        walk.suspend(ReturnTo::State(State::Code(lexical)))?;
                        match source {
                            NestedSource::Markup => {
                                let Some((head, next)) = walk.enter_head(offset, None, true)?
                                else {
                                    break;
                                };
                                cursor = next;
                                state = State::Head(head);
                            }
                            NestedSource::Template => {
                                cursor = offset + 1;
                                state = State::Template;
                            }
                        }
                    }
                }
            }
            State::Template => {
                cursor = template_boundary(content.as_bytes(), cursor, control)?;
                walk.scanned = walk.scanned.max(cursor);
                match content.as_bytes().get(cursor) {
                    Some(b'`') => {
                        cursor += 1;
                        let Some(resumed) = walk.resume(cursor)? else {
                            break;
                        };
                        state = resumed;
                    }
                    Some(b'$') => {
                        walk.suspend(ReturnTo::State(State::Template))?;
                        cursor += 2;
                        state = State::Code(ExpressionState::new());
                    }
                    _ => break,
                }
            }
        }
    }
    walk.scanned = walk.scanned.max(cursor);
    Ok(walk.into_window())
}
