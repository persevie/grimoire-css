//! Shared namespace transitions for confirmed literal tags.
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    num::NonZeroUsize,
};

use super::{first_attribute, foreign_breakout, push_source_metadata, tag_parts};
use crate::core::{
    GrimoireCssError,
    metadata_budget::{MetadataReservation, PROCESS_METADATA_BUDGET},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    Html,
    HtmlChild,
    ForeignHtmlIntegration,
    Svg,
    Math,
    MathText,
    MathAnnotation,
}

impl Context {
    fn in_html_namespace(self) -> bool {
        matches!(self, Self::Html | Self::HtmlChild)
    }

    fn allows_foreign_breakout(self) -> bool {
        matches!(self, Self::Svg | Self::Math | Self::MathAnnotation)
    }
}

pub(in crate::core::parser) struct LiteralTag<'a> {
    pub(in crate::core::parser) name: &'a str,
    pub(in crate::core::parser) closing: bool,
    pub(in crate::core::parser) self_closing: bool,
    pub(in crate::core::parser) attributes: &'a str,
}

impl<'a> LiteralTag<'a> {
    pub(in crate::core::parser) fn from_body(body: &'a str, self_closing: bool) -> Self {
        let closing = body.starts_with('/');
        let (name, attributes) = tag_parts(body.strip_prefix('/').unwrap_or(body));
        Self {
            name,
            attributes,
            closing,
            self_closing,
        }
    }
}

#[derive(Clone, Copy)]
struct ElementName<'a> {
    text: &'a str,
    html: bool,
}

impl PartialEq for ElementName<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.html == other.html && self.text.eq_ignore_ascii_case(other.text)
    }
}

impl Eq for ElementName<'_> {}

impl Hash for ElementName<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u8(u8::from(self.html));
        state.write_usize(self.text.len());
        for input in self.text.as_bytes().chunks(32) {
            let mut folded = [0; 32];
            folded[..input.len()].copy_from_slice(input);
            folded[..input.len()].make_ascii_lowercase();
            state.write(&folded[..input.len()]);
        }
    }
}

enum Boundary<'a> {
    Foreign {
        name: ElementName<'a>,
        context: Context,
        previous: Option<NonZeroUsize>,
        repeats: u32,
        outer_scope: (usize, usize, usize),
    },
    Html {
        name: ElementName<'a>,
        previous: Option<NonZeroUsize>,
        repeats: u32,
        outer: HtmlScope,
    },
    RemovedForm {
        outer_element: usize,
        outer_special: usize,
    },
}

impl<'a> Boundary<'a> {
    fn name(&self) -> Option<ElementName<'a>> {
        match *self {
            Self::Foreign { name, .. } | Self::Html { name, .. } => Some(name),
            Self::RemovedForm { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct HtmlScope {
    element: usize,
    general: usize,
    special: usize,
    button: usize,
    select: usize,
    list: usize,
}

#[derive(Default)]
struct OpenNames<'a> {
    positions: HashMap<ElementName<'a>, NonZeroUsize>,
    metadata: Option<MetadataReservation>,
}

impl<'a> OpenNames<'a> {
    fn reserve_for(&mut self, name: ElementName<'a>) -> Result<(), GrimoireCssError> {
        if self.positions.len() < self.positions.capacity() || self.positions.contains_key(&name) {
            return Ok(());
        }
        let mut reservation = PROCESS_METADATA_BUDGET.reservation();
        // Include the table's control bytes and leave room for the old table
        // until try_reserve has completed the reallocation.
        let bytes = (self.positions.len() + 1)
            .max(4)
            .checked_next_power_of_two()
            .and_then(|buckets| buckets.checked_mul(2))
            .and_then(|buckets| {
                buckets.checked_mul(size_of::<(ElementName<'_>, NonZeroUsize)>() + 1)
            })
            .and_then(|bytes| bytes.checked_add(16))
            .ok_or_else(|| reservation.overflow())?;
        reservation.grow(bytes)?;
        self.positions.try_reserve(1).map_err(|error| {
            GrimoireCssError::RuntimeError(format!("Foreign name index allocation failed: {error}"))
        })?;
        self.metadata = Some(reservation);
        Ok(())
    }
}

pub(in crate::core::parser) struct LiteralContext<'a> {
    boundaries: Vec<Boundary<'a>>,
    names: Option<OpenNames<'a>>,
    html: HtmlScope,
    templates: usize,
    form: Option<NonZeroUsize>,
    quirks_mode: bool,
    track_html: bool,
    metadata: Option<MetadataReservation>,
}

impl<'a> LiteralContext<'a> {
    pub(in crate::core::parser) fn new(quirks_mode: bool, track_html: bool) -> Self {
        Self {
            boundaries: Vec::new(),
            names: None,
            html: HtmlScope::default(),
            templates: 0,
            form: None,
            quirks_mode,
            track_html,
            metadata: None,
        }
    }

    fn current(&self) -> Context {
        match self.boundaries.last() {
            None => Context::Html,
            Some(Boundary::Html { .. }) => Context::HtmlChild,
            Some(Boundary::Foreign { context, .. }) => *context,
            Some(Boundary::RemovedForm { .. }) => unreachable!("removed form is not current"),
        }
    }

    pub(in crate::core::parser) fn allows_cdata(&self) -> bool {
        !self.current().in_html_namespace()
    }

    pub(in crate::core::parser) fn inert(&self) -> bool {
        self.templates != 0
    }

    fn push_foreign(&mut self, name: &'a str, context: Context) -> Result<(), GrimoireCssError> {
        let name = ElementName {
            text: name,
            html: false,
        };
        if let Some(Boundary::Foreign {
            name: top,
            context: current,
            repeats,
            ..
        }) = self.boundaries.last_mut()
            && *top == name
            && *current == context
        {
            *repeats += 1;
            return Ok(());
        }
        let previous = self.reserve_name(name)?;
        push_source_metadata(
            &mut self.boundaries,
            &mut self.metadata,
            Boundary::Foreign {
                name,
                context,
                previous,
                repeats: 1,
                outer_scope: (self.html.general, self.html.button, self.html.special),
            },
        )?;
        self.record_name(name);
        if matches!(
            context,
            Context::ForeignHtmlIntegration | Context::MathText | Context::MathAnnotation
        ) {
            self.html.general = self.boundaries.len();
            self.html.button = self.html.general;
            self.html.special = self.html.general;
        }
        Ok(())
    }

    fn reserve_name(
        &mut self,
        name: ElementName<'a>,
    ) -> Result<Option<NonZeroUsize>, GrimoireCssError> {
        if let Some(names) = &mut self.names {
            names.reserve_for(name)?;
            Ok(names.positions.get(&name).copied())
        } else {
            Ok(None)
        }
    }

    fn record_name(&mut self, name: ElementName<'a>) {
        if let Some(names) = &mut self.names {
            names.positions.insert(
                name,
                NonZeroUsize::new(self.boundaries.len()).expect("just pushed an element"),
            );
        }
    }

    fn push_html(&mut self, text: &'a str) -> Result<(), GrimoireCssError> {
        let name = ElementName { text, html: true };
        if let Some(Boundary::Html {
            name: top, repeats, ..
        }) = self.boundaries.last_mut()
            && *top == name
        {
            *repeats += 1;
            if text.eq_ignore_ascii_case("template") {
                self.templates += 1;
            }
            return Ok(());
        }
        let previous = self.reserve_name(name)?;
        push_source_metadata(
            &mut self.boundaries,
            &mut self.metadata,
            Boundary::Html {
                name,
                previous,
                repeats: 1,
                outer: self.html,
            },
        )?;
        self.record_name(name);
        let depth = self.boundaries.len();
        self.html.element = depth;
        if html_special(text) {
            self.html.special = depth;
        }
        if named(
            text,
            &[
                "applet", "caption", "html", "table", "td", "th", "marquee", "object", "template",
            ],
        ) {
            self.html.general = depth;
            self.html.button = depth;
        } else if text.eq_ignore_ascii_case("button") {
            self.html.button = depth;
        } else if text.eq_ignore_ascii_case("select") {
            self.html.select = depth;
        } else if named(text, &["ol", "ul"]) {
            self.html.list = depth;
        }
        if text.eq_ignore_ascii_case("template") {
            self.templates += 1;
        } else if self.templates == 0 && text.eq_ignore_ascii_case("form") {
            self.form = NonZeroUsize::new(depth);
        }
        Ok(())
    }

    fn forget_name(&mut self, name: ElementName<'a>, previous: Option<NonZeroUsize>) {
        if let Some(names) = &mut self.names {
            if let Some(previous) = previous {
                names.positions.insert(name, previous);
            } else {
                names.positions.remove(&name);
            }
        }
    }

    fn pop(&mut self) {
        let depth = self.boundaries.len();
        let (name, previous) = match self.boundaries.pop().expect("open markup boundary") {
            Boundary::Foreign {
                name,
                previous,
                outer_scope,
                ..
            } => {
                (self.html.general, self.html.button, self.html.special) = outer_scope;
                (name, previous)
            }
            Boundary::Html {
                name,
                previous,
                outer,
                repeats,
            } => {
                self.html = outer;
                if name.text.eq_ignore_ascii_case("template") {
                    self.templates -= repeats as usize;
                }
                if self.form.is_some_and(|form| form.get() == depth) {
                    self.form = None;
                }
                (name, previous)
            }
            Boundary::RemovedForm { .. } => unreachable!("removed form is not current"),
        };
        self.forget_name(name, previous);
        self.skip_removed_forms();
    }

    fn skip_removed_forms(&mut self) {
        while let Some(Boundary::RemovedForm {
            outer_element,
            outer_special,
        }) = self.boundaries.last()
        {
            if self.html.element == self.boundaries.len() {
                self.html.element = *outer_element;
            }
            if self.html.special == self.boundaries.len() {
                self.html.special = *outer_special;
            }
            self.boundaries.pop();
        }
        while self.html.element > 0
            && let Boundary::RemovedForm { outer_element, .. } =
                self.boundaries[self.html.element - 1]
        {
            self.html.element = outer_element;
        }
        while self.html.special > 0
            && let Boundary::RemovedForm { outer_special, .. } =
                self.boundaries[self.html.special - 1]
        {
            self.html.special = outer_special;
        }
    }

    fn close_form(&mut self) {
        let Some(depth) = self.form.take().map(NonZeroUsize::get) else {
            return;
        };
        if depth <= self.html.general {
            return;
        }
        if depth == self.boundaries.len() {
            self.pop();
        } else if let Boundary::Html {
            name,
            previous,
            outer,
            ..
        } = self.boundaries[depth - 1]
        {
            self.boundaries[depth - 1] = Boundary::RemovedForm {
                outer_element: outer.element,
                outer_special: outer.special,
            };
            self.forget_name(name, previous);
            self.skip_removed_forms();
        }
    }

    fn pop_while(
        &mut self,
        mut condition: impl FnMut(&Self) -> bool,
        check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
    ) -> Result<(), GrimoireCssError> {
        let mut removed = 0usize;
        while condition(self) {
            if removed.is_multiple_of(1024) {
                check()?;
            }
            self.pop();
            removed += 1;
        }
        Ok(())
    }

    fn index_names(
        &mut self,
        check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
    ) -> Result<(), GrimoireCssError> {
        let mut names = OpenNames::default();
        for (index, boundary) in self.boundaries.iter_mut().enumerate() {
            if index.is_multiple_of(1024) {
                check()?;
            }
            let Some(name) = boundary.name() else {
                continue;
            };
            let previous = match boundary {
                Boundary::Foreign { previous, .. } | Boundary::Html { previous, .. } => previous,
                Boundary::RemovedForm { .. } => unreachable!("removed form has no name"),
            };
            names.reserve_for(name)?;
            *previous = names.positions.insert(
                name,
                NonZeroUsize::new(index + 1).expect("one-based boundary index"),
            );
        }
        self.names = Some(names);
        Ok(())
    }

    fn find_name(
        &mut self,
        targets: &[ElementName<'_>],
        floor: usize,
        check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
    ) -> Result<Option<usize>, GrimoireCssError> {
        if self.boundaries.len() <= floor {
            return Ok(None);
        }
        if self
            .boundaries
            .last()
            .is_some_and(|top| top.name().is_some_and(|name| targets.contains(&name)))
        {
            return Ok(Some(self.boundaries.len()));
        }
        if let Some(names) = &self.names {
            return Ok(targets
                .iter()
                .filter_map(|name| names.positions.get(name).map(|index| index.get()))
                .filter(|&depth| depth > floor)
                .max());
        }
        let scope = &self.boundaries[floor..];
        // A successful search removes the traversed suffix. A long miss
        // builds the index once, so absent names cannot walk the stack again.
        for (distance, boundary) in scope.iter().rev().enumerate() {
            if distance != 0 && distance.is_multiple_of(1024) {
                check()?;
            }
            if boundary.name().is_some_and(|name| targets.contains(&name)) {
                return Ok(Some(self.boundaries.len() - distance));
            }
        }
        if scope.len() > 16 {
            self.index_names(check)?;
        }
        Ok(None)
    }

    fn close_named(
        &mut self,
        text: &str,
        html: bool,
        floor: usize,
        check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
    ) -> Result<bool, GrimoireCssError> {
        self.close_names(&[ElementName { text, html }], floor, check)
    }

    fn close_names(
        &mut self,
        targets: &[ElementName<'_>],
        floor: usize,
        check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
    ) -> Result<bool, GrimoireCssError> {
        let Some(depth) = self.find_name(targets, floor, check)? else {
            return Ok(false);
        };
        self.pop_while(|this| this.boundaries.len() > depth, check)?;
        let repeats = match self.boundaries.last_mut().expect("found open element") {
            Boundary::Foreign { repeats, .. } | Boundary::Html { repeats, .. } => repeats,
            Boundary::RemovedForm { .. } => unreachable!("removed form has no name"),
        };
        if *repeats > 1 {
            *repeats -= 1;
            if targets.len() == 1
                && targets[0].html
                && targets[0].text.eq_ignore_ascii_case("template")
            {
                self.templates -= 1;
            }
        } else {
            self.pop();
        }
        Ok(true)
    }

    fn close_html(
        &mut self,
        name: &str,
        check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
    ) -> Result<(), GrimoireCssError> {
        if self.templates == 0 && name.eq_ignore_ascii_case("form") {
            self.close_form();
            return Ok(());
        }
        let floor = if name.eq_ignore_ascii_case("p") {
            self.html.button
        } else if name.eq_ignore_ascii_case("li") {
            self.html.general.max(self.html.list)
        } else if named(
            name,
            &[
                "template", "table", "td", "th", "object", "marquee", "applet", "caption",
            ],
        ) {
            0
        } else if html_scoped_end(name) || html_formatting_end(name) {
            self.html.general
        } else {
            // The ordinary end-tag rule checks a special element's name
            // before it stops at that element.
            self.html.special.saturating_sub(1)
        };
        self.close_named(name, true, floor, check)?;
        Ok(())
    }

    fn close_implied(
        &mut self,
        name: &str,
        check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
    ) -> Result<(), GrimoireCssError> {
        if self.html.select == 0 && name.eq_ignore_ascii_case("li") {
            self.close_named("li", true, self.html.general.max(self.html.list), check)?;
        } else if self.html.select == 0 && named(name, &["dd", "dt"]) {
            let targets = ["dd", "dt"].map(|text| ElementName { text, html: true });
            self.close_names(&targets, self.html.general, check)?;
        } else if named(name, &["option", "optgroup"]) {
            if self
                .boundaries
                .last()
                .and_then(Boundary::name)
                .is_some_and(|top| top.html && top.text.eq_ignore_ascii_case("option"))
            {
                self.pop();
            }
            if name.eq_ignore_ascii_case("optgroup")
                && self
                    .boundaries
                    .last()
                    .and_then(Boundary::name)
                    .is_some_and(|top| top.html && top.text.eq_ignore_ascii_case("optgroup"))
            {
                self.pop();
            }
        }
        Ok(())
    }

    /// Return whether the start tag is processed as an HTML element.
    pub(in crate::core::parser) fn advance(
        &mut self,
        tag: &LiteralTag<'a>,
        mut check: impl FnMut() -> Result<(), GrimoireCssError>,
    ) -> Result<bool, GrimoireCssError> {
        let mut context = self.current();
        let foreign_dispatch = context.allows_foreign_breakout()
            || (tag.closing
                && matches!(context, Context::ForeignHtmlIntegration | Context::MathText));
        let breakout = foreign_dispatch
            && foreign_breakout(tag.name, tag.closing, tag.attributes, &mut check)?;
        if breakout {
            self.pop_while(|this| this.current().allows_foreign_breakout(), &mut check)?;
            context = self.current();
        }
        let template = tag.name.eq_ignore_ascii_case("template");
        if tag.closing {
            if !context.in_html_namespace()
                && self.close_named(tag.name, false, self.html.element, &mut check)?
            {
                return Ok(false);
            }
            if context.in_html_namespace() || self.html.element != 0 || breakout {
                self.close_html(tag.name, &mut check)?;
                return Ok(true);
            }
            return Ok(false);
        }

        if context == Context::HtmlChild {
            self.close_implied(tag.name, &mut check)?;
            if self.html.select == 0 && closes_html_paragraph(tag.name, self.quirks_mode) {
                self.close_named("p", true, self.html.button, &mut check)?;
            }
            context = self.current();
        }

        let math_text_exception = context == Context::MathText
            && ["mglyph", "malignmark"]
                .iter()
                .any(|name| tag.name.eq_ignore_ascii_case(name));
        let html = context.in_html_namespace()
            || context == Context::ForeignHtmlIntegration
            || (context == Context::MathText && !math_text_exception);
        if let Some(children) =
            foreign_context(tag, context, html, math_text_exception, &mut check)?
        {
            if !tag.self_closing {
                self.push_foreign(tag.name, children)?;
            }
            return Ok(false);
        }
        if html
            && (self.track_html || context != Context::Html || template)
            && opens_html_child(tag.name)
        {
            if self.html.select != 0
                && !named(tag.name, &["option", "optgroup", "script", "template"])
            {
                return Ok(true);
            }
            if self.templates == 0 && self.form.is_some() && tag.name.eq_ignore_ascii_case("form") {
                return Ok(true);
            }
            self.push_html(tag.name)?;
        }
        Ok(html)
    }
}

fn foreign_context(
    tag: &LiteralTag<'_>,
    context: Context,
    html: bool,
    math_text_exception: bool,
    check: &mut impl FnMut() -> Result<(), GrimoireCssError>,
) -> Result<Option<Context>, GrimoireCssError> {
    let math = !html && context != Context::Svg;
    let children = if tag.name.eq_ignore_ascii_case("svg")
        && (html || matches!(context, Context::Svg | Context::MathAnnotation))
    {
        Some(Context::Svg)
    } else if math_text_exception
        || (context != Context::Svg && tag.name.eq_ignore_ascii_case("math"))
    {
        Some(Context::Math)
    } else if context == Context::Svg
        && ["foreignObject", "desc", "title"]
            .iter()
            .any(|name| tag.name.eq_ignore_ascii_case(name))
    {
        Some(Context::ForeignHtmlIntegration)
    } else if math
        && ["mi", "mo", "mn", "ms", "mtext"]
            .iter()
            .any(|name| tag.name.eq_ignore_ascii_case(name))
    {
        Some(Context::MathText)
    } else if math && tag.name.eq_ignore_ascii_case("annotation-xml") {
        let html_encoding = if let Some(value) = first_attribute(tag.attributes, "encoding", check)?
        {
            matches_html_attribute_value(value.as_bytes(), b"text/html", check)?
                || matches_html_attribute_value(value.as_bytes(), b"application/xhtml+xml", check)?
        } else {
            false
        };
        Some(if html_encoding {
            Context::ForeignHtmlIntegration
        } else {
            Context::MathAnnotation
        })
    } else if !html {
        Some(if context == Context::Svg {
            Context::Svg
        } else {
            Context::Math
        })
    } else {
        None
    };
    Ok(children)
}

pub(in crate::core::parser) fn matches_html_attribute_value<E>(
    mut value: &[u8],
    expected: &[u8],
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<bool, E> {
    for expected in expected {
        let Some((&head, tail)) = value.split_first() else {
            return Ok(false);
        };
        let (actual, rest) = if head == b'&' {
            let Some(decoded) = encoding_reference(tail, check)? else {
                return Ok(false);
            };
            decoded
        } else {
            (head, tail)
        };
        if !actual.eq_ignore_ascii_case(expected) {
            return Ok(false);
        }
        value = rest;
    }
    Ok(value.is_empty())
}

fn encoding_reference<'a, E>(
    value: &'a [u8],
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<Option<(u8, &'a [u8])>, E> {
    let Some(numeric) = value.strip_prefix(b"#") else {
        // These are the named references that can contribute to either
        // supported MIME type.
        return Ok(value
            .strip_prefix(b"sol;")
            .map(|rest| (b'/', rest))
            .or_else(|| value.strip_prefix(b"plus;").map(|rest| (b'+', rest))));
    };
    let (radix, mut digits) = match numeric {
        [b'x' | b'X', digits @ ..] => (16u8, digits),
        _ => (10u8, numeric),
    };
    let start_len = digits.len();
    let mut code = 0u8;
    while let Some((&byte, tail)) = digits.split_first()
        && let Some(digit) = char::from(byte).to_digit(u32::from(radix))
    {
        let Some(next) = code
            .checked_mul(radix)
            .and_then(|code| code.checked_add(digit as u8))
        else {
            return Ok(None);
        };
        code = next;
        digits = tail;
        if (start_len - digits.len()).is_multiple_of(64 * 1024) {
            check()?;
        }
    }
    Ok((digits.len() != start_len).then(|| (code, digits.strip_prefix(b";").unwrap_or(digits))))
}

fn named(name: &str, choices: &[&str]) -> bool {
    choices
        .iter()
        .any(|choice| name.eq_ignore_ascii_case(choice))
}

fn html_scoped_end(name: &str) -> bool {
    named(
        name,
        &[
            "address",
            "article",
            "aside",
            "blockquote",
            "button",
            "center",
            "dd",
            "details",
            "dialog",
            "dir",
            "div",
            "dl",
            "dt",
            "fieldset",
            "figcaption",
            "figure",
            "footer",
            "form",
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "header",
            "hgroup",
            "listing",
            "main",
            "menu",
            "nav",
            "ol",
            "pre",
            "search",
            "section",
            "summary",
            "ul",
        ],
    )
}

fn html_formatting_end(name: &str) -> bool {
    // Formatting recovery may cross a special element. The ordinary
    // end-tag barrier applies only outside the formatting rule.
    named(
        name,
        &[
            "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong",
            "tt", "u",
        ],
    )
}

fn html_special(name: &str) -> bool {
    html_scoped_end(name)
        || named(
            name,
            &[
                "applet",
                "caption",
                "colgroup",
                "frameset",
                "iframe",
                "li",
                "marquee",
                "noembed",
                "noframes",
                "noscript",
                "object",
                "p",
                "plaintext",
                "script",
                "select",
                "style",
                "table",
                "tbody",
                "td",
                "template",
                "textarea",
                "tfoot",
                "th",
                "thead",
                "title",
                "tr",
                "xmp",
            ],
        )
}

fn opens_html_child(name: &str) -> bool {
    ![
        "area", "base", "basefont", "bgsound", "body", "br", "col", "embed", "head", "hr", "html",
        "img", "input", "keygen", "link", "meta", "param", "source", "track", "wbr",
    ]
    .iter()
    .any(|excluded| name.eq_ignore_ascii_case(excluded))
}

fn closes_html_paragraph(name: &str, quirks_mode: bool) -> bool {
    // In-body starts that close a p in button scope. The ordinary HTML
    // subtree still uses HTML tokenization when it has a different root.
    (!quirks_mode && name.eq_ignore_ascii_case("table"))
        || [
            "address",
            "article",
            "aside",
            "blockquote",
            "center",
            "dd",
            "details",
            "dialog",
            "dir",
            "div",
            "dl",
            "dt",
            "fieldset",
            "figcaption",
            "figure",
            "footer",
            "form",
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "header",
            "hgroup",
            "hr",
            "li",
            "listing",
            "main",
            "menu",
            "nav",
            "ol",
            "p",
            "plaintext",
            "pre",
            "search",
            "section",
            "summary",
            "ul",
            "xmp",
        ]
        .iter()
        .any(|tag| name.eq_ignore_ascii_case(tag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::cancellation::BuildCancellation;

    #[test]
    fn literal_attribute_semantics_check_cancellation_inside_long_values() {
        let source = format!("text&#{}47;html", "0".repeat(256 * 1024));
        let mut check = || Ok::<(), GrimoireCssError>(());
        assert!(matches_html_attribute_value(source.as_bytes(), b"text/html", &mut check).unwrap());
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
            matches_html_attribute_value(source.as_bytes(), b"text/html", &mut check),
            Err(GrimoireCssError::Cancelled)
        ));

        let source = format!("data-x=\"{}\" color=red", "x".repeat(256 * 1024));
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
            foreign_breakout("font", false, &source, &mut check),
            Err(GrimoireCssError::Cancelled)
        ));
    }
}
