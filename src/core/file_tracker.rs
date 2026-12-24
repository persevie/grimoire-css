//! A lock is evidence of previously published CSS ownership, never a path-list authority.
use super::{
    GrimoireCssError,
    filesystem::InputVersion,
    input_limits::{MAX_SOURCE_BYTES, exceeded},
    output_plan::{location, target_metadata},
    prepared_artifact::PreparedArtifact,
    source_capture::read_utf8_limited,
};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::os::unix::{ffi::OsStringExt, fs::MetadataExt};
use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::Hasher,
    io::Read,
    path::{Component, Path, PathBuf},
};

#[cfg(unix)]
use std::time::UNIX_EPOCH;

const FORMAT: &str = "grimoire-owned-css-1-rust1991";

fn modified(path: &Path) -> GrimoireCssError {
    GrimoireCssError::ArtifactModified {
        path: path.to_owned(),
    }
}

/// The native identity of a published file or of the project root.
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct Identity {
    device: u64,
    inode: u64,
    created: (u64, u32),
}

impl Identity {
    /// `metadata` describes the file or directory at `path`.
    fn of(path: &Path, metadata: &fs::Metadata) -> Result<Self, GrimoireCssError> {
        #[cfg(unix)]
        {
            let _ = path;
            let created = metadata
                .created()?
                .duration_since(UNIX_EPOCH)
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            Ok(Self {
                device: metadata.dev(),
                inode: metadata.ino(),
                created: (created.as_secs(), created.subsec_nanos()),
            })
        }
        #[cfg(windows)]
        {
            let _ = metadata;
            let handle = winapi_util::Handle::from_path_any(path)?;
            let information = winapi_util::file::information(&handle)?;
            Ok(Self {
                device: information.volume_serial_number(),
                inode: information.file_index(),
                // A file that replaces another one can take over its creation time.
                created: (0, 0),
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (path, metadata);
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "Native lock ownership is not implemented on this platform",
            )
            .into())
        }
    }
}

fn encode(path: &Path) -> Vec<u8> {
    path.as_os_str().as_encoded_bytes().to_vec()
}

fn decode(bytes: Vec<u8>) -> Result<PathBuf, GrimoireCssError> {
    #[cfg(unix)]
    {
        Ok(std::ffi::OsString::from_vec(bytes).into())
    }
    #[cfg(not(unix))]
    {
        // A name that is not valid Unicode has no safe conversion back.
        String::from_utf8(bytes).map(PathBuf::from).map_err(|_| {
            GrimoireCssError::InvalidInput("Unsupported native lock path encoding".into())
        })
    }
}

fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hash = DefaultHasher::new();
    hash.write(bytes);
    hash.finish()
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnedCss {
    path: Vec<u8>,
    identity: Identity,
    length: u64,
    fingerprint: u64,
}

impl OwnedCss {
    /// The file at `stage` is renamed to `path` and keeps its identity.
    pub(crate) fn prepared(
        path: &Path,
        stage: &Path,
        text: &str,
    ) -> Result<Self, GrimoireCssError> {
        Ok(Self {
            path: encode(path),
            identity: Identity::of(stage, &fs::metadata(stage)?)?,
            length: text.len() as u64,
            fingerprint: fingerprint(text.as_bytes()),
        })
    }

    fn validate(&self, path: &Path, metadata: &fs::Metadata) -> Result<(), GrimoireCssError> {
        if self.identity != Identity::of(path, metadata)?
            || self.length != metadata.len()
            || self.length > MAX_SOURCE_BYTES as u64
        {
            return Err(modified(path));
        }
        let expected = InputVersion::of(metadata)?;
        let mut file = fs::File::open(path)?;
        if InputVersion::of(&file.metadata()?)? != expected {
            return Err(modified(path));
        }
        let mut hash = DefaultHasher::new();
        let mut buffer = [0u8; 8192];
        let mut length = 0u64;
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            length += count as u64;
            if length > self.length {
                return Err(modified(path));
            }
            hash.write(&buffer[..count]);
        }
        if length != self.length
            || hash.finish() != self.fingerprint
            || InputVersion::of(&file.metadata()?)? != expected
            || target_metadata(path)?
                .as_ref()
                .map(InputVersion::of)
                .transpose()?
                != Some(expected)
        {
            return Err(modified(path));
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LockDocument {
    format: String,
    root: Vec<u8>,
    identity: Identity,
    outputs: Vec<OwnedCss>,
}

fn json_size(parts: impl IntoIterator<Item = usize>) -> Result<usize, GrimoireCssError> {
    parts.into_iter().try_fold(0usize, |sum, part| {
        sum.checked_add(part)
            .filter(|&length| length <= super::output_budget::MAX_PREPARED_BYTES)
            .ok_or_else(|| {
                exceeded(
                    "prepared output bytes",
                    super::output_budget::MAX_PREPARED_BYTES,
                    (0, 0),
                )
            })
    })
}

fn number_size(value: u64) -> usize {
    if value == 0 {
        1
    } else {
        value.ilog10() as usize + 1
    }
}

fn bytes_size(bytes: &[u8]) -> Result<usize, GrimoireCssError> {
    json_size(
        [2, bytes.len().saturating_sub(1)]
            .into_iter()
            .chain(bytes.iter().map(|&value| number_size(value as u64))),
    )
}

impl Identity {
    fn json_size(&self) -> Result<usize, GrimoireCssError> {
        json_size([
            b"{\"device\":,\"inode\":,\"created\":[,]}".len(),
            number_size(self.device),
            number_size(self.inode),
            number_size(self.created.0),
            number_size(self.created.1 as u64),
        ])
    }
}

impl OwnedCss {
    fn json_size(&self) -> Result<usize, GrimoireCssError> {
        json_size([
            b"{\"path\":,\"identity\":,\"length\":,\"fingerprint\":}".len(),
            bytes_size(&self.path)?,
            self.identity.json_size()?,
            number_size(self.length),
            number_size(self.fingerprint),
        ])
    }
}

impl LockDocument {
    fn json_size(&self) -> Result<usize, GrimoireCssError> {
        let outputs = self
            .outputs
            .iter()
            .try_fold(0usize, |sum, output| json_size([sum, output.json_size()?]))?;
        json_size(
            [
                b"{\"format\":,\"root\":,\"identity\":,\"outputs\":}".len(),
                serde_json::to_string(&self.format)?.len(),
                bytes_size(&self.root)?,
                self.identity.json_size()?,
                2,
                self.outputs.len().saturating_sub(1),
            ]
            .into_iter()
            .chain([outputs]),
        )
    }
}

pub(crate) struct OwnershipLock {
    pub(crate) path: PathBuf,
    root: PathBuf,
    identity: Identity,
    version: Option<InputVersion>,
    outputs: Vec<(PathBuf, OwnedCss, InputVersion, fs::Metadata)>,
    observations: super::metadata_budget::MetadataReservation,
}

impl OwnershipLock {
    pub(crate) fn load(root: &Path) -> Result<Self, GrimoireCssError> {
        Self::load_known(root, None, |_| None)
    }

    pub(crate) fn load_known(
        root: &Path,
        accepted_lock: Option<InputVersion>,
        known: impl FnMut(&Path) -> Option<InputVersion>,
    ) -> Result<Self, GrimoireCssError> {
        Self::load_at(
            root,
            "grimoire/grimoire.lock.json",
            accepted_lock,
            known,
            |_, _| true,
        )
    }

    pub(super) fn load_draft(
        root: &Path,
        allowed: impl Fn(&Path) -> bool,
    ) -> Result<Self, GrimoireCssError> {
        let path = root.join("grimoire/draft.lock.json");
        if location(&path)? != path {
            return Err(modified(&path));
        }
        Self::load_at(
            root,
            "grimoire/draft.lock.json",
            None,
            |_| None,
            |root, path| path.strip_prefix(root).is_ok_and(&allowed),
        )
    }

    fn load_at(
        root: &Path,
        name: &str,
        accepted_lock: Option<InputVersion>,
        mut known: impl FnMut(&Path) -> Option<InputVersion>,
        allowed: impl Fn(&Path, &Path) -> bool,
    ) -> Result<Self, GrimoireCssError> {
        let root = fs::canonicalize(root)?;
        let identity = Identity::of(&root, &fs::metadata(&root)?)?;
        let path = root.join(name);
        let metadata = target_metadata(&path)?;
        let version = metadata.as_ref().map(InputVersion::of).transpose()?;
        let mut result = Self {
            path,
            root,
            identity,
            version,
            outputs: Vec::new(),
            observations: super::metadata_budget::PROCESS_METADATA_BUDGET.reservation(),
        };
        if let Some(metadata) = metadata {
            if metadata.len() > MAX_SOURCE_BYTES as u64 {
                return Err(exceeded("input bytes", MAX_SOURCE_BYTES, (0, 0)));
            }
            let file = fs::File::open(&result.path)?;
            if Some(InputVersion::of(&file.metadata()?)?) != version {
                return Err(modified(&result.path));
            }
            let text = read_utf8_limited(file, MAX_SOURCE_BYTES, metadata.len() as usize, None)?;
            result.validate()?;
            let document: LockDocument = serde_json::from_str(&text)?;
            if document.format != FORMAT
                || document.root != encode(&result.root)
                || document.identity != result.identity
            {
                return Err(modified(&result.path));
            }
            let reuse = version.is_some() && accepted_lock == version;
            let mut locations = super::output_plan::OutputLocations::default();
            let mut previous = None;
            let metadata_bytes = document
                .outputs
                .len()
                .checked_mul(std::mem::size_of::<(
                    PathBuf,
                    OwnedCss,
                    InputVersion,
                    fs::Metadata,
                )>())
                .ok_or_else(|| result.observations.overflow())?;
            result.observations.grow(metadata_bytes)?;
            result.outputs = Vec::with_capacity(document.outputs.len());
            for output in document.outputs {
                let path = decode(output.path.clone())?;
                if !path.is_absolute()
                    || path
                        .components()
                        .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
                    || previous.as_ref().is_some_and(|previous| previous >= &path)
                    || path == result.path
                    || !allowed(&result.root, &path)
                {
                    return Err(modified(&result.path));
                }
                previous = Some(path.clone());
                let accepted = if reuse { known(&path) } else { None };
                let metadata = if let Some(expected) = accepted {
                    let (canonical, metadata) =
                        locations.observe_known(&path, &path, Some(expected))?;
                    if canonical != path {
                        return Err(modified(&result.path));
                    }
                    metadata
                } else {
                    if location(&path)? != path {
                        return Err(modified(&result.path));
                    }
                    target_metadata(&path)?
                };
                if let Some(metadata) = metadata {
                    if accepted.is_none() || Some(InputVersion::of(&metadata)?) != accepted {
                        output.validate(&path, &metadata)?;
                    }
                    result
                        .outputs
                        .push((path, output, InputVersion::of(&metadata)?, metadata));
                }
            }
        }
        Ok(result)
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.outputs.iter().map(|(path, _, _, _)| path)
    }
    pub(crate) fn inherited(&self, path: &Path) -> Option<OwnedCss> {
        self.outputs
            .binary_search_by(|(key, _, _, _)| key.as_path().cmp(path))
            .ok()
            .map(|index| self.outputs[index].1.clone())
    }

    /// Fresh lock-load proof, scoped to this attempt; aliases must resolve again.
    pub(crate) fn observed(
        &self,
        path: &Path,
        accepted: &super::prepared_artifact::OutputIdentity,
    ) -> Option<&fs::Metadata> {
        if path != accepted.path {
            return None;
        }
        let index = self
            .outputs
            .binary_search_by(|(key, _, _, _)| key.as_path().cmp(path))
            .ok()?;
        let (_, _, version, metadata) = &self.outputs[index];
        (Some(*version) == accepted.version).then_some(metadata)
    }

    pub(crate) fn validate(&self) -> Result<(), GrimoireCssError> {
        if fs::canonicalize(&self.root)? != self.root
            || Identity::of(&self.root, &fs::metadata(&self.root)?)? != self.identity
            || target_metadata(&self.path)?
                .as_ref()
                .map(InputVersion::of)
                .transpose()?
                != self.version
        {
            return Err(GrimoireCssError::SourceChanged {
                path: self.path.clone(),
            });
        }
        for (path, _, expected, _) in &self.outputs {
            let metadata = target_metadata(path).map_err(|error| match error {
                GrimoireCssError::OutputConflict { .. } => {
                    GrimoireCssError::SourceChanged { path: path.clone() }
                }
                error => error,
            })?;
            if metadata.as_ref().map(InputVersion::of).transpose()? != Some(*expected) {
                return Err(GrimoireCssError::SourceChanged { path: path.clone() });
            }
        }
        Ok(())
    }

    pub(crate) fn prepare(
        &self,
        mut outputs: Vec<(PathBuf, OwnedCss)>,
    ) -> Result<PreparedArtifact, GrimoireCssError> {
        outputs.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        let document = LockDocument {
            format: FORMAT.into(),
            root: encode(&self.root),
            identity: self.identity.clone(),
            outputs: outputs.into_iter().map(|(_, output)| output).collect(),
        };
        PreparedArtifact::serialized(self.path.clone(), &document, document.json_size()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_json_size_matches_serde_for_native_bytes_and_integer_boundaries() {
        for path in [
            vec![],
            vec![0],
            (0..=255).collect::<Vec<u8>>(),
            "🧙/a.css".as_bytes().to_vec(),
        ] {
            for count in [0, 1, 9] {
                let identity = Identity {
                    device: 0,
                    inode: u64::MAX,
                    created: (u64::MAX, 999_999_999),
                };
                let document = LockDocument {
                    format: FORMAT.into(),
                    root: path.clone(),
                    identity: identity.clone(),
                    outputs: (0..count)
                        .map(|i| OwnedCss {
                            path: path.clone(),
                            identity: identity.clone(),
                            length: i,
                            fingerprint: u64::MAX,
                        })
                        .collect(),
                };
                let expected = serde_json::to_vec(&document).unwrap();
                assert_eq!(document.json_size().unwrap(), expected.len());
                let prepared = PreparedArtifact::serialized(
                    "lock".into(),
                    &document,
                    document.json_size().unwrap(),
                )
                .unwrap();
                assert_eq!(prepared.text().as_bytes(), expected);
            }
        }
    }

    #[test]
    fn streamed_fingerprint_matches_single_write_with_multibyte_and_partial_chunks() {
        let bytes = "abcdefé🧙".repeat(1907).into_bytes();
        for size in [1, 7, 8, 9, 8192] {
            let mut hash = DefaultHasher::new();
            for part in bytes.chunks(size) {
                hash.write(part);
            }
            assert_eq!(hash.finish(), fingerprint(&bytes));
        }
    }
}
