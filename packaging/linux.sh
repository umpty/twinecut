#!/usr/bin/env bash
set -euo pipefail

# Builds the packages for Linux in a container with an old Debian, so that they run on newer systems.
# bundle.sh starts it. The sources are in /source and the packages go to /dist.
version=$1
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends libwebkit2gtk-4.1-dev file librsvg2-bin rpm > /dev/null
mkdir /build
cd /source
tar --exclude=target --exclude=node_modules --exclude=.git --exclude=./dist -c . | tar -x -C /build
cd /build
cargo build --release --locked --package twinecut
(cd app && cargo build --release --locked)

tree=/tree
install -Dm755 target/release/twinecut "$tree/usr/bin/twinecut"
install -Dm755 app/target/release/twinecut-window "$tree/usr/bin/twinecut-window"
install -Dm644 packaging/twinecut.desktop "$tree/usr/share/applications/twinecut.desktop"
install -Dm644 packaging/menus/twinecut.nemo_action "$tree/usr/share/nemo/actions/twinecut.nemo_action"
install -Dm644 packaging/menus/twinecut-pack.desktop "$tree/usr/share/kio/servicemenus/twinecut-pack.desktop"
install -Dm644 packaging/menus/twinecut-nautilus.py "$tree/usr/share/nautilus-python/extensions/twinecut.py"
install -Dm644 .github/logo.svg "$tree/usr/share/icons/hicolor/scalable/apps/twinecut.svg"
install -d "$tree/usr/share/icons/hicolor/128x128/apps" "$tree/usr/share/man/man1"
rsvg-convert --width 128 --height 128 .github/logo.svg --output "$tree/usr/share/icons/hicolor/128x128/apps/twinecut.png"
for page in '' unpack list test pack; do
  # shellcheck disable=SC2086 # without a page there is no argument
  target/release/twinecut man $page | gzip -9n > "$tree/usr/share/man/man1/twinecut${page:+-$page}.1.gz"
done
install -d "$tree/usr/share/bash-completion/completions" "$tree/usr/share/zsh/vendor-completions" "$tree/usr/share/fish/vendor_completions.d"
target/release/twinecut completions bash > "$tree/usr/share/bash-completion/completions/twinecut"
target/release/twinecut completions zsh > "$tree/usr/share/zsh/vendor-completions/_twinecut"
target/release/twinecut completions fish > "$tree/usr/share/fish/vendor_completions.d/twinecut.fish"
install -Dm644 LICENSE "$tree/usr/share/doc/twinecut/copyright"
install -Dm644 /source/target/bundle/NOTICES "$tree/usr/share/doc/twinecut/NOTICES"

mkdir -p /control/debian
cd /control
touch debian/control
needs=$(dpkg-shlibdeps -O -e"$tree/usr/bin/twinecut-window" -e"$tree/usr/bin/twinecut" 2> /dev/null | sed 's/^shlibs:Depends=//')
arch=$(dpkg --print-architecture)
mkdir "$tree/DEBIAN"
cat > "$tree/DEBIAN/control" <<CONTROL
Package: twinecut
Version: $version
Architecture: $arch
Maintainer: umpty <noreply@users.noreply.github.com>
Installed-Size: $(du -sk "$tree/usr" | cut -f 1)
Depends: $needs
Suggests: python3-nautilus
Section: utils
Priority: optional
Homepage: https://github.com/umpty/twinecut
Description: Unpacks archives with a double click
 Opens zip, 7z, rar, tar and iso files. What reads an archive runs in a
 process that can do nothing else.
CONTROL
machine=$(uname -m)
dpkg-deb --root-owner-group --build "$tree" "/dist/twinecut-v$version-linux-$machine.deb" > /dev/null
rm -r "$tree/DEBIAN"

cat > /control/twinecut.spec <<SPEC
Name: twinecut
Version: ${version//-/\~}
Release: 1
Summary: Unpacks archives with a double click
License: MIT
URL: https://github.com/umpty/twinecut
AutoReq: no
Requires: webkit2gtk4.1, gtk3
%global __os_install_post %{nil}
%define _build_id_links none
%description
Opens zip, 7z, rar, tar and iso files. What reads an archive runs in a process
that can do nothing else.
%install
cp -a $tree/. %{buildroot}/
%files
$(cd "$tree" && find usr -type f -printf '/%p\n')
SPEC
rpmbuild -bb --quiet --define '_topdir /rpm' /control/twinecut.spec
cp /rpm/RPMS/*/*.rpm "/dist/twinecut-v$version-linux-$machine.rpm"
chown "$OWNER" /dist/*
