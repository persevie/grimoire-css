use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::core::parser) struct HeaderEnd {
    pub(in crate::core::parser) angle: usize,
    pub(in crate::core::parser) self_closing: bool,
}

struct Attribute {
    name: Range<usize>,
    value: Range<usize>,
    quotes: Option<(usize, usize)>,
}

enum Item {
    Attribute(Attribute),
    End(HeaderEnd),
}

struct Attributes<'a> {
    bytes: &'a [u8],
    at: usize,
    next_check: usize,
}

impl<'a> Attributes<'a> {
    fn new(bytes: &'a [u8], at: usize) -> Self {
        Self {
            bytes,
            at,
            next_check: at,
        }
    }

    fn advance<E>(&mut self, check: &mut impl FnMut() -> Result<(), E>) -> Result<(), E> {
        if self.at >= self.next_check {
            check()?;
            self.next_check = self.at + 64 * 1024;
        }
        self.at += 1;
        Ok(())
    }

    fn take_while<E>(
        &mut self,
        test: impl Fn(u8) -> bool,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), E> {
        while self.bytes.get(self.at).is_some_and(|&byte| test(byte)) {
            self.advance(check)?;
        }
        Ok(())
    }

    fn next<E>(&mut self, check: &mut impl FnMut() -> Result<(), E>) -> Result<Option<Item>, E> {
        let self_closing = loop {
            self.take_while(|byte| byte.is_ascii_whitespace(), check)?;
            match self.bytes.get(self.at) {
                Some(b'/') => {
                    self.advance(check)?;
                    if self.bytes.get(self.at) == Some(&b'>') {
                        break true;
                    }
                }
                Some(b'>') => break false,
                None => return Ok(None),
                _ => return self.attribute(check).map(|item| item.map(Item::Attribute)),
            }
        };
        let angle = self.at;
        self.advance(check)?;
        Ok(Some(Item::End(HeaderEnd {
            angle,
            self_closing,
        })))
    }

    fn attribute<E>(
        &mut self,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Option<Attribute>, E> {
        let start = self.at;
        // Before-attribute-name accepts an unexpected '=' as part of the name.
        self.advance(check)?;
        self.take_while(
            |byte| !byte.is_ascii_whitespace() && !matches!(byte, b'/' | b'=' | b'>'),
            check,
        )?;
        let name = start..self.at;
        self.take_while(|byte| byte.is_ascii_whitespace(), check)?;
        if self.bytes.get(self.at) != Some(&b'=') {
            return Ok(Some(Attribute {
                name,
                value: self.at..self.at,
                quotes: None,
            }));
        }
        self.advance(check)?;
        self.take_while(|byte| byte.is_ascii_whitespace(), check)?;
        let start = self.at;
        if let Some(&quote @ (b'"' | b'\'')) = self.bytes.get(self.at) {
            self.advance(check)?;
            self.take_while(|byte| byte != quote, check)?;
            if self.at == self.bytes.len() {
                return Ok(None);
            }
            let close = self.at;
            self.advance(check)?;
            Ok(Some(Attribute {
                name,
                value: start + 1..close,
                quotes: Some((start, close)),
            }))
        } else {
            self.take_while(|byte| !byte.is_ascii_whitespace() && byte != b'>', check)?;
            Ok(Some(Attribute {
                name,
                value: start..self.at,
                quotes: None,
            }))
        }
    }
}

pub(in crate::core::parser) fn attributes_checked<E>(
    source: &str,
    check: impl FnMut() -> Result<(), E>,
) -> impl Iterator<Item = Result<(&str, &str), E>> {
    attribute_spans_checked(source, check)
        .map(|item| item.map(|(name, value)| (&source[name], &source[value])))
}

pub(in crate::core::parser) fn attribute_spans_checked<E>(
    source: &str,
    mut check: impl FnMut() -> Result<(), E>,
) -> impl Iterator<Item = Result<(Range<usize>, Range<usize>), E>> {
    let mut cursor = Attributes::new(source.as_bytes(), 0);
    std::iter::from_fn(move || match cursor.next(&mut check) {
        Ok(Some(Item::Attribute(attribute))) => Some(Ok((attribute.name, attribute.value))),
        Ok(Some(Item::End(_)) | None) => None,
        Err(error) => Some(Err(error)),
    })
}

/// Scan the bytes after the opening angle of a literal start or end tag.
pub(in crate::core::parser) fn header_quotes<E>(
    source: &str,
    mut check: impl FnMut() -> Result<(), E>,
    mut quote: impl FnMut(usize, usize) -> Result<(), E>,
) -> Result<Option<HeaderEnd>, E> {
    let bytes = source.as_bytes();
    let start = usize::from(bytes.first() == Some(&b'/'));
    if !bytes.get(start).is_some_and(u8::is_ascii_alphabetic) {
        return Ok(None);
    }
    let mut cursor = Attributes::new(bytes, start + 1);
    cursor.take_while(
        |byte| !byte.is_ascii_whitespace() && !matches!(byte, b'/' | b'>'),
        &mut check,
    )?;
    while let Some(item) = cursor.next(&mut check)? {
        match item {
            Item::End(end) => return Ok(Some(end)),
            Item::Attribute(Attribute {
                quotes: Some((open, close)),
                ..
            }) => quote(open, close)?,
            Item::Attribute(_) => {}
        }
    }
    Ok(None)
}
