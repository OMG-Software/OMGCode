# Platform support

## Prototype and intended first release

Windows and Linux are first-release targets. This is a target statement, not a
claim of release-qualified application or sandbox support. A Rust prototype
exists. The core records workspace configuration and authorizes a bounded file
broker. The platform crate enforces those broker operations through native
handle-relative access. Neither feature implements whole-user or process
containment.

| Item | Current position |
| --- | --- |
| Windows versions and architectures | CI tests and packages on Windows Server 2025 x86_64; supported client versions and architectures are not selected |
| Linux distributions, kernels, and architectures | CI tests on Ubuntu 24.04 and `ubuntu-latest`, packages on `ubuntu-latest`, and builds a Fedora 44 archive and the [Linux packages](repository-checks.md#linux-packages) in containers without running the tests there. All x86_64. Supported distributions, kernels, and architectures are not selected |
| Testing archives | Unsigned `.zip`/`.tar.gz` archives of `omgcode` and `omgcode-desktop` for the newest tested merge to main, published as the rolling `latest` prerelease, each named `omgcode-<version>-<platform>` (ADR-0162); a merge that arrives while a run is active can be superseded ([testing build](repository-checks.md#testing-build-workflow)). No Windows installer. Not a release or a support claim |
| Linux packages | Unsigned `.rpm` for Fedora 44 and 45 and openSUSE Leap 16.0, `.deb` for Ubuntu 24.04 and 26.04 and Debian 13, and `.pkg.tar.zst` for Arch Linux, x86_64 only, in the same `latest` prerelease. Each is built in a digest-pinned container of its distribution and installed in a fresh one, where only the start-up checks run ([Linux packages](repository-checks.md#linux-packages), ADR-0151). Not a support claim |
| Rust edition and minimum version | Edition 2024; workspace `rust-version` is 1.99.1 |
| Pinned development toolchain | Rust 1.99.1 in `rust-toolchain.toml`, with rustfmt and Clippy |
| Webview and frontend prerequisites | Windows needs the WebView2 runtime. Linux needs the WebKitGTK 4.1 development packages to build ([Desktop shell](#desktop-shell)). The frontend build needs Node 24. No other version is qualified |
| Desktop shell | Prototype `omgcode-desktop`. Built, tested, and driven end to end on Windows 11 build 26300 with WebView2 on 2026-11-16. On WSL 6.6 (Ubuntu 24.04) it compiled against WebKitGTK and its tests passed, but no window has been opened on Linux. CI builds and tests it on Ubuntu and Windows Server 2025 ([repository checks](repository-checks.md#rust-and-frontend-workflows)). No Windows installer; CI publishes testing archives and Linux packages |
| Session index | `rusqlite` with bundled SQLite 3.55.0, so a C compiler is required on every build host. With an earlier SQLite, tested on Windows 11 build 26300 and WSL 6.6 only; the Linux run covered the Unix-only inspection branch and the link-refusal tests |
| User-project toolchains | Required; native installed/managed profile matrix not yet qualified |
| Workspace directory identity | Configuration-only metadata check; required native ID and creation time must be available |
| Workspace file broker | Bounded read/list/exclusive-create/single-directory creation through trusted CLI commands; release filesystem support is not qualified |
| Model file tools | Read and list, plus exact-edit, multi-edit, create, rename, delete, and create-directory tools (with `read` and `write`) and a command tool (with `execute`, `read`, and `write`, when a toolchain profile is recorded for the platform), through chat for a workspace that enables `model_tools`. New registrations start with model tools on and at `allow` for reads, writes, and commands (ADR-0129; `prompt` for commands before). Calls at `prompt` need an approval. Approving a write needs the writers-stopped acknowledgement. A separate `web_fetch` tool sends one HTTPS `GET` from the process, with an approval unless its preference is `allow` and the host is allowlisted (ADR-0098; a new registration starts at `allow` with an empty allowlist, so every fetch asks). Edits, multi-edits, and deletions go through the checkpointed apply or removal on Linux ext4, btrfs, XFS, tmpfs, or ZFS or on Windows NTFS or ReFS (ADR-0069); a creation uses the broker's exclusive create and a rename the no-replace rename (Linux `renameat2` with `RENAME_NOREPLACE`, Windows POSIX-semantics rename without replace), neither with a checkpoint. A Linux removal is by name and a swap is detected afterwards; a Windows removal is by the verified handle. The Linux rename and removal paths are not qualified on a Linux host. General file tools are disabled and `workspace_file_tools` remains false |
| Process-tree runner | Called only by the trusted CLI `run`, through `run_confined`. Windows uses a Job Object assigned at creation and a per-workspace AppContainer. Linux uses a process group, seccomp, `close_range` (kernel 5.11 or later, x86_64 or aarch64), and Landlock ABI 3 or later. Tested on Windows 11 build 26300 and WSL 6.6 only ([execution](execution.md)) |
| Tree limits | Every trusted run. Windows uses job memory and active-process limits and job CPU accounting. Linux needs a delegated cgroup v2 with `memory` and `pids` (Linux 5.14 or later for `cgroup.kill`), normally from a `systemd-run --user` scope, so it needs a user service manager. Disk growth is sampled by the supervisor on both platforms; it is not a filesystem quota. Tested on Windows 11 build 26300 and WSL 6.6 only ([tree limits](execution.md#tree-limits)) |
| Package networking | Profiles are recorded on both platforms; no run accepts one, `--network` remains all-or-nothing, and no unprivileged destination filter exists on either platform. The trusted `packages fetch` command uses system TLS trust and a per-workspace cache root, and sends only a credential the operator bound to the matched origin (ADR-0056). The root is exposed read-only on Linux and Windows; Windows needs a read-execute container grant and traversable ancestors, and Linux falls back to application storage when no root is selected (ADR-0034, ADR-0035, ADR-0037) ([fetch](execution.md#trusted-package-fetch)) |
| Trusted runs | `omgcode run` with operator-declared toolchain profiles on Linux and Windows. Acceptance passed for Rust, Python, Node, C/C++, and Go on both hosts; Java has not run ([execution](execution.md#known-limits)) |
| Linux broker prerequisites | Linux 5.6 or later for required `openat2`; `/proc/self/fd` must be available for pinned-file reads; unsupported features fail closed |
| Checkpoint preparation/storage | Core API on Linux and Windows. Linux requires openat2/procfs, current-user mode0700 directories/mode0600 files, native birth-time metadata and real file/directory sync. Windows requires NTFS or ReFS that reports persistent ACLs, POSIX unlink and rename, case-preserved Unicode names, and extended attributes, exact protected per-user DACLs, and a trusted data root; other Windows filesystems are refused with an error naming the role (ADR-0023, ADR-0069) |
| Trusted apply | Linux ext4, btrfs, XFS, tmpfs, and ZFS and Windows NTFS and ReFS prototypes. Linux requires a positive statx mount ID (Linux 5.8 or later), same mount, supported file metadata, and file/parent sync; overlayfs, NFS, SMB, FUSE, FAT, and exFAT are refused. Windows requires one NTFS or ReFS volume and supported metadata, and refuses files with the ReFS integrity-stream or no-scrub attribute. Checkpoints are kept in the workspace's own protected `.OMGCode` folder, so the data directory may be on another volume; a file on another mount or subvolume inside the workspace is refused (ADR-0070). tmpfs is not persistent. No filesystem has a power-loss claim (ADR-0024, ADR-0069) |
| macOS | Outside the first-release target |

## Desktop shell

The shell is a Tauri 2 application with a strict TypeScript frontend. It is a
prototype. See the [desktop interface guide](desktop-interface.md).

| Platform | Prerequisites | Evidence |
| --- | --- | --- |
| Windows | WebView2 runtime, MSVC build tools, Node 24 | Built and driven end to end on Windows 11 build 26300 with WebView2 on 2026-11-16 |
| Linux | `libwebkit2gtk-4.1-dev`, `build-essential`, `curl`, `wget`, `file`, `libxdo-dev`, `libssl-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, and Node 24 | Compiled and passed the crate's tests on WSL 6.6 (Ubuntu 24.04) on 2026-11-16, with the frontend bundle built on Windows because that host has Node 18. The binary was started only to check its launch arguments; no window has been opened on Linux. The Rust workflow installs these packages on Ubuntu and has run there ([repository checks](repository-checks.md#rust-and-frontend-workflows)) |

Chat tools that start a process need a delegated cgroup v2 on Linux, as for
`omgcode run` ([execution](execution.md#tree-limits)). The package list is the
Tauri prerequisite list for Debian and Ubuntu as installed by the workflow; it
is not a supported-distribution matrix.

## Support requirements

- Define a tested OS/version/architecture matrix before the first release.
  Record sandbox primitives and prerequisites for each supported entry.
- Check required capabilities at startup and at sandbox creation. Refuse
  affected operations when required containment cannot be established.
- Exercise native paths, file access, process trees, networking, and IPC on the
  actual target OS. A successful cross-build is insufficient.
- Keep platform implementations behind narrow Rust interfaces. Preserve the
  same policy meaning across backends; report unavailable capabilities clearly.
- The current `omgcode-platform` crate checks an already-open journal file
  handle for regular-file status, reparse-point status on Windows, and a single
  hard link. Its Windows implementation borrows the handle for
  `GetFileInformationByHandle`; it does not close or transfer the handle.
- Workspace broker operations use retained root/workspace handles and relative
  native operations. Linux requires `openat2` with beneath-root, no-symlink,
  no-magic-link, and no-mount-crossing resolution for workspace paths, plus
  `/proc/self/fd` to reopen a pinned regular file. There is no weaker fallback.
  Windows uses native handle-relative opens and reparse-point checks in narrow
  platform wrappers. See [workspace file access](file-access.md) for exact
  operation limits and failures.
- Resolve the Windows directory-option contract gap described in the
  [file-access guide](file-access.md) before qualifying a Windows backend.
  A successful native test run does not settle an omission in the API contract.
- Trusted apply on Linux ext4, btrfs, XFS, tmpfs, and ZFS and on Windows NTFS
  and ReFS is available when its native checks pass. The
  [accepted replacement gates](file-access.md#native-backend-gates) require
  private staging on the target filesystem, reviewed handle-relative
  publication, security-metadata preservation, and checkpoint/directory
  persistence evidence. Native apply tests exercise one rename and ordered
  syncs on the tested mount. They do not qualify a release filesystem matrix
  or physical power-loss behavior. The
  [filesystem qualification plan](filesystem-qualification.md) defines that
  campaign; it has not run.
  Windows uses exact per-user checkpoint ACLs and a failing directory flush.
  Microsoft gives no contract for that flush, so directory-entry durability
  remains unqualified. There is no weaker fallback.
- Phase A2b uses retained private directory handles on Linux. Selecting the
  trusted data root permits mount crossings while refusing symbolic/magic links;
  all child resolution additionally refuses mount crossings. Owned directories
  and files must have exact modes 0700 and 0600. Private files are pinned and
  type/owner/link checked before procfs reopening. The opened root identity and
  creation time must match the control registration. A shared device ID is a
  preparation check, not qualification of publication across mount aliases.
- Linux source capture records bytes, device/inode, owner, group, and ordinary
  mode bits from the same pinned file. Checkpoint preparation refuses extended
  attributes (including access ACLs/labels/capabilities) and special mode bits;
  it does not silently drop them. Ordinary broker reads retain their prior
  scope. Apply adds same-mount checks, requires a source owned by the effective
  user, and verifies exact owner/group/mode on the stage and published file.
  It refuses unpreserved inode flags, project IDs, and extent hints. Kernel
  allocation layout may differ.
- Workspace registration also records a configuration-time directory identity.
  Linux uses the live handle's device and inode values. It also requires a
  creation time from the filesystem (`statx` birth time, `btime`); if the kernel
  or filesystem does not provide it, capture fails. Do not substitute a
  modification or change time. Windows reads the volume serial and 128-bit file
  ID from an open directory handle with
  `GetFileInformationByHandleEx(FileIdInfo)`, and records its creation time.
  These checks do not authorize later file access, secure every parent path,
  prevent every path-swap race, or contain processes. Filesystem support for
  creation-time metadata is not release-qualified.
- The core and CLI crates forbid unsafe Rust. The platform crate keeps Windows
  FFI in narrow journal and broker wrappers. Linux uses safe Rustix calls for
  publication and a narrow read-only `FS_IOC_FSGETXATTR` wrapper for metadata
  that safe Rustix calls do not expose. This does not permit unsafe code outside
  the reviewed platform boundary.
- Treat WSL as Linux execution on a Windows host. A WSL test does not verify
  native Windows process containment.
- Review a virtual-machine backend as a separate design if native containment
  cannot meet the contract. Do not silently change the execution environment.
- Document filesystem, toolchain, privilege, kernel, and virtualization
  requirements when a backend is selected. Do not invent support claims now.
- Qualify representative compiler/linker/SDK, interpreter, formatter, build, and
  test workflows under the [toolchain contract](development-tools.md), including
  a native Windows compiler/SDK profile. A discovered executable is not proof
  that its dependencies and child programs work in confinement.
- Verify subscription sign-in and usage under the
  [authentication contract](provider-authentication.md) on both target systems.
- Qualify LM Studio model connections and both MCP transports on Windows/Linux.
  Verify local server confinement, credential separation, and cleanup.
- Verify [session storage](session-storage.md) on supported filesystems: per-user
  protection, native filename/path handling, exclusive ownership, durable append,
  interrupted-write recovery, and archive/restore across restart.

The workflow matrix in `.github/workflows/rust.yml` runs Rust checks on Ubuntu
24.04 and Windows Server 2025, and on `ubuntu-latest` instead of Ubuntu 24.04
when the testing build calls it. In November 2026 `ubuntu-latest` was Ubuntu
26.04 with systemd 259, so it differs from Ubuntu 24.04 (systemd 255) in more
than packages: since systemd 258, `systemd-run --scope` expands `$` in
arguments unless `--expand-environment=no` is given. These CI hosts and the
testing archives are not the release support matrix.
Native filesystem, sandbox, process-tree, networking, and toolchain behavior
remain unqualified for release. Windows workspaces inherit directory ACLs, and
directory entry power-loss durability is not qualified there. Linux broker behavior
requires an available `openat2` implementation and procfs; distributions and
filesystems have not been selected as supported targets.

Read the [security rules](security-coding-rules.md) and
[testing standards](testing-standards.md) for the acceptance requirements.
