# shellcheck shell=bash
# Fedora and openSUSE: a binary .rpm built with rpmbuild from omgcode.spec.
# Sourced by build.sh and verify.sh.

rpm_is_suse() {
  (
    # shellcheck source=/dev/null
    . /etc/os-release
    [[ "$ID" == opensuse-* ]]
  )
}

install_build_deps() {
  # A C compiler for bundled SQLite, the Tauri prerequisites this build links
  # (WebKitGTK 4.1 and OpenSSL) named by their pkg-config provides so one
  # list serves both distributions, rpm-build, and the distribution's rustup.
  local packages=(
    gcc gcc-c++ make findutils rpm-build desktop-file-utils rustup
    'pkgconfig(webkit2gtk-4.1)'
  )
  if rpm_is_suse; then
    # On openSUSE pkgconfig(openssl) resolves to libressl-devel, so name
    # the OpenSSL 3 development package, which provides libssl.so.3.
    zypper --non-interactive refresh
    zypper --non-interactive install --no-recommends pkg-config libopenssl-3-devel "${packages[@]}"
  else
    dnf -y install --setopt=install_weak_deps=False pkgconf-pkg-config 'pkgconfig(openssl)' "${packages[@]}"
  fi
}

# make_package WORK VERSION OUT_FILE: WORK/root holds the staged tree.
make_package() {
  local work=$1 version=$2 out_file=$3 here built
  here=$(dirname "${BASH_SOURCE[0]}")
  rpmbuild -bb \
    --define "_topdir $work/rpmbuild" \
    --define "omgcode_staged $work/root" \
    --define "omgcode_version $version" \
    --define "omgcode_release $PACKAGE_RELEASE" \
    "$here/omgcode.spec"
  built=("$work"/rpmbuild/RPMS/*/"$PACKAGE_NAME"-*.rpm)
  [[ "${#built[@]}" -eq 1 && -f "${built[0]}" ]] || die "expected one built RPM, found: ${built[*]}"
  cp -- "${built[0]}" "$out_file"
  rpm -qip "$out_file"
  echo 'Requires:'
  rpm -qp --requires "$out_file"
}

install_package() {
  if rpm_is_suse; then
    zypper --non-interactive refresh
    zypper --non-interactive install --no-recommends --allow-unsigned-rpm "$1"
  else
    dnf -y install --setopt=install_weak_deps=False "$1"
  fi
}

remove_package() {
  if rpm_is_suse; then
    zypper --non-interactive remove "$PACKAGE_NAME"
  else
    dnf -y remove "$PACKAGE_NAME"
  fi
}
