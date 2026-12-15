#!/usr/bin/env bash
# Install a built package in a fresh container of the distribution it targets,
# check that both programs start, then remove it (ADR-0151). Run as root:
#
#   bash packaging/linux/verify.sh fedora44 /dist/omgcode-0.102.0-fedora44-x86_64.rpm
#
# The package manager resolves the runtime dependencies from the
# distribution's own repositories, so a missing dependency fails here.
set -euo pipefail

if [[ "$#" -ne 2 ]]; then
  echo "usage: $0 EXPECTED_OS PACKAGE_FILE" >&2
  exit 2
fi
expected_os=$1
package_file=$(realpath -e -- "$2")

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=packaging/linux/common.sh
. "$here/common.sh"

require_os "$expected_os"
family=$(os_family) || die "no package family for $(os_name)"
# shellcheck disable=SC1090
. "$here/$family/package.sh"

install_package "$package_file"
check_installed
remove_package
check_removed
echo "Verified $package_file on $expected_os"
