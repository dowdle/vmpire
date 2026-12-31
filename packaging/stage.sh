#!/bin/sh
# Installs built VMpire (cargo build --release) into DESTDIR, laid out for
# packages: the RPM spec uses it.
#
#   packaging/stage.sh DESTDIR
#
# SPDX-License-Identifier: GPL-3.0-or-later
set -eu
D=$1
cd "$(dirname "$(readlink -f "$0")")/.."
T=${TARGET_DIR:-target/release}

install -D -m 755 "$T/vmpired" "$D/usr/bin/vmpired"
install -D -m 755 "$T/vmpire-admin" "$D/usr/bin/vmpire-admin"
install -D -m 755 "$T/my-vms" "$D/usr/bin/my-vms"
install -D -m 755 contrib/simulate-use "$D/usr/bin/vmpire-simulate-use"
install -D -m 755 "$T/vmpire-helper" "$D/usr/libexec/vmpire-helper"
install -D -m 755 "$T/vmpire-login" "$D/usr/libexec/vmpire-login"
install -D -m 644 data/vmpired.service "$D/usr/lib/systemd/system/vmpired.service"
install -D -m 644 data/vmpire-helper.service "$D/usr/lib/systemd/system/vmpire-helper.service"
install -D -m 644 data/vmpire-helper.socket "$D/usr/lib/systemd/system/vmpire-helper.socket"
install -D -m 644 data/vmpire-login@.service "$D/usr/lib/systemd/system/vmpire-login@.service"
install -D -m 644 data/vmpire-login.socket "$D/usr/lib/systemd/system/vmpire-login.socket"
install -D -m 644 data/vmpire.pam "$D/etc/pam.d/vmpire"
install -D -m 644 data/vmpire.sysusers "$D/usr/lib/sysusers.d/vmpire.conf"
install -D -m 644 data/vmpire.tmpfiles "$D/usr/lib/tmpfiles.d/vmpire.conf"
install -D -m 644 data/vmpire.firewalld.xml "$D/usr/lib/firewalld/services/vmpire.xml"
install -D -m 644 data/vmpire-desktops.firewalld.xml "$D/usr/lib/firewalld/services/vmpire-desktops.xml"
install -D -m 644 data/vmpire.conf "$D/etc/vmpire/vmpire.conf"
install -D -m 644 data/vmpire-admin.bash-completion "$D/usr/share/bash-completion/completions/vmpire-admin"
install -D -m 644 data/vmpire-simulate-use.bash-completion "$D/usr/share/bash-completion/completions/vmpire-simulate-use"
install -D -m 644 data/my-vms.bash-completion "$D/usr/share/bash-completion/completions/my-vms"
for m in data/man/*.[158]; do
    install -D -m 644 "$m" "$D/usr/share/man/man${m##*.}/$(basename "$m")"
done
