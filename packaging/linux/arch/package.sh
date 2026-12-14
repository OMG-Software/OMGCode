# shellcheck shell=bash
# Arch Linux: a .pkg.tar.zst built with makepkg from a generated PKGBUILD.
# makepkg refuses to run as root, so the package step runs as an unprivileged
# build user. Sourced by build.sh and verify.sh.

readonly ARCH_BUILD_USER=omgcode-build

install_build_deps() {
  # base-devel for makepkg and the compiler, the Tauri prerequisites this
  # build links (WebKitGTK 4.1 and OpenSSL; Arch ships headers with them),
  # and the distribution's rustup.
  pacman -Syu --noconfirm --needed \
    base-devel webkit2gtk-4.1 openssl desktop-file-utils rustup
}

# The packages that own the shared libraries the binaries name directly
# (DT_NEEDED), resolved through the loader's search path.
arch_depends() {
  local binary lib path
  for binary in "$@"; do
    while read -r lib; do
      # awk reads all of ldd's output: an early exit would SIGPIPE ldd under pipefail.
      # The loader's own line names its directory ("/lib64/ld-linux-x86-64.so.2 => ...").
      path=$(ldd "$binary" | awk -v lib="$lib" '
        $2 == "=>" && ($1 == lib || substr($1, length($1) - length(lib)) == "/" lib) && !found { print $3; found = 1 }')
      [[ -n "$path" ]] || die "$binary needs $lib, which the loader cannot find"
      # Resolve symlinks such as /usr/lib64: the file database names the real path.
      pacman -Qqo "$(realpath -e -- "$path")"
    done < <(readelf -d "$binary" | sed -n 's/.*(NEEDED).*\[\(.*\)\]$/\1/p')
  done | sort -u
}

# make_package WORK VERSION OUT_FILE: WORK/root holds the staged tree.
make_package() {
  local work=$1 version=$2 out_file=$3 depends built pkgbuild
  local build=$work/makepkg
  mapfile -t depends < <(arch_depends "$work/root/usr/bin/omgcode" "$work/root/usr/bin/omgcode-desktop")
  [[ " ${depends[*]} " == *" webkit2gtk-4.1 "* ]] \
    || die "found no WebKitGTK dependency: ${depends[*]:-none}"

  id -u "$ARCH_BUILD_USER" >/dev/null 2>&1 || useradd --system --no-create-home "$ARCH_BUILD_USER"
  mkdir -p "$build/out"
  pkgbuild=$build/PKGBUILD
  {
    echo "pkgname=$PACKAGE_NAME"
    echo "pkgver=$version"
    echo "pkgrel=$PACKAGE_RELEASE"
    echo "pkgdesc='Prototype coding assistant (testing build)'"
    echo "arch=('$(uname -m)')"
    echo "url='https://github.com/OMG-Software/OMGCode'"
    echo "license=('Apache-2.0')"
    printf 'depends=('
    printf "'%s' " "${depends[@]}"
    echo ')'
    # Prebuilt binaries: no debug package. makepkg may still strip them.
    echo "options=('!debug')"
    echo 'package() {'
    # Copy without the build user's ownership so fakeroot records root.
    # shellcheck disable=SC2016 # expanded by makepkg, not here
    echo '  cp -R --no-preserve=ownership "$OMGCODE_STAGED"/. "$pkgdir"/'
    echo '}'
  } >"$pkgbuild"
  cat "$pkgbuild"
  # mktemp made WORK private to root; the build user must reach its tree.
  chmod 0755 "$work"
  chown -R "$ARCH_BUILD_USER:" "$build"
  chmod -R a+rX "$work/root"
  (
    cd "$build" || exit
    runuser -u "$ARCH_BUILD_USER" -- env \
      OMGCODE_STAGED="$work/root" PKGDEST="$build/out" PACKAGER='OMGCode CI <ci@omgcode.invalid>' \
      makepkg --force --noconfirm --nocheck
  )
  built=("$build"/out/"$PACKAGE_NAME"-*.pkg.tar.zst)
  [[ "${#built[@]}" -eq 1 && -f "${built[0]}" ]] || die "expected one built package, found: ${built[*]}"
  cp -- "${built[0]}" "$out_file"
  pacman -Qip "$out_file"
}

install_package() {
  pacman -Syu --noconfirm
  pacman -U --noconfirm "$1"
}

remove_package() {
  pacman -R --noconfirm "$PACKAGE_NAME"
}
