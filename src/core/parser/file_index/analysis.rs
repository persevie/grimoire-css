//! Immutable tooling projection of the engine's admitted file contribution.
use super::*;
use crate::core::metadata_budget::{MetadataReservation, PROCESS_METADATA_BUDGET};
use std::{fmt, ops::Range};

/// Zero-based coordinates of an original UTF-8 source boundary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexedPosition {
    pub line: u32,
    pub byte_column: u32,
    pub utf16_column: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexedRange {
    pub start: IndexedPosition,
    pub end: IndexedPosition,
}

#[derive(Clone, Copy, Debug)]
pub struct IndexedOccurrence<'a> {
    pub token: &'a str,
    pub byte_span: (usize, usize),
    pub range: IndexedRange,
}

struct Group {
    span: (usize, usize),
    occurrences: Range<usize>,
}

/// A reusable query view. It retains spellings/positions, never the source payload.
pub struct IndexedSource {
    source: SourceFile,
    pub(super) contribution: Arc<FileContribution>,
    ordered: Vec<usize>,
    groups: Vec<Group>,
    // The admitted 64MiB source bound makes these byte offsets lossless in u32.
    positions: Vec<(u32, IndexedPosition)>,
    _metadata: MetadataReservation,
}

impl fmt::Debug for IndexedSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IndexedSource")
            .field("source", &self.source)
            .field("occurrences", &self.ordered.len())
            .field("groups", &self.groups.len())
            .finish()
    }
}

impl IndexedSource {
    /// Capture all query projections in one scan using the engine's file budget.
    pub fn capture(source: &Arc<SourceFile>, parser: &Parser) -> Result<Self, GrimoireCssError> {
        Self::capture_reusing(source, parser, None, None)
    }

    pub(super) fn capture_reusing(
        source: &Arc<SourceFile>,
        parser: &Parser,
        existing: Option<Arc<FileContribution>>,
        cancel: Option<&crate::core::cancellation::BuildCancellation>,
    ) -> Result<Self, GrimoireCssError> {
        let content = source.content().ok_or_else(|| {
            GrimoireCssError::InvalidInput("Indexed source requires captured text".into())
        })?;
        let mut extraction = match cancel {
            Some(cancel) => parser.extract_cancellable(content.as_str(), cancel),
            None => parser.extract(content.as_str()),
        }
        .map_err(|error| error.with_source(source.clone()))?;
        extraction.remove_broken_ambient(content.as_str(), parser.scroll_names());
        let occurrences = extraction.candidates().count();
        let group_count: usize = extraction.groups.iter().map(Vec::len).sum();
        let mut metadata = PROCESS_METADATA_BUDGET.reservation();
        let boundaries = occurrences
            .checked_add(group_count)
            .and_then(|count| count.checked_mul(2))
            .ok_or_else(|| metadata.overflow())?;
        let bytes = occurrences
            .checked_mul(size_of::<usize>())
            .and_then(|bytes| {
                group_count
                    .checked_mul(size_of::<Group>())
                    .and_then(|n| bytes.checked_add(n))
            })
            .and_then(|bytes| {
                boundaries
                    .checked_mul(size_of::<(u32, IndexedPosition)>())
                    .and_then(|n| bytes.checked_add(n))
            })
            .and_then(|bytes| bytes.checked_add(size_of::<Self>()))
            .ok_or_else(|| metadata.overflow())?;
        metadata.grow(bytes)?;
        let mut groups = Vec::with_capacity(group_count);
        let mut positions = Vec::with_capacity(boundaries);
        let mut next = 0;
        for group in extraction.groups.iter().flatten() {
            let end = next + group.tokens.len();
            groups.push(Group {
                span: group.value_span,
                occurrences: next..end,
            });
            next = end;
            positions.push((group.value_span.0 as u32, IndexedPosition::default()));
            positions.push((
                (group.value_span.0 + group.value_span.1) as u32,
                IndexedPosition::default(),
            ));
        }
        for (start, len) in extraction.candidates() {
            positions.push((start as u32, IndexedPosition::default()));
            positions.push(((start + len) as u32, IndexedPosition::default()));
        }
        positions.sort_unstable_by_key(|(byte, _)| *byte);
        positions.dedup_by_key(|(byte, _)| *byte);
        let mut previous = 0;
        let mut position = IndexedPosition::default();
        let mut unchecked_bytes = 0;
        for (boundary, value) in &mut positions {
            let boundary = *boundary as usize;
            for ch in content[previous..boundary].chars() {
                unchecked_bytes += ch.len_utf8();
                if unchecked_bytes >= 64 * 1024 {
                    if let Some(cancel) = cancel {
                        cancel.check()?;
                    }
                    unchecked_bytes = 0;
                }
                if ch == '\n' {
                    position.line += 1;
                    position.byte_column = 0;
                    position.utf16_column = 0;
                } else {
                    // Scanner's 64MiB source bound also bounds every coordinate to u32.
                    position.byte_column += ch.len_utf8() as u32;
                    position.utf16_column += ch.len_utf16() as u32;
                }
            }
            *value = position;
            previous = boundary;
        }
        let contribution = match existing {
            Some(contribution) => contribution,
            None => Arc::new(FileContribution::capture(
                source,
                extraction,
                parser,
                &PROCESS_INDEX_BUDGET,
                cancel,
            )?),
        };
        let mut ordered = Vec::with_capacity(occurrences);
        ordered.extend(0..occurrences);
        ordered.sort_unstable_by_key(|&index| contribution.occurrences[index].span);
        ordered.dedup_by_key(|index| contribution.occurrences[*index].span);
        Ok(Self {
            source: source.without_text(),
            contribution,
            ordered,
            groups,
            positions,
            _metadata: metadata,
        })
    }

    pub(crate) fn content_hash(&self) -> u64 {
        self.contribution.content_hash
    }

    pub fn source(&self) -> &SourceFile {
        &self.source
    }

    pub fn occurrences(&self) -> impl Iterator<Item = IndexedOccurrence<'_>> {
        self.ordered.iter().map(|&index| self.occurrence(index))
    }

    pub fn groups(&self) -> impl Iterator<Item = IndexedClassGroup<'_>> {
        self.groups.iter().map(|group| IndexedClassGroup {
            source: self,
            group,
        })
    }

    /// Query an original editor position without retaining or rereading disk text.
    pub fn token_at_utf16(&self, line: u32, column: u32) -> Option<IndexedOccurrence<'_>> {
        let cursor = (line, column);
        self.occurrences().find(|item| {
            (item.range.start.line, item.range.start.utf16_column) <= cursor
                && cursor < (item.range.end.line, item.range.end.utf16_column)
        })
    }

    fn occurrence(&self, index: usize) -> IndexedOccurrence<'_> {
        let occurrence = &self.contribution.occurrences[index];
        IndexedOccurrence {
            token: &occurrence.token,
            byte_span: occurrence.span,
            range: self.range(occurrence.span),
        }
    }

    fn range(&self, span: (usize, usize)) -> IndexedRange {
        let position = |byte| {
            self.positions[self
                .positions
                .binary_search_by_key(&(byte as u32), |(offset, _)| *offset)
                .expect("indexed boundary")]
            .1
        };
        IndexedRange {
            start: position(span.0),
            end: position(span.0 + span.1),
        }
    }
}

pub struct IndexedClassGroup<'a> {
    source: &'a IndexedSource,
    group: &'a Group,
}

impl<'a> IndexedClassGroup<'a> {
    pub fn byte_span(&self) -> (usize, usize) {
        self.group.span
    }
    pub fn range(&self) -> IndexedRange {
        self.source.range(self.group.span)
    }
    pub fn tokens(&self) -> impl Iterator<Item = IndexedOccurrence<'a>> {
        self.group
            .occurrences
            .clone()
            .map(|index| self.source.occurrence(index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_views_preserve_duplicates_groups_and_non_bmp_coordinates() {
        let source = Arc::new(
            SourceFile::new(
                None,
                "editor".into(),
                "🧙 <x class=\"color:red color:red café\">\r\n'color:blue'".into(),
            )
            .unwrap(),
        );
        let index = IndexedSource::capture(&source, &Parser::new()).unwrap();
        let rows: Vec<_> = index.occurrences().collect();
        assert_eq!(
            rows.iter().map(|item| item.token).collect::<Vec<_>>(),
            ["color:red", "color:red", "café", "color:blue"]
        );
        assert_eq!(rows[0].byte_span, (15, 9));
        assert_eq!(
            rows[0].range.start,
            IndexedPosition {
                line: 0,
                byte_column: 15,
                utf16_column: 13
            }
        );
        assert_eq!(rows[0].range.end.utf16_column, 22);
        assert_eq!(
            rows[3].range.start,
            IndexedPosition {
                line: 1,
                byte_column: 1,
                utf16_column: 1
            }
        );
        let groups: Vec<_> = index.groups().collect();
        assert_eq!(groups.len(), 1);
        assert_eq!(
            groups[0]
                .tokens()
                .map(|item| item.token)
                .collect::<Vec<_>>(),
            ["color:red", "color:red", "café"]
        );
        assert_eq!(index.token_at_utf16(0, 14).unwrap().token, "color:red");
        assert!(
            index.token_at_utf16(0, 22).is_none(),
            "exclusive token end is whitespace"
        );
        assert_eq!(index.token_at_utf16(1, 1).unwrap().token, "color:blue");
    }

    #[test]
    fn retained_query_view_releases_the_original_text_owner() {
        let source = Arc::new(
            SourceFile::new(
                None,
                "disk".into(),
                "<x className=\"width:1px plain\">".into(),
            )
            .unwrap(),
        );
        let text = Arc::downgrade(source.content().unwrap());
        let index = IndexedSource::capture(&source, &Parser::new()).unwrap();
        drop(source);
        assert!(
            text.upgrade().is_none(),
            "query view must not retain full disk text"
        );
        assert!(index.source().content().is_none());
        assert_eq!(index.groups().next().unwrap().tokens().count(), 2);
        assert_eq!(index.occurrences().next().unwrap().token, "width:1px");
    }
}
