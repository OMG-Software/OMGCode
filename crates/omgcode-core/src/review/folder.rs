//! Writing a review folder.
//!
//! Every file of `pr/`, `fetched/`, and `review.json` goes through the file
//! broker's anchored exclusive create beneath a handle opened on the folder,
//! never through a path joined from host text. A path reaches here only as a
//! validated [`ReviewPath`](super::path::ReviewPath), and the writer creates
//! each missing directory one name at a time.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use omgcode_platform::broker::{RelativePath, Workspace};
use uuid::Uuid;

use super::error::ReviewError;
use super::model::{MAX_PR_BYTES, PR_METADATA_RESERVE};
use crate::workspace::DirectoryRecord;

/// The folders a new review folder starts with, parents first.
const BASE_DIRECTORIES: [&str; 6] = ["pr", "pr/base", "pr/head", "pr/diff", "fetched", "scratch"];

/// An open review folder.
pub struct ReviewFolder {
    workspace: Workspace,
    directories: HashSet<String>,
    pr_bytes: u64,
}

/// The fixed text of a write that found another entry under that name: a path
/// that the volume treats as the same as a stored one although this module's
/// case fold did not (NTFS and APFS compare names by tables of their own).
pub const COLLISION: &str = "a stored path collides with another";

/// Whether `error` is the collision of [`COLLISION`], which a caller records as
/// a version that cannot be stored instead of ending the fetch.
pub fn is_collision(error: &ReviewError) -> bool {
    matches!(error, ReviewError::Folder(text) if *text == COLLISION)
}

impl ReviewFolder {
    /// Create `<root>/<id>` with its base folders and open it. The caller owns
    /// the folder from here on: it must delete it when the review does not
    /// start.
    ///
    /// # Errors
    ///
    /// [`ReviewError::Folder`] with a fixed text.
    pub fn create(root: &Path, id: Uuid) -> Result<(Self, PathBuf), ReviewError> {
        crate::storage::create_private_directories(root)
            .map_err(|_| ReviewError::Folder("the reviews folder cannot be created"))?;
        let path = root.join(id.to_string());
        std::fs::create_dir(&path)
            .map_err(|_| ReviewError::Folder("the review folder cannot be created"))?;
        // From here the directory exists, so a failure deletes it again: the
        // caller never learns its path from an error.
        Self::open_created(root, id, path.clone())
            .inspect_err(|_| {
                let _ = std::fs::remove_dir_all(&path);
            })
            .map(|folder| (folder, path))
    }

    /// Identify and open the directory `create` just made, and make its base
    /// folders.
    fn open_created(root: &Path, id: Uuid, path: PathBuf) -> Result<Self, ReviewError> {
        let root_record = DirectoryRecord::capture(root)
            .map_err(|_| ReviewError::Folder("the reviews folder cannot be identified"))?;
        let folder_record = DirectoryRecord::capture(&path)
            .map_err(|_| ReviewError::Folder("the review folder cannot be identified"))?;
        // The record holds canonical paths: a folder reached through a link
        // differs, and the root must be the real data root's child.
        if folder_record.live_path().ok().as_deref()
            != Some(
                &root_record
                    .live_path()
                    .map_err(|_| ReviewError::Folder("the reviews folder cannot be identified"))?
                    .join(id.to_string()),
            )
        {
            return Err(ReviewError::Folder(
                "the review folder is not where expected",
            ));
        }
        let name = RelativePath::new(Path::new(&id.to_string()))
            .map_err(|_| ReviewError::Folder("the review folder name is invalid"))?;
        let opened = || {
            Workspace::open(
                root,
                root_record.live_identity()?,
                &name,
                folder_record.live_identity()?,
            )
        };
        let workspace =
            opened().map_err(|_| ReviewError::Folder("the review folder cannot be opened"))?;
        let mut folder = Self::from_workspace(workspace);
        for directory in BASE_DIRECTORIES {
            folder.make_directory(directory)?;
        }
        Ok(folder)
    }

    /// Wrap a workspace that an authorised review scope opened.
    pub fn from_workspace(workspace: Workspace) -> Self {
        Self {
            workspace,
            directories: HashSet::new(),
            pr_bytes: 0,
        }
    }

    /// The bytes written under `pr/` so far.
    pub const fn pr_bytes(&self) -> u64 {
        self.pr_bytes
    }

    /// Whether `bytes` more of a version or a diff fit the `pr/` budget, which
    /// keeps [`PR_METADATA_RESERVE`] free for the file list written after them.
    pub const fn pr_has_room(&self, bytes: u64) -> bool {
        self.pr_bytes.saturating_add(bytes) <= MAX_PR_BYTES - PR_METADATA_RESERVE
    }

    /// Create the file `relative` (`/`-separated, already validated) with
    /// `bytes`, creating each missing directory above it. A file that exists
    /// is an error: nothing is replaced.
    ///
    /// # Errors
    ///
    /// [`ReviewError::Folder`] with a fixed text.
    pub fn write(&mut self, relative: &str, bytes: &[u8]) -> Result<(), ReviewError> {
        let mut prefix = String::new();
        let mut parts = relative.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                break;
            }
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            self.make_directory(&prefix)?;
        }
        let path = RelativePath::new(Path::new(relative))
            .map_err(|_| ReviewError::Folder("a stored path is refused by the file broker"))?;
        self.workspace.create_new(&path, bytes).map_err(|error| {
            if error.is_name_conflict() {
                ReviewError::Folder(COLLISION)
            } else {
                ReviewError::Folder("a file cannot be created")
            }
        })?;
        if relative.starts_with("pr/") {
            self.pr_bytes = self.pr_bytes.saturating_add(bytes.len() as u64);
        }
        Ok(())
    }

    /// Read the file `relative`, at most `max` bytes.
    ///
    /// # Errors
    ///
    /// [`ReviewError::Folder`] with a fixed text.
    pub fn read(&self, relative: &str, max: usize) -> Result<Vec<u8>, ReviewError> {
        let path = RelativePath::new(Path::new(relative))
            .map_err(|_| ReviewError::Folder("a stored path is refused by the file broker"))?;
        self.workspace
            .read(&path, max)
            .map_err(|_| ReviewError::Folder("a file cannot be read"))
    }

    fn make_directory(&mut self, relative: &str) -> Result<(), ReviewError> {
        if self.directories.contains(relative) {
            return Ok(());
        }
        let path = RelativePath::new(Path::new(relative))
            .map_err(|_| ReviewError::Folder("a stored path is refused by the file broker"))?;
        match self.workspace.create_dir(&path) {
            Ok(()) => {}
            // A folder from an earlier call, or the model's own: fine. A file
            // of that name makes the next create fail instead.
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) if error.is_name_conflict() => {
                return Err(ReviewError::Folder(COLLISION));
            }
            Err(_) => return Err(ReviewError::Folder("a directory cannot be created")),
        }
        self.directories.insert(relative.to_owned());
        Ok(())
    }
}

/// Delete a review folder and everything in it, after the caller has checked
/// that the folder is the one its record names and dropped every
/// [`ReviewFolder`] on it (an open handle pins the folder on Windows).
/// Returns whether nothing is left.
///
/// Only core and the broker ever created entries here, and the broker makes
/// no link, so removal follows none: a link would be removed, not entered.
pub fn delete_folder(path: &Path) -> bool {
    delete_folder_with(path, remove_tree)
}

fn remove_tree(path: &Path) -> io::Result<()> {
    std::fs::remove_dir_all(path)
}

/// [`delete_folder`] with the removal given. A failure counts as success only
/// when nothing is at `path`: a `NotFound` error can name an entry inside the
/// folder (or, on Windows, a path component), and the folder is still there.
fn delete_folder_with(path: &Path, remove: impl FnOnce(&Path) -> io::Result<()>) -> bool {
    match remove(path) {
        Ok(()) => true,
        Err(_) => is_absent(path),
    }
}

/// Whether nothing, not even a link, is at `path`. A path that cannot be
/// examined is not absent.
pub fn is_absent(path: &Path) -> bool {
    matches!(
        std::fs::symlink_metadata(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_root() -> tempfile::TempDir {
        tempfile::tempdir().expect("temp dir")
    }

    #[test]
    fn the_pr_budget_keeps_room_for_the_file_list_written_after_the_versions() {
        let data = data_root();
        let root = data.path().join("reviews-v1");
        let (folder, _) = ReviewFolder::create(&root, Uuid::new_v4()).expect("create");
        let versions = MAX_PR_BYTES - PR_METADATA_RESERVE;
        assert!(folder.pr_has_room(versions));
        assert!(!folder.pr_has_room(versions + 1));
        assert!(!folder.pr_has_room(u64::MAX), "a sum cannot wrap");
    }

    #[test]
    fn a_folder_is_created_with_its_base_folders_and_never_replaces_a_file() {
        let data = data_root();
        let root = data.path().join("reviews-v1");
        let id = Uuid::new_v4();
        let (mut folder, path) = ReviewFolder::create(&root, id).expect("create");
        for directory in BASE_DIRECTORIES {
            assert!(path.join(directory).is_dir(), "{directory}");
        }
        folder
            .write("pr/head/src/a/b.rs", b"fn main() {}\n")
            .expect("write");
        assert_eq!(
            folder.read("pr/head/src/a/b.rs", 1024).expect("read"),
            b"fn main() {}\n"
        );
        assert_eq!(folder.pr_bytes(), 13);
        assert!(folder.write("pr/head/src/a/b.rs", b"x").is_err());
        // A file where a later path needs a directory is refused, not replaced.
        assert!(folder.write("pr/head/src/a/b.rs/c", b"x").is_err());
        assert_eq!(
            folder.read("pr/head/src/a/b.rs", 1024).expect("read"),
            b"fn main() {}\n"
        );
        // Writes outside the stored trees would be refused by the control
        // layer; this layer refuses only what the broker refuses.
        assert!(folder.write("pr/head/.OMGCode/x", b"x").is_err());
        // The open handle pins the folder on Windows, so close it first.
        drop(folder);
        assert!(delete_folder(&path));
        assert!(!path.exists());
        assert!(delete_folder(&path), "an absent folder counts as deleted");
    }

    #[test]
    fn an_entry_of_the_same_name_is_a_collision_and_no_other_failure_is() {
        let data = data_root();
        let root = data.path().join("reviews-v1");
        let (mut folder, path) = ReviewFolder::create(&root, Uuid::new_v4()).expect("create");
        folder.write("pr/head/a", b"first").expect("write");
        // The same name again, and a file where a folder is needed.
        for relative in ["pr/head/a", "pr/head/a/b"] {
            let error = folder.write(relative, b"second").expect_err(relative);
            assert!(is_collision(&error), "{relative}: {error:?}");
        }
        assert_eq!(folder.read("pr/head/a", 16).expect("read"), b"first");
        // A refusal by the broker is another failure.
        let error = folder
            .write("pr/head/.OMGCode/x", b"x")
            .expect_err("reserved");
        assert!(!is_collision(&error), "{error:?}");
        drop(folder);
        assert!(delete_folder(&path));
    }

    #[test]
    fn a_failed_removal_counts_only_when_nothing_is_left_at_the_folder() {
        let data = data_root();
        let root = data.path().join("reviews-v1");
        let (folder, path) = ReviewFolder::create(&root, Uuid::new_v4()).expect("create");
        drop(folder);
        let failure = |kind| move |_: &Path| Err(io::Error::from(kind));
        // `NotFound` from inside a folder that is still there is not success.
        assert!(!delete_folder_with(&path, failure(io::ErrorKind::NotFound)));
        assert!(!delete_folder_with(
            &path,
            failure(io::ErrorKind::PermissionDenied)
        ));
        assert!(path.is_dir());
        // The same error once the folder is gone is.
        assert!(delete_folder(&path));
        assert!(delete_folder_with(&path, failure(io::ErrorKind::NotFound)));
        assert!(is_absent(&path));
        assert!(!is_absent(&root));
    }

    #[test]
    fn a_failed_create_leaves_no_folder_behind() {
        let data = data_root();
        let root = data.path().join("reviews-v1");
        let id = Uuid::new_v4();
        // A file of the folder's name makes `create_dir` fail before anything
        // exists to remove, and the file is not touched.
        std::fs::create_dir_all(&root).expect("root");
        std::fs::write(root.join(id.to_string()), b"x").expect("file");
        assert!(ReviewFolder::create(&root, id).is_err());
        assert!(root.join(id.to_string()).is_file());
    }

    #[test]
    fn a_second_folder_with_the_same_id_is_refused() {
        let data = data_root();
        let root = data.path().join("reviews-v1");
        let id = Uuid::new_v4();
        let (folder, path) = ReviewFolder::create(&root, id).expect("create");
        assert!(ReviewFolder::create(&root, id).is_err());
        drop(folder);
        assert!(delete_folder(&path));
    }
}
