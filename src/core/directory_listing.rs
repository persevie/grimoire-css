//! Owned sorted provider results with admission before retaining paths/vector slots.
use super::{
    GrimoireCssError,
    metadata_budget::{MetadataBudget, MetadataReservation},
};
use std::{
    ops::Deref,
    path::{Path, PathBuf},
    sync::Arc,
};

/// One owned entry of an admitted listing.
pub(crate) trait ListingEntry: Ord {
    /// Heap bytes that the entry owns. They are charged with the entry's vector slot.
    fn owned_bytes(&self) -> usize;
}

impl ListingEntry for PathBuf {
    fn owned_bytes(&self) -> usize {
        self.capacity()
    }
}

/// The type of a directory entry as the directory stream reports it. A link is not followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum EntryType {
    File,
    Directory,
    Symlink,
    Other,
}

/// A path of a discovery listing and its type. `kind` is `None` for a path that the author
/// wrote (a pattern part without wildcards, `.` or `..`): discovery resolves it in full.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ListedPath {
    pub(crate) path: Box<Path>,
    pub(crate) kind: Option<EntryType>,
}

impl ListingEntry for ListedPath {
    fn owned_bytes(&self) -> usize {
        self.path.as_os_str().len()
    }
}

/// The admission of one listing, shared by the listing and every entry moved out of it.
#[derive(Debug)]
struct ListingOwner {
    /// The listed directory was opened at a canonical path equal to the path it was listed
    /// under, so an entry that is not a link is its own canonical path.
    derivable: bool,
    reservation: MetadataReservation,
}

#[derive(Debug)]
pub(crate) struct DirectoryListing<E = PathBuf> {
    entries: Vec<E>,
    owner: Arc<ListingOwner>,
}

impl<E: ListingEntry> DirectoryListing<E> {
    pub(crate) fn capture(
        entries: impl IntoIterator<Item = Result<E, GrimoireCssError>>,
        budget: &Arc<MetadataBudget>,
    ) -> Result<Self, GrimoireCssError> {
        Self::capture_in(false, entries, budget)
    }

    /// Admits the entries of a directory listing. `derivable` tells whether the directory was
    /// listed under its canonical path.
    pub(crate) fn capture_in(
        derivable: bool,
        entries: impl IntoIterator<Item = Result<E, GrimoireCssError>>,
        budget: &Arc<MetadataBudget>,
    ) -> Result<Self, GrimoireCssError> {
        // Drop partial entries before returning their reservation on every error.
        let mut reservation = budget.reservation();
        let mut kept = Vec::new();
        let mut admitted_slots = 0usize;
        for entry in entries {
            let entry = entry?;
            let next_slots = if kept.len() == admitted_slots {
                admitted_slots
                    .checked_mul(2)
                    .map(|slots| slots.max(4))
                    .ok_or_else(|| reservation.overflow())?
            } else {
                admitted_slots
            };
            let slot_bytes = (next_slots - admitted_slots)
                .checked_mul(size_of::<E>())
                .ok_or_else(|| reservation.overflow())?;
            let additional = slot_bytes
                .checked_add(entry.owned_bytes())
                .ok_or_else(|| reservation.overflow())?;
            reservation.grow(additional)?;
            if next_slots != admitted_slots {
                kept.try_reserve_exact(next_slots - kept.len())
                    .map_err(|error| {
                        GrimoireCssError::RuntimeError(format!(
                            "Directory listing allocation failed: {error}"
                        ))
                    })?;
                admitted_slots = next_slots;
            }
            kept.push(entry);
        }
        kept.sort_unstable();
        Ok(Self {
            entries: kept,
            owner: Arc::new(ListingOwner {
                derivable,
                reservation,
            }),
        })
    }

    /// Whether the directory was listed under its canonical path.
    pub(crate) fn derivable(&self) -> bool {
        self.owner.derivable
    }

    /// The metadata bytes that admit this listing.
    pub(crate) fn admitted_bytes(&self) -> usize {
        self.owner.reservation.bytes()
    }

    pub(crate) fn retain(&mut self, predicate: impl FnMut(&E) -> bool) {
        self.entries.retain(predicate);
    }

    /// Admits copies of the entries that `predicate` selects, with this listing's `derivable`
    /// mark. The copies are charged as entries of a listing of their own.
    pub(crate) fn select(
        &self,
        predicate: impl Fn(&E) -> bool,
        budget: &Arc<MetadataBudget>,
    ) -> Result<Self, GrimoireCssError>
    where
        E: Clone,
    {
        Self::capture_in(
            self.owner.derivable,
            self.entries
                .iter()
                .filter(|entry| predicate(entry))
                .cloned()
                .map(Ok),
            budget,
        )
    }
}

impl<E> Deref for DirectoryListing<E> {
    type Target = [E];
    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

/// A moved listing entry keeps its listing's original admission alive.
#[derive(Debug)]
pub(crate) struct DirectoryPath<E = PathBuf> {
    entry: E,
    owner: Arc<ListingOwner>,
}

impl<E> DirectoryPath<E> {
    /// Whether the directory that listed this entry was listed under its canonical path.
    pub(crate) fn derivable(&self) -> bool {
        self.owner.derivable
    }
}

impl<E> Deref for DirectoryPath<E> {
    type Target = E;
    fn deref(&self) -> &Self::Target {
        &self.entry
    }
}

impl AsRef<Path> for DirectoryPath {
    fn as_ref(&self) -> &Path {
        &self.entry
    }
}

pub(crate) struct DirectoryPaths<E = PathBuf> {
    entries: std::vec::IntoIter<E>,
    owner: Arc<ListingOwner>,
}

impl<E> Iterator for DirectoryPaths<E> {
    type Item = DirectoryPath<E>;
    fn next(&mut self) -> Option<Self::Item> {
        self.entries.next().map(|entry| DirectoryPath {
            entry,
            owner: self.owner.clone(),
        })
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.entries.size_hint()
    }
}

impl<E> DoubleEndedIterator for DirectoryPaths<E> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.entries.next_back().map(|entry| DirectoryPath {
            entry,
            owner: self.owner.clone(),
        })
    }
}

impl<E> IntoIterator for DirectoryListing<E> {
    type Item = DirectoryPath<E>;
    type IntoIter = DirectoryPaths<E>;
    fn into_iter(self) -> Self::IntoIter {
        DirectoryPaths {
            entries: self.entries.into_iter(),
            owner: self.owner,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::source_store::SourceStore;
    use std::{fs, io, sync::Barrier};

    fn fixture(names: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("entries");
        fs::create_dir(&directory).unwrap();
        for name in names {
            fs::write(directory.join(name), "").unwrap();
        }
        (root, directory)
    }

    fn single_charge(directory: &Path) -> usize {
        // Independently use the provider's native Path::join storage and the
        // specified initial four vector slots; do not call candidate admission.
        directory.join("alpha").capacity() + 4 * size_of::<PathBuf>()
    }

    fn limited(error: GrimoireCssError, limit: usize) {
        assert!(matches!(error, GrimoireCssError::ResourceLimit {
            resource: "discovery metadata bytes", limit: actual, ..
        } if actual == limit));
    }

    #[test]
    fn actual_listing_exact_path_and_slot_growth_boundaries_release_partial_results() {
        let (root, directory) = fixture(&["alpha"]);
        let limit = single_charge(&directory);
        let budget = Arc::new(MetadataBudget::new(limit));
        let store = SourceStore::with_metadata_budget(root.path(), &budget);
        let first = store.directory_entries(&directory).unwrap();
        assert_eq!(&*first, &[directory.join("alpha")]);
        drop(first);
        fs::write(directory.join("bravo"), "").unwrap();
        limited(store.directory_entries(&directory).unwrap_err(), limit);
        fs::remove_file(directory.join("bravo")).unwrap();
        assert_eq!(store.directory_entries(&directory).unwrap().len(), 1);

        for name in ["bravo", "delta", "gamma"] {
            fs::write(directory.join(name), "").unwrap();
        }
        let path_bytes = directory.join("alpha").capacity();
        // Enough for five paths and four slots; the fifth path needs eight slots.
        let limit = 5 * path_bytes + 4 * size_of::<PathBuf>();
        let store =
            SourceStore::with_metadata_budget(root.path(), &Arc::new(MetadataBudget::new(limit)));
        assert_eq!(store.directory_entries(&directory).unwrap().len(), 4);
        fs::write(directory.join("omega"), "").unwrap();
        limited(store.directory_entries(&directory).unwrap_err(), limit);
        fs::remove_file(directory.join("omega")).unwrap();
        assert_eq!(store.directory_entries(&directory).unwrap().len(), 4);
    }

    #[test]
    fn admission_stops_before_an_iterator_is_drained_with_a_former_collect_control() {
        fn entries<'a>(
            directory: &'a Path,
            calls: &'a mut usize,
        ) -> impl Iterator<Item = Result<PathBuf, GrimoireCssError>> + 'a {
            std::iter::from_fn(move || {
                *calls += 1;
                match *calls {
                    1 => Some(Ok(directory.join("alpha"))),
                    2 => Some(Ok(directory.join("bravo"))),
                    3 => Some(Err(io::Error::from(io::ErrorKind::UnexpectedEof).into())),
                    _ => None,
                }
            })
        }
        let (_root, directory) = fixture(&[]);
        let budget = Arc::new(MetadataBudget::new(single_charge(&directory)));
        let mut calls = 0;
        limited(
            DirectoryListing::capture(entries(&directory, &mut calls), &budget).unwrap_err(),
            single_charge(&directory),
        );
        assert_eq!(
            calls, 2,
            "admission stops before asking the provider for later entries"
        );
        calls = 0;
        let former: Result<Vec<_>, _> = entries(&directory, &mut calls).collect();
        assert!(
            matches!(former, Err(GrimoireCssError::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof)
        );
        assert_eq!(
            calls, 3,
            "the former unadmitted collect crosses the quota boundary"
        );
    }

    #[test]
    fn moved_paths_keep_cross_store_admission_after_the_iterator_is_dropped() {
        let (root, directory) = fixture(&["alpha"]);
        let limit = single_charge(&directory);
        let budget = Arc::new(MetadataBudget::new(limit));
        let first_store = SourceStore::with_metadata_budget(root.path(), &budget);
        let other_store = SourceStore::with_metadata_budget(root.path(), &budget);
        let mut paths = first_store
            .directory_entries(&directory)
            .unwrap()
            .into_iter();
        let retained = paths.next().unwrap();
        drop(paths);
        drop(first_store);
        limited(
            other_store.directory_entries(&directory).unwrap_err(),
            limit,
        );
        assert_eq!(retained.as_ref(), directory.join("alpha"));
        drop(retained);
        assert_eq!(other_store.directory_entries(&directory).unwrap().len(), 1);
    }

    #[test]
    fn concurrent_actual_stores_cannot_overbook_listing_capacity() {
        let (root, directory) = fixture(&["alpha"]);
        let budget = Arc::new(MetadataBudget::new(single_charge(&directory)));
        let start = Barrier::new(2);
        let held = Barrier::new(2);
        let results = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let (root, directory, budget, start, held) =
                        (&root, &directory, &budget, &start, &held);
                    scope.spawn(move || {
                        let store = SourceStore::with_metadata_budget(root.path(), budget);
                        start.wait();
                        let result = store.directory_entries(directory);
                        held.wait();
                        result
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|child| child.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(results.iter().filter(|result| result.is_err()).count(), 1);
        drop(results);
        let store = SourceStore::with_metadata_budget(root.path(), &budget);
        assert_eq!(store.directory_entries(&directory).unwrap().len(), 1);
    }

    #[test]
    fn iteration_failure_releases_its_partial_charge_without_refunding_other_owners() {
        let (root, directory) = fixture(&["alpha"]);
        let limit = single_charge(&directory);
        let budget = Arc::new(MetadataBudget::new(2 * limit));
        let store = SourceStore::with_metadata_budget(root.path(), &budget);
        let held = store.directory_entries(&directory).unwrap();
        let failure = DirectoryListing::capture(
            [
                Ok(directory.join("alpha")),
                Err(io::Error::from(io::ErrorKind::PermissionDenied).into()),
            ],
            &budget,
        )
        .unwrap_err();
        assert!(
            matches!(failure, GrimoireCssError::Io(error) if error.kind() == io::ErrorKind::PermissionDenied)
        );
        let second = store.directory_entries(&directory).unwrap();
        limited(store.directory_entries(&directory).unwrap_err(), 2 * limit);
        drop(second);
        drop(held);
        assert_eq!(store.directory_entries(&directory).unwrap().len(), 1);
    }

    #[test]
    fn empty_and_filtered_listings_keep_explicit_ownership() {
        let (root, directory) = fixture(&[]);
        let empty_store =
            SourceStore::with_metadata_budget(root.path(), &Arc::new(MetadataBudget::new(0)));
        assert!(
            empty_store
                .directory_entries(&directory)
                .unwrap()
                .is_empty()
        );
        fs::write(directory.join("alpha"), "").unwrap();
        let limit = single_charge(&directory);
        let budget = Arc::new(MetadataBudget::new(limit));
        let store = SourceStore::with_metadata_budget(root.path(), &budget);
        let mut filtered = store.directory_entries(&directory).unwrap();
        filtered.retain(|_| false);
        assert!(filtered.is_empty());
        limited(store.directory_entries(&directory).unwrap_err(), limit);
        drop(filtered);
        assert_eq!(store.directory_entries(&directory).unwrap().len(), 1);
    }
}
