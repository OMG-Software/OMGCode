# Binary RPM of prebuilt OMGCode binaries (ADR-0151). rpm/package.sh builds
# the binaries first and passes the staged tree and versions as macros:
# omgcode_staged, omgcode_version, and omgcode_release. rpmbuild's dependency
# generator derives Requires from the binaries' shared libraries.

# The binaries come from cargo, not from this spec, so there is no debuginfo
# package and no build-id link tree to own.
%global debug_package %{nil}
%global _build_id_links none

Name:           omgcode
Version:        %{omgcode_version}
Release:        %{omgcode_release}%{?dist}
Summary:        Prototype coding assistant (testing build)
License:        Apache-2.0
URL:            https://github.com/OMG-Software/OMGCode

%description
The omgcode command-line tool and the omgcode-desktop shell, built from the
main branch. Not release-qualified.

%install
cp -R --no-preserve=ownership %{omgcode_staged}/. %{buildroot}/

%files
%{_bindir}/omgcode
%{_bindir}/omgcode-desktop
%{_datadir}/applications/org.omg-software.omgcode.desktop
%{_datadir}/icons/hicolor/32x32/apps/org.omg-software.omgcode.png
%{_datadir}/icons/hicolor/128x128/apps/org.omg-software.omgcode.png
%{_datadir}/icons/hicolor/256x256/apps/org.omg-software.omgcode.png
%{_datadir}/icons/hicolor/512x512/apps/org.omg-software.omgcode.png
%license %{_datadir}/licenses/omgcode/LICENSE
%doc %{_datadir}/doc/omgcode/README.md
%doc %{_datadir}/doc/omgcode/BUILD-INFO.txt
