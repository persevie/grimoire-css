use super::{
    GrimoireCssError,
    capture_budget::{CaptureBudget, PROCESS_CAPTURE_BUDGET, Reservation},
    input_limits::{MAX_SOURCE_BYTES, check_source_bytes},
    metadata_budget::{MetadataBudget, MetadataReservation, PROCESS_METADATA_BUDGET},
    output_budget::OutputReservation,
    source_capture::read_utf8_limited,
};
use std::{
    fmt,
    hash::{Hash, Hasher},
    io::Read,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

/// Immutable captured or prepared text. Shared owners retain every applicable lease.
pub struct SourceText {
    text: Box<str>,
    _reservation: Option<Reservation>,
    _output_reservation: Option<OutputReservation>,
}

impl SourceText {
    pub(crate) fn prepared(
        text: Box<str>,
        output: OutputReservation,
        capture: Option<Reservation>,
    ) -> Self {
        Self {
            text,
            _reservation: capture,
            _output_reservation: Some(output),
        }
    }
    /// Adopt programmatic dependency text with a process-wide retained charge.
    pub fn new(content: String) -> Result<Self, GrimoireCssError> {
        let reservation = check_source_bytes(content.len())
            .and_then(|()| PROCESS_CAPTURE_BUDGET.reserve(content.len()))
            .map_err(|error| match Self::dependency_location() {
                Ok(source) => error.with_source(Arc::new(source)),
                Err(error) => error,
            })?;
        Ok(Self {
            text: content.into_boxed_str(),
            _reservation: Some(reservation),
            _output_reservation: None,
        })
    }

    fn dependency_location() -> Result<SourceFile, GrimoireCssError> {
        SourceFile::path_only_with_metadata(None, "dependency", &PROCESS_METADATA_BUDGET)
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl Deref for SourceText {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Debug for SourceText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SourceText")
            .field("bytes", &self.len())
            .finish()
    }
}

/// Immutable display metadata. Its last owner releases its native storage charge.
#[derive(Debug)]
struct SourceLocation {
    name: String,
    path: Option<PathBuf>,
    _reservation: MetadataReservation,
}

impl SourceLocation {
    fn charge(
        name: usize,
        path: usize,
        budget: &Arc<MetadataBudget>,
    ) -> Result<MetadataReservation, GrimoireCssError> {
        let mut reservation = budget.reservation();
        let bytes = size_of::<Self>()
            .checked_add(name)
            .and_then(|bytes| bytes.checked_add(path))
            .ok_or_else(|| reservation.overflow())?;
        reservation.grow(bytes)?;
        Ok(reservation)
    }

    fn adopt(
        path: Option<PathBuf>,
        name: String,
        budget: &Arc<MetadataBudget>,
    ) -> Result<Arc<Self>, GrimoireCssError> {
        let reservation = Self::charge(
            name.capacity(),
            path.as_ref().map_or(0, PathBuf::capacity),
            budget,
        )?;
        Ok(Arc::new(Self {
            name,
            path,
            _reservation: reservation,
        }))
    }

    fn copy(
        path: Option<&Path>,
        name: &str,
        budget: &Arc<MetadataBudget>,
    ) -> Result<Arc<Self>, GrimoireCssError> {
        let reservation = Self::charge(
            name.len(),
            path.map_or(0, |path| path.as_os_str().len()),
            budget,
        )?;
        Ok(Arc::new(Self {
            name: name.to_owned(),
            path: path.map(Path::to_owned),
            _reservation: reservation,
        }))
    }
}

/// Owns the allocation identity, but neither its text nor its content lease.
#[derive(Debug, Clone)]
pub(crate) struct CapturedSourceVersion(Weak<SourceText>);

impl PartialEq for CapturedSourceVersion {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for CapturedSourceVersion {}

impl Hash for CapturedSourceVersion {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.as_ptr().hash(state);
    }
}

/// A captured source view. Clones share location/text, with borrowed access only.
#[derive(Debug, Clone)]
pub struct SourceFile {
    location: Arc<SourceLocation>,
    content: Option<Arc<SourceText>>,
    version: Option<CapturedSourceVersion>,
}

impl SourceFile {
    fn with_content(location: Arc<SourceLocation>, content: Arc<SourceText>) -> Self {
        Self {
            location,
            version: Some(CapturedSourceVersion(Arc::downgrade(&content))),
            content: Some(content),
        }
    }

    pub(crate) fn captured_version(&self) -> Option<&CapturedSourceVersion> {
        self.version.as_ref()
    }

    pub fn name(&self) -> &str {
        &self.location.name
    }

    pub fn path(&self) -> Option<&Path> {
        self.location.path.as_deref()
    }

    pub fn content(&self) -> Option<&Arc<SourceText>> {
        self.content.as_ref()
    }

    pub(crate) fn without_text(&self) -> Self {
        Self {
            location: self.location.clone(),
            content: None,
            version: self.version.clone(),
        }
    }

    pub(crate) fn replacement_admission(
        &self,
        bytes: usize,
    ) -> Result<Reservation, GrimoireCssError> {
        Self::admit(&self.location, bytes, &PROCESS_CAPTURE_BUDGET)
    }

    pub(crate) fn with_prepared_text(
        &self,
        text: Arc<SourceText>,
    ) -> Result<Self, GrimoireCssError> {
        if text._reservation.is_none() {
            return Err(GrimoireCssError::RuntimeError(
                "Prepared source text has no capture admission".into(),
            ));
        }
        Ok(Self::with_content(self.location.clone(), text))
    }

    /// Adopt caller-owned buffers after source and location admission.
    pub fn new(
        path: Option<PathBuf>,
        name: String,
        content: String,
    ) -> Result<Self, GrimoireCssError> {
        let location = SourceLocation::adopt(path, name, &PROCESS_METADATA_BUDGET)?;
        let reservation = Self::admit(&location, content.len(), &PROCESS_CAPTURE_BUDGET)?;
        Ok(Self::with_content(
            location,
            Arc::new(SourceText {
                text: content.into_boxed_str(),
                _reservation: Some(reservation),
                _output_reservation: None,
            }),
        ))
    }

    /// Copy borrowed memory only after both location and content admission.
    pub(crate) fn capture(
        path: Option<&Path>,
        name: &str,
        content: &str,
        budget: &Arc<CaptureBudget>,
    ) -> Result<Self, GrimoireCssError> {
        Self::capture_with_metadata(path, name, content, budget, &PROCESS_METADATA_BUDGET)
    }

    fn capture_with_metadata(
        path: Option<&Path>,
        name: &str,
        content: &str,
        budget: &Arc<CaptureBudget>,
        metadata: &Arc<MetadataBudget>,
    ) -> Result<Self, GrimoireCssError> {
        let location = SourceLocation::copy(path, name, metadata)?;
        let reservation = Self::admit(&location, content.len(), budget)?;
        Ok(Self::with_content(
            location,
            Arc::new(SourceText {
                text: Box::from(content),
                _reservation: Some(reservation),
                _output_reservation: None,
            }),
        ))
    }

    #[cfg(test)]
    pub(crate) fn capture_reader(
        path: Option<&Path>,
        name: &str,
        reader: impl Read,
        hint: usize,
        budget: &Arc<CaptureBudget>,
    ) -> Result<Self, GrimoireCssError> {
        Self::capture_reader_with_metadata(
            path,
            name,
            reader,
            hint,
            budget,
            &PROCESS_METADATA_BUDGET,
        )
    }

    /// Admit location before Read; retain the same admitted location on rejection.
    pub(crate) fn capture_reader_with_metadata(
        path: Option<&Path>,
        name: &str,
        reader: impl Read,
        hint: usize,
        budget: &Arc<CaptureBudget>,
        metadata: &Arc<MetadataBudget>,
    ) -> Result<Self, GrimoireCssError> {
        let location = SourceLocation::copy(path, name, metadata)?;
        let mut reservation = Self::admit(&location, 0, budget)?;
        let text = read_utf8_limited(reader, MAX_SOURCE_BYTES, hint, Some(&mut reservation))
            .map_err(|error| Self::with_location(error, &location))?
            .into_boxed_str();
        reservation.release_spare(text.len());
        Ok(Self::with_content(
            location,
            Arc::new(SourceText {
                text,
                _reservation: Some(reservation),
                _output_reservation: None,
            }),
        ))
    }

    pub(crate) fn alias(
        path: &Path,
        source: &Self,
        metadata: &Arc<MetadataBudget>,
    ) -> Result<Self, GrimoireCssError> {
        let location = SourceLocation::copy(Some(path), &path.to_string_lossy(), metadata)?;
        Ok(Self {
            location,
            content: source.content.clone(),
            version: source.version.clone(),
        })
    }

    fn admit(
        location: &Arc<SourceLocation>,
        bytes: usize,
        budget: &Arc<CaptureBudget>,
    ) -> Result<Reservation, GrimoireCssError> {
        check_source_bytes(bytes)
            .and_then(|()| budget.reserve(bytes))
            .map_err(|error| Self::with_location(error, location))
    }

    fn with_location(error: GrimoireCssError, location: &Arc<SourceLocation>) -> GrimoireCssError {
        match error {
            GrimoireCssError::ResourceLimit { .. } => error.with_source(Arc::new(Self {
                location: location.clone(),
                content: None,
                version: None,
            })),
            error => error,
        }
    }

    pub(crate) fn path_only_with_metadata(
        path: Option<&Path>,
        name: &str,
        metadata: &Arc<MetadataBudget>,
    ) -> Result<Self, GrimoireCssError> {
        Ok(Self {
            location: SourceLocation::copy(path, name, metadata)?,
            content: None,
            version: None,
        })
    }

    pub fn new_path_only(path: Option<PathBuf>, name: String) -> Result<Self, GrimoireCssError> {
        Ok(Self {
            location: SourceLocation::adopt(path, name, &PROCESS_METADATA_BUDGET)?,
            content: None,
            version: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io, sync::Barrier};

    #[test]
    fn weak_capture_version_survives_text_release_without_owning_its_quota() {
        let budget = Arc::new(CaptureBudget::new(1, 1));
        let source = SourceFile::capture(None, "source", "x", &budget).unwrap();
        let version = source.captured_version().unwrap().clone();
        let released = source.without_text();
        assert_eq!(released.captured_version(), Some(&version));
        drop(source);
        drop(budget.reserve(1).unwrap());
        let fresh = SourceFile::capture(None, "source", "x", &budget).unwrap();
        assert_ne!(fresh.captured_version(), Some(&version));
        assert!(
            SourceFile::new_path_only(None, "missing".into())
                .unwrap()
                .captured_version()
                .is_none()
        );
    }

    #[test]
    fn prepared_text_replacement_uses_new_capture_identity_with_the_same_location() {
        let source = SourceFile::new(None, "source".into(), "\"color:red\"".into()).unwrap();
        let replacement = Arc::new(SourceText::new("\"color:blue\"".into()).unwrap());
        let prepared = source.with_prepared_text(replacement.clone()).unwrap();
        let shared = source.with_prepared_text(replacement).unwrap();
        assert_eq!(prepared.name(), source.name());
        assert_ne!(prepared.captured_version(), source.captured_version());
        assert_eq!(prepared.captured_version(), shared.captured_version());
        assert_eq!(source.content().unwrap().as_str(), "\"color:red\"");
        assert_eq!(prepared.content().unwrap().as_str(), "\"color:blue\"");
    }

    struct WatchingReader {
        data: io::Cursor<Vec<u8>>,
        budget: Arc<CaptureBudget>,
        denied: Vec<bool>,
    }

    impl Read for WatchingReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            // Observe the actual shared admission boundary from inside Read.
            self.denied.push(self.budget.reserve(1).is_err());
            self.data.read(buffer)
        }
    }

    #[test]
    fn reader_reserves_before_read_and_refunds_only_completed_spare_storage() {
        let budget = Arc::new(CaptureBudget::new(6, 8));
        let retained = SourceFile::capture(None, "retained", "ab", &budget).unwrap();
        let mut reader = WatchingReader {
            data: io::Cursor::new("é".as_bytes().to_vec()),
            budget: budget.clone(),
            denied: Vec::new(),
        };
        // A hint larger than remaining capacity must not reject short content.
        let source = SourceFile::capture_reader(None, "short", &mut reader, 64, &budget).unwrap();
        assert_eq!(source.content().unwrap().as_str(), "é");
        assert_eq!(reader.denied, [true, true]);
        // Completed short text releases two unused hinted bytes.
        let additional = SourceFile::capture(None, "fits", "cd", &budget).unwrap();
        let escaped = source.content().unwrap().clone();
        drop(source);
        assert!(budget.reserve(1).is_err());
        drop(escaped);
        assert!(budget.reserve(2).is_ok());
        drop(additional);
        drop(retained);

        // Negative control: the temporary reader without a lease exposes free
        // admission during Read, as the former deferred-admission path did.
        reader.data.set_position(0);
        reader.denied.clear();
        assert_eq!(read_utf8_limited(&mut reader, 4, 4, None).unwrap(), "é");
        assert_eq!(reader.denied, [false, false]);
    }

    #[test]
    fn reader_file_quota_rejects_before_read_and_growth_releases_on_failure() {
        let budget = Arc::new(CaptureBudget::new(4, 1));
        let retained = SourceFile::capture(None, "empty", "", &budget).unwrap();
        let mut reader = io::Cursor::new(b"abcd".as_slice());
        assert!(matches!(
            SourceFile::capture_reader(None, "next", &mut reader, 4, &budget),
            Err(GrimoireCssError::ResourceLimit {
                resource: "captured files",
                ..
            })
        ));
        assert_eq!(reader.position(), 0);
        drop(retained);

        let source = SourceFile::capture_reader(None, "exact", &mut reader, 0, &budget).unwrap();
        assert_eq!(source.content().unwrap().as_str(), "abcd");
        drop(source);
        let excess = FailingReader {
            data: io::Cursor::new(b"abcde".to_vec()),
            interrupt: false,
        };
        assert!(matches!(
            SourceFile::capture_reader(None, "excess", excess, 0, &budget),
            Err(GrimoireCssError::ResourceLimit { resource: "captured content bytes", limit: 4, source_file: Some(source), .. })
                if source.content().is_none() && source.name() == "excess"
        ));
        assert!(
            budget.reserve(4).is_ok(),
            "failed growth releases its file and bytes"
        );
    }

    struct FailingReader {
        data: io::Cursor<Vec<u8>>,
        interrupt: bool,
    }

    impl Read for FailingReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.interrupt {
                self.interrupt = false;
                return Err(io::ErrorKind::Interrupted.into());
            }
            if self.data.position() == self.data.get_ref().len() as u64 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let count = buffer.len().min(1);
            self.data.read(&mut buffer[..count])
        }
    }

    #[test]
    fn partial_read_and_decode_failures_release_capture_without_hiding_errors() {
        let budget = Arc::new(CaptureBudget::new(4, 1));
        let reader = FailingReader {
            data: io::Cursor::new(b"ab".to_vec()),
            interrupt: true,
        };
        assert!(matches!(
            SourceFile::capture_reader(None, "io", reader, 4, &budget),
            Err(GrimoireCssError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied
        ));
        assert!(budget.reserve(4).is_ok());
        assert!(matches!(
            SourceFile::capture_reader(None, "utf8", io::Cursor::new([0xff]), 4, &budget),
            Err(GrimoireCssError::Io(error)) if error.kind() == io::ErrorKind::InvalidData
        ));
        assert_eq!(
            SourceFile::capture_reader(None, "retry", io::Cursor::new("éé"), 4, &budget)
                .unwrap()
                .content()
                .unwrap()
                .as_str(),
            "éé"
        );
    }

    #[test]
    fn concurrent_reader_growth_cannot_overbook_retained_text() {
        struct SynchronizedReader {
            first: bool,
            start: Arc<Barrier>,
        }
        impl Read for SynchronizedReader {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if !self.first {
                    return Ok(0);
                }
                self.first = false;
                self.start.wait();
                buffer[..2].copy_from_slice("é".as_bytes());
                Ok(2)
            }
        }
        let budget = Arc::new(CaptureBudget::new(4, 8));
        let start = Arc::new(Barrier::new(8));
        let held = Arc::new(Barrier::new(9));
        let workers: Vec<_> = (0..8)
            .map(|index| {
                let budget = budget.clone();
                let start = start.clone();
                let held = held.clone();
                std::thread::spawn(move || {
                    let source = SourceFile::capture_reader(
                        None,
                        &index.to_string(),
                        SynchronizedReader { first: true, start },
                        0,
                        &budget,
                    );
                    held.wait();
                    source
                })
            })
            .collect();
        held.wait();
        // Thread results retain their text until joined/dropped here.
        let results: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 2);
        assert!(
            results
                .iter()
                .filter_map(|result| result.as_ref().err())
                .all(|error| matches!(
                    error,
                    GrimoireCssError::ResourceLimit {
                        resource: "captured content bytes",
                        ..
                    }
                ))
        );
        assert!(budget.reserve(1).is_err());
        drop(results);
        assert!(budget.reserve(4).is_ok());
    }

    #[test]
    fn concurrent_capture_admission_cannot_overbook_retained_text() {
        let budget = Arc::new(CaptureBudget::new(4, 8));
        let barrier = Arc::new(Barrier::new(9));
        let workers: Vec<_> = (0..8)
            .map(|index| {
                let budget = budget.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let source = SourceFile::capture(None, &index.to_string(), "éé", &budget);
                    barrier.wait();
                    barrier.wait();
                    source
                })
            })
            .collect();
        barrier.wait();
        let additional = SourceFile::capture(None, "extra", "x", &budget);
        barrier.wait();
        let results: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert!(matches!(
            additional,
            Err(GrimoireCssError::ResourceLimit {
                resource: "captured content bytes",
                limit: 4,
                ..
            })
        ));
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .filter_map(|result| result.as_ref().err())
                .all(|error| matches!(
                    error,
                    GrimoireCssError::ResourceLimit {
                        resource: "captured content bytes",
                        limit: 4,
                        ..
                    }
                ))
        );
        drop(results);
        assert_eq!(
            SourceFile::capture(None, "retry", "éé", &budget)
                .unwrap()
                .content()
                .unwrap()
                .as_str(),
            "éé"
        );
    }

    #[test]
    fn owned_location_charges_spare_capacity_and_releases_rejected_adoption() {
        let mut name = String::with_capacity(512);
        name.push_str("label");
        let mut path = PathBuf::with_capacity(256);
        path.push("input.html");
        let charge = size_of::<SourceLocation>() + name.capacity() + path.capacity();
        let budget = Arc::new(MetadataBudget::new(charge - 1));
        assert!(matches!(
            SourceLocation::adopt(Some(path), name, &budget),
            Err(GrimoireCssError::ResourceLimit {
                resource: "discovery metadata bytes",
                source_file: None,
                ..
            })
        ));
        budget.reservation().grow(charge - 1).unwrap();

        let mut name = String::with_capacity(512);
        name.push_str("label");
        let mut path = PathBuf::with_capacity(256);
        path.push("input.html");
        let budget = Arc::new(MetadataBudget::new(charge));
        let location = SourceLocation::adopt(Some(path), name, &budget).unwrap();
        assert_eq!(location.name, "label");
        assert!(budget.reservation().grow(1).is_err());
        drop(location);
        budget.reservation().grow(charge).unwrap();
    }

    #[test]
    fn metadata_rejection_precedes_actual_read_and_content_admission() {
        let metadata = Arc::new(MetadataBudget::new(0));
        let content = Arc::new(CaptureBudget::new(4, 1));
        let mut reader = io::Cursor::new(b"data");
        let error = SourceFile::capture_reader_with_metadata(
            Some(Path::new("input.html")),
            "input.html",
            &mut reader,
            4,
            &content,
            &metadata,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::ResourceLimit {
                resource: "discovery metadata bytes",
                limit: 0,
                source_file: None,
                ..
            }
        ));
        assert_eq!(reader.position(), 0, "location rejection must precede Read");
        content.reserve(4).unwrap();
    }

    #[test]
    fn clones_share_location_and_text_but_each_allocation_has_its_own_lifetime() {
        let path = Path::new("input.html");
        let name = "display";
        let charge = size_of::<SourceLocation>() + path.as_os_str().len() + name.len();
        let metadata = Arc::new(MetadataBudget::new(charge));
        let text = Arc::new(CaptureBudget::new(1, 1));
        let source =
            SourceFile::capture_with_metadata(Some(path), name, "x", &text, &metadata).unwrap();
        let cloned = source.clone();
        assert!(Arc::ptr_eq(&source.location, &cloned.location));
        assert!(Arc::ptr_eq(
            source.content().unwrap(),
            cloned.content().unwrap()
        ));
        assert_eq!(source.name().as_ptr(), cloned.name().as_ptr());
        assert_eq!(cloned.path(), Some(path));
        drop(source);
        assert!(metadata.reservation().grow(1).is_err());
        let escaped_text = cloned.content().unwrap().clone();
        drop(cloned);
        metadata.reservation().grow(charge).unwrap();
        assert!(
            text.reserve(1).is_err(),
            "escaped text still owns its independent charge"
        );
        drop(escaped_text);
        text.reserve(1).unwrap();
    }

    #[test]
    fn path_only_resource_diagnostic_retains_location_without_copy_or_reload() {
        use crate::infrastructure::GrimoireCssDiagnostic;
        use miette::Diagnostic;
        let name = "rejected-input";
        let charge = size_of::<SourceLocation>() + name.len();
        let metadata = Arc::new(MetadataBudget::new(charge));
        let text = Arc::new(CaptureBudget::new(1, 1));
        let error = SourceFile::capture_reader_with_metadata(
            None,
            name,
            io::Cursor::new(b"ab"),
            0,
            &text,
            &metadata,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::ResourceLimit {
                resource: "captured content bytes",
                ..
            }
        ));
        let source = error.source().unwrap();
        assert_eq!(source.name(), name);
        assert!(source.content().is_none());
        let diagnostic = GrimoireCssDiagnostic::from(&error);
        if let GrimoireCssDiagnostic::ResourceLimit {
            src: Some(retained),
            ..
        } = &diagnostic
        {
            assert!(
                Arc::ptr_eq(source, retained),
                "diagnostic must retain the admitted path-only view"
            );
        } else {
            panic!("expected retained metadata source");
        }
        assert!(diagnostic.source_code().is_none() && diagnostic.labels().is_none());
        assert!(diagnostic.to_string().contains(name));
        drop(error);
        assert!(metadata.reservation().grow(1).is_err());
        text.reserve(1).unwrap();
        drop(diagnostic);
        metadata.reservation().grow(charge).unwrap();
    }

    #[test]
    fn rendered_source_name_borrows_the_original_admitted_location() {
        use crate::infrastructure::GrimoireCssDiagnostic;
        use miette::Diagnostic;
        let name = "original-name-🧙.html";
        let charge = size_of::<SourceLocation>() + name.len();
        let metadata = Arc::new(MetadataBudget::new(charge));
        let text = Arc::new(CaptureBudget::new(6, 1));
        let source = Arc::new(
            SourceFile::capture_with_metadata(None, name, "secret", &text, &metadata).unwrap(),
        );
        let error = GrimoireCssError::CompileError {
            message: "failure".into(),
            span: (0, 1),
            label: "input".into(),
            help: None,
            source_file: Some(source.clone()),
        };
        let diagnostic = GrimoireCssDiagnostic::from(&error);
        {
            let span = diagnostic
                .source_code()
                .unwrap()
                .read_span(&(0, 1).into(), 0, 0)
                .unwrap();
            assert_eq!(span.name(), Some(name));
            assert_eq!(
                span.name().unwrap().as_ptr(),
                source.name().as_ptr(),
                "span naming must borrow, not copy, the admitted name"
            );
            assert_eq!(span.data(), b"s");
        }
        drop(source);
        drop(error);
        assert!(metadata.reservation().grow(1).is_err());
        let mut rendered = String::new();
        miette::GraphicalReportHandler::new()
            .render_report(&mut rendered, &diagnostic)
            .unwrap();
        assert!(rendered.contains(name) && rendered.contains("secret"));
        drop(diagnostic);
        metadata.reservation().grow(charge).unwrap();
        text.reserve(6).unwrap();
    }

    #[test]
    fn concurrent_location_admission_cannot_refund_another_retained_owner() {
        let charge = size_of::<SourceLocation>() + "one".len();
        let metadata = Arc::new(MetadataBudget::new(charge * 2));
        let text = Arc::new(CaptureBudget::new(3, 3));
        let retained =
            SourceFile::capture_with_metadata(None, "one", "x", &text, &metadata).unwrap();
        let barrier = Arc::new(Barrier::new(3));
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let metadata = metadata.clone();
                let text = text.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    let result =
                        SourceFile::capture_with_metadata(None, "one", "x", &text, &metadata);
                    barrier.wait();
                    result
                })
            })
            .collect();
        barrier.wait();
        barrier.wait();
        let results: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .filter_map(|result| result.as_ref().err())
                .all(|error| matches!(
                    error,
                    GrimoireCssError::ResourceLimit {
                        resource: "discovery metadata bytes",
                        source_file: None,
                        ..
                    }
                ))
        );
        assert!(metadata.reservation().grow(1).is_err());
        drop(results);
        assert!(
            metadata.reservation().grow(charge + 1).is_err(),
            "failed owner cannot refund the retained owner's admission"
        );
        drop(retained);
        metadata.reservation().grow(charge * 2).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn actual_store_alias_diagnostic_owns_its_display_location_after_store_drop() {
        use crate::core::source_store::{SourceRole, SourceStore};
        use crate::infrastructure::GrimoireCssDiagnostic;
        use std::{fs, os::unix::fs::symlink};
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("input.html");
        let alias_path = fixture.path().join("alias.html");
        fs::write(&path, "\"color:red\"").unwrap();
        symlink("input.html", &alias_path).unwrap();
        let first_charge = size_of::<SourceLocation>() + path.as_os_str().len() * 2;
        let alias_charge = size_of::<SourceLocation>() + alias_path.as_os_str().len() * 2;
        let metadata = Arc::new(MetadataBudget::new(first_charge + alias_charge));
        let store = SourceStore::with_metadata_budget(fixture.path(), &metadata);
        let (id, first) = store.capture(&path, SourceRole::Project).unwrap();
        let (_, repeated) = store.capture(&path, SourceRole::CriticalHtml).unwrap();
        assert!(Arc::ptr_eq(&first, &repeated));
        let (alias_id, alias) = store.capture(&alias_path, SourceRole::SharedCss).unwrap();
        assert_eq!(id, alias_id);
        assert!(Arc::ptr_eq(
            first.content().unwrap(),
            alias.content().unwrap()
        ));
        assert_eq!(alias.path(), Some(alias_path.as_path()));
        assert!(metadata.reservation().grow(1).is_err());
        let error = GrimoireCssError::CompileError {
            message: "failure".into(),
            span: (0, 1),
            label: "input".into(),
            help: None,
            source_file: Some(alias.clone()),
        };
        let diagnostic = GrimoireCssDiagnostic::from(&error);
        drop(first);
        drop(repeated);
        drop(alias);
        drop(error);
        drop(store);
        metadata.reservation().grow(first_charge).unwrap();
        assert!(
            metadata.reservation().grow(first_charge + 1).is_err(),
            "alias diagnostic still owns its own location"
        );
        drop(diagnostic);
        metadata
            .reservation()
            .grow(first_charge + alias_charge)
            .unwrap();
    }
}
