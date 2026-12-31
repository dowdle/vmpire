# VMpire RPM (Fedora, Enterprise Linux 10). Built offline from the source
# tarball and a tarball of the Rust crates it uses (cargo vendor):
# packaging/build-rpm.sh makes both and runs rpmbuild.

Name:           vmpire
Version:        0.8.1
Release:        0.7.test%{?dist}
Summary:        Web-based manager for KVM virtual machines
# VMpire is GPL-3.0-or-later; the htmx it serves is 0BSD.
License:        GPL-3.0-or-later AND 0BSD
URL:            https://github.com/dowdle/vmpire
Source0:        %{name}-%{version}.tar.gz
Source1:        %{name}-%{version}-vendor.tar.gz

BuildRequires:  cargo >= 1.88
BuildRequires:  rust >= 1.88
BuildRequires:  cargo-rpm-macros
BuildRequires:  gcc
BuildRequires:  pkgconfig(libvirt)
# vmpire-login is linked to libpam.so.0 by that name: no headers needed
BuildRequires:  pam-libs
BuildRequires:  systemd-rpm-macros

Requires:       libvirt-daemon-driver-qemu
Requires:       libvirt-daemon-driver-storage-core
Requires:       qemu-kvm-core
Requires:       edk2-ovmf
Requires:       swtpm
Requires:       novnc
%if 0%{?rhel}
# Enterprise Linux ships QEMU's virtio display (Linux VMs' video card)
# separately; virtio-vga needs virtio-gpu too.
Requires:       qemu-kvm-device-display-virtio-vga
Requires:       qemu-kvm-device-display-virtio-gpu
%endif
Requires:       polkit
# vmpire-helper checks and converts imported disk images
Requires:       /usr/bin/qemu-img
# vmpired downloads disk images
Requires:       /usr/bin/curl
Recommends:     libvirt-daemon-config-network
Recommends:     passt
Recommends:     firewalld-filesystem
# vmpire-admin storage add labels folders for SELinux
Recommends:     policycoreutils-python-utils
# virt-sysprep and virt-customize, which vmpire-helper runs
Recommends:     guestfs-tools
# with which it grows partitions
Recommends:     /usr/bin/guestfish
# guests on Btrfs (RHEL has neither this nor Btrfs; AlmaLinux has both)
Recommends:     btrfs-progs
# vmpire-simulate-use logs in to the VMs
Recommends:     openssh-clients
%{?systemd_requires}

%description
VMpire manages KVM virtual machines from a web browser: create, start,
stop and delete them, change their hardware, upload installation ISOs and
use each VM's console in the browser. It has its own accounts, which
can log in with the system's passwords if that is turned on. Off until enabled: systemctl enable --now vmpired

%prep
%autosetup -p1
tar -xzf %{SOURCE1}
mkdir -p .cargo
cat > .cargo/config.toml <<'CFG'
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
CFG

%build
export RUSTFLAGS="%{build_rustflags}"
export VMPIRE_RELEASE="%{version}-%{release}"
cargo build --release --frozen --offline

%install
packaging/stage.sh %{buildroot}
install -D -m 644 docs/INSTALL.md %{buildroot}%{_docdir}/%{name}/INSTALL.md
install -D -m 644 docs/sample-people.csv %{buildroot}%{_docdir}/%{name}/sample-people.csv
install -D -m 644 docs/sample-people-users.csv %{buildroot}%{_docdir}/%{name}/sample-people-users.csv

%check
export RUSTFLAGS="%{build_rustflags}"
export VMPIRE_RELEASE="%{version}-%{release}"
cargo test --release --frozen --offline

%post
# (Newer rpm makes the user from the sysusers file itself; this covers older.)
systemd-sysusers %{_sysusersdir}/vmpire.conf >/dev/null 2>&1 || :
systemd-tmpfiles --create %{_tmpfilesdir}/vmpire.conf >/dev/null 2>&1 || :
%systemd_post vmpired.service vmpire-helper.socket vmpire-helper.service vmpire-login.socket
%if 0%{?rhel}
# libvirt does not notice QEMU modules installed after it last looked at
# QEMU (the virtio display above): make it look again. Restarting
# virtqemud (or libvirtd) leaves running VMs alone.
rm -f /var/cache/libvirt/qemu/capabilities/*.xml
systemctl try-restart virtqemud.service libvirtd.service >/dev/null 2>&1 || :
%endif

%preun
%systemd_preun vmpired.service vmpire-helper.socket vmpire-helper.service vmpire-login.socket

%postun
%systemd_postun_with_restart vmpired.service
%systemd_postun vmpire-helper.socket vmpire-helper.service vmpire-login.socket

%posttrans
# A helper from before 0.6.0 does not hand over to a new version by
# itself, and would refuse what the new web service asks. It is stopped
# here unless it is working (its tools are its child processes); the next
# request starts the new one.
if [ -d /run/systemd/system ] && systemctl -q is-active vmpire-helper.service 2>/dev/null; then
    pid=$(systemctl show -p MainPID --value vmpire-helper.service 2>/dev/null)
    if [ -n "$pid" ] && [ "$pid" != 0 ] && ! grep -qs "^PPid:[[:space:]]*$pid\$" /proc/[0-9]*/status; then
        systemctl stop vmpire-helper.service >/dev/null 2>&1 || :
    fi
fi

%files
%license LICENSE vmpire/assets/htmx-LICENSE vmpire/assets/logos/debian-logo-LICENSE
%doc README.md
%{_docdir}/%{name}/INSTALL.md
%{_docdir}/%{name}/sample-people.csv
%{_docdir}/%{name}/sample-people-users.csv
%{_bindir}/vmpired
%{_bindir}/vmpire-admin
%{_bindir}/vmpire-simulate-use
%{_bindir}/my-vms
%{_datadir}/bash-completion/completions/vmpire-admin
%{_datadir}/bash-completion/completions/vmpire-simulate-use
%{_datadir}/bash-completion/completions/my-vms
%{_mandir}/man1/my-vms.1*
%{_mandir}/man5/vmpire.conf.5*
%{_mandir}/man8/vmpire-admin.8*
%{_mandir}/man8/vmpire-helper.8*
%{_mandir}/man8/vmpire-login.8*
%{_mandir}/man8/vmpire-simulate-use.8*
%{_mandir}/man8/vmpired.8*
%{_unitdir}/vmpired.service
%{_unitdir}/vmpire-helper.service
%{_unitdir}/vmpire-helper.socket
%{_libexecdir}/vmpire-helper
%{_unitdir}/vmpire-login@.service
%{_unitdir}/vmpire-login.socket
%{_libexecdir}/vmpire-login
%config(noreplace) %{_sysconfdir}/pam.d/vmpire
%{_sysusersdir}/vmpire.conf
%{_tmpfilesdir}/vmpire.conf
%dir %{_prefix}/lib/firewalld
%dir %{_prefix}/lib/firewalld/services
%{_prefix}/lib/firewalld/services/vmpire.xml
%{_prefix}/lib/firewalld/services/vmpire-desktops.xml
%dir %{_sysconfdir}/vmpire
%config(noreplace) %{_sysconfdir}/vmpire/vmpire.conf

%changelog
* Wed Dec 30 2026 VMpire developers - 0.8.1-0.7.test
- In test versions, the Release notes page lists what to test.

* Wed Dec 30 2026 VMpire developers - 0.8.1-0.6.test
- my-vms: people logged in to the host list their own VMs, with the ssh
  command for each (my_vms, my_vms_text and my_vms_user in vmpire.conf).
- The Templates page is up to date when one comes back to it, and says
  beside Delete why a template cannot be deleted.

* Wed Dec 30 2026 VMpire developers - 0.8.1-0.5.test
- Generalizing a template leaves a connection that uses DHCP: with
  NetworkManager-config-server, its VMs had no network.
- Guide: reaching VMs by name from the host; templates and typed-in addresses.

* Wed Dec 30 2026 VMpire developers - 0.8.1-0.4.test
- The dashboard shows VMpire's whole version, with the package's release.
- The release notes are a page, opened by a click on that version.

* Wed Dec 30 2026 VMpire developers - 0.8.1-0.3.test
- Browsers fetch the pages' style and scripts anew after an upgrade.

* Wed Dec 30 2026 VMpire developers - 0.8.1-0.2.test
- A new pool can take over the fixed addresses of VMs deleted shortly before
  it, also when VMpire was restarted in between.
- Rename is a button beside Start on a VM's page, and says why it cannot be
  used while the VM runs or belongs to a pool.

* Wed Dec 30 2026 VMpire developers - 0.8.1-0.1.test
- Moving the disk of a shut-off VM that was made from a template no longer
  makes it a full copy: it still takes little space, and the VM can still be
  reset to its template.

* Wed Dec 30 2026 VMpire developers - 0.8.0-1
- Pools can give each VM to one person, also from a list (CSV) that makes
  the accounts and puts starting passwords into the VMs: for root, for a user
  of their own (who may use sudo or not), or both. Samples of both kinds are
  with the docs. Take back all ends it for everyone at once.
- VMs and pools can have fixed addresses on libvirt's own networks.
- CPUs and memory can be set for all VMs of a pool at once.
- Accounts can log in with the password they have on the host, such as
  Active Directory's (host_logins in vmpire.conf; off by default).
- The list of VMs puts those of a pool together in one row that opens and
  closes. It, the Users page and a pool's list of VMs can be filtered.
- VMs and templates can be renamed. The Templates page says what uses a
  template, and so why it cannot be deleted yet.
- The long pages are split into tabs.
- Disks of shut-off VMs can be compacted, and exported as qcow2, VMDK or
  VHDX to download. Growing a disk can grow a Linux guest's last partition
  and its file system too, or keep the guest from growing them by itself.
- Templates can be moved to another storage location while VMs are linked to
  them, if those are shut off.
- The lists of VMs show every VM's distribution, not only of those whose page
  was opened.
- The list of cloud images says which have cloud-init, and has two that do
  not: Debian's nocloud image and Fedora Server's. It has Debian's generic
  image instead of genericcloud, whose kernel lacks what desktops need.
- Templates and cloud images have notes on what to know about them, and a
  page explains cloud-init. Forms fit the template that is chosen.
- Setting a guest's host name also adds it to its /etc/hosts, unless the guest
  has nss-myhostname to look itself up with.
- Guest settings are not written to VMs with a saved state.
- Downloads of ISO images and imports of templates can be cancelled.
- vmpire-admin update tells whether a newer package is on GitHub, and with
  --download fetches the one for the host and checks it.

* Fri Dec 18 2026 VMpire developers - 0.7.1-1
- Guest settings can allow SSH logins with a password, which most cloud
  images turn off and Entanglement needs.
- Repeated failed logins are refused for a while.

* Thu Dec 17 2026 VMpire developers - 0.7.0-1
- Templates from disk images (such as cloud images), uploaded or
  downloaded; their VMs are set up by cloud-init.
- A VM made from a template can have a larger first disk.
- The import page lists the newest cloud images of six distributions,
  fills the form in with one, and checks their servers for newer ones.
- ISO images can be downloaded by VMpire, from an address or from a list
  of the distributions' newest installers, with their checksums compared.
- Users have profiles (picture, full name, email, about) and notes shared
  with the administrators.
- VMs have notes, kept by those who manage them and read by their users.
- Distribution icons for VMs, templates and ISOs; administrators can add
  the distributions' own logos in /etc/vmpire/logos.

* Thu Dec 17 2026 VMpire developers - 0.6.1-1
- A man page for vmpire.conf.
- vmpire-admin --help and --version work without the database, for any
  user; with no command it shows the usage.
- The dashboard's latest activity keeps user names whole.
- The SSH public keys box shows each key on one line.

* Thu Dec 17 2026 VMpire developers - 0.6.0-2
- Man pages for vmpire-admin, vmpired, vmpire-helper and
  vmpire-simulate-use.

* Thu Dec 17 2026 VMpire developers - 0.6.0-1
- Memory sharing: the dashboard shows what KSM saves; a VM can be left out
  of merging, and gives memory it has freed back to the host (on for new
  VMs). Pools set both for all their VMs.
- vmpire-simulate-use stands in for people using a pool's VMs.
- vmpire-helper, a service started when needed, works on the disks of
  shut-off VMs with guestfs-tools, as an account without rights.
- Making a template generalizes the copy of a Linux guest (machine ID, SSH
  host keys, logs and the like), also on Btrfs on AlmaLinux hosts.
- Guest settings for Linux VMs made from a template, for pools and for
  shut-off VMs: host name, time zone, a password, SSH keys, packages and a
  script run at the first start. Kept and applied again after a reset.
- Pools can take the CD drive out of their VMs.

* Tue Dec 15 2026 VMpire developers - 0.5.0-1
- A dashboard for administrators: the host, its VMs, pools and storage, with
  graphs of the last hour, day and month. VM and pool pages show the same
  figures for themselves.
- Current activity: who is logged in to VMpire, the host and the VMs, and
  who has which console or desktop open. Administrators can end a login.
- An activity log of who did what, when and from where.
- Monthly reports, mailed if report_to is set in vmpire.conf.
- Storage locations: VM disks and templates on more than one disk
  (vmpire-admin storage add), and moving them, also while VMs run.
- Consoles close when the login ends or access to the VM is taken away.

* Tue Dec 15 2026 VMpire developers - 0.4.0-1
- A VM's CPU type can be chosen: host model, host passthrough, a baseline
  that many hosts share (x86-64-v2 to v4) or a named model.
- The CD drive of a shut-off VM can be removed, and put back.
- Making a template can keep the VM.
- The VM page no longer resets its forms every few seconds.
- The .deb packages are gone: Fedora and Enterprise Linux 10 only.

* Mon Dec 14 2026 VMpire developers - 0.3.0-1
- Open desktop: Entanglement's web page in a VM through the host, also for
  VMs on a NAT network. Each VM opened gets a port on the host, 9500-9599
  (desktop_ports in vmpire.conf); VMpire checks the login and the role.
- A firewalld service for those ports, vmpire-desktops.

* Mon Dec 14 2026 VMpire developers - 0.2.3-1
- A VM made from a template can become a template itself: its changes are
  merged with the old template's images into new, complete ones.

* Mon Dec 14 2026 VMpire developers - 0.2.2-1
- VMs can be put on the host's own bridges, chosen like a network, without
  defining a libvirt network first.
- Removing a network card works for virtual network and bridge cards, and
  says when the running VM has not released the card yet.
- Ways in finds Entanglement without its web access, through the guest
  agent, and shows the command for its client.
- The logo in the web interface: login page, header, console, browser tab.

* Mon Dec 14 2026 VMpire developers - 0.2.1-1
- Ways in works under the packaged service: it may now read the host's
  own addresses (netlink), which it needs to find a VM's subnet.
- Bash completion for vmpire-admin (commands, accounts, groups).
- Enterprise Linux 10 packages: require QEMU's virtio display
  (virtio-vga and virtio-gpu), which Linux VMs use, and have libvirt look
  at QEMU again after installing.

* Mon Dec 14 2026 VMpire developers - 0.2.0-1
- Users and groups: VMpire accounts are administrators or users; users
  see the VMs assigned to them, to use or to manage; groups.
- Templates, VMs made from them (linked clones, reset to template) and
  pools of numbered VMs assigned together.
- A running VM's page shows what the guest agent reports and the ways in
  (Entanglement, SSH, Remote Desktop) found from the host.

* Sun Dec 13 2026 VMpire developers - 0.1.0-1
- First packages: VMs created, started, stopped and deleted from the web;
  hardware editing; ISO uploads; the console in the browser (noVNC);
  administrator accounts (vmpire-admin).
