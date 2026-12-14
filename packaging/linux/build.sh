#!/usr/bin/env bash
# Build one Linux package inside a container of the distribution it targets
# (ADR-0151). Run as root from the repository root, with the frontend already
# built into crates/omgcode-desktop/ui/dist:
#
#   PACKAGE_RELEASE=1 bash packaging/linux/build.sh fedora44 dist/omgcode-fedora44-x86_64.rpm
#
# It installs the build packages from the distribution's own repositories and
# the pinned toolchain through the distribution's rustup, builds and checks
# the release binaries, and writes the package to OUT_FILE. Nothing here needs
# or reads a credential.
set -euo pipefail
umask 022

if [[ "$#" -ne 2 ]]; then
  echo "usage: $0 EXPECTED_OS OUT_FILE" >&2
  exit 2
fi
expected_os=$1
out_file=$2

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=packaging/linux/common.sh
. "$here/common.sh"

require_os "$expected_os"
require_release
family=$(os_family) || die "no package family for $(os_name)"
# shellcheck disable=SC1090
. "$here/$family/package.sh"

install_build_deps
install_toolchain
build_binaries

bin_dir="${CARGO_TARGET_DIR:-target}/release"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
write_build_info "$bin_dir" "$work/BUILD-INFO.txt"
stage_tree "$bin_dir" "$work/root" "$work/BUILD-INFO.txt"
mkdir -p "$(dirname "$out_file")"
make_package "$work" "$(package_version "$bin_dir")" "$out_file"
echo "Built $out_file"
