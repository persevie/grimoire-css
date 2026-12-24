//! Capture source files and resolve project configuration paths.

use super::GrimoireCssError;
#[cfg(not(unix))]
use super::input_limits::{MAX_SOURCE_BYTES, exceeded};
#[cfg(any(test, not(unix)))]
use super::metadata_budget::PROCESS_METADATA_BUDGET;
use super::{SourceFile, capture_budget::CaptureBudget, metadata_budget::MetadataBudget};
mod input_version;
#[cfg(unix)]
mod unix_input_root;
pub(crate) use input_version::InputVersion;
#[cfg(not(unix))]
use std::io::Read;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
#[cfg(unix)]
pub(crate) use unix_input_root::{OpenedDirectory, PreparedInput, UnixInputRoot};

pub struct Filesystem;

impl Filesystem {
    #[cfg(not(unix))]
    pub(crate) fn read_source_file_with_budget(
        path: &Path,
        budget: &Arc<CaptureBudget>,
        metadata_budget: &Arc<MetadataBudget>,
    ) -> Result<SourceFile, GrimoireCssError> {
        let (file, length) = Self::open_input(path)?;
        SourceFile::capture_reader_with_metadata(
            Some(path),
            &path.to_string_lossy(),
            file,
            length,
            budget,
            metadata_budget,
        )
    }

    #[cfg(all(unix, test))]
    pub(crate) fn read_source_file_rooted(
        path: &Path,
        root: &UnixInputRoot,
    ) -> Result<SourceFile, GrimoireCssError> {
        Self::read_prepared_with_budget(
            root.prepare(path)?,
            &super::PROCESS_CAPTURE_BUDGET,
            &PROCESS_METADATA_BUDGET,
        )
    }

    #[cfg(unix)]
    pub(crate) fn read_prepared_with_budget(
        prepared: PreparedInput<'_>,
        budget: &Arc<CaptureBudget>,
        metadata_budget: &Arc<MetadataBudget>,
    ) -> Result<SourceFile, GrimoireCssError> {
        let path = prepared.path().to_owned();
        let (file, length) = prepared
            .open()
            .map_err(|error| Self::input_error_with_metadata(&path, error, metadata_budget))?;
        SourceFile::capture_reader_with_metadata(
            Some(&path),
            &path.to_string_lossy(),
            file,
            length,
            budget,
            metadata_budget,
        )
    }

    #[cfg(not(unix))]
    fn open_input(path: &Path) -> Result<(impl Read, usize), GrimoireCssError> {
        let file = fs::File::open(path)?;
        let length = file.metadata()?.len();
        if length > MAX_SOURCE_BYTES as u64 {
            return Err(Self::input_error(
                path,
                exceeded("input bytes", MAX_SOURCE_BYTES, (0, 0)),
            ));
        }
        Ok((file, length as usize))
    }

    #[cfg(not(unix))]
    fn input_error(path: &Path, error: GrimoireCssError) -> GrimoireCssError {
        Self::input_error_with_metadata(path, error, &PROCESS_METADATA_BUDGET)
    }

    pub(crate) fn input_error_with_metadata(
        path: &Path,
        error: GrimoireCssError,
        metadata: &Arc<MetadataBudget>,
    ) -> GrimoireCssError {
        match error {
            GrimoireCssError::ResourceLimit { .. } => {
                match SourceFile::path_only_with_metadata(
                    Some(path),
                    &path.to_string_lossy(),
                    metadata,
                ) {
                    Ok(source) => error.with_source(Arc::new(source)),
                    Err(error) => error,
                }
            }
            error => error,
        }
    }

    /// Create missing parent directories and return the config path without writing the file.
    pub fn get_config_path(current_dir: &Path) -> Result<PathBuf, GrimoireCssError> {
        let grimoire_dir = Self::get_or_create_grimoire_path(current_dir)?;
        let config_path = grimoire_dir.join("config");
        if !config_path.exists() {
            fs::create_dir(&config_path)?;
        }
        Ok(config_path.join("grimoire.config.json"))
    }

    /// When creating `grimoire`, also create its `config` directory.
    pub fn get_or_create_grimoire_path(cwd: &Path) -> Result<PathBuf, GrimoireCssError> {
        let grimoire_path = cwd.join("grimoire");
        if !grimoire_path.exists() {
            fs::create_dir(&grimoire_path)?;
            let config_path = grimoire_path.join("config");
            if !config_path.exists() {
                fs::create_dir(&config_path)?;
            }
        }
        Ok(grimoire_path)
    }
}

#[cfg(test)]
mod tests {
    use super::super::source_capture::read_utf8_limited;
    use super::*;
    use std::io::Read;
    use std::{fs, io};
    use tempfile::tempdir;

    #[test]
    fn real_file_capture_shares_retained_budget_and_preserves_original_text() {
        let root = tempdir().unwrap();
        let first = root.path().join("first.txt");
        let second = root.path().join("second.txt");
        fs::write(&first, "éé").unwrap();
        fs::write(&second, "x").unwrap();
        let budget = Arc::new(CaptureBudget::new(4, 2));
        #[cfg(unix)]
        let authority = UnixInputRoot::new(root.path()).unwrap();
        let capture = |path: &Path| {
            #[cfg(unix)]
            {
                Filesystem::read_prepared_with_budget(
                    authority.prepare(path)?,
                    &budget,
                    &PROCESS_METADATA_BUDGET,
                )
            }
            #[cfg(not(unix))]
            {
                Filesystem::read_source_file_with_budget(path, &budget, &PROCESS_METADATA_BUDGET)
            }
        };
        let captured = capture(&first).unwrap();
        fs::write(&first, "replacement").unwrap();
        assert_eq!(captured.content().unwrap().as_str(), "éé");
        let failure = capture(&second).unwrap_err();
        assert!(matches!(failure,
            GrimoireCssError::ResourceLimit { resource: "captured content bytes", source_file: Some(source), .. }
                if source.path() == Some(second.as_path()) && source.content().is_none()
        ));
        drop(captured);
        assert_eq!(capture(&second).unwrap().content().unwrap().as_str(), "x");
    }

    struct ShortReader {
        data: io::Cursor<Vec<u8>>,
        interrupt: bool,
        fail_at: Option<u64>,
    }

    impl Read for ShortReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.interrupt {
                self.interrupt = false;
                return Err(io::ErrorKind::Interrupted.into());
            }
            if self.fail_at == Some(self.data.position()) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let count = buffer.len().min(1);
            self.data.read(&mut buffer[..count])
        }
    }

    #[test]
    fn bounded_reader_handles_short_utf8_reads_and_inaccurate_hints() {
        for hint in [0, 1, 4, 100] {
            let reader = ShortReader {
                data: io::Cursor::new("éé".as_bytes().to_vec()),
                interrupt: true,
                fail_at: None,
            };
            assert_eq!(read_utf8_limited(reader, 4, hint, None).unwrap(), "éé");
        }
        let mut reader = io::Cursor::new(b"abcde-and-more".as_slice());
        assert!(matches!(
            read_utf8_limited(&mut reader, 4, 0, None),
            Err(GrimoireCssError::ResourceLimit { limit: 4, .. })
        ));
        assert_eq!(
            reader.position(),
            5,
            "capture reads only limit plus a stack probe"
        );
    }

    #[test]
    fn bounded_reader_does_not_hide_decode_or_partial_io_errors() {
        assert!(
            matches!(read_utf8_limited(io::Cursor::new([0xff]), 4, 1, None), Err(GrimoireCssError::Io(error)) if error.kind()==io::ErrorKind::InvalidData)
        );
        let reader = ShortReader {
            data: io::Cursor::new(b"abcd".to_vec()),
            interrupt: false,
            fail_at: Some(2),
        };
        assert!(
            matches!(read_utf8_limited(reader, 4, 1, None), Err(GrimoireCssError::Io(error)) if error.kind()==io::ErrorKind::PermissionDenied)
        );
        let reader = ShortReader {
            data: io::Cursor::new(b"abcd".to_vec()),
            interrupt: false,
            fail_at: Some(4),
        };
        assert!(
            matches!(read_utf8_limited(reader, 4, 4, None), Err(GrimoireCssError::Io(error)) if error.kind()==io::ErrorKind::PermissionDenied)
        );
    }

    #[test]
    fn test_get_or_create_grimoire_path_creates_directory() {
        let temp_dir = tempdir().unwrap();
        let cwd = temp_dir.path();

        let grimoire_path = cwd.join("grimoire");
        assert!(!grimoire_path.exists());

        let result = Filesystem::get_or_create_grimoire_path(cwd)
            .expect("Failed to get or create grimoire path");
        assert_eq!(result, grimoire_path);

        assert!(grimoire_path.exists());
        assert!(grimoire_path.is_dir());

        let config_path = grimoire_path.join("config");
        assert!(config_path.exists());
        assert!(config_path.is_dir());
    }

    #[test]
    fn test_get_or_create_grimoire_path_does_not_create_if_exists() {
        let temp_dir = tempdir().unwrap();
        let cwd = temp_dir.path();

        let grimoire_path = cwd.join("grimoire");
        let config_path = grimoire_path.join("config");
        fs::create_dir(&grimoire_path).unwrap();
        fs::create_dir(&config_path).unwrap();

        let result = Filesystem::get_or_create_grimoire_path(cwd)
            .expect("Failed to get or create grimoire path");
        assert_eq!(result, grimoire_path);

        assert!(grimoire_path.exists());
        assert!(grimoire_path.is_dir());
        assert!(config_path.exists());
        assert!(config_path.is_dir());
    }

    #[test]
    fn test_get_config_path_creates_config_file_path() {
        let temp_dir = tempdir().unwrap();
        let cwd = temp_dir.path();

        let result = Filesystem::get_config_path(cwd).expect("Failed to get or create config path");

        let expected_path = cwd.join("grimoire/config/grimoire.config.json");
        assert_eq!(result, expected_path);

        let grimoire_path = cwd.join("grimoire");
        let config_dir = grimoire_path.join("config");
        assert!(grimoire_path.exists());
        assert!(grimoire_path.is_dir());
        assert!(config_dir.exists());
        assert!(config_dir.is_dir());
    }

    #[test]
    fn test_get_config_path_does_not_create_if_exists() {
        let temp_dir = tempdir().unwrap();
        let cwd = temp_dir.path();

        let grimoire_path = cwd.join("grimoire");
        let config_dir = grimoire_path.join("config");
        let config_file_path = config_dir.join("grimoire.config.json");
        fs::create_dir(&grimoire_path).unwrap();
        fs::create_dir(&config_dir).unwrap();
        fs::write(&config_file_path, b"{}").unwrap();

        let result = Filesystem::get_config_path(cwd).expect("Failed to get or create config path");
        assert_eq!(result, config_file_path);

        assert!(grimoire_path.exists());
        assert!(grimoire_path.is_dir());
        assert!(config_dir.exists());
        assert!(config_dir.is_dir());
        assert!(config_file_path.exists());
    }
}
