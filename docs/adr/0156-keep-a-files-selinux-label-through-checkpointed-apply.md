# 0156: Keep a file's SELinux label through checkpointed apply

- Status: Accepted
- Date: 2026-12-14

## Context

On Linux, checkpoint capture and checkpointed apply refused any file with an
extended attribute (ADR-0022, ADR-0069). ADR-0069 lists that as a known limit
for SELinux hosts. On an SELinux host the kernel reports `security.selinux` for
every file on a mount with `seclabel`, so the limit refused every file: the
model's edit, multi-edit, and delete tools, and trusted CLI apply and restore,
could change nothing.

This was observed on Fedora 45 with SELinux enforcing. A desktop session's three
`workspace_edit_file` calls, on `ui/src/main/conversation.ts` and
`ui/src/styles/main.css` in an ext4 workspace, each ended the turn with
`native_error`. The file-operations journal shows the edit's source read
succeeding, then the apply's read failing about a millisecond later, before any
checkpoint work. `os.listxattr` on the target returned `['security.selinux']`
and nothing else. On the same host, 15 of the existing Linux replacement
tests in `broker/linux/replacement.rs` failed on tmpfs `/tmp` with the same
error. CI runs on Ubuntu, which has no SELinux labels, so they pass there.

The apply publishes a new inode: a stage file created in the private operation
directory, then renamed over the target. A new file gets its label from
policy and its parent directory, not from the target. A stage that kept its
own label would change the published file's label, and that could widen or
narrow which confined processes can use it.

## Decision

1. **An SELinux label is the one extended attribute that capture and apply
   accept** (`private_store/linux/selinux_label.rs`). The file's complete
   `flistxattr` list must be empty or exactly `security.selinux`. Access and
   default ACLs, capabilities, `user.*`, `trusted.*`, and every other name stay
   refused, alone or beside a label. A list longer than the label alone, an
   empty label, or a label over 4096 bytes is `Unsupported`.
2. **The stage receives the target's exact label bytes.** The bytes are read
   from the pinned source handle during capture. After the stage's bytes,
   owner, group, and mode are set, and before it is synced, the label is
   written with `fsetxattr` on the stage handle and read back. The stage is
   still inside the mode-0700 operation directory. Nothing is written if the
   stage already has that label, so no relabel permission is needed when the
   labels match. If it cannot be set (SELinux policy, or a kernel without
   SELinux that keeps labels on disk and requires `CAP_SYS_ADMIN`), or reads
   back differently, the stage is not recorded and no rename follows, with no
   fallback. As with any other stage failure, the checkpoint is already
   prepared, so the operation is left unresolved for the trusted CLI to
   inspect and acknowledge. A stage with a label for a target without one is
   refused, because a label cannot be dropped.
3. **The label is compared wherever the other metadata is compared.** The
   capture rereads it after reading the bytes. The pre-commit recheck and the
   last check before the rename require the current target to have the
   captured label: a relabelled target is a changed target, as a changed
   mode is. The stage check and the published check require the stage's
   label, before and after the bytes are compared.
4. **The label is not recorded in the checkpoint.** It is carried in the
   Linux replacement types only, not in `FileCapture`, `NativeSecurity`, or
   `StageMetadata`. The manifest format, the core store, and the journals are
   unchanged. Restore applies against the current target, so it keeps that
   target's label. Recreating a deleted file is unchanged: the new file gets
   the broker's default creation metadata, which includes its default label.
5. **Windows, ordinary reads, and other metadata are unchanged.** Owner,
   group, and permission bits are still preserved as before. Special mode bits
   and inode flags are still refused.

## Alternatives considered

- **Keep refusing every extended attribute.** Rejected: on an SELinux host
  that refuses every file, so checkpointed writes do not work there at all.
- **Accept the label but publish the stage with its own label.** Rejected:
  every edit would silently relabel the file, which changes its access for
  confined processes. Editors that write by rename copy the label for the
  same reason.
- **Record the label in the checkpoint manifest.** Deferred: it needs a
  manifest format change that older readers refuse (`deny_unknown_fields`).
  No operation reads it back: restore keeps the live target's label, and
  restoring a deleted file is documented as using default metadata.
- **Preserve every extended attribute by copying them all.** Rejected: ACLs
  and capabilities have their own semantics and checks. Copying `user.*` or
  `trusted.*` attributes blindly is not a reviewed preservation policy.
- **Call `restorecon`, or ask libselinux for the policy's default label.**
  Rejected: it runs a program or links a library, and it can choose a
  different label from the one the operator set. The goal is to keep the
  target's existing label, not to choose a new one.

## Consequences

- On an SELinux host, the model's edit, multi-edit, and delete tools, trusted
  CLI apply and restore, and standalone checkpoint preparation now work on
  a file whose only extended attribute is its label, and an edited file keeps
  its label.
- The process needs SELinux permission to relabel the stage to the target's
  label, unless the two already match. Unconfined users have it. A confined
  OMGCode domain might not, and then each apply fails closed and leaves an
  unresolved operation that blocks further broker work until it is
  acknowledged. No check before the checkpoint predicts that refusal: that
  would need the policy's decision for a file that does not exist yet.
- As before, nothing detects a concurrent writer, and a relabel between the
  last check and the rename is not prevented.
- Two tests that need an SELinux host and relabel permission are `#[ignore]`d
  and run with `--ignored`. They passed on Fedora 45 (enforcing,
  `unconfined_t`) on tmpfs and on ext4. On that host the existing Linux
  replacement tests now exercise labelled files too, and they pass. Ubuntu
  CI has no SELinux labels, so it does not exercise the labelled-file
  replacement paths; the helper's unit tests still run there. No desktop turn on a real model was
  rerun after the change.
- ADR-0069's SELinux limit is lifted. ADR-0022 and ADR-0069 are amended.

## References

- [ADR-0022: Publish one verified stage on Linux ext4](0022-publish-one-verified-stage-on-linux-ext4.md)
- [ADR-0069: Allow ReFS, btrfs, XFS, tmpfs, and ZFS for trusted apply](0069-allow-refs-btrfs-xfs-tmpfs-and-zfs-for-trusted-apply.md)
- [ADR-0070: Keep checkpoints in a protected per-workspace `.OMGCode` folder](0070-keep-checkpoints-in-a-protected-per-workspace-omgcode-folder.md)
- [File access](../file-access.md)
- Linux man pages: [`listxattr(2)`](https://man7.org/linux/man-pages/man2/listxattr.2.html),
  [`getxattr(2)`](https://man7.org/linux/man-pages/man2/getxattr.2.html),
  [`setxattr(2)`](https://man7.org/linux/man-pages/man2/setxattr.2.html),
  [`xattr(7)`](https://man7.org/linux/man-pages/man7/xattr.7.html)
