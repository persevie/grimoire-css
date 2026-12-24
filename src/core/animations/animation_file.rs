//! A custom animation file must define `@keyframes` with the file stem as its name.
//! Only comments, keyframes and one optional `.GRIMOIRE_CSS_ANIMATION` rule
//! are allowed. Other rules could be overridden by the spells emitted after the file.

/// Why an animation file has the wrong form, with the byte span to show.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AnimationFileProblem {
    pub span: (usize, usize),
    pub message: String,
    pub label: String,
    pub help: String,
}

/// Checks the top level of the file text of animation `name`.
pub(crate) fn check_animation_file(name: &str, text: &str) -> Result<(), AnimationFileProblem> {
    let bytes = text.as_bytes();
    let only = |span: (usize, usize), label: &str| AnimationFileProblem {
        span,
        message: "An animation file can hold only @keyframes.".to_string(),
        label: label.to_string(),
        help: format!(
            "Keep only @keyframes {name} {{…}} in grimoire/animations/{name}.css. Write other styles as spells. \
For reduced motion, use the spell (prefers-reduced-motion:reduce)__animation:none."
        ),
    };
    let mut defines_name = false;
    let mut at = 0;
    loop {
        at = skip_space_and_comments(bytes, at)
            .ok_or_else(|| only((at, bytes.len() - at), "this comment is not closed"))?;
        if at == bytes.len() {
            break;
        }
        let Some(open) = find_top_level(bytes, at, b'{') else {
            return Err(only((at, bytes.len() - at), "this text is not in a block"));
        };
        let Some(close) = matching_close(bytes, open) else {
            return Err(only((at, bytes.len() - at), "this block is not closed"));
        };
        let prelude = text[at..open].trim();
        let keyframes = ["@keyframes", "@-webkit-keyframes"]
            .iter()
            .find_map(|keyword| prelude.strip_prefix(keyword))
            .filter(|rest| rest.starts_with(char::is_whitespace));
        match keyframes {
            Some(rest) => defines_name |= rest.trim().trim_matches(['"', '\'']) == name,
            None if prelude == ".GRIMOIRE_CSS_ANIMATION" => {}
            None => return Err(only((at, close + 1 - at), "this is not @keyframes")),
        }
        at = close + 1;
    }
    if defines_name {
        Ok(())
    } else {
        Err(AnimationFileProblem {
            span: (0, bytes.len().min(1)),
            message: format!("This file has no @keyframes {name}."),
            label: "the file starts here".to_string(),
            help: format!(
                "Write @keyframes {name} {{…}} in grimoire/animations/{name}.css. \
The file name is the animation name: use animation:{name}_1s."
            ),
        })
    }
}

/// The first byte after whitespace and `/* */` comments; `None` if a comment is not closed.
fn skip_space_and_comments(bytes: &[u8], mut at: usize) -> Option<usize> {
    loop {
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if bytes[at..].starts_with(b"/*") {
            at += 2 + find(&bytes[at + 2..], b"*/")? + 2;
        } else {
            return Some(at);
        }
    }
}

/// The position of `target` outside comments and strings, starting at `at`.
fn find_top_level(bytes: &[u8], mut at: usize, target: u8) -> Option<usize> {
    while at < bytes.len() {
        match bytes[at] {
            b if b == target => return Some(at),
            b'"' | b'\'' => at = string_end(bytes, at)?,
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at += 2 + find(&bytes[at + 2..], b"*/")? + 1;
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// The `}` that closes the `{` at `open`, ignoring braces in comments and strings.
fn matching_close(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = open;
    loop {
        at = find_brace(bytes, at)?;
        if bytes[at] == b'{' {
            depth += 1;
        } else {
            depth -= 1;
            if depth == 0 {
                return Some(at);
            }
        }
        at += 1;
    }
}

fn find_brace(bytes: &[u8], at: usize) -> Option<usize> {
    let open = find_top_level(bytes, at, b'{');
    let close = find_top_level(bytes, at, b'}');
    match (open, close) {
        (Some(open), Some(close)) => Some(open.min(close)),
        (open, close) => open.or(close),
    }
}

/// The position of the closing quote of the string that starts at `at`.
fn string_end(bytes: &[u8], at: usize) -> Option<usize> {
    let quote = bytes[at];
    let mut i = at + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b if b == quote => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::animations::ANIMATIONS;

    #[test]
    fn every_built_in_animation_has_the_form_of_an_animation_file() {
        for (name, text) in ANIMATIONS.iter() {
            assert_eq!(check_animation_file(name, text), Ok(()), "{name}");
        }
    }

    #[test]
    fn keyframes_comments_and_the_g_anim_block_are_accepted() {
        let text = "/* fade */\n@keyframes pulse { 0%, 100% { opacity: 1; } 50% { opacity: 0.4; } }\n\
@-webkit-keyframes pulse { to { content: \"}\"; } }\n.GRIMOIRE_CSS_ANIMATION { animation-name: pulse; }\n";
        assert_eq!(check_animation_file("pulse", text), Ok(()));
    }

    #[test]
    fn plain_css_after_the_keyframes_is_an_error_at_that_block() {
        // This block lost to the spell rule `animation:pulse_1.6s_infinite`.
        let keyframes = "@keyframes pulse { 0%, 100% { opacity: 1; } 50% { opacity: 0.4; } }\n";
        let media =
            "@media (prefers-reduced-motion: reduce) { .dot { animation: none; opacity: 1; } }";
        let problem = check_animation_file("pulse", &format!("{keyframes}{media}\n")).unwrap_err();
        assert_eq!(problem.span, (keyframes.len(), media.len()));
        assert_eq!(
            problem.message,
            "An animation file can hold only @keyframes."
        );
        assert!(
            problem
                .help
                .contains("(prefers-reduced-motion:reduce)__animation:none"),
            "{}",
            problem.help
        );
    }

    #[test]
    fn a_file_without_keyframes_of_its_name_is_an_error() {
        let problem =
            check_animation_file("pulse", "@keyframes blink { to { opacity: 0 } }").unwrap_err();
        assert_eq!(problem.message, "This file has no @keyframes pulse.");
        let problem = check_animation_file("pulse", "").unwrap_err();
        assert_eq!(problem.message, "This file has no @keyframes pulse.");
    }

    #[test]
    fn text_outside_a_block_and_unclosed_parts_are_errors() {
        for (text, label) in [
            (
                "@keyframes pulse { to { opacity: 0 } } @import 'x.css';",
                "this text is not in a block",
            ),
            (
                "@keyframes pulse { to { opacity: 0 }",
                "this block is not closed",
            ),
            ("/* note", "this comment is not closed"),
        ] {
            assert_eq!(
                check_animation_file("pulse", text).unwrap_err().label,
                label,
                "{text}"
            );
        }
    }
}
