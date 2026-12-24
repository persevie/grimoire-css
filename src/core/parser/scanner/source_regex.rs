//! The forward source cursor delivers a regex range on demand.

use std::ops::Range;

use crate::core::parser::markup::find_in_windows;

use super::source_proof::type_argument_end_with;
use super::{
    ExpressionState, GrimoireCssError, LexicalInput, LexicalState, MetadataReservation, PriorToken,
    ScanControl, expression_walk, jsx_header, push_source_metadata,
};

pub(super) fn regex_slash(tail: &str) -> bool {
    tail.as_bytes()
        .get(1)
        .is_some_and(|byte| !matches!(byte, b'/' | b'*'))
}

pub(super) struct SourceRegexes {
    root: RegexCursor,
    headers: Vec<HeaderCursor>,
    metadata: Option<MetadataReservation>,
}

struct HeaderCursor {
    end: usize,
    cursor: RegexCursor,
}

impl SourceRegexes {
    pub(super) fn new() -> Self {
        Self {
            root: RegexCursor::new(0, ExpressionState::statements()),
            headers: Vec::new(),
            metadata: None,
        }
    }

    fn cursor_at<'a>(&mut self, content: &'a str, at: usize) -> (&mut RegexCursor, &'a str) {
        while self.headers.last().is_some_and(|header| header.end <= at) {
            self.headers.pop();
        }
        match self.headers.last_mut() {
            Some(header) => (&mut header.cursor, &content[..header.end]),
            None => (&mut self.root, content),
        }
    }

    pub(super) fn header_value<C: ScanControl>(
        &mut self,
        content: &str,
        header: Range<usize>,
        start: usize,
        code_before: bool,
        control: &C,
    ) -> Result<(), GrimoireCssError> {
        if let Some(owner) = self.headers.last_mut()
            && owner.end == header.end
        {
            owner.cursor.reset(start, ExpressionState::new());
            return Ok(());
        }
        let (outer, source) = self.cursor_at(content, header.start);
        outer.markup(source, header.clone(), code_before, false, control)?;
        push_source_metadata(
            &mut self.headers,
            &mut self.metadata,
            HeaderCursor {
                end: header.end,
                cursor: RegexCursor::new(start, ExpressionState::new()),
            },
        )
    }

    pub(super) fn declaration_types<C: ScanControl>(
        &mut self,
        content: &str,
        angle: usize,
        require_prefix_hint: bool,
        probed_through: &mut usize,
        control: &C,
    ) -> Result<Option<usize>, GrimoireCssError> {
        let (cursor, source) = self.cursor_at(content, angle);
        if require_prefix_hint && !cursor.has_declaration_prefix(source, angle, control)? {
            return Ok(None);
        }
        cursor.declaration_types(source, angle, probed_through, control)
    }

    pub(super) fn close<C: ScanControl>(
        &mut self,
        content: &str,
        slash: usize,
        control: &C,
    ) -> Result<Option<usize>, GrimoireCssError> {
        let (cursor, source) = self.cursor_at(content, slash);
        cursor.close(source, slash, control)
    }

    pub(super) fn markup<C: ScanControl>(
        &mut self,
        content: &str,
        span: Range<usize>,
        code_before: bool,
        script_start: bool,
        control: &C,
    ) -> Result<(), GrimoireCssError> {
        let (cursor, source) = self.cursor_at(content, span.end);
        cursor.markup(source, span, code_before, script_start, control)
    }

    pub(super) fn trivia<C: ScanControl>(
        &mut self,
        content: &str,
        span: Range<usize>,
        code_before: bool,
        control: &C,
    ) -> Result<(), GrimoireCssError> {
        let (cursor, source) = self.cursor_at(content, span.end);
        cursor.trivia(source, span, code_before, control)
    }
}

fn has_type_prefix(state: &ExpressionState, bytes: &[u8]) -> bool {
    let PriorToken::Word {
        start,
        end,
        function_head,
        heritage_path,
        ..
    } = state.prior
    else {
        return false;
    };
    let Ok(word) = std::str::from_utf8(&bytes[start..end]) else {
        return false;
    };
    let mut name = word.chars();
    name.next().is_some_and(jsx_header::identifier_start)
        && name.all(|ch| ch == '$' || unicode_id_start::is_id_continue(ch))
        && (function_head.is_some()
            || heritage_path
            || state
                .classes
                .last()
                .is_some_and(|class| class.depth == state.depth() && class.first_word == start))
}

struct RegexCursor {
    cursor: usize,
    lex: LexicalState,
    declaration_hint_through: usize,
}

impl RegexCursor {
    fn new(at: usize, state: ExpressionState) -> Self {
        Self {
            cursor: at,
            lex: LexicalState::new(state, at),
            declaration_hint_through: at,
        }
    }

    fn reset(&mut self, at: usize, state: ExpressionState) {
        let regex_probe = self.lex.regex_probe;
        self.cursor = at;
        self.lex = LexicalState::new(state, at);
        self.lex.regex_probe = regex_probe;
    }

    fn advance<C: ScanControl>(
        &mut self,
        content: &str,
        end: usize,
        control: &C,
        regex: impl FnMut(usize, usize),
    ) -> Result<(), GrimoireCssError> {
        if self.cursor >= end {
            return Ok(());
        }
        let input = LexicalInput {
            content,
            start: self.cursor,
            end,
            outer_quote: None,
            markup: false,
            prose_apostrophes: false,
        };
        expression_walk::<true, _>(input, &mut self.lex, None, control, regex)?;
        self.cursor = end.max(self.lex.regex_end);
        Ok(())
    }

    fn has_declaration_prefix<C: ScanControl>(
        &mut self,
        content: &str,
        angle: usize,
        control: &C,
    ) -> Result<bool, GrimoireCssError> {
        if self.cursor > angle {
            return Ok(false);
        }
        let state = &self.lex.expression;
        let bytes = content.as_bytes();
        if !state.classes.is_empty()
            || state.prior.class_keyword(bytes).is_some()
            || state.prior.function_keyword(bytes).is_some()
            || matches!(
                state.prior,
                PriorToken::Word {
                    function_head: Some(_),
                    ..
                } | PriorToken::Word {
                    heritage_path: true,
                    ..
                } | PriorToken::FunctionName(_)
            )
        {
            return Ok(true);
        }

        // An identifier may straddle a prior scan boundary.
        const OVERLAP: usize = "function".len() - 1;
        let start = content.floor_char_boundary(
            self.cursor
                .max(self.declaration_hint_through)
                .saturating_sub(OVERLAP),
        );
        self.declaration_hint_through = angle;
        Ok(find_in_windows(
            &content[start..angle],
            &mut || control.check(),
            |chunk, offset| {
                let left = content.floor_char_boundary((start + offset).saturating_sub(OVERLAP));
                let window = &content[left..start + offset + chunk.len()];
                (window.contains("class")
                    || window.contains("function")
                    || window.contains("extends"))
                .then_some(0)
            },
        )?
        .is_some())
    }

    fn declaration_types<C: ScanControl>(
        &mut self,
        content: &str,
        angle: usize,
        probed_through: &mut usize,
        control: &C,
    ) -> Result<Option<usize>, GrimoireCssError> {
        self.advance(content, angle, control, |_, _| {})?;
        if self.cursor != angle || self.lex.quote.is_some() || self.lex.comment.is_some() {
            return Ok(None);
        }
        let bytes = content.as_bytes();
        if !has_type_prefix(&self.lex.expression, bytes) {
            return Ok(None);
        }
        let heritage = matches!(
            self.lex.expression.prior,
            PriorToken::Word {
                heritage_path: true,
                ..
            }
        );
        let mut start = angle + 1;
        let mut valid = true;
        let (end, complete) = type_argument_end_with::<true, _>(bytes, angle, control, |end| {
            if valid {
                let lookahead = jsx_header::Lookahead::default();
                let mut reader =
                    jsx_header::Reader::new(&content[..end], control, &lookahead, false);
                let allow_empty = start > angle + 1 && bytes[end] == b'>';
                let object_type = heritage
                    && reader
                        .trivia(start)?
                        .is_some_and(|at| content[at..].starts_with('{'));
                valid = if object_type {
                    reader.type_tail(start, end)?
                } else {
                    reader.type_parameter(start, end, allow_empty)?
                };
            }
            start = end + 1;
            Ok(())
        })?;
        *probed_through = end;
        if !complete || !valid {
            return Ok(None);
        }
        self.cursor = end + 1;
        self.resume_at(end + 1);
        Ok(Some(end))
    }

    fn close<C: ScanControl>(
        &mut self,
        content: &str,
        slash: usize,
        control: &C,
    ) -> Result<Option<usize>, GrimoireCssError> {
        let mut found = None;
        self.advance(content, slash + 1, control, |open, close| {
            if open == slash
                && content.as_bytes()[open + 1..close]
                    .iter()
                    .any(|byte| matches!(byte, b'<' | b'\'' | b'"' | b'`' | b'{' | b'}'))
            {
                found = Some(close);
            }
        })?;
        Ok(found)
    }

    fn markup<C: ScanControl>(
        &mut self,
        content: &str,
        span: Range<usize>,
        code_before: bool,
        script_start: bool,
        control: &C,
    ) -> Result<(), GrimoireCssError> {
        if code_before
            && !script_start
            && self.cursor < span.start
            && contains_delimiter(&content.as_bytes()[self.cursor..span.start], control)?
        {
            self.advance(content, span.start, control, |_, _| {})?;
        }
        if self.cursor >= span.end {
            return Ok(());
        }
        if script_start {
            self.reset(span.end, ExpressionState::statements());
        } else {
            self.lex.expression.prior = PriorToken::Value;
            self.lex.expression.line_break = false;

            self.resume_at(span.end);
        }
        self.cursor = span.end;
        Ok(())
    }

    fn trivia<C: ScanControl>(
        &mut self,
        content: &str,
        span: Range<usize>,
        code_before: bool,
        control: &C,
    ) -> Result<(), GrimoireCssError> {
        if code_before {
            self.advance(content, span.start, control, |_, _| {})?;
        }
        if self.cursor <= span.end {
            self.resume_at(span.end);
            self.cursor = span.end;
        }
        Ok(())
    }

    fn resume_at(&mut self, at: usize) {
        self.lex.quote = None;
        self.lex.comment = None;
        self.lex.escaped = false;
        self.lex.regex_end = at;
        self.lex.token_through = at;
    }
}

fn contains_delimiter<C: ScanControl>(
    source: &[u8],
    control: &C,
) -> Result<bool, GrimoireCssError> {
    for (index, chunk) in source.chunks(64 * 1024).enumerate() {
        if index != 0 {
            control.check()?;
        }
        if chunk
            .iter()
            .any(|byte| matches!(byte, b'(' | b')' | b'{' | b'}'))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::super::RegexProbe;
    use super::*;
    use std::cell::Cell;

    struct Checks(Cell<usize>, usize);

    impl ScanControl for Checks {
        fn observe(&mut self, _: usize, _: usize) -> Result<(), GrimoireCssError> {
            Ok(())
        }

        fn check(&self) -> Result<(), GrimoireCssError> {
            self.0.set(self.0.get() + 1);
            if self.0.get() > self.1 {
                return Err(GrimoireCssError::Cancelled);
            }
            Ok(())
        }
    }

    #[test]
    fn nested_type_rhs_does_not_accept_a_separate_attribute() {
        for source in [
            r#"function f<T extends Box<U> style="color:red">() {}"#,
            r#"function f<T = Box<(x: U) => V> style="color:red">() {}"#,
            "function f<T = U\u{00a0}style=\"color:red\">() {}",
            r#"class C extends Base<{x: U} style="color:red"> {}"#,
        ] {
            let mut regexes = SourceRegexes::new();
            let mut through = 0;
            assert_eq!(
                regexes
                    .declaration_types(source, source.find('<').unwrap(), false, &mut through, &())
                    .unwrap(),
                None,
                "{source}"
            );
        }
    }

    #[test]
    fn type_rhs_keeps_nonclosing_angles_inside_balanced_groups() {
        for source in [
            "function f<T = {x: U > V}>() {}",
            "function f<T = {x: Box<U>}>() {}",
            "function f<T = (x: Box<U>) => V>() {}",
        ] {
            let mut regexes = SourceRegexes::new();
            let mut through = 0;
            assert!(
                regexes
                    .declaration_types(source, source.find('<').unwrap(), false, &mut through, &())
                    .unwrap()
                    .is_some(),
                "{source}"
            );
        }
    }

    #[test]
    fn regex_probe_only_visits_the_requested_operand() {
        let source = "/</;".repeat(100_000);
        let mut regexes = SourceRegexes::new();
        let control = Checks(Cell::new(0), 2);
        assert_eq!(regexes.close(&source, 0, &control).unwrap(), Some(2));
        assert_eq!(control.0.get(), 2);
        assert_eq!(regexes.close(&source, 4, &()).unwrap(), Some(6));
    }

    #[test]
    fn reusing_a_regex_probe_preserves_fresh_results() {
        let alphabet = b"/[]\\a\r\n";
        let mut source = [0; 6];
        for mut sample in 0..alphabet.len().pow(source.len() as u32) {
            for byte in &mut source {
                *byte = alphabet[sample % alphabet.len()];
                sample /= alphabet.len();
            }
            let mut reused = RegexProbe::default();
            for (slash, &byte) in source.iter().enumerate() {
                if byte == b'/' {
                    let fresh = RegexProbe::default().end(&source, slash, &()).unwrap();
                    assert_eq!(
                        reused.end(&source, slash, &()).unwrap(),
                        fresh,
                        "{source:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn starting_a_script_does_not_revisit_the_rejected_regex_suffix() {
        let mut regexes = SourceRegexes::new();
        let source = format!("/[<script>/[{}\n/<!--/;", "x".repeat(128 * 1024));
        assert_eq!(regexes.close(&source, 0, &()).unwrap(), None);
        regexes.markup(&source, 2..10, true, true, &()).unwrap();
        assert_eq!(
            regexes
                .close(&source, 10, &Checks(Cell::new(0), 2))
                .unwrap(),
            None
        );
    }

    #[test]
    fn escaped_crlf_keeps_the_source_quote_open() {
        let mut regexes = SourceRegexes::new();
        let source = "\"before\\\r\n/<!--/\"; const re = /<!--/;";
        assert_eq!(
            regexes
                .close(source, source.find('/').unwrap(), &())
                .unwrap(),
            None
        );
        let slash = source.rfind("/<!--/").unwrap();
        assert_eq!(regexes.close(source, slash, &()).unwrap(), Some(slash + 5));
    }
}
