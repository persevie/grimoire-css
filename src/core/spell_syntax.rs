//! Structural inspection of one complete spell token; no registry or source wrapper parsing.
use super::{
    GrimoireCssError,
    input_limits::{self, Delimiters, MAX_NESTING},
};

#[derive(Debug, Clone, Copy)]
pub(super) enum IssueKind {
    UnexpectedClosing(char),
    Unclosed(char),
    UnclosedString,
    UnclosedComment,
    TrailingEscape,
    DynamicValue,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Issue {
    pub kind: IssueKind,
    pub offset: usize,
}

pub(super) fn has_interpolation(value: &str) -> bool {
    value.contains("${") || value.contains("#{")
}

/// Retain the first syntax issue, but finish resource checks before returning it.
/// Malformed text cannot reset the depth counter to evade a safety bound.
pub(super) fn inspect(raw: &str, span: (usize, usize)) -> Result<Option<Issue>, GrimoireCssError> {
    input_limits::check_token_bytes(raw.len(), span)?;
    let mut stack = Delimiters::new(MAX_NESTING);
    let mut first_open = None;
    let mut quote = None;
    let mut escaped = false;
    let mut escape_offset = 0;
    let mut comment = None;
    let mut url_depth = None;
    let mut in_value = false;
    let mut issue = None;
    for (offset, ch) in raw.char_indices() {
        if let Some(start) = comment {
            if ch == '/' && offset >= start + 3 && raw[..offset].ends_with('*') {
                comment = None;
            }
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        if let Some((end, _)) = quote {
            if ch == '\\' {
                escaped = true;
                escape_offset = offset;
            } else if ch == end {
                quote = None;
            }
            continue;
        }
        if ch == '/' && raw[offset..].starts_with("/*") && url_depth.is_none() {
            comment = Some(offset);
            continue;
        }
        if ch == '\\' {
            escaped = true;
            escape_offset = offset;
            continue;
        }
        if matches!(ch, '\'' | '"') {
            quote = Some((ch, offset));
            continue;
        }
        if ch == ':' && stack.is_empty() {
            in_value = true;
        }
        if ch == '{' && in_value {
            issue.get_or_insert(Issue {
                kind: IssueKind::DynamicValue,
                offset,
            });
        }
        match ch {
            '(' | '[' | '{' => {
                if stack.is_empty() {
                    first_open = Some((ch, offset));
                }
                stack.push(
                    match ch {
                        '(' => ')',
                        '[' => ']',
                        _ => '}',
                    },
                    span,
                )?;
                if ch == '(' && is_url_function(raw, offset) {
                    url_depth = Some(stack.len());
                }
            }
            ')' | ']' | '}' => {
                if stack.last() == Some(&ch) {
                    stack.pop();
                    if stack.is_empty() {
                        first_open = None;
                    }
                } else {
                    issue.get_or_insert(Issue {
                        kind: IssueKind::UnexpectedClosing(ch),
                        offset,
                    });
                }
                if url_depth.is_some_and(|depth| stack.len() < depth) {
                    url_depth = None;
                }
            }
            _ => {}
        }
    }
    if issue.is_none() {
        issue = if let Some((_, offset)) = quote {
            Some(Issue {
                kind: IssueKind::UnclosedString,
                offset,
            })
        } else if let Some(offset) = comment {
            Some(Issue {
                kind: IssueKind::UnclosedComment,
                offset,
            })
        } else if escaped {
            Some(Issue {
                kind: IssueKind::TrailingEscape,
                offset: escape_offset,
            })
        } else {
            first_open.map(|(ch, offset)| Issue {
                kind: IssueKind::Unclosed(ch),
                offset,
            })
        };
    }
    Ok(issue)
}

pub(super) fn is_url_function(raw: &str, opening: usize) -> bool {
    let Some(start) = opening.checked_sub(3) else {
        return false;
    };
    raw.get(start..opening)
        .is_some_and(|name| name.eq_ignore_ascii_case("url"))
        && raw[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_alphanumeric() && !matches!(ch, '-' | '_' | '\\'))
}
