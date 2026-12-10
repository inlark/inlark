%global debug_package %{nil}
Name: inlark-native
Version: %{inlark_version}
Release: 1%{?dist}
Summary: Keyboard-friendly JMAP and IMAP email client (native preview)
License: AGPL-3.0-only
URL: https://inlark.com
Conflicts: inlark
Requires: ca-certificates, fontconfig, vulkan-loader, libwayland-client, xdg-utils

%description
inlark connects directly to your JMAP or IMAP mail server.
This package contains the native desktop preview.

%install
mkdir -p "%{buildroot}"
cp -a "%{_sourcedir}/payload/." "%{buildroot}"

%files
/usr/bin/inlark
/usr/share/applications/inlark.desktop
/usr/share/icons/hicolor/512x512/apps/inlark.png
%license /usr/share/licenses/inlark-native
