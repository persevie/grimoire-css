//! Shared safety bounds for source capture and explicit spell parsing.
use super::GrimoireCssError;
type Span = (usize, usize);
pub(crate) const MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;
pub(super) const MAX_TOKEN_BYTES: usize = 64 * 1024;
pub(super) const MAX_NESTING: usize = 128;
pub(super) const MAX_SCROLL_DEPTH: usize = 64;

pub(super) fn check_source_bytes(bytes: usize) -> Result<(), GrimoireCssError> {
    if bytes > MAX_SOURCE_BYTES {
        return Err(exceeded("source bytes", MAX_SOURCE_BYTES, (0, 0)));
    }
    Ok(())
}

/// Run before any owned token or recursive CSS parser is constructed. This is
/// a resource guard, not another spell recognizer or malformed-value diagnostic.
pub(super) fn check_token_bytes(bytes: usize, span: Span) -> Result<(), GrimoireCssError> {
    if bytes > MAX_TOKEN_BYTES {
        return Err(exceeded("token bytes", MAX_TOKEN_BYTES, span));
    }
    Ok(())
}

pub(super) fn exceeded(resource: &'static str, limit: usize, span: Span) -> GrimoireCssError {
    GrimoireCssError::ResourceLimit {
        resource,
        limit,
        span,
        source_file: None,
    }
}

pub(super) struct Delimiters {
    closes: [char; MAX_NESTING],
    len: usize,
    limit: usize,
}

impl Delimiters {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            closes: ['\0'; MAX_NESTING],
            len: 0,
            limit,
        }
    }

    pub(super) fn reset(&mut self) {
        self.len = 0;
    }

    pub(super) fn push(&mut self, close: char, span: Span) -> Result<(), GrimoireCssError> {
        if self.len >= self.limit {
            return Err(exceeded("CSS nesting", self.limit, span));
        }
        self.closes[self.len] = close;
        self.len += 1;
        Ok(())
    }

    pub(super) fn pop(&mut self) -> Option<char> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        Some(self.closes[self.len])
    }

    pub(super) fn last(&self) -> Option<&char> {
        self.len.checked_sub(1).map(|index| &self.closes[index])
    }

    pub(super) fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub(super) fn len(&self) -> usize {
        self.len
    }
}
