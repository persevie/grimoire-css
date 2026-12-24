//! Shared lexical rules for literal HTML and foreign markup.

pub(super) mod context;
mod doctype;
mod header;

use crate::core::{
    GrimoireCssError,
    metadata_budget::{MetadataReservation, PROCESS_METADATA_BUDGET},
};

pub(super) use doctype::{trim_html_space, uses_quirks_mode_checked, whitespace_reference_checked};
pub(super) use header::{attributes_checked, header_quotes};

pub(super) fn tag_parts(body: &str) -> (&str, &str) {
    let name_end = body
        .find(|ch: char| ch.is_ascii_whitespace() || ch == '/')
        .unwrap_or(body.len());
    body.split_at(name_end)
}

pub(super) fn first_attribute<'a, E>(
    source: &'a str,
    name: &str,
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<Option<&'a str>, E> {
    for attribute in attributes_checked(source, check) {
        let (actual, value) = attribute?;
        if actual.eq_ignore_ascii_case(name) {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

pub(super) fn foreign_breakout<E>(
    name: &str,
    closing: bool,
    source: &str,
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<bool, E> {
    if closing {
        return Ok(name.eq_ignore_ascii_case("br") || name.eq_ignore_ascii_case("p"));
    }
    if name.eq_ignore_ascii_case("font") {
        for attribute in attributes_checked(source, check) {
            let (name, _) = attribute?;
            if ["color", "face", "size"]
                .iter()
                .any(|expected| name.eq_ignore_ascii_case(expected))
            {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    Ok([
        "b",
        "big",
        "blockquote",
        "body",
        "br",
        "center",
        "code",
        "dd",
        "div",
        "dl",
        "dt",
        "em",
        "embed",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "head",
        "hr",
        "i",
        "img",
        "li",
        "listing",
        "menu",
        "meta",
        "nobr",
        "ol",
        "p",
        "pre",
        "ruby",
        "s",
        "small",
        "span",
        "strong",
        "strike",
        "sub",
        "sup",
        "table",
        "tt",
        "u",
        "ul",
        "var",
    ]
    .iter()
    .any(|candidate| name.eq_ignore_ascii_case(candidate)))
}

pub(super) fn tag_name_matches(tail: &str, name: &str) -> bool {
    tail.get(..name.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(name))
        && tail
            .as_bytes()
            .get(name.len())
            .is_some_and(|byte| byte.is_ascii_whitespace() || matches!(byte, b'>' | b'/'))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScriptText {
    Data,
    Escaped,
    DoubleEscaped,
}

pub(super) fn script_end<'a>(
    content: &'a str,
    check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
) -> Result<&'a str, GrimoireCssError> {
    let mut state = ScriptText::Data;
    let bytes = content.as_bytes();
    for (offset, &byte) in bytes.iter().enumerate() {
        if offset.is_multiple_of(64 * 1024) {
            check()?;
        }
        if byte == b'<' {
            let tail = &content[offset + 1..];
            if tail
                .strip_prefix('/')
                .is_some_and(|rest| tag_name_matches(rest, "script"))
            {
                if state != ScriptText::DoubleEscaped {
                    return Ok(&content[offset..]);
                }
                // This end tag only leaves the double-escaped state.
                state = ScriptText::Escaped;
            } else if state == ScriptText::Data && tail.starts_with("!--") {
                state = ScriptText::Escaped;
            } else if state == ScriptText::Escaped && tag_name_matches(tail, "script") {
                state = ScriptText::DoubleEscaped;
            }
        } else if byte == b'>' && bytes[..offset].ends_with(b"--") {
            state = ScriptText::Data;
        }
    }
    Ok("")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TextRegionKind {
    Comment,
    Cdata,
}

#[derive(Clone, Copy)]
pub(super) struct TextRegion {
    pub(super) kind: TextRegionKind,
    pub(super) start: usize,
    pub(super) payload_end: usize,
    pub(super) end: usize,
}

/// The caller decides whether the adjusted current node allows CDATA.
#[cfg(test)]
fn text_region(source: &str, allows_cdata: bool) -> Option<TextRegion> {
    text_region_checked(source, allows_cdata, || {
        Ok::<(), std::convert::Infallible>(())
    })
    .unwrap()
}

pub(super) fn text_region_checked<E>(
    source: &str,
    allows_cdata: bool,
    mut check: impl FnMut() -> Result<(), E>,
) -> Result<Option<TextRegion>, E> {
    if let Some(body) = source.strip_prefix("<!--") {
        let (payload, end) = html_comment_end(body, &mut check)?;
        return Ok(Some(TextRegion {
            kind: TextRegionKind::Comment,
            start: 4,
            payload_end: 4 + payload,
            end: 4 + end,
        }));
    }
    if let Some(body) = source.strip_prefix("<![CDATA[") {
        let (kind, start) = if allows_cdata {
            (TextRegionKind::Cdata, 9)
        } else {
            // In the HTML namespace this opener is a bogus comment.
            (TextRegionKind::Comment, 2)
        };
        let (payload, end) = find_text_end(body, &mut check, |before| {
            if allows_cdata {
                before.ends_with("]]").then_some(2)
            } else {
                Some(0)
            }
        })?
        .unwrap_or((body.len(), body.len()));
        return Ok(Some(TextRegion {
            kind,
            start,
            payload_end: 9 + payload,
            end: 9 + end,
        }));
    }
    Ok(None)
}

fn html_comment_end<E>(
    body: &str,
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<(usize, usize), E> {
    if body.starts_with('>') {
        return Ok((0, 1));
    }
    if body.starts_with("->") {
        return Ok((0, 2));
    }
    if let Some(end) = find_text_end(body, check, |before| {
        if before.ends_with("--") {
            Some(2)
        } else if before.ends_with("--!") {
            Some(3)
        } else {
            None
        }
    })? {
        return Ok(end);
    }
    let pending = ["--!", "--", "-"]
        .into_iter()
        .find(|pending| body.ends_with(pending))
        .map_or(0, str::len);
    Ok((body.len() - pending, body.len()))
}

fn find_text_end<E>(
    body: &str,
    check: &mut impl FnMut() -> Result<(), E>,
    marker_width: impl Fn(&str) -> Option<usize>,
) -> Result<Option<(usize, usize)>, E> {
    let mut end = None;
    find_ascii(body, '>', check, |angle| {
        end = marker_width(&body[..angle]).map(|width| (angle - width, angle + 1));
        end.is_some()
    })?;
    Ok(end)
}

pub(super) fn find_ascii<E>(
    source: &str,
    byte: char,
    check: &mut impl FnMut() -> Result<(), E>,
    mut accept: impl FnMut(usize) -> bool,
) -> Result<Option<usize>, E> {
    find_in_windows(source, check, |chunk, offset| {
        chunk
            .match_indices(byte)
            .find_map(|(relative, _)| accept(offset + relative).then_some(relative))
    })
}

pub(super) fn find_in_windows<E>(
    source: &str,
    check: &mut impl FnMut() -> Result<(), E>,
    mut search: impl FnMut(&str, usize) -> Option<usize>,
) -> Result<Option<usize>, E> {
    let mut offset = 0;
    while offset < source.len() {
        check()?;
        let end = source.floor_char_boundary((offset + 64 * 1024).min(source.len()));
        if let Some(relative) = search(&source[offset..end], offset) {
            return Ok(Some(offset + relative));
        }
        offset = end;
    }
    Ok(None)
}

pub(super) fn push_source_metadata<T>(
    storage: &mut Vec<T>,
    metadata: &mut Option<MetadataReservation>,
    item: T,
) -> Result<(), GrimoireCssError> {
    let length = storage.len();
    if length == storage.capacity() {
        let metadata = metadata.get_or_insert_with(|| PROCESS_METADATA_BUDGET.reservation());
        let additional = length.max(4);
        let bytes = additional
            .checked_mul(size_of::<T>())
            .ok_or_else(|| metadata.overflow())?;
        metadata.grow(bytes)?;
        storage.try_reserve_exact(additional).map_err(|error| {
            GrimoireCssError::RuntimeError(format!("Source scope allocation failed: {error}"))
        })?;
    }
    storage.push(item);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_regions_check_cancellation_and_keep_delimiters_across_windows() {
        for (open, marker) in [("<!--", "--!>"), ("<![CDATA[", "]]>")] {
            let payload = "a".repeat(64 * 1024 - 3) + "é";
            let source = format!("{open}{payload}{marker}<div>");
            let region = text_region(&source, true).unwrap();
            assert_eq!(&source[region.start..region.payload_end], payload);
            assert_eq!(&source[region.end..], "<div>");
            let mut checks = 0;
            let stopped = text_region_checked(&source, true, || {
                checks += 1;
                if checks == 2 {
                    Err("cancelled")
                } else {
                    Ok(())
                }
            });
            assert!(matches!(stopped, Err("cancelled")));
            assert_eq!(checks, 2);
        }
    }
}
