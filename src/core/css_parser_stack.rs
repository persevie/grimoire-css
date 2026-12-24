//! Stack admission for the pinned recursive CSS parser at supported nesting depths.
use super::GrimoireCssError;

/// Deep parsing borrows its input on one process-serialized 8-MiB scoped stack.
pub(crate) fn run<T: Send>(
    input: &str,
    parse: impl FnOnce() -> Result<T, GrimoireCssError> + Send,
) -> Result<T, GrimoireCssError> {
    if !deep(input) {
        return parse();
    }
    static STACK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _slot = STACK
        .lock()
        .map_err(|_| GrimoireCssError::RuntimeError("CSS parser stack lock poisoned".into()))?;
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("grimoire-css-parser".into())
            .stack_size(8 * 1024 * 1024)
            .spawn_scoped(scope, parse)
            .map_err(|e| GrimoireCssError::RuntimeError(format!("CSS parser worker: {e}")))?
            .join()
            .map_err(|_| GrimoireCssError::RuntimeError("CSS parser worker panicked".into()))?
    })
}

fn deep(input: &str) -> bool {
    use cssparser::{Parser, ParserInput, Token};
    if input
        .bytes()
        .filter(|b| matches!(b, b'(' | b'[' | b'{'))
        .take(17)
        .count()
        <= 16
    {
        return false;
    }
    fn walk(parser: &mut Parser<'_, '_>, depth: usize, found: &mut bool) {
        while !*found {
            let Ok(token) = parser.next_including_whitespace_and_comments().cloned() else {
                break;
            };
            if matches!(
                token,
                Token::Function(_)
                    | Token::ParenthesisBlock
                    | Token::SquareBracketBlock
                    | Token::CurlyBracketBlock
            ) {
                if depth == 16 {
                    *found = true;
                    return;
                }
                let _ = parser.parse_nested_block(|inner| {
                    walk(inner, depth + 1, found);
                    Ok::<_, cssparser::ParseError<'_, ()>>(())
                });
            }
        }
    }
    let mut source = ParserInput::new(input);
    let mut found = false;
    walk(&mut Parser::new(&mut source), 0, &mut found);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn css_comment_and_url_tokens_cannot_hide_deep_selectors() {
        let selector = format!(".x{}y{}{{color:red}}", ":not(".repeat(32), ")".repeat(32));
        assert!(deep(&selector));
        assert!(deep(&format!("/*/ \" */{selector}")));
        assert!(deep(&format!(".x{{background:url(/*)}}{selector}")));
    }

    #[test]
    fn routing_depends_on_depth_not_width_or_literal_delimiters() {
        assert!(!deep(
            &".x:is(.a,.b){content:'((((((((((((((((('; }".repeat(100)
        ));
        assert!(!deep("/* ((((((((((((((((((( */ .x{color:red}"));
        assert!(!deep(r".x\(\(\(\(\(\(\(\(\(\(\(\(\(\(\(\(\({color:red}"));
        assert!(deep(&format!("{}{}", "(".repeat(17), ")".repeat(17))));
    }
}
