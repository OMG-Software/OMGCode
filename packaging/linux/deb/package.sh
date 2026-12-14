# shellcheck shell=bash
# Debian and Ubuntu: a .deb built with dpkg-deb, whose Depends come from
# dpkg-shlibdeps on the built binaries. Sourced by build.sh and verify.sh.

export DEBIAN_FRONTEND=noninteractive

install_build_deps() {
  apt-get update
  # The Tauri prerequisites for Debian and Ubuntu that this build links
  # (WebKitGTK 4.1 and OpenSSL), a C compiler for bundled SQLite, dpkg-dev
  # for dpkg-shlibdeps, and the distribution's rustup.
  apt-get install -y --no-install-recommends \
    ca-certificates build-essential pkg-config dpkg-dev file \
    libwebkit2gtk-4.1-dev libssl-dev desktop-file-utils rustup
  # The rustup 1.26 package (Ubuntu 24.04) fails with "rustup is not installed
  # at ~/.cargo" unless ~/.cargo/bin/rustup exists, and it then looks for a
  # self-update. Point that path at the packaged binary and turn the
  # self-update off; newer packages are unaffected.
  mkdir -p "$HOME/.cargo/bin"
  ln -sf /usr/bin/rustup "$HOME/.cargo/bin/rustup"
  rustup set auto-self-update disable
}

# make_package WORK VERSION OUT_FILE: WORK/root holds the staged tree.
make_package() {
  local work=$1 version=$2 out_file=$3
  local root=$work/root arch depends installed_size
  arch=$(dpkg --print-architecture)

  # Debian keeps the licence in the copyright file, not /usr/share/licenses.
  rm -r "$root/usr/share/licenses"
  {
    echo 'Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/'
    echo 'Upstream-Name: OMGCode'
    echo 'Source: https://github.com/OMG-Software/OMGCode'
    echo
    echo 'Files: *'
    echo 'Copyright: OMGCode contributors'
    echo 'License: Apache-2.0'
    echo ' On Debian systems, the full text of the Apache License, Version 2.0,'
    echo ' is in /usr/share/common-licenses/Apache-2.0.'
  } >"$root/usr/share/doc/$PACKAGE_NAME/copyright"
  chmod 0644 "$root/usr/share/doc/$PACKAGE_NAME/copyright"

  # dpkg-shlibdeps reads debian/control from the current directory.
  mkdir -p "$work/debian"
  printf 'Source: %s\n\nPackage: %s\nArchitecture: any\n' "$PACKAGE_NAME" "$PACKAGE_NAME" \
    >"$work/debian/control"
  depends=$(cd "$work" && dpkg-shlibdeps -O \
    -e root/usr/bin/omgcode -e root/usr/bin/omgcode-desktop \
    | sed -n 's/^shlibs:Depends=//p')
  [[ "$depends" == *libwebkit2gtk-4.1* ]] \
    || die "dpkg-shlibdeps found no WebKitGTK dependency: ${depends:-none}"

  installed_size=$(du -sk --apparent-size "$root" | cut -f1)
  mkdir -p "$root/DEBIAN"
  {
    echo "Package: $PACKAGE_NAME"
    echo "Version: $version-$PACKAGE_RELEASE"
    echo "Architecture: $arch"
    echo 'Maintainer: OMGCode maintainers <https://github.com/OMG-Software/OMGCode/issues>'
    echo "Installed-Size: $installed_size"
    echo "Depends: $depends"
    echo 'Section: devel'
    echo 'Priority: optional'
    echo 'Homepage: https://github.com/OMG-Software/OMGCode'
    echo 'Description: Prototype coding assistant (testing build)'
    echo ' The omgcode command-line tool and the omgcode-desktop shell, built from'
    echo ' the main branch. Not release-qualified.'
  } >"$root/DEBIAN/control"
  (cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum) >"$root/DEBIAN/md5sums"
  chmod 0644 "$root/DEBIAN/control" "$root/DEBIAN/md5sums"

  dpkg-deb --root-owner-group --build "$root" "$out_file"
  dpkg-deb --info "$out_file"
}

install_package() {
  apt-get update
  apt-get install -y --no-install-recommends "$1"
}

remove_package() {
  apt-get remove -y "$PACKAGE_NAME"
}
