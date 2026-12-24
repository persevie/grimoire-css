use super::super::markup::{
    TextRegionKind, attributes_checked,
    context::{LiteralContext, LiteralTag},
    find_ascii, find_in_windows, first_attribute, header_quotes, script_end, tag_name_matches,
    text_region_checked, trim_html_space, uses_quirks_mode_checked,
};
use super::frameset::{Frameset, TextToken};
use super::{ClassPlacement, MAX_IGNORED_PER_SOURCE, Occurrence};
use crate::core::{GrimoireCssError, spell::Spell};

/// What the HTML tags of a document say, excluding inert markup. Collected for the captured bytes; only
/// HTML pages use them.
#[derive(Default)]
pub(super) struct PageFacts {
    /// Literal stylesheet links.
    pub hrefs: Vec<Box<str>>,
    pub misplaced_classes: Vec<(usize, ClassPlacement)>,
}

pub(super) fn page_facts(
    content: &str,
    ambient: &[Occurrence],
    mut check: impl FnMut() -> Result<(), GrimoireCssError>,
) -> Result<PageFacts, GrimoireCssError> {
    check()?;
    let has_link = find_ascii(content, '<', &mut check, |offset| {
        tag_name_matches(&content[offset + 1..], "link")
    })?
    .is_some();
    let ambient = if ambient.iter().any(|entry| entry.token.starts_with('(')) {
        ambient
    } else {
        &[]
    };
    if !has_link && ambient.is_empty() && !may_have_misplaced_class(content) {
        return Ok(PageFacts::default());
    }
    collect_page_facts(content, ambient, &mut check)
}

/// A cheap filter: some `class=` before a quote follows a word that is not a tag name: the end of
/// another attribute's value, or a boolean attribute. Correct markup usually has a quote or a tag name there.
fn may_have_misplaced_class(content: &str) -> bool {
    content.match_indices("class=").any(|(at, _)| {
        let quoted = matches!(content.as_bytes().get(at + 6), Some(b'"' | b'\''));
        let before = &content[..at];
        let word = before.trim_end_matches(|ch: char| ch.is_ascii_whitespace());
        if !quoted || word.len() == before.len() {
            return false;
        }
        let start = word
            .rfind(|ch: char| {
                ch.is_ascii_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | '=')
            })
            .map_or(0, |i| i + 1);
        start < word.len() && word.as_bytes().get(start.wrapping_sub(1)) != Some(&b'<')
    })
}

/// The attribute, other than `class`, whose quoted value ends with `class=` after a space: its quote closed
/// before the class attribute that the author wrote. Returns the offset of `class=` in `base`.
fn misplaced_class<'a>(
    base: &str,
    attributes: &'a str,
    check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
) -> Result<Option<(usize, &'a str)>, GrimoireCssError> {
    if !attributes.contains("class=") {
        return Ok(None);
    }
    for attribute in attributes_checked(attributes, &mut *check) {
        let (name, value) = attribute?;
        if name.eq_ignore_ascii_case("class") {
            continue;
        }
        if let Some(head) = value.strip_suffix("class=")
            && head.ends_with(|ch: char| ch.is_ascii_whitespace())
        {
            // `value` is a slice of `base`, so its address gives its offset.
            let offset = value.as_ptr() as usize - base.as_ptr() as usize + head.len();
            return Ok(Some((offset, name)));
        }
    }
    Ok(None)
}

/// Match an accepted ambient spell immediately after the closing class quote in a literal tag.
fn media_after_class_quote(
    base: &str,
    attributes: &str,
    ambient: &[Occurrence],
    check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
) -> Result<Option<(usize, usize)>, GrimoireCssError> {
    let start = attributes.as_ptr() as usize - base.as_ptr() as usize;
    let end = start + attributes.len();
    let candidates = &ambient[ambient.partition_point(|entry| entry.span.0 < start)..];
    if !candidates.first().is_some_and(|entry| entry.span.0 < end) {
        return Ok(None);
    }
    let Some(value) = first_attribute(attributes, "class", check)? else {
        return Ok(None);
    };
    let open = value.as_ptr() as usize - base.as_ptr() as usize;
    let close = open + value.len();
    let quote = base.as_bytes()[open - 1];
    if !matches!(quote, b'\'' | b'"') || close >= end || base.as_bytes()[close] != quote {
        return Ok(None);
    }
    let after_quote = &base[close + 1..end];
    let tail = trim_html_space(after_quote, check)?;
    if tail.is_empty() || tail.len() == after_quote.len() {
        return Ok(None);
    }
    let offset = end - tail.len();
    let index = candidates.partition_point(|entry| entry.span.0 < offset);
    Ok(candidates.get(index).and_then(|entry| {
        (entry.span.0 == offset
            && Spell::media_area_contains_tag_end(&entry.token)
            && !entry.token.as_bytes().contains(&quote))
        .then_some(entry.span)
    }))
}

// Keep the common no-link scan independent from the HTML tokenizer.
#[inline(never)]
fn collect_page_facts(
    mut content: &str,
    ambient: &[Occurrence],
    check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
) -> Result<PageFacts, GrimoireCssError> {
    let base = content;
    let mut hrefs = Vec::new();
    let mut misplaced_classes = Vec::new();
    let mut detached_count = 0;
    let mut has_frameset = false;
    let mut has_foreign = false;
    find_ascii(content, '<', check, |offset| {
        let tail = &content[offset + 1..];
        has_frameset |= tag_name_matches(tail, "frameset");
        has_foreign |= tag_name_matches(tail, "svg") || tag_name_matches(tail, "math");
        has_frameset && has_foreign
    })?;
    let mut context = LiteralContext::new(uses_quirks_mode_checked(content, check)?, has_foreign);
    content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut frameset = has_frameset.then(Frameset::default);
    loop {
        let was_html = !context.allows_cdata();
        let inert = context.inert();
        let Some((tag, may_misplace_class)) =
            next_tag(&mut content, !was_html, check, |text, check| {
                if !inert && let Some(frameset) = &mut frameset {
                    frameset.text(text, hrefs.len(), check)?;
                }
                Ok(())
            })?
        else {
            break;
        };
        let html = context.advance(&tag, &mut *check)?;
        if let Some(frameset) = &mut frameset
            && let Some(keep) = frameset.tag(&tag, was_html, html, inert, hrefs.len(), check)?
        {
            hrefs.truncate(keep);
            break;
        }
        if tag.closing || !html {
            continue;
        }
        if !context.inert() {
            if may_misplace_class
                && let Some((offset, name)) = misplaced_class(base, tag.attributes, check)?
            {
                misplaced_classes.push((offset, ClassPlacement::InsideAttribute(name.into())));
            }
            if !ambient.is_empty()
                && detached_count < MAX_IGNORED_PER_SOURCE
                && let Some((offset, len)) =
                    media_after_class_quote(base, tag.attributes, ambient, check)?
            {
                misplaced_classes.push((offset, ClassPlacement::AfterQuote(len)));
                detached_count += 1;
            }
        }
        if tag.name.eq_ignore_ascii_case("link") && !context.inert() {
            if let Some(href) = stylesheet_href(tag.attributes, check)? {
                hrefs.push(href.into());
            }
        } else if tag.name.eq_ignore_ascii_case("plaintext") {
            break;
        } else if tag.name.eq_ignore_ascii_case("script") {
            content = script_end(content, check)?;
        } else if [
            "style", "title", "textarea", "xmp", "iframe", "noembed", "noframes", "noscript",
        ]
        .iter()
        .any(|name| tag.name.eq_ignore_ascii_case(name))
        {
            content = find_ascii(content, '<', check, |offset| {
                content[offset + 1..]
                    .strip_prefix('/')
                    .is_some_and(|tail| tag_name_matches(tail, tag.name))
            })?
            .map_or("", |offset| &content[offset..]);
        }
    }
    Ok(PageFacts {
        hrefs,
        misplaced_classes,
    })
}

/// The next literal tag, and whether one of its quoted values ends with a space and `class=`: only
/// such a tag can hold a misplaced class. The tag's attributes run the same attribute states from the
/// end of its name, so they have the same quoted values.
fn next_tag<'a, C: FnMut() -> Result<(), GrimoireCssError>>(
    content: &mut &'a str,
    allows_cdata: bool,
    check: &mut C,
    mut text: impl FnMut(TextToken<'a>, &mut C) -> Result<(), GrimoireCssError>,
) -> Result<Option<(LiteralTag<'a>, bool)>, GrimoireCssError> {
    while let Some(angle) = find_ascii(content, '<', check, |_| true)? {
        let opening = &content[angle..];
        let rest = &opening[1..];
        text(TextToken::Data(&content[..angle]), check)?;
        if let Some(region) = text_region_checked(opening, allows_cdata, &mut *check)? {
            if region.kind == TextRegionKind::Cdata {
                text(
                    TextToken::Cdata(&opening[region.start..region.payload_end]),
                    check,
                )?;
            }
            *content = &opening[region.end..];
            continue;
        }
        let body = rest.strip_prefix('/').unwrap_or(rest);
        if !body.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
            *content = if rest.starts_with(['!', '?', '/']) {
                find_ascii(rest, '>', check, |_| true)?.map_or("", |end| &rest[end + 1..])
            } else {
                text(TextToken::Data("<"), check)?;
                rest
            };
            continue;
        }
        let mut may_misplace_class = false;
        let Some(header) = header_quotes(rest, &mut *check, |_, close| {
            let value = &rest.as_bytes()[..close];
            may_misplace_class |= value.ends_with(b"class=")
                && value
                    .len()
                    .checked_sub(7)
                    .is_some_and(|space| value[space].is_ascii_whitespace());
            Ok(())
        })?
        else {
            break;
        };
        *content = &rest[header.angle + 1..];
        return Ok(Some((
            LiteralTag::from_body(&rest[..header.angle], header.self_closing),
            may_misplace_class,
        )));
    }
    Ok(None)
}

fn stylesheet_href<'a>(
    source: &'a str,
    check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
) -> Result<Option<&'a str>, GrimoireCssError> {
    let mut rel = None;
    let mut href = None;
    for attribute in attributes_checked(source, &mut *check) {
        let (name, value) = attribute?;
        if name.eq_ignore_ascii_case("rel") {
            rel.get_or_insert(value);
        } else if name.eq_ignore_ascii_case("href") {
            href.get_or_insert(value);
        }
    }
    let Some(rel) = rel else {
        return Ok(None);
    };
    let linked = stylesheet_relation(rel, check)?;
    Ok(href.filter(|value| linked && !value.is_empty()))
}

fn stylesheet_relation(
    value: &str,
    check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
) -> Result<bool, GrimoireCssError> {
    let mut start = 0;
    let found = find_in_windows(value, check, |chunk, offset| {
        for (relative, _) in chunk.match_indices(|ch: char| ch.is_ascii_whitespace()) {
            let end = offset + relative;
            if value[start..end].eq_ignore_ascii_case("stylesheet") {
                return Some(relative);
            }
            start = end + 1;
        }
        None
    })?;
    Ok(found.is_some() || value[start..].eq_ignore_ascii_case("stylesheet"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::cancellation::BuildCancellation;
    use crate::core::{SourceFile, parser::Parser};
    use std::sync::Arc;

    /// A page whose fact follows 1,000 ordinary tags with class attributes.
    fn page_after_plain_tags(fact: &str) -> (String, Arc<super::super::FileContribution>) {
        let text = format!(
            "<!doctype html>\n<html>\n<body>\n{}{fact}\n</body>\n</html>\n",
            "<p class=\"card\" title=\"Plain\">Plain text</p>\n".repeat(1000)
        );
        let source = Arc::new(SourceFile::new(None, "page.html".into(), text.clone()).unwrap());
        let contribution =
            super::super::FileContribution::from_source(&source, &Parser::new()).unwrap();
        (text, contribution)
    }

    #[test]
    fn stylesheet_link_after_many_plain_tags_is_found() {
        let (_, facts) = page_after_plain_tags("<link rel=\"stylesheet\" href=\"late.css\">");
        assert_eq!(facts.stylesheet_hrefs, ["late.css".into()]);
        assert!(facts.misplaced_classes.is_empty());
    }

    #[test]
    fn class_inside_a_quoted_value_after_many_plain_tags_is_found() {
        let (text, facts) =
            page_after_plain_tags("<a class='x class=' title='Open class='color:red'>Open</a>");
        let inside: Vec<_> = facts
            .misplaced_classes
            .iter()
            .map(|(offset, placement)| match placement {
                ClassPlacement::InsideAttribute(name) => (*offset, name.as_ref()),
                ClassPlacement::AfterQuote(_) => panic!("unexpected placement"),
            })
            .collect();
        // The class attribute's own value is not a misplaced class; the title value is.
        assert_eq!(inside, [(text.find("class='color:red").unwrap(), "title")]);
    }

    #[test]
    fn spell_after_the_class_quote_after_many_plain_tags_is_found() {
        let spell = "(width>=48rem)__display:none";
        let (text, facts) = page_after_plain_tags(&format!("<p class=\"card\" {spell}>Text</p>"));
        let after: Vec<_> = facts
            .misplaced_classes
            .iter()
            .map(|(offset, placement)| match placement {
                ClassPlacement::AfterQuote(len) => (*offset, *len),
                ClassPlacement::InsideAttribute(_) => panic!("unexpected placement"),
            })
            .collect();
        assert_eq!(after, [(text.find(spell).unwrap(), spell.len())]);
    }

    #[test]
    fn cancellation_reaches_stylesheet_preflight_and_header_windows() {
        let cancel = BuildCancellation::default();
        let mut checks = 0;
        let mut check = || {
            checks += 1;
            if checks == 3 {
                cancel.cancel();
            }
            cancel.check()
        };
        let source = "é".repeat(128 * 1024);
        assert!(matches!(
            page_facts(&source, &[], &mut check),
            Err(GrimoireCssError::Cancelled)
        ));
        assert_eq!(checks, 3);

        let cancel = BuildCancellation::default();
        let mut checks = 0;
        let mut check = || {
            checks += 1;
            if checks == 3 {
                cancel.cancel();
            }
            cancel.check()
        };
        let source = format!(
            "<link data-value=\"{}\" href=dist/main.css rel=stylesheet>",
            "x".repeat(256 * 1024)
        );
        assert!(matches!(
            next_tag(&mut source.as_str(), false, &mut check, |_, _| Ok(())),
            Err(GrimoireCssError::Cancelled)
        ));
        assert_eq!(checks, 3);
    }

    #[test]
    fn relation_token_can_cross_a_cancellation_window() {
        let source = format!("{} stylesheet", "é".repeat(64 * 1024));
        let cancel = BuildCancellation::default();
        let mut checks = 0;
        let mut check = || {
            checks += 1;
            if checks == 2 {
                cancel.cancel();
            }
            cancel.check()
        };
        assert!(matches!(
            stylesheet_relation(&source, &mut check),
            Err(GrimoireCssError::Cancelled)
        ));
        assert_eq!(checks, 2);

        let crossing = format!("{}StYlEsHeEt next", " ".repeat(64 * 1024 - 5));
        assert!(stylesheet_relation(&crossing, &mut || Ok(())).unwrap());
        assert!(!stylesheet_relation("éstylesheet next", &mut || Ok(())).unwrap());
    }
}
