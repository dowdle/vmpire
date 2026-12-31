#!/bin/bash
# Builds VMpire's RPMs from this source tree, offline (the crates are
# vendored first, which needs the network once). Needs rpm-build and the
# spec's BuildRequires (sudo dnf builddep packaging/vmpire.spec).
# The packages go to target/packages.
#
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."
V=$(sed -n 's/^Version: *//p' packaging/vmpire.spec)
grep -q "^version = \"$V\"" Cargo.toml || { echo "Cargo.toml's version is not $V" >&2; exit 1; }
for m in data/man/*.[158]; do
    grep -q "^\.TH .* \"VMpire $V\" " "$m" || { echo "$m does not say VMpire $V" >&2; exit 1; }
done
OUT=$PWD/target/packages
# (Under target: a build needs a few GB, more than /tmp may have.)
TOP=$PWD/target/rpmbuild
rm -rf "$TOP"
trap 'rm -rf "$TOP"' EXIT
mkdir -p "$TOP/SOURCES" "$OUT"

# The source: what git knows (or, without git, the tree less builds).
if git rev-parse --git-dir >/dev/null 2>&1; then
    git ls-files -co --exclude-standard -z | while IFS= read -r -d '' f; do
        [ -e "$f" ] && printf '%s\0' "$f"
    done
else
    find . -path ./target -prune -o -path ./.git -prune -o -type f -print0
fi | tar --null -T - --transform "s,^\(\./\)\?,vmpire-$V/," -czf "$TOP/SOURCES/vmpire-$V.tar.gz"

cargo vendor --locked --versioned-dirs "$TOP/vendor" >/dev/null
tar -C "$TOP" -czf "$TOP/SOURCES/vmpire-$V-vendor.tar.gz" vendor

# RPMBUILD_ARGS: more rpmbuild options (such as --nodeps).
# shellcheck disable=SC2086
rpmbuild --define "_topdir $TOP" ${RPMBUILD_ARGS:-} -ba packaging/vmpire.spec
find "$TOP/RPMS" "$TOP/SRPMS" -name '*.rpm' -exec cp {} "$OUT/" \;
ls -1 "$OUT"/*.rpm
