//! A metadata observation is a version hint, separate from canonical identity.
use crate::core::GrimoireCssError;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{fs::Metadata, time::SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InputVersion {
    length: u64,
    modified: SystemTime,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    changed: (i64, i64),
}

impl InputVersion {
    #[cfg(unix)]
    pub(crate) fn native_id(&self) -> (u64, u64) {
        (self.device, self.inode)
    }

    /// A known own hardlink/rename changes ctime. Check the other observations
    /// before refreshing the full version at that operation boundary.
    pub(crate) fn same_payload_version(
        &self,
        metadata: &Metadata,
    ) -> Result<bool, GrimoireCssError> {
        // The metadata of the standard library holds no file identity on Windows. Length and
        // write time decide there, as in the comparison of two versions.
        Ok((cfg!(not(unix)) || self.same_file(metadata))
            && self.length == metadata.len()
            && self.modified == metadata.modified()?)
    }

    /// Whether both are known to be one file; never known without a native identity.
    pub(crate) fn same_file(&self, metadata: &Metadata) -> bool {
        #[cfg(unix)]
        {
            self.device == metadata.dev() && self.inode == metadata.ino()
        }
        #[cfg(not(unix))]
        {
            let _ = metadata;
            false
        }
    }

    pub(crate) fn of(metadata: &Metadata) -> Result<Self, GrimoireCssError> {
        Ok(Self {
            length: metadata.len(),
            modified: metadata.modified()?,
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
            #[cfg(unix)]
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }
}
