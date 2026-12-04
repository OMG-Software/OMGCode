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
use super::model::MAX_PR_BYTES;
use crate::workspace::DirectoryRecord;

/// The folders a new review folder starts with, parents first.
const BASE_DIRECTORIES: [&str; 6] = ["pr", "pr/base", "pr/head", "pr/diff", "fetched", "scratch"];

/// An open review folder.
pub struct ReviewFolder {
    workspace: Workspace,
    directories: HashSet<String>,
    pr_bytes: u64,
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
        let workspace = Workspace::open(
            root,
            root_record.native_identity(),
            &name,
            folder_record.native_identity(),
        )
        .map_err(|_| ReviewError::Folder("the review folder cannot be opened"))?;
        let mut folder = Self::from_workspace(workspace);
        for directory in BASE_DIRECTORIES {
            folder.make_directory(directory)?;
        }
        Ok((folder, path))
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

    /// Whether `bytes` more fit the `pr/` budget.
    pub const fn pr_has_room(&self, bytes: u64) -> bool {
        self.pr_bytes.saturating_add(bytes) <= MAX_PR_BYTES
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
        self.workspace
            .create_new(&path, bytes)
            .map_err(|_| ReviewError::Folder("a file cannot be created"))?;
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
    match std::fs::remove_dir_all(path) {
        Ok(()) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_root() -> tempfile::TempDir {
        tempfile::tempdir().expect("temp dir")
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
