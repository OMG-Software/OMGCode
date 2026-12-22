//! Grant and revoke round trips on real NTFS or ReFS directories.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;
use crate::broker::windows::tests::create_junction_bounded;
use crate::container::{ContainerAccess, ContainerName, grant as public_grant};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A unique test container whose profile is deleted on drop, so test runs do
/// not leave per-user AppContainer profiles behind.
pub(crate) struct TestContainer(ContainerName);

impl std::ops::Deref for TestContainer {
    type Target = ContainerName;

    fn deref(&self) -> &ContainerName {
        &self.0
    }
}

impl Drop for TestContainer {
    fn drop(&mut self) {
        if let Err(error) = delete_profile(&self.0) {
            eprintln!("could not delete test profile {}: {error}", self.0.as_str());
        }
    }
}

pub(crate) fn unique_name() -> TestContainer {
    let count = NEXT.fetch_add(1, Ordering::Relaxed);
    TestContainer(
        ContainerName::new(&format!("OMGCode.Test.{}.{count}", std::process::id()))
            .expect("test container name"),
    )
}

pub(crate) fn identity(path: &Path) -> DirectoryIdentity {
    let directory = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .expect("open directory");
    directory_identity(&directory).expect("directory identity")
}

fn access(path: &Path, name: &ContainerName) -> Option<ContainerAccess> {
    granted_access(path, &derive_sid(name).expect("sid")).expect("granted access")
}

fn protected(path: &Path) -> bool {
    ObjectSecurity::read(&open_object(path).expect("object"))
        .expect("security")
        .dacl_protected()
        .expect("protection")
}

#[test]
fn derived_sids_are_stable_container_sids() {
    let name = unique_name();
    let first = sid_string(&derive_sid(&name).expect("sid")).expect("text");
    let second = sid_string(&derive_sid(&name).expect("sid")).expect("text");
    let other = sid_string(&derive_sid(&unique_name()).expect("sid")).expect("text");
    assert!(first.starts_with("S-1-15-2-"), "{first}");
    assert_eq!(first, second);
    assert_ne!(first, other);
    assert_eq!(
        crate::container::container_sid(&name).expect("public sid"),
        first
    );
}

#[test]
fn the_first_grant_creates_a_profile_that_can_be_deleted() {
    let root = tempfile::tempdir().expect("root");
    let name = unique_name();
    delete_profile(&name).expect("deleting a missing profile succeeds");
    assert!(!profile_exists(&name).expect("lookup"));
    grant(
        root.path(),
        identity(root.path()),
        &name,
        ContainerAccess::ReadExecute,
    )
    .expect("grant");
    assert!(profile_exists(&name).expect("lookup"));
    assert!(!ensure_profile(&name).expect("existing profile is kept"));
    revoke(root.path(), identity(root.path()), &name).expect("revoke");
    assert!(profile_exists(&name).expect("revocation keeps the profile"));
    delete_profile(&name).expect("delete");
    assert!(!profile_exists(&name).expect("lookup"));
}

/// A read-execute grant does not let the container change a folder or its
/// files; a read-write grant does, and so does one right alone, such as
/// adding a subdirectory, which a full write grant check would miss.
#[test]
fn any_change_right_counts_and_read_execute_does_not() {
    let root = tempfile::tempdir().expect("root");
    let folder = root.path().join("tools");
    fs::create_dir(&folder).expect("folder");
    let file = folder.join("gh.exe");
    fs::write(&file, b"program").expect("file");
    let name = unique_name();
    let sid = derive_sid(&name).expect("sid");
    let expected = identity(&folder);
    for path in [&folder, &file] {
        assert!(!may_change(path, &sid).expect("ungranted"));
    }
    grant(&folder, expected, &name, ContainerAccess::ReadExecute).expect("read grant");
    for path in [&folder, &file] {
        assert!(!may_change(path, &sid).expect("read-execute"));
    }
    grant(&folder, expected, &name, ContainerAccess::ReadWrite).expect("write grant");
    for path in [&folder, &file] {
        assert!(may_change(path, &sid).expect("read-write"));
    }
    let directory = open_granted_directory(&folder, expected).expect("directory");
    set_entry(
        &directory,
        &sid,
        SET_ACCESS,
        READ_EXECUTE_MASK | FILE_APPEND_DATA,
    )
    .expect("narrow entry");
    drop(directory);
    assert_eq!(access(&folder, &name), Some(ContainerAccess::ReadExecute));
    assert!(may_change(&folder, &sid).expect("add a subdirectory"));
    assert!(
        crate::container::may_change(&folder, &name).expect("public check"),
        "the public check reads the same entries"
    );
}

/// An explicit allow comes before an inherited deny for the same right, so
/// Windows grants the right; the change check counts the allow and ignores
/// the deny, which the subtracting mask would not.
#[test]
fn an_explicit_allow_before_an_inherited_deny_counts_as_a_change_right() {
    let root = tempfile::tempdir().expect("root");
    let parent = root.path().join("tools");
    let child = parent.join("gh");
    fs::create_dir_all(&child).expect("folders");
    let name = unique_name();
    let sid = derive_sid(&name).expect("sid");
    grant(
        &parent,
        identity(&parent),
        &name,
        ContainerAccess::ReadExecute,
    )
    .expect("creates the profile");
    let directory = open_granted_directory(&parent, identity(&parent)).expect("parent");
    set_entry(
        &directory,
        &sid,
        windows_sys::Win32::Security::Authorization::DENY_ACCESS,
        FILE_WRITE_DATA,
    )
    .expect("inherited deny");
    drop(directory);
    let directory = open_granted_directory(&child, identity(&child)).expect("child");
    set_entry(
        &directory,
        &sid,
        SET_ACCESS,
        READ_EXECUTE_MASK | FILE_WRITE_DATA,
    )
    .expect("explicit allow");
    drop(directory);
    let object = open_object(&child).expect("child");
    let masks = entry_masks(&object, &[&sid]).expect("masks");
    assert_ne!(
        masks.allowed & FILE_WRITE_DATA,
        0,
        "the explicit allow is read"
    );
    assert_ne!(masks.denied & FILE_WRITE_DATA, 0, "the deny is inherited");
    assert_eq!(
        allowed_mask(&object, &[&sid]).expect("mask") & FILE_WRITE_DATA,
        0
    );
    assert!(may_change(&child, &sid).expect("change check"));
}

/// A conditional allow entry, whose trustee and rights are not read here,
/// counts as a change right, so a folder that carries one is refused.
#[test]
fn a_conditional_allow_entry_counts_as_a_change_right() {
    use crate::private_store::windows::{apply_security, read_security};
    use windows_sys::Win32::Storage::FileSystem::WRITE_OWNER;

    let root = tempfile::tempdir().expect("root");
    let folder = root.path().join("gh");
    fs::create_dir(&folder).expect("folder");
    let name = unique_name();
    let sid = derive_sid(&name).expect("sid");
    grant(
        &folder,
        identity(&folder),
        &name,
        ContainerAccess::ReadExecute,
    )
    .expect("creates the profile");
    assert!(!may_change(&folder, &sid).expect("read-execute"));
    let handle = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | WRITE_OWNER)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&folder)
        .expect("security handle");
    let current = read_security(&handle).expect("security");
    let text = sid_string(&sid).expect("sid text");
    apply_security(
        &handle,
        &format!("{current}(XA;;FW;;;{text};(@User.Title == \"x\"))"),
    )
    .expect("conditional allow");
    drop(handle);
    let object = open_object(&folder).expect("folder");
    let masks = entry_masks(&object, &[&sid]).expect("masks");
    assert_eq!(masks.allowed & FILE_WRITE_DATA, 0, "no plain write entry");
    assert!(may_change(&folder, &sid).expect("change check"));
}

/// Add one entry, as SDDL, after the folder's current entries.
fn append_entry(folder: &Path, entry: &str) {
    use crate::private_store::windows::{apply_security, read_security};
    use windows_sys::Win32::Storage::FileSystem::WRITE_OWNER;

    let handle = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | WRITE_OWNER)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .expect("security handle");
    let current = read_security(&handle).expect("security");
    apply_security(&handle, &format!("{current}{entry}")).expect("entry");
}

/// A write entry for a principal that only the user's check reads, such as
/// `Everyone`, or for a capability a run never holds, gives the container
/// nothing; one for all (or all restricted) application packages or for
/// `internetClient`, which a networked run holds, does.
#[test]
fn broad_principals_count_only_when_they_reach_the_container() {
    let name = unique_name();
    let sid = derive_sid(&name).expect("sid");
    for (entry, changes) in [
        ("(A;;FW;;;WD)", false),
        ("(A;;FW;;;BU)", false),
        ("(A;;FW;;;S-1-15-2-1)", true),
        ("(A;;FW;;;S-1-15-2-2)", true),
        ("(A;;FW;;;S-1-15-3-1)", true),
        // A capability a run is never started with, as another app's on a
        // user folder.
        (
            "(A;;FW;;;S-1-15-3-3557520199-3666692283-3112367039-3524159787-2791857073-3163583606-3692855932)",
            false,
        ),
    ] {
        let root = tempfile::tempdir().expect("root");
        let folder = root.path().join("gh");
        fs::create_dir(&folder).expect("folder");
        assert!(!may_change(&folder, &sid).expect("before"), "{entry}");
        append_entry(&folder, entry);
        assert_eq!(
            may_change(&folder, &sid).expect("after"),
            changes,
            "{entry}"
        );
    }
}

/// A deny read before an allow removes the rights it names: an explicit deny
/// of every write right keeps an inherited read-write grant from changing the
/// folder, while a deny of one right leaves the others.
#[test]
fn a_deny_before_an_allow_removes_the_rights_it_names() {
    let root = tempfile::tempdir().expect("root");
    let parent = root.path().join("tools");
    let child = parent.join("gh");
    fs::create_dir_all(&child).expect("folders");
    let name = unique_name();
    let sid = derive_sid(&name).expect("sid");
    grant(
        &parent,
        identity(&parent),
        &name,
        ContainerAccess::ReadWrite,
    )
    .expect("grant");
    assert!(may_change(&child, &sid).expect("inherited read-write"));
    let deny = |mask| {
        let directory = open_granted_directory(&child, identity(&child)).expect("child");
        set_entry(
            &directory,
            &sid,
            windows_sys::Win32::Security::Authorization::DENY_ACCESS,
            mask,
        )
        .expect("explicit deny");
    };
    deny(FILE_WRITE_DATA);
    assert!(may_change(&child, &sid).expect("other write rights remain"));
    deny(CHANGE_MASK);
    assert!(!may_change(&child, &sid).expect("every write right denied"));
}

#[test]
fn grants_propagate_to_children_and_revocation_removes_them() {
    let root = tempfile::tempdir().expect("root");
    let granted = root.path().join("workspace");
    let nested = granted.join("nested");
    fs::create_dir_all(&nested).expect("tree");
    let file = nested.join("file.txt");
    fs::write(&file, b"data").expect("file");
    let name = unique_name();
    let expected = identity(&granted);

    assert_eq!(access(&granted, &name), None);
    assert_eq!(access(&file, &name), None);

    public_grant(&granted, expected, &name, ContainerAccess::ReadExecute).expect("read grant");
    for path in [&granted, &nested, &file] {
        assert_eq!(access(path, &name), Some(ContainerAccess::ReadExecute));
    }
    // A second grant replaces the entry instead of adding one.
    grant(&granted, expected, &name, ContainerAccess::ReadWrite).expect("write grant");
    for path in [&granted, &nested, &file] {
        assert_eq!(access(path, &name), Some(ContainerAccess::ReadWrite));
    }
    let sid = derive_sid(&name).expect("sid");
    let directory = open_object(&granted).expect("granted");
    assert_eq!(
        explicit_entries(&directory, &sid).expect("entries"),
        [Explicit::Allowed {
            flags: GRANT_INHERITANCE,
            mask: READ_WRITE_MASK
        }]
    );
    // New children inherit the entry without another grant.
    let later = granted.join("later.txt");
    fs::write(&later, b"later").expect("later file");
    assert_eq!(access(&later, &name), Some(ContainerAccess::ReadWrite));

    revoke(&granted, expected, &name).expect("revoke");
    for path in [&granted, &nested, &file, &later] {
        assert_eq!(access(path, &name), None, "{}", path.display());
    }
    assert!(
        explicit_entries(&directory, &sid)
            .expect("entries")
            .is_empty()
    );
    // Revoking again is a confirmed no-op.
    revoke(&granted, expected, &name).expect("second revoke");
    assert_eq!(fs::read(&file).expect("data unchanged"), b"data");
}

#[test]
fn grants_keep_the_protection_state_and_other_entries() {
    let root = tempfile::tempdir().expect("root");
    let granted = root.path().join("workspace");
    fs::create_dir(&granted).expect("directory");
    let before = protected(&granted);
    let user = crate::private_store::windows::current_user_sid().expect("user");
    let user_mask = allowed_mask(&open_object(&granted).expect("object"), &[&user]).expect("mask");
    let name = unique_name();
    grant(
        &granted,
        identity(&granted),
        &name,
        ContainerAccess::ReadWrite,
    )
    .expect("grant");
    assert_eq!(protected(&granted), before);
    assert_eq!(
        allowed_mask(&open_object(&granted).expect("object"), &[&user]).expect("mask"),
        user_mask
    );
    revoke(&granted, identity(&granted), &name).expect("revoke");
    assert_eq!(protected(&granted), before);
}

#[test]
fn propagation_does_not_follow_junctions_out_of_the_grant() {
    let root = tempfile::tempdir().expect("root");
    let granted = root.path().join("workspace");
    let outside = root.path().join("outside");
    fs::create_dir(&granted).expect("granted");
    fs::create_dir(&outside).expect("outside");
    let secret = outside.join("secret.txt");
    fs::write(&secret, b"secret").expect("secret");
    let link = granted.join("link");
    create_junction_bounded(&link, &outside).expect("junction");
    let name = unique_name();

    grant(
        &granted,
        identity(&granted),
        &name,
        ContainerAccess::ReadWrite,
    )
    .expect("grant");
    assert_eq!(access(&outside, &name), None);
    assert_eq!(access(&secret, &name), None);
    let error = granted_access(&link, &derive_sid(&name).expect("sid"))
        .expect_err("a junction is refused as a confinement path");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    revoke(&granted, identity(&granted), &name).expect("revoke");
}

#[test]
fn hard_links_carry_a_grant_to_their_other_names() {
    // A hard link shares one security descriptor, so propagation reaches the
    // file under every name. This records the documented limit; it is why
    // same-user actors are not isolated from grants.
    let root = tempfile::tempdir().expect("root");
    let granted = root.path().join("workspace");
    let outside = root.path().join("outside");
    fs::create_dir(&granted).expect("granted");
    fs::create_dir(&outside).expect("outside");
    let original = outside.join("shared.txt");
    fs::write(&original, b"shared").expect("original");
    fs::hard_link(&original, granted.join("linked.txt")).expect("hard link");
    let name = unique_name();

    grant(
        &granted,
        identity(&granted),
        &name,
        ContainerAccess::ReadExecute,
    )
    .expect("grant");
    assert_eq!(access(&original, &name), Some(ContainerAccess::ReadExecute));
    revoke(&granted, identity(&granted), &name).expect("revoke");
}

#[test]
fn grants_refuse_a_replaced_or_unsuitable_directory() {
    let root = tempfile::tempdir().expect("root");
    let first = root.path().join("first");
    let second = root.path().join("second");
    fs::create_dir(&first).expect("first");
    fs::create_dir(&second).expect("second");
    let file = root.path().join("file.txt");
    fs::write(&file, b"x").expect("file");
    let link = root.path().join("link");
    create_junction_bounded(&link, &first).expect("junction");
    let name = unique_name();
    let expected = identity(&first);

    let replaced =
        grant(&second, expected, &name, ContainerAccess::ReadWrite).expect_err("another directory");
    assert_eq!(replaced.kind(), io::ErrorKind::InvalidInput);
    grant(&link, expected, &name, ContainerAccess::ReadWrite).expect_err("a junction");
    grant(&file, expected, &name, ContainerAccess::ReadWrite).expect_err("a file");
    grant(
        Path::new("relative"),
        expected,
        &name,
        ContainerAccess::ReadWrite,
    )
    .expect_err("a relative path");
    revoke(&second, expected, &name).expect_err("revoke checks identity too");
    assert_eq!(access(&first, &name), None);
    assert_eq!(access(&second, &name), None);
}

#[test]
fn all_packages_entries_count_toward_access() {
    let windows = std::env::var_os("SystemRoot").expect("SystemRoot");
    let system = Path::new(&windows).join("System32");
    assert_eq!(
        access(&system, &unique_name()),
        Some(ContainerAccess::ReadExecute),
        "System32 is readable by every application package"
    );
}

/// Whether `folder` is on ReFS, where CI also runs these tests and a folder
/// is never found by its identity (ADR-0181).
fn on_refs(folder: &Path) -> bool {
    let directory = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .expect("open directory");
    require_supported_filesystem(&directory, VolumeRole::ContainerGrant).expect("filesystem")
        == WindowsFilesystem::Refs
}

fn assert_refused_on_refs(recorded: &Path, expected: DirectoryIdentity, name: &ContainerName) {
    let located = locate_by_identity(recorded, expected).expect_err("not looked for");
    assert_eq!(located.kind(), io::ErrorKind::Unsupported);
    let revoked = revoke_by_identity(recorded, expected, name).expect_err("not revoked");
    assert_eq!(revoked.kind(), io::ErrorKind::Unsupported);
}

/// A folder that was moved on its drive is found by its identity and loses
/// its entry there; one put at its old path is never changed. On ReFS it is
/// refused and nothing changes.
#[test]
fn a_moved_folder_is_revoked_by_its_identity() {
    let name = unique_name();
    let base = tempfile::tempdir().expect("base");
    let recorded = base.path().join("release");
    let moved = base.path().join("moved");
    fs::create_dir(&recorded).expect("folder");
    fs::write(recorded.join("file"), b"x").expect("child");
    let expected = identity(&recorded);
    public_grant(&recorded, expected, &name, ContainerAccess::ReadExecute).expect("grant");
    fs::rename(&recorded, &moved).expect("move");
    fs::create_dir(&recorded).expect("another folder at the path");
    public_grant(
        &recorded,
        identity(&recorded),
        &name,
        ContainerAccess::ReadExecute,
    )
    .expect("grant the other folder");

    if on_refs(base.path()) {
        assert_refused_on_refs(&recorded, expected, &name);
        assert_eq!(access(&moved, &name), Some(ContainerAccess::ReadExecute));
        assert_eq!(access(&recorded, &name), Some(ContainerAccess::ReadExecute));
        return;
    }
    assert_eq!(
        locate_by_identity(&recorded, expected).expect("located"),
        RecordedDirectory::Found
    );
    assert!(revoke(&recorded, expected, &name).is_err());
    assert_eq!(
        revoke_by_identity(&recorded, expected, &name).expect("revoked"),
        RecordedDirectory::Found
    );

    assert_eq!(access(&moved, &name), None);
    assert_eq!(access(&moved.join("file"), &name), None);
    assert_eq!(access(&recorded, &name), Some(ContainerAccess::ReadExecute));
}

/// A deleted folder is reported gone, also when another folder took its
/// path; a folder on another volume is never reported gone, and neither is
/// one on ReFS.
#[test]
fn a_deleted_folder_is_gone_and_another_volume_is_not_an_answer() {
    let name = unique_name();
    let base = tempfile::tempdir().expect("base");
    let recorded = base.path().join("release");
    fs::create_dir(&recorded).expect("folder");
    let expected = identity(&recorded);
    fs::remove_dir(&recorded).expect("delete");
    fs::create_dir(&recorded).expect("another folder at the path");

    if on_refs(base.path()) {
        assert_refused_on_refs(&recorded, expected, &name);
        return;
    }
    assert_eq!(
        locate_by_identity(&recorded, expected).expect("located"),
        RecordedDirectory::Gone
    );
    assert_eq!(
        revoke_by_identity(&recorded, expected, &name).expect("nothing to remove"),
        RecordedDirectory::Gone
    );
    let elsewhere = DirectoryIdentity {
        volume: expected.volume ^ 1,
        ..expected
    };
    assert!(locate_by_identity(&recorded, elsewhere).is_err());
}
