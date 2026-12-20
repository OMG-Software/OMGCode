# 0170: Match a recorded Linux folder by filesystem ID across a reboot

- Status: Accepted
- Date: 2026-12-19
- Amends: [ADR-0012](0012-separate-workspace-settings-from-execution-authority.md)
  (a folder record stores native directory identity and creation time) and
  [ADR-0135](0135-bind-linux-landlock-rules-to-the-checked-folders.md)
  (a checked folder's identity is its device and inode on Linux)

## Context

A folder record (`DirectoryRecord`) stores a folder's canonical path,
volume, file identifier, and creation time. Every check that the folder is
still the one recorded compares all four with the live folder. On Linux the
volume is the device number, `st_dev`.

btrfs reports a subvolume's device number from an anonymous device that the
kernel allocates when the subvolume is first used after mounting. The order
of those allocations depends on the boot, so the number can change after a
reboot. Fedora installs `/home` and `/` as btrfs subvolumes.

An operator on Fedora 45 could not create a session:
`container grant refused: a Claude Code connection's sign-in folder changed
since it was recorded`. The connection's sign-in folder,
`~/.local/share/omgcode-claude-code/<id>`, was recorded with device 55 at
00:13. The machine rebooted at 01:11, and the folder now reported device 52
with the same inode and the same creation time to the nanosecond. Folder
records that the same operator had added earlier showed device 40. Every
check of such a record failed, and the session worktree's check of every
Claude Code sign-in folder refused the session (ADR-0164). The workspaces
on an ext4 partition, whose device number is the partition's, were not
affected.

`statfs` reports a filesystem identifier, `f_fsid`. btrfs derives it from
the filesystem UUID and the subvolume's root identifier, ext4 from the
filesystem UUID, and XFS from the data device. None of them depends on the
order of mounting. On the affected machine `/home` and `/` reported
different values, as did an ext4 partition and tmpfs. A filesystem that has
none, such as FUSE, reports zero.

## Decision

1. `omgcode_platform::stable_volume_key` returns a handle's `f_fsid` on
   Linux, through `fstatvfs`, and `None` when it is zero or on any other
   platform. The Windows volume serial number already persists.
2. A folder record captured from now on also stores that value as
   `volume_key`, written only when present. Records without it, including
   every record written before 0.108.1, still read.
3. Two records name the same folder when their file identifiers and creation
   times are equal and they are on the same volume. They are on the same
   volume when both have a `volume_key`, the keys are equal, and either the
   device numbers or the recorded paths are equal; or, when one of them has
   no key, when the device numbers are equal. Equal device numbers with
   different keys are different volumes. A device-number difference is
   accepted only at the same path, which is the reboot case: two
   filesystems that report the same key, such as a cloned image, stay apart
   at different paths.
4. A native check that compares an opened handle with a record (the file
   broker's rooted opens, Landlock's checked folders, the checkpoint, skill,
   and private stores, container grants, and the ancestor walk) takes the
   identity from `DirectoryRecord::live_identity`. For a record with a key
   whose folder at the recorded path matches it by rule 3 under another
   device number, that is the live device number with the recorded file
   identifier. When the folder at the recorded path reports another key,
   whatever its device number, it is an error, which the stores report as a
   changed folder: equal device numbers must not let a native check accept
   a folder that the record check refuses. Otherwise, a failed capture
   included, it is the recorded identity, as before, which the check then
   refuses for a changed folder. The handle check still requires that
   device number and that file identifier together, so a folder replaced
   between the two steps is refused as before unless the replacement has
   both, which on one filesystem means a deleted folder's inode reused.
   That is the handle check's existing limit; callers that also compare
   creation time refuse that case by a separate check.
5. Binding a workspace's checkpoint folder captures the workspace again,
   requires it to be the recorded folder by rule 3, and requires the new
   folder to be on the same volume as that fresh capture by rule 3's volume
   rule, filesystem ID included, not on the recorded device number.
6. A record without a key is never matched across a device-number change.
   A folder recorded before 0.108.1 on a btrfs subvolume that has since
   changed its device number has to be recorded again: for a Claude Code
   connection, remove it and add it again. Nothing rewrites existing
   records.

## Alternatives considered

- **Replace the device number with `f_fsid` everywhere on Linux.** Every
  existing record holds a device number, so each would need a migration,
  and the broker, private store, and checkpoint code compare live device
  numbers of handles with each other. Keeping the device number and adding
  the key changes only how a record is compared.
- **Match a changed device number by inode and creation time alone.** That
  repairs old records too, but drops the volume from the identity, so two
  filesystems with a folder of the same inode and creation time would be
  taken for one. The key keeps a volume in the comparison.
- **Rewrite old records that are still current when the store opens.** That
  needs a new journal event for every store that holds records, and it would
  not repair the records whose device number has already changed.
- **Use the filesystem UUID (`FS_IOC_GETFSUUID`).** It does not separate
  btrfs subvolumes, and it needs Linux 6.8 and filesystem support.

## Consequences

- A folder recorded on btrfs keeps its identity across reboots, so Claude
  Code connections, toolchain profiles, granted folders, worktrees, and
  workspaces on btrfs no longer appear changed after one.
- A record of a folder whose filesystem has no `f_fsid` keeps the old
  behaviour, and a reboot can still change it.
- Two filesystems can report the same `f_fsid`, for example a disk image
  cloned with its UUID. The key is only compared together with the path,
  file identifier, and creation time, and mounting either requires rights a
  model's command does not have. Changing an ext4 filesystem's UUID changes
  its key, and its records then have to be added again.
- A check of a keyed record now also captures the folder at its path once
  more, a few system calls.
- Folder records refuse unknown fields, so 0.108.0 cannot read a control
  journal, a run journal, or a Claude Code turn record once 0.108.1 has
  written a `volume_key` into it. The control journal gets one at the first
  folder recorded on a Linux filesystem that reports an ID, and the run
  journal at the first run that records a package cache root there. 0.108.0
  then refuses the whole file, including runs whose cleanup is pending.
  Going back to 0.108.0 needs the data folder from before the upgrade. A
  new journal schema version would not help, since 0.108.0 refuses that
  too.
- Equal device numbers still accept a folder at another path, so that one
  folder reached by two paths compares equal. Device numbers are unique
  among the filesystems mounted at one time, not across boots: if a
  recorded filesystem moves to another device number after a reboot and a
  block-level clone of it, with the same filesystem ID, inode, and creation
  time, is mounted elsewhere under the old number, a record can match the
  clone. That gap existed with device numbers alone before this change, and
  making such a clone and mounting it needs administrator rights.
- The checkpoint manifests still store a file's device number and compare it
  with the store root's (`replacement/manifest.rs`), so a checkpoint taken
  in a workspace on a btrfs subvolume can still be refused after a reboot
  that changes its device number. That is not changed here.
- Tested on Linux only, with records whose device number was changed in the
  test and with the live `f_fsid` of the test folder's filesystem. A real
  reboot was not run with this change. On Windows the key is always absent
  and the comparison is unchanged; it was not run there.

## References

- [Workspace identity and permission settings](../workspace-permissions.md)
- [Execution contract](../execution.md)
- `statfs(2)`, `f_fsid`; Linux `btrfs_statfs`, `ext4_statfs`, `xfs_fs_statfs`
- [ADR-0109](0109-drive-the-signed-in-claude-code-cli-as-a-model-connection.md),
  [ADR-0164](0164-create-a-git-worktree-for-each-session-under-a-worktree-root.md)
