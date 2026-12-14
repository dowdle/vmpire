#!/bin/bash
# Builds VMpire's .deb package from this source tree, for the Debian or
# Ubuntu release it runs on (Debian 13, Ubuntu 24.04 or newer). Needs Rust
# 1.88 or newer (rustup's works where the release's is older), dpkg-dev and
# the build dependencies:
#
#   apt install build-essential dpkg-dev pkg-config libvirt-dev
#
# The package goes to target/packages. NO_TESTS=1 skips the tests; set
# DEBFULLNAME and DEBEMAIL to name the packager.
#
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
# Files in packages: 0644 and 0755, whatever the builder's umask.
umask 022
cd "$(dirname "$(readlink -f "$0")")/.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# The revision follows the RPM spec's Release (DEB_REVISION overrides it).
REV=${DEB_REVISION:-$(sed -n 's/^Release: *\([0-9][0-9.]*\).*/\1/p' packaging/vmpire.spec)}
ARCH=$(dpkg --print-architecture)
OUT=$PWD/target/packages
ROOT=$PWD/target/debroot
PKG=vmpire
MAINTAINER="${DEBFULLNAME:-VMpire developers} <${DEBEMAIL:-vmpire@localhost}>"

cargo build --release --locked
[ "${NO_TESTS:-}" = 1 ] || cargo test --release --locked

rm -rf "$ROOT"
mkdir -p "$ROOT" "$OUT"
D=$ROOT/$PKG
packaging/stage.sh "$D"
find "$D/usr/bin" -type f -exec strip --strip-unneeded {} +
install -D -m 644 docs/INSTALL.md "$D/usr/share/doc/$PKG/INSTALL.md"
install -m 644 README.md "$D/usr/share/doc/$PKG/README.md"
install -m 644 packaging/debian/copyright "$D/usr/share/doc/$PKG/copyright"
printf '%s (%s-%s) unstable; urgency=medium\n\n  * Packaged from the source tree.\n\n -- %s  %s\n' \
    "$PKG" "$V" "$REV" "$MAINTAINER" "$(date -R)" | gzip -9n > "$D/usr/share/doc/$PKG/changelog.Debian.gz"

# The libraries' packages, from what the programs link to.
tmp=$(mktemp -d)
mkdir "$tmp/debian"
printf 'Source: %s\n\nPackage: %s\nArchitecture: any\n' "$PKG" "$PKG" > "$tmp/debian/control"
libs=$(cd "$tmp" && dpkg-shlibdeps -O "$D"/usr/bin/* 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
rm -rf "$tmp"

mkdir -p "$D/DEBIAN"
{
    echo "Package: $PKG"
    echo "Version: $V-$REV"
    echo "Architecture: $ARCH"
    echo "Maintainer: $MAINTAINER"
    echo "Installed-Size: $(du -sk --exclude=DEBIAN "$D" | cut -f1)"
    echo "Depends: ${libs:+$libs, }systemd, libvirt-daemon-system, qemu-system-x86, ovmf, swtpm, swtpm-tools, novnc"
    echo "Recommends: passt, qemu-utils"
    echo "Section: admin"
    echo "Priority: optional"
    echo "Homepage: https://github.com/dowdle/vmpire"
    echo "Description: Web-based manager for KVM virtual machines"
    echo "VMpire manages KVM virtual machines from a web browser: create, start, stop and delete them, change their hardware, upload installation ISOs and use each VM's console in the browser. It has its own accounts, unrelated to the system's. Off until enabled: systemctl enable --now vmpired" \
        | fold -s -w 72 | sed 's/ *$//; s/^/ /'
} > "$D/DEBIAN/control"
(cd "$D" && find etc -type f | sed 's,^,/,' | sort) > "$D/DEBIAN/conffiles"

script() {
    install -m 755 /dev/stdin "$D/DEBIAN/$1"
}
script postinst <<'SH'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    systemd-sysusers /usr/lib/sysusers.d/vmpire.conf
    systemd-tmpfiles --create /usr/lib/tmpfiles.d/vmpire.conf
fi
# Off until the administrator enables it; restarted on upgrades if running.
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
    if [ -n "$2" ]; then
        systemctl try-restart vmpired.service || true
    fi
fi
SH
script prerm <<'SH'
#!/bin/sh
set -e
if [ "$1" = remove ] && [ -d /run/systemd/system ]; then
    systemctl disable --now vmpired.service || true
fi
SH
script postrm <<'SH'
#!/bin/sh
set -e
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
fi
# Purging removes the configuration and VMpire's accounts, never VMs or
# their disks (they belong to libvirt).
if [ "$1" = purge ]; then
    rm -rf /etc/vmpire /var/lib/vmpire
fi
SH

dpkg-deb --root-owner-group -Zxz --build "$D" "$OUT/${PKG}_${V}-${REV}_${ARCH}.deb" >/dev/null
rm -rf "$ROOT"
ls -1 "$OUT"/*.deb
