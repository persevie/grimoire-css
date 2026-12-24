//! The part of document attachment that can remove an implicit body.
use super::super::markup::{
    context::{LiteralTag, matches_html_attribute_value},
    first_attribute, trim_html_space, whitespace_reference_checked,
};

pub(super) enum TextToken<'a> {
    Data(&'a str),
    Cdata(&'a str),
}

#[derive(Default)]
pub(super) struct Frameset {
    head_closed: bool,
    body_start: Option<usize>,
    forbidden: bool,
}

impl Frameset {
    /// A text token can create the implicit body and turn off frameset-ok.
    pub(super) fn text<E>(
        &mut self,
        token: TextToken<'_>,
        links: usize,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), E> {
        if self.forbidden && self.body_start.is_some() {
            return Ok(());
        }
        let (mut source, references) = match token {
            TextToken::Data(source) => (source, true),
            TextToken::Cdata(source) => (source, false),
        };
        loop {
            source = trim_html_space(source, check)?;
            if source.is_empty() {
                return Ok(());
            }
            if references && let Some(tail) = whitespace_reference_checked(source, check)? {
                source = tail;
            } else if let Some(tail) = source.strip_prefix('\0') {
                self.body_start.get_or_insert(links);
                source = tail;
            } else {
                self.body_start.get_or_insert(links);
                self.forbidden = true;
                return Ok(());
            }
        }
    }

    /// Return the number of attached head links when a frameset takes over.
    pub(super) fn tag<E>(
        &mut self,
        tag: &LiteralTag<'_>,
        was_html: bool,
        html: bool,
        inert: bool,
        links: usize,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Option<usize>, E> {
        if inert || (self.forbidden && self.body_start.is_some()) {
            return Ok(None);
        }
        let name = tag.name;
        let named = |expected: &str| name.eq_ignore_ascii_case(expected);
        if !html {
            if was_html && !tag.closing && (named("svg") || named("math")) {
                self.body_start.get_or_insert(links);
            }
            return Ok(None);
        }
        if tag.closing {
            if self.body_start.is_none() && named("head") {
                self.head_closed = true;
            }
            if named("br") {
                self.body_start.get_or_insert(links);
                self.forbidden = true;
            } else if named("body") || named("html") {
                self.body_start.get_or_insert(links);
            }
            return Ok(None);
        }
        if named("frameset") {
            return Ok(Some(self.body_start.unwrap_or(links)));
        }
        if named("template") {
            self.forbidden = true;
            return Ok(None);
        }
        if self.body_start.is_none() {
            if named("html")
                || named("head")
                || (!self.head_closed && named("noscript"))
                || [
                    "base", "basefont", "bgsound", "link", "meta", "noframes", "script", "style",
                    "title",
                ]
                .iter()
                .any(|name| named(name))
            {
                return Ok(None);
            }
            self.body_start = Some(links);
        }
        self.forbidden |= [
            "body", "pre", "listing", "li", "dd", "dt", "button", "applet", "marquee", "object",
            "table", "area", "br", "embed", "img", "image", "keygen", "wbr", "hr", "textarea",
            "xmp", "iframe", "select",
        ]
        .iter()
        .any(|name| named(name))
            || (named("input")
                && match first_attribute(tag.attributes, "type", check)? {
                    Some(value) => {
                        !matches_html_attribute_value(value.as_bytes(), b"hidden", check)?
                    }
                    None => true,
                });
        Ok(None)
    }
}
