//! Sequential scroll selector transformations.
use cssparser::{Parser, ParserInput, Token};
use lightningcss::{
    selector::{Component, PseudoElement, SelectorList},
    stylesheet::ParserOptions,
    traits::ParseWithOptions,
};

use super::{GrimoireCssError, input_limits, spell::Spell};

fn invalid(detail: impl std::fmt::Display) -> GrimoireCssError {
    GrimoireCssError::InvalidInput(format!("Invalid scroll selector composition: {detail}"))
}

fn admit(bytes: Option<usize>) -> Result<usize, GrimoireCssError> {
    let bytes = bytes.ok_or_else(|| {
        input_limits::exceeded("token bytes", input_limits::MAX_TOKEN_BYTES, (0, 0))
    })?;
    input_limits::check_token_bytes(bytes, (0, 0))?;
    Ok(bytes)
}

fn validate(selector: &str) -> Result<(), GrimoireCssError> {
    inspect_selector(selector, false)
}

fn inspect_selector(selector: &str, reject_has: bool) -> Result<(), GrimoireCssError> {
    super::css_parser_stack::run(selector, || parse_selector(selector, reject_has))
}

fn parse_selector(selector: &str, reject_has: bool) -> Result<(), GrimoireCssError> {
    let mut input = ParserInput::new(selector);
    let mut parser = Parser::new(&mut input);
    let list = SelectorList::parse_with_options(&mut parser, &ParserOptions::default())
        .map_err(|e| invalid(format!("{selector}: {e:?}")))?;
    parser
        .expect_exhausted()
        .map_err(|e| invalid(format!("{selector}: {e:?}")))?;
    if reject_has {
        let mut pending: Vec<_> = list.0.iter().collect();
        while let Some(selector) = pending.pop() {
            for component in selector.iter_raw_match_order() {
                match component {
                    Component::Has(_) => return Err(invalid("nested :has()")),
                    Component::Negation(children)
                    | Component::Is(children)
                    | Component::Where(children)
                    | Component::Any(_, children) => pending.extend(children.iter()),
                    Component::NthOf(data) => pending.extend(data.selectors().iter()),
                    Component::Host(Some(child)) | Component::Slotted(child) => pending.push(child),
                    Component::PseudoElement(
                        PseudoElement::CueFunction { selector }
                        | PseudoElement::CueRegionFunction { selector },
                    ) => pending.push(selector),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug)]
enum Part {
    Text(String),
    Choices(Vec<String>),
    Anchor,
}

struct Pattern {
    parts: Vec<Part>,
    anchored: bool,
    count: usize,
    bytes: usize,
}

impl Pattern {
    fn push(&mut self, part: Part, selectors: &[String]) -> Result<(), GrimoireCssError> {
        let (choices, length) = match &part {
            Part::Text(text) => (1, text.len()),
            Part::Anchor => (selectors.len(), total_length(selectors)?),
            Part::Choices(choices) => (choices.len(), total_length(choices)?),
        };
        let bytes = admit(self.bytes.checked_mul(choices).and_then(|n| {
            length
                .checked_mul(self.count)
                .and_then(|m| n.checked_add(m))
        }))?;
        let count = self.count.checked_mul(choices).ok_or_else(|| {
            input_limits::exceeded("token bytes", input_limits::MAX_TOKEN_BYTES, (0, 0))
        })?;
        admit(bytes.checked_add(count.saturating_sub(1)))?;
        self.bytes = bytes;
        self.count = count;
        self.parts.push(part);
        Ok(())
    }
}

fn total_length(values: &[String]) -> Result<usize, GrimoireCssError> {
    values
        .iter()
        .try_fold(0usize, |n, s| admit(n.checked_add(s.len())))
}

struct Row {
    key: Vec<usize>,
    branch: usize,
    text: String,
}

/// One successful result for one immutable invocation base. The cache is bounded
/// independently of the number of declarations; errors are never cached.
pub(crate) struct SelectorCache {
    base: String,
    previous: Option<(usize, String, String)>,
}

impl SelectorCache {
    pub(crate) fn new(base: String) -> Self {
        Self {
            base,
            previous: None,
        }
    }

    pub(crate) fn render<'a>(
        &mut self,
        identity: usize,
        clause: &str,
        layers: impl IntoIterator<Item = &'a str>,
    ) -> Result<&str, GrimoireCssError> {
        let hit = self
            .previous
            .as_ref()
            .is_some_and(|(key, previous, _)| *key == identity && previous == clause);
        if !hit {
            let selector = compose(&self.base, layers)?;
            self.previous = Some((identity, clause.to_owned(), selector));
        }
        Ok(&self
            .previous
            .as_ref()
            .expect("successful selector render")
            .2)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Grammar {
    List,
    RelativeList,
    NthList,
    Single,
    Unknown,
}

/// Ask the pinned parser which grammar this function has in its actual role.
/// Custom functions are intentionally not inferred from a matching name.
fn function_grammar(prefix: &str, colons: usize) -> Grammar {
    if !(1..=2).contains(&colons) {
        return Grammar::Unknown;
    }
    for body in [".scroll", "2n of .scroll"] {
        let probe = format!("{}{prefix}{body})", ":".repeat(colons));
        let mut input = ParserInput::new(&probe);
        let mut parser = Parser::new(&mut input);
        let Ok(list) = SelectorList::parse_with_options(&mut parser, &ParserOptions::default())
        else {
            continue;
        };
        if parser.expect_exhausted().is_err() {
            continue;
        }
        for selector in &list.0 {
            for component in selector.iter_raw_match_order() {
                match component {
                    Component::Negation(_)
                    | Component::Is(_)
                    | Component::Where(_)
                    | Component::Any(_, _) => return Grammar::List,
                    Component::Has(_) => return Grammar::RelativeList,
                    Component::NthOf(_) => return Grammar::NthList,
                    Component::Host(Some(_))
                    | Component::Slotted(_)
                    | Component::PseudoElement(
                        PseudoElement::CueFunction { .. } | PseudoElement::CueRegionFunction { .. },
                    ) => return Grammar::Single,
                    _ => {}
                }
            }
        }
    }
    Grammar::Unknown
}

/// Decodes source spelling once. Substituted CSS never re-enters escape decoding.
pub(crate) fn compose<'a>(
    base: &str,
    layers: impl IntoIterator<Item = &'a str>,
) -> Result<String, GrimoireCssError> {
    admit(Some(base.len()))?;
    let mut selectors = vec![base.to_owned()];
    let mut previous = Vec::new();
    for raw in layers.into_iter().filter(|s| !s.is_empty()) {
        let clause = Spell::spaces(raw);
        let next = container(&clause, &selectors, true, 0, None, !previous.is_empty()).map_err(
            |error| match error {
                GrimoireCssError::InvalidInput(message) => {
                    invalid(format!("layers {previous:?} then {raw:?}: {message}"))
                }
                other => other,
            },
        )?;
        for selector in &next {
            // Generated layers also obey the existing depth bound before CSS parsing.
            let _ = super::spell_syntax::inspect(selector, (0, 0))?;
        }
        if !previous.is_empty() {
            for selector in &next {
                validate(selector).map_err(|e| match e {
                    GrimoireCssError::InvalidInput(message) => {
                        invalid(format!("layers {previous:?} then {raw:?}: {message}"))
                    }
                    other => other,
                })?;
            }
        }
        previous.push(raw);
        selectors = next;
    }
    join(&selectors)
}

fn join(parts: &[String]) -> Result<String, GrimoireCssError> {
    let bytes = parts
        .iter()
        .try_fold(parts.len().saturating_sub(1), |n, s| {
            admit(n.checked_add(s.len()))
        })?;
    let mut text = String::with_capacity(bytes);
    for (index, part) in parts.iter().enumerate() {
        if index != 0 {
            text.push(',');
        }
        text.push_str(part);
    }
    Ok(text)
}

fn container(
    raw: &str,
    selectors: &[String],
    suffix: bool,
    depth: usize,
    grammar: Option<&str>,
    strict: bool,
) -> Result<Vec<String>, GrimoireCssError> {
    if depth >= input_limits::MAX_NESTING {
        return Err(input_limits::exceeded(
            "CSS nesting",
            input_limits::MAX_NESTING,
            (0, 0),
        ));
    }
    let mut patterns = Vec::new();
    let (mut total_bytes, mut total_count) = (0usize, 0usize);
    for branch in Spell::top_level_parts(raw) {
        let mut pattern = pattern(branch, selectors, depth, strict)?;
        if suffix && !pattern.anchored {
            pattern.push(Part::Anchor, selectors)?;
            pattern.parts.rotate_right(1);
        }
        total_bytes = admit(total_bytes.checked_add(pattern.bytes))?;
        total_count = admit(total_count.checked_add(pattern.count))?;
        admit(total_bytes.checked_add(total_count.saturating_sub(1)))?;
        patterns.push(pattern);
    }
    let mut rows = Vec::new();
    for (branch, pattern) in patterns.into_iter().enumerate() {
        let start = rows.len();
        expand(&pattern, selectors, branch, &mut rows);
        if strict
            && pattern.anchored
            && let Some(grammar) = grammar
        {
            for row in &rows[start..] {
                validate_argument(grammar, &row.text)?;
            }
        }
    }
    rows.sort_by(|a, b| a.key.cmp(&b.key).then(a.branch.cmp(&b.branch)));
    Ok(rows.into_iter().map(|r| r.text).collect())
}

fn expand(pattern: &Pattern, selectors: &[String], branch: usize, rows: &mut Vec<Row>) {
    let widths: Vec<_> = pattern
        .parts
        .iter()
        .filter_map(|p| match p {
            Part::Text(_) => None,
            Part::Anchor => Some(selectors.len()),
            Part::Choices(choices) => Some(choices.len()),
        })
        .collect();
    let mut key = vec![0usize; widths.len()];
    for _ in 0..pattern.count {
        let mut text = String::new();
        let mut slot = 0;
        for part in &pattern.parts {
            match part {
                Part::Text(value) => text.push_str(value),
                Part::Anchor => {
                    text.push_str(&selectors[key[slot]]);
                    slot += 1;
                }
                Part::Choices(choices) => {
                    text.push_str(&choices[key[slot]]);
                    slot += 1;
                }
            }
        }
        rows.push(Row {
            key: key.clone(),
            branch,
            text,
        });
        for slot in (0..key.len()).rev() {
            key[slot] += 1;
            if key[slot] < widths[slot] {
                break;
            }
            key[slot] = 0;
        }
    }
}

fn pattern(
    raw: &str,
    selectors: &[String],
    depth: usize,
    strict: bool,
) -> Result<Pattern, GrimoireCssError> {
    let mut input = ParserInput::new(raw);
    let mut parser = Parser::new(&mut input);
    let mut pattern = Pattern {
        parts: Vec::new(),
        anchored: false,
        count: 1,
        bytes: 0,
    };
    let mut anchored = false;
    let mut colons = 0usize;
    while !parser.is_exhausted() {
        let start = parser.position();
        let token = parser
            .next_including_whitespace_and_comments()
            .map_err(|e| invalid(format!("{e:?}")))?
            .clone();
        let role = colons;
        match &token {
            Token::Colon => colons += 1,
            Token::WhiteSpace(_) | Token::Comment(_) => {}
            _ => colons = 0,
        }
        match token {
            Token::Delim('&') => {
                anchored = true;
                pattern.push(Part::Anchor, selectors)?;
            }
            Token::Function(name) => {
                let open = parser.position();
                let body = parser
                    .parse_nested_block(|inner| {
                        let start = inner.position();
                        while inner.next_including_whitespace_and_comments().is_ok() {}
                        Ok::<_, cssparser::ParseError<'_, ()>>(inner.slice_from(start).to_owned())
                    })
                    .map_err(|e| invalid(format!("{e:?}")))?;
                let has_anchor = Spell::has_nesting_selector(&body);
                anchored |= has_anchor;
                let prefix = &raw[start.byte_index()..open.byte_index()];
                if !has_anchor {
                    pattern.push(
                        Part::Text(
                            raw[start.byte_index()..parser.position().byte_index()].to_owned(),
                        ),
                        selectors,
                    )?;
                    continue;
                }
                let name = name.to_ascii_lowercase();
                let grammar = function_grammar(prefix, role);
                let (argument_prefix, argument) = if grammar == Grammar::NthList {
                    nth_argument(&body)?
                } else {
                    ("", body.as_str())
                };
                let list = matches!(
                    grammar,
                    Grammar::List | Grammar::RelativeList | Grammar::NthList
                );
                let single = grammar == Grammar::Single;
                if !list && !single && selectors.len() > 1 {
                    return Err(invalid(format!("unknown argument grammar of {name}()")));
                }
                let alternatives = container(
                    argument,
                    selectors,
                    false,
                    depth + 1,
                    if list { Some(name.as_str()) } else { None },
                    strict,
                )?;
                if list {
                    let value = join(&alternatives)?;
                    admit(
                        prefix
                            .len()
                            .checked_add(argument_prefix.len())
                            .and_then(|n| n.checked_add(value.len()))
                            .and_then(|n| n.checked_add(1)),
                    )?;
                    pattern.push(
                        Part::Text(format!("{prefix}{argument_prefix}{value})")),
                        selectors,
                    )?;
                } else {
                    let argument_bytes = total_length(&alternatives)?;
                    admit(
                        alternatives
                            .len()
                            .checked_mul(prefix.len() + 1)
                            .and_then(|n| n.checked_add(argument_bytes)),
                    )?;
                    let mut functions = Vec::new();
                    for value in alternatives {
                        admit(
                            prefix
                                .len()
                                .checked_add(value.len())
                                .and_then(|n| n.checked_add(1)),
                        )?;
                        let function = format!("{prefix}{value})");
                        if single && strict {
                            let wrapper = format!("{}{function}", ":".repeat(role));
                            validate(&wrapper)?;
                        }
                        functions.push(function);
                    }
                    pattern.push(Part::Choices(functions), selectors)?;
                }
            }
            Token::SquareBracketBlock | Token::ParenthesisBlock => {
                parser
                    .parse_nested_block(|inner| {
                        while inner.next_including_whitespace_and_comments().is_ok() {}
                        Ok::<_, cssparser::ParseError<'_, ()>>(())
                    })
                    .map_err(|e| invalid(format!("{e:?}")))?;
                pattern.push(
                    Part::Text(raw[start.byte_index()..parser.position().byte_index()].to_owned()),
                    selectors,
                )?;
            }
            _ => pattern.push(
                Part::Text(raw[start.byte_index()..parser.position().byte_index()].to_owned()),
                selectors,
            )?,
        }
    }
    pattern.anchored = anchored;
    Ok(pattern)
}

fn nth_argument(body: &str) -> Result<(&str, &str), GrimoireCssError> {
    let mut input = ParserInput::new(body);
    let mut parser = Parser::new(&mut input);
    while let Ok(token) = parser.next() {
        if matches!(token, Token::Ident(name) if name.eq_ignore_ascii_case("of")) {
            let mut end = parser.position().byte_index();
            end += body[end..].len()
                - body[end..]
                    .trim_start_matches([' ', '\n', '\r', '\t', '\u{c}'])
                    .len();
            return Ok((&body[..end], &body[end..]));
        }
    }
    Err(invalid(
        "nth selector anchor requires an 'of' selector list",
    ))
}

fn validate_argument(name: &str, value: &str) -> Result<(), GrimoireCssError> {
    let _ = super::spell_syntax::inspect(value, (0, 0))?;
    // :not is unforgiving and rejects pseudo-elements in selector-list arguments.
    let check = if name == "has" {
        format!(":not(:scope {})", value.trim_start())
    } else {
        format!(":not({value})")
    };
    inspect_selector(&check, name == "has")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequential_layers_preserve_lists_anchors_and_literal_underscores() {
        for (layers, want) in [
            (
                vec![":hover", ":focus,:active"],
                ".x:hover:focus,.x:hover:active",
            ),
            (vec![":hover", ".dark_&"], ".dark .x:hover"),
            (
                vec![".my|_class_&,:hover", "::before,::after"],
                ".my_class .x::before,.my_class .x::after,.x:hover::before,.x:hover::after",
            ),
            (
                vec!["&.a,&.b", "&_+_&"],
                ".x.a + .x.a,.x.a + .x.b,.x.b + .x.a,.x.b + .x.b",
            ),
            (
                vec!["&.a,&.b", ":not(&_+_&)"],
                ":not(.x.a + .x.a,.x.a + .x.b,.x.b + .x.a,.x.b + .x.b)",
            ),
            (
                vec!["&.a,&.b", ":nth-child(2n_of_&)"],
                ":nth-child(2n of .x.a,.x.b)",
            ),
            (
                vec!["&.a,&.b", "::slotted(&)"],
                "::slotted(.x.a),::slotted(.x.b)",
            ),
            (vec!["&.a,&.b", "::cue(&)"], "::cue(.x.a),::cue(.x.b)"),
            (
                vec!["&.a,&.b", "::cue-region(&)"],
                "::cue-region(.x.a),::cue-region(.x.b)",
            ),
        ] {
            assert_eq!(compose(".x", layers).unwrap(), want);
        }
    }

    #[test]
    fn mixed_anchor_vectors_keep_the_contract_order() {
        assert_eq!(
            compose(".x", ["&.a,&.b", ":not(&),&_+_&,:focus"]).unwrap(),
            ":not(.x.a,.x.b),.x.a:focus,.x.a + .x.a,.x.a + .x.b,.x.b:focus,.x.b + .x.a,.x.b + .x.b"
        );
    }

    #[test]
    fn source_literals_and_authored_forgiving_branches_remain_opaque() {
        assert_eq!(
            compose(".x", [":is(&::before,.ok)"]).unwrap(),
            ":is(.ok,.x::before)"
        );
        assert_eq!(compose(".x", [r#"[data="&"]"#]).unwrap(), r#".x[data="&"]"#);
        assert_eq!(compose(".x", [r".foo\&bar"]).unwrap(), r".x.foo\&bar");
        assert_eq!(
            compose(".x", [":is(&,::before)", ":focus"]).unwrap(),
            ":is(::before,.x):focus"
        );
    }

    #[test]
    fn generated_invalid_branches_are_never_forgiven_or_partially_kept() {
        for layers in [
            vec!["::before", "_span"],
            vec!["&.ok,::before", ":is(&)"],
            vec![":has(.child)", ":has(&)"],
            vec!["&_span", "::slotted(&)"],
            vec!["&.a,&.b", ":future(&)"],
            vec!["&.a,&.b", "::is(&)"],
            vec!["&.a,&.b", "::has(&)"],
            vec!["&.a,&.b", ":slotted(&)"],
        ] {
            assert!(matches!(
                compose(".x", layers),
                Err(GrimoireCssError::InvalidInput(_))
            ));
        }
        assert_eq!(compose(".x", [":future(&)"]).unwrap(), ":future(.x)");
    }

    #[test]
    fn opaque_unknown_function_arguments_do_not_invent_nested_has() {
        assert_eq!(
            compose(".x", [":future(has(foo))", ":has(&)"]).unwrap(),
            ":has(.x:future(has(foo)))"
        );
    }

    #[test]
    fn output_bytes_are_admitted_at_the_existing_exact_boundary() {
        let clause = format!(".{}", "a".repeat(input_limits::MAX_TOKEN_BYTES - 3));
        assert_eq!(
            compose(".x", [clause.as_str()]).unwrap().len(),
            input_limits::MAX_TOKEN_BYTES
        );
        let over = format!("{clause}a");
        assert!(matches!(
            compose(".x", [over.as_str()]),
            Err(GrimoireCssError::ResourceLimit {
                resource: "token bytes",
                ..
            })
        ));
        let anchors = "&".repeat(100);
        assert!(matches!(
            compose(".x", ["&.a,&.b", anchors.as_str()]),
            Err(GrimoireCssError::ResourceLimit {
                resource: "token bytes",
                ..
            })
        ));
    }

    #[test]
    fn anchor_count_is_not_nesting_but_composed_function_depth_is_bounded() {
        let anchors = "&".repeat(200);
        assert_eq!(compose(".x", [anchors.as_str()]).unwrap(), ".x".repeat(200));
        assert!(matches!(
            compose(
                ".x",
                std::iter::repeat_n(":not(&)", input_limits::MAX_NESTING + 1)
            ),
            Err(GrimoireCssError::ResourceLimit {
                resource: "CSS nesting",
                ..
            })
        ));
    }
}
