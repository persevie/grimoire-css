//! The document-mode decision needed for paragraph handling.
use super::{find_ascii, find_in_windows, text_region_checked};

// Identifier values from the WHATWG initial insertion mode.
const QUIRKY_PUBLIC_PREFIXES: &[&str] = &[
    "-//advasoft ltd//dtd html 3.0 aswedit + extensions//",
    "-//as//dtd html 3.0 aswedit + extensions//",
    "-//ietf//dtd html 2.0 level 1//",
    "-//ietf//dtd html 2.0 level 2//",
    "-//ietf//dtd html 2.0 strict level 1//",
    "-//ietf//dtd html 2.0 strict level 2//",
    "-//ietf//dtd html 2.0 strict//",
    "-//ietf//dtd html 2.0//",
    "-//ietf//dtd html 2.1e//",
    "-//ietf//dtd html 3.0//",
    "-//ietf//dtd html 3.2 final//",
    "-//ietf//dtd html 3.2//",
    "-//ietf//dtd html 3//",
    "-//ietf//dtd html level 0//",
    "-//ietf//dtd html level 1//",
    "-//ietf//dtd html level 2//",
    "-//ietf//dtd html level 3//",
    "-//ietf//dtd html strict level 0//",
    "-//ietf//dtd html strict level 1//",
    "-//ietf//dtd html strict level 2//",
    "-//ietf//dtd html strict level 3//",
    "-//ietf//dtd html strict//",
    "-//ietf//dtd html//",
    "-//metrius//dtd metrius presentational//",
    "-//microsoft//dtd internet explorer 2.0 html strict//",
    "-//microsoft//dtd internet explorer 2.0 html//",
    "-//microsoft//dtd internet explorer 2.0 tables//",
    "-//microsoft//dtd internet explorer 3.0 html strict//",
    "-//microsoft//dtd internet explorer 3.0 html//",
    "-//microsoft//dtd internet explorer 3.0 tables//",
    "-//netscape comm. corp.//dtd html//",
    "-//netscape comm. corp.//dtd strict html//",
    "-//o'reilly and associates//dtd html 2.0//",
    "-//o'reilly and associates//dtd html extended 1.0//",
    "-//o'reilly and associates//dtd html extended relaxed 1.0//",
    "-//softquad software//dtd hotmetal pro 6.0::19990601::extensions to html 4.0//",
    "-//softquad//dtd hotmetal pro 4.0::19971010::extensions to html 4.0//",
    "-//spyglass//dtd html 2.0 extended//",
    "-//sq//dtd html 2.0 hotmetal + extensions//",
    "-//sun microsystems corp.//dtd hotjava html//",
    "-//sun microsystems corp.//dtd hotjava strict html//",
    "-//w3c//dtd html 3 1995-03-24//",
    "-//w3c//dtd html 3.2 draft//",
    "-//w3c//dtd html 3.2 final//",
    "-//w3c//dtd html 3.2//",
    "-//w3c//dtd html 3.2s draft//",
    "-//w3c//dtd html 4.0 frameset//",
    "-//w3c//dtd html 4.0 transitional//",
    "-//w3c//dtd html experimental 19960712//",
    "-//w3c//dtd html experimental 970421//",
    "-//w3c//dtd w3 html//",
    "-//w3o//dtd w3 html 3.0//",
    "-//webtechs//dtd mozilla html 2.0//",
    "-//webtechs//dtd mozilla html//",
];

const QUIRKY_PUBLIC_MATCHES: &[&str] = &[
    "-//w3o//dtd w3 html strict 3.0//en//",
    "-/w3c/dtd html 4.0 transitional/en",
    "html",
];

const QUIRKY_SYSTEM_MATCHES: &[&str] =
    &["http://www.ibm.com/data/dtd/v11/ibmxhtml1-transitional.dtd"];

const HTML4_PUBLIC_PREFIXES: &[&str] = &[
    "-//w3c//dtd html 4.01 frameset//",
    "-//w3c//dtd html 4.01 transitional//",
];

pub(in crate::core::parser) fn html_space(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\x0c' | '\r' | ' ')
}

fn strip_ascii_prefix<'a>(source: &'a str, prefix: &str) -> Option<&'a str> {
    source
        .get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &source[prefix.len()..])
}

pub(in crate::core::parser) fn whitespace_reference_checked<'a, E>(
    source: &'a str,
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<Option<&'a str>, E> {
    if let Some(tail) = source
        .strip_prefix("&Tab;")
        .or_else(|| source.strip_prefix("&NewLine;"))
    {
        return Ok(Some(tail));
    }
    let Some(numeric) = source.strip_prefix("&#") else {
        return Ok(None);
    };
    let (radix, digits) = numeric
        .strip_prefix(['x', 'X'])
        .map_or((10, numeric), |tail| (16, tail));
    let mut value = 0u8;
    let mut len = 0;
    for byte in digits.bytes() {
        let Some(digit) = char::from(byte).to_digit(radix) else {
            break;
        };
        let Some(next) = value
            .checked_mul(radix as u8)
            .and_then(|value| value.checked_add(digit as u8))
        else {
            return Ok(None);
        };
        value = next;
        len += 1;
        if len % (64 * 1024) == 0 {
            check()?;
        }
    }
    Ok((len > 0 && html_space(char::from(value))).then(|| {
        let tail = &digits[len..];
        tail.strip_prefix(';').unwrap_or(tail)
    }))
}

pub(in crate::core::parser) fn trim_html_space<'a, E>(
    source: &'a str,
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<&'a str, E> {
    let first = find_in_windows(source, check, |chunk, _| chunk.find(|ch| !html_space(ch)))?;
    Ok(&source[first.unwrap_or(source.len())..])
}

fn declaration<'a, E>(
    mut source: &'a str,
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<Option<&'a str>, E> {
    source = source.strip_prefix('\u{feff}').unwrap_or(source);
    loop {
        source = trim_html_space(source, check)?;
        if let Some(declaration) = strip_ascii_prefix(source, "<!doctype") {
            return Ok(Some(declaration));
        }
        if let Some(comment) = text_region_checked(source, false, &mut *check)? {
            source = &source[comment.end..];
        } else if let Some(tail) = whitespace_reference_checked(source, check)? {
            source = tail;
        } else {
            let bogus = source.starts_with("<!")
                || source.starts_with("<?")
                || source.strip_prefix("</").is_some_and(|tail| {
                    tail.as_bytes()
                        .first()
                        .is_some_and(|byte| !byte.is_ascii_alphabetic())
                });
            if !bogus {
                return Ok(None);
            }
            let Some(end) = find_ascii(source, '>', check, |_| true)? else {
                return Ok(None);
            };
            source = &source[end + 1..];
        }
    }
}

fn identifier<'a, E>(
    source: &'a str,
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<Option<(&'a str, &'a str)>, E> {
    let Some(quote @ ('\'' | '"')) = source.chars().next() else {
        return Ok(None);
    };
    let body = &source[1..];
    let end = find_in_windows(body, check, |chunk, _| chunk.find([quote, '>']))?;
    Ok(end.and_then(|end| {
        (body.as_bytes()[end] == quote as u8).then(|| (&body[..end], &body[end + 1..]))
    }))
}

type DoctypeIdentifiers<'a> = (Option<&'a str>, Option<&'a str>);

fn doctype_identifiers<'a, E>(
    source: &'a str,
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<Option<DoctypeIdentifiers<'a>>, E> {
    let source = trim_html_space(source, check)?;
    let Some(name_end) = find_in_windows(source, check, |chunk, _| {
        chunk.find(|ch| html_space(ch) || ch == '>')
    })?
    else {
        return Ok(None);
    };
    if !source[..name_end].eq_ignore_ascii_case("html") {
        return Ok(None);
    }
    let after_name = trim_html_space(&source[name_end..], check)?;
    if after_name.starts_with('>') {
        return Ok(Some((None, None)));
    }
    let (public, system) = if let Some(tail) = strip_ascii_prefix(after_name, "public") {
        let Some((public, tail)) = identifier(trim_html_space(tail, check)?, check)? else {
            return Ok(None);
        };
        let tail = trim_html_space(tail, check)?;
        if tail.starts_with('>') {
            return Ok(Some((Some(public), None)));
        }
        (Some(public), tail)
    } else {
        let Some(tail) = strip_ascii_prefix(after_name, "system") else {
            return Ok(None);
        };
        (None, trim_html_space(tail, check)?)
    };
    let Some((system, tail)) = identifier(system, check)? else {
        return Ok(None);
    };
    // A non-space character after the system identifier can enter bogus
    // DOCTYPE without setting force-quirks. EOF here does set it.
    Ok((!trim_html_space(tail, check)?.is_empty()).then_some((public, Some(system))))
}

pub(in crate::core::parser) fn uses_quirks_mode_checked<E>(
    source: &str,
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<bool, E> {
    let Some(declaration) = declaration(source, check)? else {
        return Ok(true);
    };
    let Some((public, system)) = doctype_identifiers(declaration, check)? else {
        return Ok(true);
    };
    let public_matches = |names: &[&str]| {
        public.is_some_and(|id| names.iter().any(|name| id.eq_ignore_ascii_case(name)))
    };
    let public_starts = |prefixes: &[&str]| {
        public.is_some_and(|id| {
            prefixes
                .iter()
                .any(|prefix| strip_ascii_prefix(id, prefix).is_some())
        })
    };
    Ok(public_matches(QUIRKY_PUBLIC_MATCHES)
        || public_starts(QUIRKY_PUBLIC_PREFIXES)
        || (system.is_none() && public_starts(HTML4_PUBLIC_PREFIXES))
        || system.is_some_and(|id| {
            QUIRKY_SYSTEM_MATCHES
                .iter()
                .any(|name| id.eq_ignore_ascii_case(name))
        }))
}
