# 0180: Search only the system folder for libraries loaded by name

- Status: Accepted
- Date: 2026-12-22
- Amends: [ADR-0124](0124-add-an-operator-terminal-to-the-desktop-terminal-tab.md)

## Context

The [security baseline](../security/baseline.md) recorded DASA-1.5.2 (safe
library loading) as failed on Windows. `portable-pty` 0.9.0 opens the
operator's terminal. Before it uses the system's pseudoconsole, it tries an
optional `conpty.dll` by bare name through `LoadLibraryW`. Windows then
searches the program's folder, the current folder, and every folder on `PATH`.
A library planted in one of them runs inside OMGCode, with the operator's
rights and outside every sandbox. Its entry point runs even if it exports none
of the expected functions.

`tao`, the desktop's window library, also loads `uxtheme.dll` by bare name,
and Windows looks in the program's folder before the system folder.

## Decision

`omgcode_platform::library_search::restrict_to_system_folder` calls
`SetDefaultDllDirectories` with `LOAD_LIBRARY_SEARCH_SYSTEM32`. A library
loaded by name alone then comes from the system folder or not at all, unless
the caller passes its own search flags to `LoadLibraryEx`, which override this
default. `portable-pty` and `tao` pass none in the loads above.

- `omgcode` and `omgcode-desktop` call it first, and exit if it fails.
- Starting a terminal calls it again and refuses the terminal if it fails, so
  no other caller can reach the load without it.
- Nothing turns it off. Child processes, such as the operator's shell, do not
  inherit it.

OMGCode ships no `conpty.dll`, so the terminal keeps using the system's
pseudoconsole.

## Alternatives considered

- **Patch or fork `portable-pty`.** It fixes one load in one crate, and the
  project would maintain the fork.
- **Call the Windows pseudoconsole functions directly.** It adds reviewed
  unsafe code for handles, attributes, and process creation, and still leaves
  `uxtheme.dll`.
- **Also allow the program's folder.** The testing build is a plain archive
  that people may unpack beside other downloads, so that folder is not
  trusted.

## Consequences

- The limit covers only libraries loaded while the process runs. Windows
  resolves the executable's own imports before `main`, and looks for some of
  them in the program's folder first. The linker option
  `/DEPENDENTLOADFLAG:0x800` would cover those; it is not set, and which
  imports are affected has not been checked. DASA-1.5.2 therefore becomes
  UNKNOWN, not PASS.
- A shell extension that a native dialog or **Open with** loads into the
  desktop, and that needs its own libraries by name, may fail to load. None
  was tried.
- `a_planted_conpty_library_is_not_loaded` plants a real library in each of
  the three places. It first shows that the library loads without the limit,
  then that a working terminal does not load it. It runs only on Windows, in
  CI.
- The Windows `Binary hardening` job and the Testing build, before it
  publishes, start the release desktop and require a WebView2 page process, because the limit applies to WebView2's libraries too.

## References

- [SetDefaultDllDirectories](https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-setdefaultdlldirectories)
- [Dynamic-link library search order](https://learn.microsoft.com/en-us/windows/win32/dlls/dynamic-link-library-search-order)
