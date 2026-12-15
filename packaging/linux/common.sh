# shellcheck shell=bash
# Helpers shared by the Linux package scripts (ADR-0151). Sourced by build.sh
# and verify.sh, never run on its own. Each family file (deb/, rpm/, arch/)
# defines install_build_deps, make_package, install_package, and
# remove_package.

readonly APP_ID=org.omg-software.omgcode
readonly PACKAGE_NAME=omgcode

die() {
  echo "error: $*" >&2
  exit 1
}

# The distribution as ID and VERSION_ID from /etc/os-release, such as
# fedora44, ubuntu24.04, debian13, opensuse-leap16.0, or arch.
os_name() {
  (
    # shellcheck source=/dev/null
    . /etc/os-release
    # Arch is rolling; its image's VERSION_ID is only the image's build date.
    [[ "$ID" == arch ]] && VERSION_ID=
    printf '%s%s\n' "$ID" "${VERSION_ID:-}"
  )
}

# The package family directory for this distribution, or failure.
os_family() {
  (
    # shellcheck source=/dev/null
    . /etc/os-release
    case "$ID" in
      debian | ubuntu) echo deb ;;
      fedora | opensuse-leap | opensuse-tumbleweed) echo rpm ;;
      arch) echo arch ;;
      *) exit 1 ;;
    esac
  )
}

# Stop unless the container is the distribution the caller named, so a wrong
# or moved image cannot produce a package under another distribution's name.
require_os() {
  local expected=$1 actual
  actual=$(os_name)
  [[ "$actual" == "$expected" ]] || die "expected $expected, running on $actual"
}

# PACKAGE_RELEASE is the package revision: the workflow run number in CI, so
# each rolling build sorts after the one before it.
require_release() {
  [[ "${PACKAGE_RELEASE:-}" =~ ^[1-9][0-9]{0,8}$ ]] \
    || die "PACKAGE_RELEASE must be a positive integer of at most nine digits"
}

# The version that the built omgcode reports, checked to be plain
# MAJOR.MINOR.PATCH so it is valid in every package format.
package_version() {
  local bin_dir=$1 out version
  out=$("$bin_dir/omgcode" --version) || die "omgcode --version failed"
  version=${out#omgcode }
  # The update check's grammar (ADR-0162): no leading zero, at most 999999.
  [[ "$out" == "omgcode $version" && "$version" =~ ^(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})$ ]] \
    || die "unexpected omgcode --version output: $out"
  printf '%s\n' "$version"
}

# The pinned Rust toolchain from rust-toolchain.toml.
pinned_toolchain() {
  local channel
  channel=$(sed -n 's/^channel *= *"\([0-9.]*\)"$/\1/p' rust-toolchain.toml)
  [[ -n "$channel" ]] || die "no pinned channel in rust-toolchain.toml"
  printf '%s\n' "$channel"
}

# Install the pinned toolchain with the distribution's own rustup package.
# Some distributions ship rustup-init, which must create ~/.cargo first;
# others ship rustup with its proxies on PATH already.
install_toolchain() {
  export PATH="$HOME/.cargo/bin:$PATH"
  if command -v rustup-init >/dev/null 2>&1 && ! command -v rustup >/dev/null 2>&1; then
    rustup-init -y --profile minimal --default-toolchain none --no-modify-path
  fi
  command -v rustup >/dev/null 2>&1 || die "rustup is not installed"
  rustup toolchain install "$(pinned_toolchain)" --profile minimal
}

# Build the release binaries and check that both start. The frontend must
# already be built into ui/dist; Tauri embeds it at compile time.
build_binaries() {
  local bin_dir status=0
  [[ -f crates/omgcode-desktop/ui/dist/index.html ]] \
    || die "crates/omgcode-desktop/ui/dist is missing; build the frontend first"
  cargo build --release --locked -p omgcode-cli -p omgcode-desktop
  bin_dir="${CARGO_TARGET_DIR:-target}/release"
  "$bin_dir/omgcode" --version
  # An unknown option exits with the usage code (2) before any window opens,
  # after the dynamic loader has resolved WebKitGTK.
  "$bin_dir/omgcode-desktop" --unknown-option || status=$?
  [[ "$status" -eq 2 ]] || die "omgcode-desktop exited with $status, expected 2"
}

# Write BUILD-INFO.txt for the package's documentation folder.
write_build_info() {
  local bin_dir=$1 out=$2
  (
    # shellcheck source=/dev/null
    . /etc/os-release
    echo 'OMGCode testing build (prototype; not release-qualified)'
    echo "Version: $("$bin_dir/omgcode" --version)"
    echo "Package release: $PACKAGE_RELEASE"
    echo "Commit: ${GITHUB_SHA:-unknown}"
    if [[ -n "${GITHUB_RUN_ID:-}" ]]; then
      echo "Workflow run: ${GITHUB_SERVER_URL:-}/${GITHUB_REPOSITORY:-}/actions/runs/$GITHUB_RUN_ID"
    fi
    echo "Built on: $PRETTY_NAME (container; image digest in testing-build.yml at this commit)"
    echo "Toolchain: $(rustc --version)"
    echo 'The workspace tests did not run on this distribution; only start-up checks ran.'
  ) >"$out"
}

# Lay out the installed tree under ROOT: both binaries in /usr/bin (the
# desktop shell finds its relay, omgcode, beside itself), the desktop entry,
# icons, licence, README, and BUILD-INFO.txt.
stage_tree() {
  local bin_dir=$1 root=$2 build_info=$3
  local here icons=crates/omgcode-desktop/icons
  here=$(dirname "${BASH_SOURCE[0]}")
  install -D -m 0755 "$bin_dir/omgcode" "$root/usr/bin/omgcode"
  install -D -m 0755 "$bin_dir/omgcode-desktop" "$root/usr/bin/omgcode-desktop"
  install -D -m 0644 "$here/$APP_ID.desktop" "$root/usr/share/applications/$APP_ID.desktop"
  desktop-file-validate "$root/usr/share/applications/$APP_ID.desktop"
  install -D -m 0644 "$icons/32x32.png" "$root/usr/share/icons/hicolor/32x32/apps/$APP_ID.png"
  install -D -m 0644 "$icons/128x128.png" "$root/usr/share/icons/hicolor/128x128/apps/$APP_ID.png"
  install -D -m 0644 "$icons/128x128@2x.png" "$root/usr/share/icons/hicolor/256x256/apps/$APP_ID.png"
  install -D -m 0644 "$icons/icon.png" "$root/usr/share/icons/hicolor/512x512/apps/$APP_ID.png"
  install -D -m 0644 LICENSE "$root/usr/share/licenses/$PACKAGE_NAME/LICENSE"
  install -D -m 0644 README.md "$root/usr/share/doc/$PACKAGE_NAME/README.md"
  install -D -m 0644 "$build_info" "$root/usr/share/doc/$PACKAGE_NAME/BUILD-INFO.txt"
}

# Check an installed package: both commands on PATH resolve to /usr/bin, both
# start, and the desktop entry and an icon are present. PATH may find them
# through a merged /usr/sbin symlink first, so compare the resolved path.
check_installed() {
  local status=0 name
  for name in omgcode omgcode-desktop; do
    [[ "$(realpath -e -- "$(command -v "$name")")" == "/usr/bin/$name" ]] \
      || die "$name is not installed in /usr/bin"
  done
  omgcode --version
  omgcode-desktop --unknown-option || status=$?
  [[ "$status" -eq 2 ]] || die "installed omgcode-desktop exited with $status, expected 2"
  [[ -f "/usr/share/applications/$APP_ID.desktop" ]] || die "the desktop entry is missing"
  [[ -f "/usr/share/icons/hicolor/128x128/apps/$APP_ID.png" ]] || die "the icon is missing"
}

# Check that removing the package removed its files.
check_removed() {
  local path
  for path in /usr/bin/omgcode /usr/bin/omgcode-desktop \
    "/usr/share/applications/$APP_ID.desktop"; do
    [[ ! -e "$path" ]] || die "$path is still present after removal"
  done
}
