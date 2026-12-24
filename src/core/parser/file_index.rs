//! Per-canonical-file contributions; no retained project source payload.
#[cfg(feature = "analyzer")]
mod analysis;
mod frameset;
mod stylesheet;
use super::{Parser, scanner::Extraction};
use crate::core::{
    GrimoireCssError, SourceFile, input_limits::exceeded, source_file::CapturedSourceVersion,
};
#[cfg(feature = "analyzer")]
pub use analysis::{
    IndexedClassGroup, IndexedOccurrence, IndexedPosition, IndexedRange, IndexedSource,
};
use once_cell::sync::Lazy;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use stylesheet::page_facts;

struct IndexBudget {
    files: AtomicUsize,
    occurrences: AtomicUsize,
    max_files: usize,
    max_occurrences: usize,
}

impl IndexBudget {
    fn new(max_files: usize, max_occurrences: usize) -> Self {
        Self {
            files: AtomicUsize::new(0),
            occurrences: AtomicUsize::new(0),
            max_files,
            max_occurrences,
        }
    }

    fn reserve(self: &Arc<Self>, count: usize) -> Result<IndexReservation, GrimoireCssError> {
        self.files
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(1).filter(|&next| next <= self.max_files)
            })
            .map_err(|_| exceeded("indexed files", self.max_files, (0, 0)))?;
        if self
            .occurrences
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(count)
                    .filter(|&next| next <= self.max_occurrences)
            })
            .is_err()
        {
            self.files.fetch_sub(1, Ordering::AcqRel);
            return Err(exceeded(
                "indexed occurrences",
                self.max_occurrences,
                (0, 0),
            ));
        }
        Ok(IndexReservation {
            budget: self.clone(),
            count,
        })
    }
}

struct IndexReservation {
    budget: Arc<IndexBudget>,
    count: usize,
}

impl Drop for IndexReservation {
    fn drop(&mut self) {
        self.budget.files.fetch_sub(1, Ordering::AcqRel);
        self.budget
            .occurrences
            .fetch_sub(self.count, Ordering::AcqRel);
    }
}

static PROCESS_INDEX_BUDGET: Lazy<Arc<IndexBudget>> =
    Lazy::new(|| Arc::new(IndexBudget::new(10_000, 1_000_000)));

pub(crate) struct Occurrence {
    pub token: Arc<str>,
    pub span: (usize, usize),
    pub priority: u8,
}

/// A spell after another spell in the same class attribute that sets the same property in the same
/// area and state: `span` is the later spell, `first` the earlier one. When `first` is the same
/// text as the span, the token repeats.
pub(crate) struct OverrideSpan {
    pub span: (usize, usize),
    /// The earlier token with the same text or the same `spell_key`.
    pub first: (usize, usize),
}

pub(crate) struct FileContribution {
    version: CapturedSourceVersion,
    /// In-process fingerprint; never sufficient proof of content equality.
    pub content_hash: u64,
    pub occurrences: Vec<Occurrence>,
    /// Spells that override another spell of the same element.
    pub overrides: Vec<OverrideSpan>,
    /// Literal stylesheet links in the captured bytes, used for HTML inputs.
    pub stylesheet_hrefs: Vec<Box<str>>,
    /// Misplaced classes in the captured bytes, used for HTML inputs.
    pub misplaced_classes: Vec<(usize, ClassPlacement)>,
    /// Tokens outside a class attribute that do not build, and spells followed by parts of their
    /// value or split across class tokens: the span and the warning.
    pub ignored: Vec<((usize, usize), Box<str>)>,
    _reservation: IndexReservation,
    first_occurrences: Vec<usize>,
    _first_metadata: crate::core::metadata_budget::MetadataReservation,
}

pub(crate) enum ClassPlacement {
    InsideAttribute(Box<str>),
    AfterQuote(usize),
}

/// The key of a spell: its prefix `area__{clause}` and its property. Two spells with the same key set the
/// same property in the same area and state. A class such as `md:flex` has no key.
fn spell_key(token: &str) -> Option<(&str, &str)> {
    let (component, target) = crate::core::spell::Spell::candidate_component(token)?;
    let target = target?;
    if component.is_empty() || !crate::core::spell::Spell::is_known_property(component) {
        return None;
    }
    let prefix_len = token.len() - target.len() - 1 - component.len();
    Some((&token[..prefix_len], component))
}

/// The `spell_key` of each class-group token, in the order of `extraction.groups` flattened.
/// `overrides` and `split_spells` both need it; the key depends only on the token text.
fn group_spell_keys<'a>(
    content: &'a str,
    extraction: &Extraction,
) -> Vec<Option<(&'a str, &'a str)>> {
    extraction
        .groups
        .iter()
        .flatten()
        .flat_map(|group| group.tokens.iter())
        .map(|&(start, len)| spell_key(&content[start..start + len]))
        .collect()
}

/// The keys of the declarations after the first one in `color:navy;opacity:0.8`.
fn later_declaration_keys<'a>(
    token: &'a str,
    prefix: &'a str,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    let target = token
        .split_at(prefix.len())
        .1
        .split_once(':')
        .map_or("", |(_, target)| target);
    crate::core::spell::Spell::declarations(target)
        .into_iter()
        .skip(1)
        .filter_map(move |declaration| {
            let (property, _) = declaration.split_once(':')?;
            Some((prefix, property))
        })
}

/// Detect repeated tokens and conflicting properties within one class attribute.
/// Compare declarations across groups only. Repeated properties within one
/// group can supply CSS fallbacks.
fn overrides<'a>(
    content: &'a str,
    extraction: &Extraction,
    keys: &[Option<(&'a str, &'a str)>],
) -> Vec<OverrideSpan> {
    let mut found = Vec::new();
    let mut keys = keys.iter();
    // Reuse table capacity across attributes without sharing their entries.
    let mut tokens: HashSet<&str> = HashSet::new();
    let mut seen: HashMap<(&str, &str), (usize, usize)> = HashMap::new();
    for group in extraction.groups.iter().flatten() {
        tokens.clear();
        seen.clear();
        for &(start, len) in &group.tokens {
            let span = (start, len);
            let token = &content[start..start + len];
            let key = *keys.next().expect("one key per group token");
            if !tokens.insert(token) {
                found.push(OverrideSpan { span, first: span });
                continue;
            }
            let Some(key) = key else {
                continue;
            };
            if !token.contains(';') {
                match seen.get(&key) {
                    Some(&first) => found.push(OverrideSpan { span, first }),
                    None => {
                        seen.insert(key, span);
                    }
                }
                continue;
            }
            let keys: Vec<_> = std::iter::once(key)
                .chain(later_declaration_keys(token, key.0))
                .collect();
            if let Some(&first) = keys.iter().find_map(|key| seen.get(key)) {
                found.push(OverrideSpan { span, first });
            }
            for key in keys {
                seen.entry(key).or_insert(span);
            }
        }
    }
    found
}

/// A token without `:` that starts like a CSS value: a digit, `#`, or `-`, `+`, `.` before a digit.
/// Words such as `solid` are not checked: they are also ordinary class names.
fn looks_like_value_part(token: &str) -> bool {
    let bytes = token.as_bytes();
    !token.contains(':')
        && match bytes.first() {
            Some(b'0'..=b'9' | b'#') => true,
            Some(b'-' | b'+' | b'.') => bytes.get(1).is_some_and(u8::is_ascii_digit),
            _ => false,
        }
}

/// Diagnose literal whitespace in a selector clause or a value.
fn split_spells(
    content: &str,
    extraction: &Extraction,
    keys: &[Option<(&str, &str)>],
) -> Vec<((usize, usize), Box<str>)> {
    let mut found = Vec::new();
    let mut keys = keys.iter();
    for group in extraction.groups.iter().flatten() {
        let mut tokens = group.tokens.iter().zip(keys.by_ref()).peekable();
        while let Some((&(start, len), key)) = tokens.next() {
            if found.len() == MAX_IGNORED_PER_SOURCE {
                return found;
            }
            let spell = &content[start..start + len];
            if key.is_none() {
                if let Some(&(&(tail_start, tail_len), _)) = tokens.peek()
                    && let Some(corrected) = crate::core::spell::Spell::split_selector_correction(
                        spell,
                        &content[tail_start..tail_start + tail_len],
                    )
                {
                    found.push((
                        (start, tail_start + tail_len - start),
                        format!(
                            "A space inside the selector splits this spell into two classes. Use _ for a selector space. Correct: {corrected}"
                        )
                        .into(),
                    ));
                    tokens.next();
                }
                continue;
            }
            let mut parts = Vec::new();
            while let Some(&(&(part_start, part_len), _)) = tokens.peek() {
                let part = &content[part_start..part_start + part_len];
                if !looks_like_value_part(part) {
                    break;
                }
                parts.push(part);
                tokens.next();
            }
            if !parts.is_empty() {
                found.push((
                    (start, len),
                    format!(
                        "'{}' after '{spell}' looks like a part of its value: a space separates spells. Write {spell}_{}",
                        parts.join(" "),
                        parts.join("_")
                    )
                    .into(),
                ));
            }
        }
    }
    found
}

/// The warnings of one source: a file with more of them is not a source of spells.
pub(crate) const MAX_IGNORED_PER_SOURCE: usize = 16;

impl FileContribution {
    pub(crate) fn from_source(
        source: &Arc<SourceFile>,
        parser: &Parser,
    ) -> Result<Arc<Self>, GrimoireCssError> {
        let extraction = parser
            .extract(source.content().expect("candidate index input").as_str())
            .map_err(|error| error.with_source(source.clone()))?;
        Ok(Arc::new(Self::capture(
            source,
            extraction,
            parser,
            &PROCESS_INDEX_BUDGET,
            None,
        )?))
    }

    pub(crate) fn from_source_cancellable(
        source: &Arc<SourceFile>,
        parser: &Parser,
        cancel: &crate::core::cancellation::BuildCancellation,
    ) -> Result<Arc<Self>, GrimoireCssError> {
        let extraction = parser
            .extract_cancellable(
                source.content().expect("candidate index input").as_str(),
                cancel,
            )
            .map_err(|error| error.with_source(source.clone()))?;
        Ok(Arc::new(Self::capture(
            source,
            extraction,
            parser,
            &PROCESS_INDEX_BUDGET,
            Some(cancel),
        )?))
    }

    pub(crate) fn matches_ordered_tokens<'a>(
        &self,
        mut expected: impl Iterator<Item = &'a str>,
    ) -> bool {
        let mut seen = HashSet::new();
        for occurrence in &self.occurrences {
            if seen.insert(occurrence.token.as_ref())
                && expected.next() != Some(occurrence.token.as_ref())
            {
                return false;
            }
        }
        expected.next().is_none()
    }

    fn capture(
        source: &Arc<SourceFile>,
        extraction: Extraction,
        parser: &Parser,
        budget: &Arc<IndexBudget>,
        cancel: Option<&crate::core::cancellation::BuildCancellation>,
    ) -> Result<Self, GrimoireCssError> {
        let reservation = budget
            .reserve(extraction.candidates().count())
            .map_err(|error| error.with_source(source.clone()))?;
        Self::capture_reserved(source, extraction, parser, reservation, cancel)
    }

    fn capture_reserved(
        source: &Arc<SourceFile>,
        extraction: Extraction,
        parser: &Parser,
        reservation: IndexReservation,
        cancel: Option<&crate::core::cancellation::BuildCancellation>,
    ) -> Result<Self, GrimoireCssError> {
        let content = source.content().expect("captured index input").as_str();
        // The table of tokens visits each occurrence anyway, so a token outside a class is checked once here.
        struct UniqueToken {
            token: Arc<str>,
            first: Option<usize>,
            problem_outside_class: Option<Option<String>>,
        }
        let mut tokens = HashMap::<&str, UniqueToken>::new();
        let mut occurrences = Vec::with_capacity(extraction.candidates().count());
        // Show the repair before generic warnings about the separate fragments.
        let keys = group_spell_keys(content, &extraction);
        let mut ignored = split_spells(content, &extraction, &keys);
        for (priority, span) in extraction.prioritized_candidates() {
            let raw = &content[span.0..span.0 + span.1];
            let unique = tokens.entry(raw).or_insert_with(|| UniqueToken {
                token: Arc::from(raw),
                first: None,
                problem_outside_class: None,
            });
            if priority == 2 {
                let problem = unique.problem_outside_class.get_or_insert_with(|| {
                    super::scanner::problem_of_ambient_token(raw, parser.scroll_names())
                });
                if let Some(message) = problem {
                    if ignored.len() < MAX_IGNORED_PER_SOURCE {
                        ignored.push((span, message.as_str().into()));
                    }
                    continue;
                }
            }
            unique.first.get_or_insert(occurrences.len());
            occurrences.push(Occurrence {
                token: unique.token.clone(),
                span,
                priority,
            });
        }
        let mut first_metadata =
            crate::core::metadata_budget::PROCESS_METADATA_BUDGET.reservation();
        let index_bytes = tokens
            .len()
            .checked_mul(std::mem::size_of::<usize>())
            .and_then(|bytes| {
                bytes.checked_add(
                    std::mem::size_of::<Vec<usize>>()
                        + std::mem::size_of::<crate::core::metadata_budget::MetadataReservation>(),
                )
            })
            .ok_or_else(|| first_metadata.overflow())?;
        first_metadata.grow(index_bytes)?;
        // Explicit capacity also avoids collect's minimum-capacity spare bytes.
        let mut first_occurrences = Vec::with_capacity(tokens.len());
        first_occurrences.extend(tokens.into_values().filter_map(|unique| unique.first));
        first_occurrences.sort_unstable();
        let overrides = overrides(content, &extraction, &keys);
        // A captured version can be shared by HTML and non-HTML aliases. Only
        // the page report classifies the path; the cached facts describe bytes.
        // Ambient occurrences are the final group and retain source order.
        let ambient = &occurrences[occurrences.partition_point(|entry| entry.priority < 2)..];
        let facts = page_facts(content, ambient, || {
            cancel.map_or(Ok(()), |cancel| cancel.check())
        })
        .map_err(|error| error.with_source(source.clone()))?;
        let (stylesheet_hrefs, misplaced_classes) = (facts.hrefs, facts.misplaced_classes);
        first_metadata.grow(
            overrides
                .iter()
                .map(|_| size_of::<OverrideSpan>())
                .chain(
                    ignored.iter().map(|(_, message)| {
                        size_of::<((usize, usize), Box<str>)>() + message.len()
                    }),
                )
                .chain(
                    stylesheet_hrefs
                        .iter()
                        .map(|h| size_of::<Box<str>>() + h.len()),
                )
                .chain(misplaced_classes.iter().map(|(_, placement)| {
                    size_of::<(usize, ClassPlacement)>()
                        + match placement {
                            ClassPlacement::InsideAttribute(name) => name.len(),
                            ClassPlacement::AfterQuote(_) => 0,
                        }
                }))
                .sum(),
        )?;
        Ok(Self {
            first_occurrences,
            _first_metadata: first_metadata,
            overrides,
            stylesheet_hrefs,
            misplaced_classes,
            ignored,
            version: source
                .captured_version()
                .expect("captured contribution identity")
                .clone(),
            content_hash: crate::core::source_store::content_hash(content),
            occurrences,
            _reservation: reservation,
        })
    }

    pub(crate) fn unique_occurrences(&self) -> impl Iterator<Item = &Occurrence> {
        self.first_occurrences
            .iter()
            .map(|&index| &self.occurrences[index])
    }

    /// Source rank is supplied by the caller; priority/offset order is per file.
    pub(crate) fn classes(&self, seen: &mut HashSet<String>) -> Vec<(String, (usize, usize))> {
        let mut classes = Vec::new();
        debug_assert!(
            self.occurrences
                .windows(2)
                .all(|pair| pair[0].priority <= pair[1].priority)
        );
        for occurrence in &self.occurrences {
            if !seen.contains(occurrence.token.as_ref()) {
                seen.insert(occurrence.token.to_string());
                classes.push((occurrence.token.to_string(), occurrence.span));
            }
        }
        classes
    }

    pub(crate) fn collect_classes_for_build(
        &self,
        classes: &mut Vec<(String, (usize, usize))>,
        seen: &mut HashSet<String>,
        mut accept_ambient: impl FnMut(&str, (usize, usize)) -> Result<bool, GrimoireCssError>,
    ) -> Result<(), GrimoireCssError> {
        for occurrence in self.unique_occurrences() {
            let raw = occurrence.token.as_ref();
            if !seen.contains(raw)
                && (occurrence.priority != 2 || accept_ambient(raw, occurrence.span)?)
            {
                seen.insert(raw.to_owned());
                classes.push((raw.to_owned(), occurrence.span));
            }
        }
        Ok(())
    }
}

pub(crate) struct FileIndex {
    entries: HashMap<CapturedSourceVersion, Arc<FileContribution>>,
    budget: Arc<IndexBudget>,
    registry: Option<Arc<HashSet<String>>>,
    #[cfg(feature = "analyzer")]
    queries: HashMap<CapturedSourceVersion, Arc<IndexedSource>>,
}

impl FileIndex {
    pub(crate) fn reset(&mut self) {
        self.entries.clear();
        self.registry = None;
        #[cfg(feature = "analyzer")]
        self.queries.clear();
    }

    pub(crate) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            budget: PROCESS_INDEX_BUDGET.clone(),
            registry: None,
            #[cfg(feature = "analyzer")]
            queries: HashMap::new(),
        }
    }

    /// Share admitted immutable entries; recognition still validates the registry.
    pub(crate) fn fork(&self) -> Self {
        Self {
            entries: self.entries.clone(),
            budget: self.budget.clone(),
            registry: self.registry.clone(),
            #[cfg(feature = "analyzer")]
            queries: self.queries.clone(),
        }
    }

    /// Caller keeps one immutable config/registry owner across this prepared capture.
    /// Source identity must match even if bytes or path happen to be equal.
    pub(crate) fn adopt_prepared(
        &mut self,
        source: &SourceFile,
        contribution: Arc<FileContribution>,
    ) -> bool {
        if source.captured_version() != Some(&contribution.version) {
            return false;
        }
        // Without project extraction there is no registry owner to extend yet.
        if self.registry.is_some() {
            self.entries
                .insert(contribution.version.clone(), contribution);
        }
        true
    }

    #[cfg(feature = "analyzer")]
    pub(crate) fn indexed_source(
        &mut self,
        source: &Arc<SourceFile>,
        parser: &Parser,
        cancel: &crate::core::cancellation::BuildCancellation,
    ) -> Result<(Arc<IndexedSource>, bool), GrimoireCssError> {
        let registry = parser.registry_names();
        if !self
            .registry
            .as_ref()
            .is_some_and(|previous| previous.as_ref() == registry.as_ref())
        {
            self.reset();
            self.registry = Some(registry.clone());
        }
        let version = source.captured_version().ok_or_else(|| {
            GrimoireCssError::InvalidInput("Query requires a captured source".into())
        })?;
        if let Some(view) = self.queries.get(version) {
            return Ok((view.clone(), false));
        }
        let view = Arc::new(IndexedSource::capture_reusing(
            source,
            parser,
            self.entries.get(version).cloned(),
            Some(cancel),
        )?);
        self.entries
            .insert(version.clone(), view.contribution.clone());
        self.queries.insert(version.clone(), view.clone());
        Ok((view, true))
    }

    #[cfg(feature = "analyzer")]
    pub(crate) fn retain_queries(&mut self, views: &[Arc<IndexedSource>]) {
        let versions: HashSet<_> = views
            .iter()
            .filter_map(|view| view.source().captured_version())
            .collect();
        self.queries.retain(|version, _| versions.contains(version));
        self.entries.retain(|version, _| versions.contains(version));
    }

    #[cfg(test)]
    pub(crate) fn contribution(
        &mut self,
        source: &Arc<SourceFile>,
        parser: &Parser,
    ) -> Result<Arc<FileContribution>, GrimoireCssError> {
        self.use_registry(parser);
        let scan = self.scan(source, parser, None)?;
        self.admit(source, scan, parser, None)
    }

    pub(crate) fn contribution_cancellable(
        &mut self,
        source: &Arc<SourceFile>,
        parser: &Parser,
        cancel: &crate::core::cancellation::BuildCancellation,
    ) -> Result<Arc<FileContribution>, GrimoireCssError> {
        cancel.check()?;
        self.use_registry(parser);
        let scan = self.scan(source, parser, Some(cancel))?;
        self.admit(source, scan, parser, Some(cancel))
    }

    /// Selects the registry that identifies extraction; a different registry clears the index.
    /// Call before `scan`, because `scan` cannot change the index.
    pub(crate) fn use_registry(&mut self, parser: &Parser) {
        let registry = parser.registry_names();
        let same_registry = self.registry.as_ref().is_some_and(|previous| {
            Arc::ptr_eq(previous, registry) || previous.as_ref() == registry.as_ref()
        });
        if !same_registry {
            self.reset();
            self.registry = Some(registry.clone());
        }
    }

    /// Returns the indexed contribution of the captured version, or scans the captured text.
    /// Takes `&self`, so several threads can scan different files against one index.
    /// The result enters the index only through `admit`.
    pub(crate) fn scan(
        &self,
        source: &Arc<SourceFile>,
        parser: &Parser,
        cancel: Option<&crate::core::cancellation::BuildCancellation>,
    ) -> Result<Scan, GrimoireCssError> {
        debug_assert!(
            self.registry.as_ref().is_some_and(|registry| {
                let current = parser.registry_names();
                Arc::ptr_eq(registry, current) || registry.as_ref() == current.as_ref()
            }),
            "use_registry selects the scan registry"
        );
        if let Some(cancel) = cancel {
            cancel.check()?;
        }
        // The captured allocation and registry names identify extraction.
        // Store-local integers or content hashes cannot authorize a hit.
        let changed = || GrimoireCssError::SourceChanged {
            path: source
                .path()
                .unwrap_or_else(|| std::path::Path::new(source.name()))
                .to_owned(),
        };
        let version = source.captured_version().ok_or_else(changed)?;
        if let Some(entry) = self.entries.get(version) {
            return Ok(Scan::Ready(entry.clone()));
        }
        let content = source.content().ok_or_else(changed)?;
        let extraction = match cancel {
            Some(cancel) => parser.extract_cancellable(content.as_str(), cancel),
            None => parser.extract(content.as_str()),
        }
        .map_err(|error| error.with_source(source.clone()))?;
        let Ok(reservation) = self.budget.reserve(extraction.candidates().count()) else {
            return Ok(Scan::OverBudget(PendingScan(extraction)));
        };
        Ok(Scan::Ready(Arc::new(FileContribution::capture_reserved(
            source,
            extraction,
            parser,
            reservation,
            cancel,
        )?)))
    }

    /// Puts a `scan` result of this captured source into the index and returns its contribution.
    pub(crate) fn admit(
        &mut self,
        source: &Arc<SourceFile>,
        scan: Scan,
        parser: &Parser,
        cancel: Option<&crate::core::cancellation::BuildCancellation>,
    ) -> Result<Arc<FileContribution>, GrimoireCssError> {
        let entry = match scan {
            Scan::Ready(entry) => entry,
            Scan::OverBudget(PendingScan(extraction)) => {
                // Cache-only entries may yield to a new snapshot; live owners
                // keep their charges even after this cache drops its reference.
                self.entries.retain(|_, entry| Arc::strong_count(entry) > 1);
                let reservation = self
                    .budget
                    .reserve(extraction.candidates().count())
                    .map_err(|error| error.with_source(source.clone()))?;
                Arc::new(FileContribution::capture_reserved(
                    source,
                    extraction,
                    parser,
                    reservation,
                    cancel,
                )?)
            }
        };
        if !self.adopt_prepared(source, entry.clone()) {
            return Err(GrimoireCssError::RuntimeError(
                "Scanned contribution belongs to another capture".into(),
            ));
        }
        Ok(entry)
    }
}

/// The result of `FileIndex::scan` for one captured source.
pub(crate) enum Scan {
    /// The indexed contribution, or a new one that holds its index-budget charge.
    Ready(Arc<FileContribution>),
    /// The process index budget is full. `FileIndex::admit` may free cache-only entries for it.
    OverBudget(PendingScan),
}

/// A complete extraction that waits for an index-budget charge.
pub(crate) struct PendingScan(Extraction);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::source_store::{SourceRole, SourceStore};

    #[cfg(feature = "analyzer")]
    #[test]
    fn engine_and_tooling_queries_share_the_captured_contribution() {
        let source = Arc::new(
            SourceFile::new(None, "query".into(), "\"color:red color:red\"".into()).unwrap(),
        );
        let parser = Parser::new();
        let cancel = crate::core::cancellation::BuildCancellation::default();
        let mut index = FileIndex::new();
        let (view, fresh) = index.indexed_source(&source, &parser, &cancel).unwrap();
        assert!(fresh);
        let released = Arc::new(source.without_text());
        drop(source);
        let build = index.contribution(&released, &parser).unwrap();
        assert!(Arc::ptr_eq(&build, &view.contribution));
        let (again, fresh) = index.indexed_source(&released, &parser, &cancel).unwrap();
        assert!(!fresh);
        assert!(Arc::ptr_eq(&view, &again));
        assert_eq!(again.occurrences().count(), 2);
    }

    #[test]
    fn overrides_and_value_parts_are_found_per_class_attribute() {
        let text = "<p class=\"color:red color:blue md__x color:blue\">a</p>\
                    <p class=\"color:red 12px gap:1px gap:2px\">b</p>";
        let source = Arc::new(SourceFile::new(None, "groups".into(), text.into()).unwrap());
        let contribution = FileContribution::from_source(&source, &Parser::new()).unwrap();
        let at =
            |needle: &str, from: usize| (text[from..].find(needle).unwrap() + from, needle.len());
        let second = text.find("</p>").unwrap();
        let overrides: Vec<_> = contribution
            .overrides
            .iter()
            .map(|entry| (entry.span, entry.first))
            .collect();
        assert_eq!(
            overrides,
            [
                // Same property in one attribute.
                (at("color:blue", 0), at("color:red", 0)),
                // Same text in one attribute.
                (
                    (text[..second].rfind("color:blue").unwrap(), 10),
                    (text[..second].rfind("color:blue").unwrap(), 10)
                ),
                (at("gap:2px", second), at("gap:1px", second)),
            ]
        );
        let ignored: Vec<_> = contribution
            .ignored
            .iter()
            .map(|(span, message)| (*span, message.contains("'12px' after 'color:red'")))
            .collect();
        assert_eq!(ignored, [(at("color:red", second), true)]);
    }

    #[test]
    fn unique_rule_visits_preserve_first_spans_and_all_occurrence_charges() {
        let source = Arc::new(
            SourceFile::new(
                None,
                "duplicates".into(),
                "\"color:red color:red height:2px\"".into(),
            )
            .unwrap(),
        );
        let contribution = FileContribution::from_source(&source, &Parser::new()).unwrap();
        assert_eq!(contribution.occurrences.len(), 3);
        let visits: Vec<_> = contribution
            .unique_occurrences()
            .map(|o| (o.token.as_ref(), o.span))
            .collect();
        assert_eq!(visits, [("color:red", (1, 9)), ("height:2px", (21, 10))]);
        assert_eq!(
            contribution._reservation.count, 3,
            "duplicate occurrences still consume the full limit"
        );
    }

    #[test]
    fn prepared_adoption_rejects_different_capture_even_with_equal_text() {
        let a = Arc::new(SourceFile::new(None, "same".into(), "\"color:red\"".into()).unwrap());
        let b = Arc::new(SourceFile::new(None, "same".into(), "\"color:red\"".into()).unwrap());
        let parser = Parser::new();
        let mut index = FileIndex::new();
        let original = index.contribution(&a, &parser).unwrap();
        assert!(!index.adopt_prepared(&b, original.clone()));
        assert!(
            index
                .contribution(&Arc::new(b.without_text()), &parser)
                .is_err()
        );
        assert!(index.adopt_prepared(&a, original.clone()));
        assert!(Arc::ptr_eq(
            &original,
            &index
                .contribution(&Arc::new(a.without_text()), &parser)
                .unwrap()
        ));
    }

    #[test]
    fn cancelled_extraction_does_not_return_a_partial_contribution() {
        let source = Arc::new(
            SourceFile::new(None, "memory:cancel".into(), "\"color:red \"".repeat(20000)).unwrap(),
        );
        let cancel = crate::core::cancellation::BuildCancellation::default();
        cancel.cancel();
        assert!(matches!(
            FileContribution::from_source_cancellable(&source, &Parser::new(), &cancel),
            Err(GrimoireCssError::Cancelled)
        ));
        let contribution = FileContribution::from_source_cancellable(
            &source,
            &Parser::new(),
            &crate::core::cancellation::BuildCancellation::default(),
        )
        .unwrap();
        assert_eq!(contribution.occurrences.len(), 20000);
        assert_eq!(contribution.occurrences[0].token.as_ref(), "color:red");
        assert_eq!(contribution.occurrences.last().unwrap().span, (239989, 9));
    }

    #[test]
    fn canonical_contribution_preserves_priority_spans_and_shares_spellings() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("input.html");
        let text = "🧙 'color:green' <p class='color:red color:red' className='color:blue'>";
        std::fs::write(&path, text).unwrap();
        let store = SourceStore::new(root.path());
        let (_, source) = store.capture(&path, SourceRole::Project).unwrap();
        let mut index = FileIndex::new();
        let contribution = index.contribution(&source, &Parser::new()).unwrap();
        let actual: Vec<_> = contribution
            .occurrences
            .iter()
            .map(|o| (o.token.as_ref(), o.priority, o.span))
            .collect();
        assert_eq!(
            actual,
            [
                ("color:blue", 0, (text.find("color:blue").unwrap(), 10)),
                ("color:red", 1, (text.find("color:red").unwrap(), 9)),
                ("color:red", 1, (text.rfind("color:red").unwrap(), 9)),
                ("color:green", 2, (text.find("color:green").unwrap(), 11)),
            ]
        );
        assert!(Arc::ptr_eq(
            &contribution.occurrences[1].token,
            &contribution.occurrences[2].token
        ));
        store
            .release_project_text(&source, contribution.content_hash)
            .unwrap();
        drop(source);
        let (_, released) = store.capture(&path, SourceRole::Project).unwrap();
        assert!(released.content().is_none());
        assert!(Arc::ptr_eq(
            &contribution,
            &index.contribution(&released, &Parser::new()).unwrap()
        ));
        let second = root.path().join("same.html");
        std::fs::write(&second, text).unwrap();
        let (_, other) = store.capture(&second, SourceRole::Project).unwrap();
        let other = index.contribution(&other, &Parser::new()).unwrap();
        assert_eq!(contribution.content_hash, other.content_hash);
        assert!(
            !Arc::ptr_eq(&contribution, &other),
            "equal fingerprints must not merge distinct sources"
        );
    }

    #[test]
    fn actual_index_admits_before_growth_and_retained_contributions_hold_quota() {
        let root = tempfile::tempdir().unwrap();
        let store = SourceStore::new(root.path());
        let mut captures = Vec::new();
        for (name, text) in [
            ("a", "\"color:red color:blue\""),
            ("b", "\"width:1px height:2px\""),
            ("c", "\"color:green\""),
        ] {
            let path = root.path().join(name);
            std::fs::write(&path, text).unwrap();
            captures.push(store.capture(&path, SourceRole::Project).unwrap());
        }
        let budget = Arc::new(IndexBudget::new(2, 3));
        let mut index = FileIndex {
            entries: HashMap::new(),
            budget: budget.clone(),
            registry: None,
            #[cfg(feature = "analyzer")]
            queries: HashMap::new(),
        };
        let first = index.contribution(&captures[0].1, &Parser::new()).unwrap();
        assert!(matches!(
            index.contribution(&captures[1].1, &Parser::new()),
            Err(GrimoireCssError::ResourceLimit {
                resource: "indexed occurrences",
                limit: 3,
                ..
            })
        ));
        assert_eq!(index.entries.len(), 1);
        let third = index.contribution(&captures[2].1, &Parser::new()).unwrap();
        assert!(matches!(
            index.contribution(&captures[1].1, &Parser::new()),
            Err(GrimoireCssError::ResourceLimit {
                resource: "indexed files",
                limit: 2,
                ..
            })
        ));
        drop(index);
        assert!(
            budget.reserve(0).is_err(),
            "retained contributions own both file slots"
        );
        drop(third);
        assert!(
            budget.reserve(2).is_err(),
            "failed admission must not refund the surviving occurrences"
        );
        drop(first);
        drop(budget.reserve(3).unwrap());
    }

    fn registry(names: &[(&str, &str)]) -> Parser {
        let scrolls = names
            .iter()
            .map(|(name, body)| {
                (
                    name.to_string(),
                    crate::core::ScrollDefinition {
                        spells: vec![body.to_string()],
                        spells_by_args: None,
                        declared_property: false,
                    },
                )
            })
            .collect();
        Parser::new().with_scrolls(&Some(scrolls))
    }

    #[test]
    fn independent_captures_never_hit_by_local_id_path_or_equal_content_hash() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("input.html");
        std::fs::write(&path, "\"color:red\"").unwrap();
        let first_store = SourceStore::new(root.path());
        let second_store = SourceStore::new(root.path());
        let (first_id, first_source) = first_store.capture(&path, SourceRole::Project).unwrap();
        let (second_id, second_source) = second_store.capture(&path, SourceRole::Project).unwrap();
        assert_eq!(first_id, second_id, "local ids alone cannot prove reuse");
        let mut index = FileIndex::new();
        let parser = Parser::new();
        let first = index.contribution(&first_source, &parser).unwrap();
        let cloned = Arc::new(first_source.as_ref().clone());
        assert!(Arc::ptr_eq(
            &first,
            &index.contribution(&cloned, &parser).unwrap()
        ));
        let second = index.contribution(&second_source, &parser).unwrap();
        assert_eq!(first.content_hash, second.content_hash);
        assert!(
            !Arc::ptr_eq(&first, &second),
            "different captures must miss"
        );
        std::fs::write(&path, "\"color:blue\"").unwrap();
        let third_store = SourceStore::new(root.path());
        let (_, changed) = third_store.capture(&path, SourceRole::Project).unwrap();
        let third = index.contribution(&changed, &parser).unwrap();
        assert_eq!(third.occurrences[0].token.as_ref(), "color:blue");
        assert_eq!(first.occurrences[0].token.as_ref(), "color:red");
        let prepared = Arc::new(
            first_source
                .with_prepared_text(Arc::new(
                    crate::core::SourceText::new("\"color:green\"".into()).unwrap(),
                ))
                .unwrap(),
        );
        let replacement = index.contribution(&prepared, &parser).unwrap();
        assert_eq!(replacement.occurrences[0].token.as_ref(), "color:green");
        assert_eq!(first.occurrences[0].token.as_ref(), "color:red");
    }

    #[cfg(unix)]
    #[test]
    fn released_symlink_alias_keeps_capture_identity_without_retaining_text() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("input.html");
        let alias = root.path().join("alias.html");
        std::fs::write(&path, "\"color:red\"").unwrap();
        std::os::unix::fs::symlink("input.html", &alias).unwrap();
        let budget = Arc::new(crate::core::capture_budget::CaptureBudget::new(11, 11));
        let store = SourceStore::with_budget(root.path(), &budget);
        let (_, source) = store.capture(&path, SourceRole::Project).unwrap();
        let mut index = FileIndex::new();
        let parser = Parser::new();
        let first = index.contribution(&source, &parser).unwrap();
        store
            .release_project_text(&source, first.content_hash)
            .unwrap();
        drop(source);
        drop(budget.reserve(11).unwrap());
        let (_, alias) = store.capture(&alias, SourceRole::Project).unwrap();
        assert!(alias.content().is_none());
        assert!(Arc::ptr_eq(
            &first,
            &index.contribution(&alias, &parser).unwrap()
        ));
    }

    #[test]
    fn pressure_evicts_cache_only_entries_but_cannot_refund_active_snapshot_owners() {
        let budget = Arc::new(IndexBudget::new(1, 1));
        let mut index = FileIndex {
            entries: HashMap::new(),
            budget: budget.clone(),
            registry: None,
            #[cfg(feature = "analyzer")]
            queries: HashMap::new(),
        };
        let parser = Parser::new();
        let red = Arc::new(SourceFile::new(None, "red".into(), "\"color:red\"".into()).unwrap());
        let blue = Arc::new(SourceFile::new(None, "blue".into(), "\"color:blue\"".into()).unwrap());
        let green =
            Arc::new(SourceFile::new(None, "green".into(), "\"color:green\"".into()).unwrap());
        drop(index.contribution(&red, &parser).unwrap());
        let second = index.contribution(&blue, &parser).unwrap();
        assert_eq!(second.occurrences[0].token.as_ref(), "color:blue");
        assert_eq!(index.entries.len(), 1);
        assert!(matches!(
            index.contribution(&green, &parser),
            Err(GrimoireCssError::ResourceLimit {
                resource: "indexed files",
                ..
            })
        ));
        assert!(Arc::ptr_eq(
            &second,
            &index.contribution(&blue, &parser).unwrap()
        ));
        index.reset();
        assert!(
            budget.reserve(0).is_err(),
            "reset cannot refund an active owner"
        );
        drop(second);
        drop(budget.reserve(1).unwrap());
    }

    #[test]
    fn malformed_new_capture_never_falls_back_to_a_cached_success() {
        let parser = Parser::new();
        let mut index = FileIndex::new();
        let good = Arc::new(SourceFile::new(None, "good".into(), "\"color:red\"".into()).unwrap());
        let first = index.contribution(&good, &parser).unwrap();
        let bad = Arc::new(
            SourceFile::new(None, "bad".into(), format!("color:{}", "a".repeat(65536))).unwrap(),
        );
        let Err(error) = index.contribution(&bad, &parser) else {
            panic!("new invalid capture must fail");
        };
        assert!(
            Arc::ptr_eq(error.source().unwrap(), &bad),
            "preserve the actual rejected source"
        );
        assert!(Arc::ptr_eq(
            &first,
            &index.contribution(&good, &parser).unwrap()
        ));
    }

    #[test]
    fn registry_name_changes_reextract_real_index_but_body_changes_reuse_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("input.html");
        std::fs::write(&path, "\"custom\" \"renamed\" \"color:red\"").unwrap();
        let store = SourceStore::new(root.path());
        let (_, source) = store.capture(&path, SourceRole::Project).unwrap();
        let mut index = FileIndex::new();
        let tokens = |c: &FileContribution| {
            c.occurrences
                .iter()
                .map(|o| o.token.to_string())
                .collect::<Vec<_>>()
        };
        let old = index.contribution(&source, &Parser::new()).unwrap();
        assert_eq!(tokens(&old), ["color:red"]);
        let added = index
            .contribution(&source, &registry(&[("custom", "\"color:blue\"")]))
            .unwrap();
        assert_eq!(tokens(&added), ["custom", "color:red"]);
        assert_eq!(tokens(&old), ["color:red"], "old owners remain immutable");
        let body = index
            .contribution(&source, &registry(&[("custom", "\"color:green\"")]))
            .unwrap();
        assert!(
            Arc::ptr_eq(&added, &body),
            "body-only change does not change recognition"
        );
        let ordered = index
            .contribution(
                &source,
                &registry(&[("custom", "\"color:red\""), ("extra", "\"width:1px\"")]),
            )
            .unwrap();
        let reversed = index
            .contribution(
                &source,
                &registry(&[("extra", "\"height:1px\""), ("custom", "\"color:blue\"")]),
            )
            .unwrap();
        assert!(
            Arc::ptr_eq(&ordered, &reversed),
            "registry map order is not identity"
        );
        let renamed = index
            .contribution(&source, &registry(&[("renamed", "\"color:blue\"")]))
            .unwrap();
        assert_eq!(tokens(&renamed), ["renamed", "color:red"]);
        let removed = index.contribution(&source, &Parser::new()).unwrap();
        assert_eq!(tokens(&removed), ["color:red"]);
    }

    #[test]
    fn changed_registry_cannot_hit_a_released_source_or_refund_retained_owners() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("input.html");
        std::fs::write(&path, "\"custom color:red\"").unwrap();
        let store = SourceStore::new(root.path());
        let (_, source) = store.capture(&path, SourceRole::Project).unwrap();
        let budget = Arc::new(IndexBudget::new(1, 1));
        let mut index = FileIndex {
            entries: HashMap::new(),
            budget: budget.clone(),
            registry: None,
            #[cfg(feature = "analyzer")]
            queries: HashMap::new(),
        };
        let old = index.contribution(&source, &Parser::new()).unwrap();
        store
            .release_project_text(&source, old.content_hash)
            .unwrap();
        let (_, released) = store.capture(&path, SourceRole::Project).unwrap();
        assert!(released.content().is_none());
        assert!(Arc::ptr_eq(
            &old,
            &index.contribution(&released, &Parser::new()).unwrap()
        ));
        assert!(
            matches!(index.contribution(&released, &registry(&[("custom", "\"color:blue\"")])), Err(GrimoireCssError::SourceChanged { path: changed }) if changed == path)
        );
        assert!(
            budget.reserve(0).is_err(),
            "invalidating index cannot refund a retained old owner"
        );
        drop(old);
        drop(budget.reserve(1).unwrap());
    }
}
