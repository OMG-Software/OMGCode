# 0163: Name the GTK program after the application identifier

- Status: Accepted
- Date: 2026-12-15

## Context

The Linux packages install the desktop entry and hicolor icons under the
application identifier, `org.omg-software.omgcode` (ADR-0151). On KDE Plasma
6.8.4 under Wayland, the installed 0.103.0 Fedora 45 package showed a generic
icon in the task bar and the title bar.

A Wayland client cannot hand the compositor a window icon through the core
`xdg-shell` protocol. The compositor finds the desktop entry whose name
matches the window's `xdg_toplevel` app_id and shows that entry's `Icon`.
GTK 3 sends its program name (`g_get_prgname`) as the app_id. Tao, under
Tauri, registers its `GtkApplication` with no identifier and never sets the
program name, so the name was the executable's. KWin reported both windows
with resource class and desktop file name `omgcode-desktop`, which matches no
entry. The X11 `WM_CLASS` instance comes from the same program name.

## Decision

Before Tauri initialises GTK, the desktop shell sets the GLib program name to
the identifier in `tauri.conf.json`, read from the generated Tauri context
(`crates/omgcode-desktop/src/lib.rs`). This is Linux only, through the safe
`glib::set_prgname` of the `glib` 0.18.5 crate that `gtk` already links; the
crate is now a direct, Linux-only dependency and no crate is added to the
lockfile. GTK keeps a program name that is already set.

A unit test requires the program name to equal the identifier, the packaged
desktop entry to be named after it with an `Icon` of the same name, and the
packaging scripts' `APP_ID` to be the identifier.

Observed on Fedora 45 with KDE Plasma 6.8.4 under Wayland, with the 0.103.0
package installed: the release shell built by `packaging/linux/build.sh
fedora45` and started with a scratch data root showed both its windows to
KWin with resource class and desktop file name `org.omg-software.omgcode`,
while the installed 0.103.0 shell's windows still showed `omgcode-desktop`.

## Alternatives considered

- **Tauri's `enableGTKAppId`.** It registers the `GtkApplication` under the
  identifier, which takes that name on the session bus. A second launch then
  finds the name taken and becomes a remote of the first instance. That is a
  behaviour change this fix does not need, and it was not tested.
- **Rename the desktop entry to `omgcode-desktop.desktop`.** The entry and
  icons are named after the reverse-DNS identifier on purpose (ADR-0151), the
  form the Desktop Entry Specification recommends for desktop file IDs.
- **Add `StartupWMClass=omgcode-desktop`.** KWin and GNOME Shell use it to
  match X11 windows. A Wayland window has only its app_id.
- **Set a window icon through the `xdg-toplevel-icon-v1` protocol.** GTK 3
  does not implement it, and Tao exposes no way to send it.

## Consequences

- Desktop shells match the windows to the installed entry by app_id on
  Wayland and show its icon. Only KWin was observed. On X11 the `WM_CLASS`
  instance should change the same way; no X11 session and no other
  compositor was tested.
- A shell started from a build tree with no installed entry still has no
  entry to match. Its windows show a generic icon on Wayland.
- GTK uses the program name in other places, such as the default application
  name. None of OMGCode's own data paths depend on it; Tauri's paths use the
  identifier.
- Windows takes a window's icon from the executable and is unchanged.

## References

- [ADR-0151](0151-publish-linux-distribution-packages-in-the-latest-release.md)
- [Desktop Entry Specification](https://specifications.freedesktop.org/desktop-entry-spec/latest/)
- [`xdg_toplevel.set_app_id`](https://wayland.app/protocols/xdg-shell#xdg_toplevel:request:set_app_id)
