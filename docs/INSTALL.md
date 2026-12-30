# Installing VMpire

VMpire is a web interface for the KVM virtual machines on one host. It
runs as a service, `vmpired`, under its own account (`vmpire`), talks to
libvirt, and serves HTTPS on port 9443.

This is the short version; the User's Guide (`USERS-GUIDE.md`, and the
PDF on the releases page) covers everything, with screenshots.
The commands have man pages: `man vmpire-admin`, `man vmpired`,
`man vmpire-helper`, `man vmpire-login` and `man vmpire-simulate-use`, and the settings
file has `man vmpire.conf`.

## Requirements

- A 64-bit x86 host with hardware virtualization (Intel VT-x or AMD-V)
  turned on in its firmware: `ls /dev/kvm` should show the device.
- Fedora, Enterprise Linux 10 (AlmaLinux, Rocky Linux, RHEL; with EPEL,
  which has noVNC).
- libvirt, QEMU, UEFI firmware (OVMF), swtpm (for Windows 11's TPM) and
  noVNC. The packages pull these in.

## 1. Install the package

Fedora:

    sudo dnf install ./vmpire-0.8.0-1.fc45.x86_64.rpm

Enterprise Linux 10 (EPEL first, for noVNC):

    sudo dnf install epel-release
    sudo dnf install ./vmpire-0.8.0-1.el10.x86_64.rpm

The package creates the `vmpire` account and adds it to the `libvirt`
group, which is what allows it to manage VMs.

Make sure libvirt runs:

    sudo systemctl enable --now virtqemud.socket virtstoraged.socket virtnetworkd.socket

## 2. Create an administrator

VMpire's accounts are its own, unrelated to the system's accounts (logging
in with the host's passwords can be turned on later; see the User's Guide):

    sudo vmpire-admin add alice

It asks for the password twice. After that, administrators manage
accounts on the **Users** page; `vmpire-admin` can too (`list`,
`add NAME --user [--can-create]`, `passwd NAME`, `level NAME admin|user`,
`can-create NAME yes|no`, `remove NAME`). The last administrator cannot be
removed or made a user. (Run as root, vmpire-admin works
as the `vmpire` user, so the database stays the service's.) Bash completes
vmpire-admin's commands, and in a root shell account and group names too.

### Users and what they can do

- **Administrators** see and manage every VM, the ISO images and the
  accounts.
- **Users** see only the VMs assigned to them. On each VM a user either
  *uses* it (console, start, shut down, reboot, pause, force off) or
  *manages* it (also its hardware and CD, deleting it, and choosing who
  uses it). Assign users on the **Access** tab of a VM's page.
- A user an administrator lets **create VMs** manages the VMs they
  create and may upload ISO images.
- **Groups** (the **Groups** page, or `vmpire-admin group add|remove|join|leave`)
  can be given either role on a VM too; a user's role is the strongest of
  their own and their groups'.

## 3. Start the service

    sudo systemctl enable --now vmpired

On its first start vmpired:

- creates two libvirt storage pools: `vmpire-images` for the VMs' qcow2
  disks (`/var/lib/libvirt/images/vmpire`) and `vmpire-iso` for
  installation ISOs (`/var/lib/libvirt/images/vmpire-iso`);
- makes a self-signed certificate (in `/var/lib/vmpire`) unless you
  give it your own (see below).

Check it with `systemctl status vmpired` and `journalctl -u vmpired`.

## 4. Open the firewall

With firewalld:

    sudo firewall-cmd --reload
    sudo firewall-cmd --permanent --add-service=vmpire
    sudo firewall-cmd --reload

To let people open VMs' desktops through the host (**Open desktop**), also
add the service `vmpire-desktops` (TCP ports 9500-9599).

Then browse to `https://HOST:9443/` and log in. With the self-signed
certificate the browser warns the first time; check the fingerprint
against the one the server shows:

    sudo openssl x509 -in /var/lib/vmpire/vmpire.crt -noout -fingerprint -sha256

## Storage locations

VM disks and templates can be kept on more disks than the one with
`/var/lib/libvirt/images`: in an empty or new folder on any mounted ext4,
XFS or Btrfs disk, which may have other files on it. (For the mount in
`/etc/fstab`, the option `nofail` lets the host start without the disk.)

```
sudo vmpire-admin storage add big /srv/vms
```

The [User's Guide](USERS-GUIDE.md#512-storage-locations) has the rest.

## Settings

`/etc/vmpire/vmpire.conf` lists every setting with its default. After
changing it, `sudo systemctl restart vmpired`.

- **Your own certificate:** set `certificate` and `key` to PEM files the
  `vmpire` user can read.
- **Another port or address:** `port` and `listen`. Ports below 1024
  are not allowed for the service's account.
- **The activity log** (who did what): `log_days`, the days it keeps
  (default 90). Entries also go to the journal (`journalctl -u vmpired`).
- **Monthly reports** by mail: `report_to`, a user on the host such as
  `root` or an address. Needs a mail server on the host, such as Postfix.
- **Ports for desktops:** `desktop_ports` (default `9500-9599`), or `off`.
- **Other storage folders:** `images_dir` and `iso_dir`. They become
  the storage pools the first time vmpired starts with them. QEMU must be
  able to reach them, and with SELinux they need the label for VM images
  (folders under `/var/lib/libvirt/images` have it). An existing pool
  keeps its folder: to move one, remove the pool first
  (`virsh pool-destroy vmpire-iso; virsh pool-undefine vmpire-iso`).

## The guest agent

A running VM's page has a **Guest** part, on its Overview tab, with what the guest itself
reports through the QEMU guest agent: operating system and version,
kernel, host name, time zone, who is logged in, and its network
addresses. VMs that VMpire creates have the agent's channel; install the
agent inside the guest:

- **Linux:** `dnf install qemu-guest-agent` or `apt install
  qemu-guest-agent`, then `systemctl enable --now qemu-guest-agent`
  (most cloud and live images have it already).
- **Windows:** the virtio-win guest tools, which include the agent.

Without the agent, addresses come from the DHCP leases of libvirt's
networks when there are any.

## Ways in

A running VM's page also has **Ways in** there: VMpire looks, from the
host, for Entanglement's web page (port 8443), SSH (22) and Remote
Desktop (3389) at the guest's addresses, and shows **Open desktop** (its
Entanglement page through the host, also for VMs on a NAT network),
the `ssh` command, and a `.rdp` file to download. It looks again every
minute.

- It only tries addresses on the subnet the host itself has on the VM's
  virtual network or bridge (the guest reports its addresses, so it
  cannot make VMpire look at other machines), and never the host's own.
- Guests on user-mode (passt) networking cannot be reached from the host;
  give them a card on a virtual network or bridge for these.
- Open the service in the guest's firewall too.

## Templates

A shut-off VM can be turned into a **template** from its page (*Make a
template*): its disks are copied into the template store
(`/var/lib/libvirt/images/vmpire-templates`, the `vmpire-templates` pool;
setting `templates_dir`) as read-only base images, compacted on the way,
and the VM itself is kept or removed, as
you choose. Administrators can do this with any VM;
users who can create VMs, with VMs they manage. The **Templates** page
lists templates and deletes ones no VM is using (administrators delete
any; others the ones they made).

Every VM made from a template starts as an exact copy of it, so
**generalize the guest before making the template**, or the copies will
share its identity:

- **Windows:** run `C:\Windows\System32\Sysprep\sysprep.exe /generalize
  /oobe /shutdown` inside the VM. It shuts down when done; then make the
  template. Each copy runs Windows' first-start setup.
- **Linux:** shut the VM down; VMpire generalizes the template's copy of
  its disks while making the template (a box in the form, on for Linux
  VMs). It needs `guestfs-tools` on the host, which the package
  recommends, and the helper service below. Without them, clear
  `/etc/machine-id` (empty the file) and remove `/etc/ssh/ssh_host_*`
  inside the VM before shutting it down, or run
  `sudo virt-sysprep -d NAME --operations defaults,-customize` on the host.

The work on disks is done by `vmpire-helper`, a service of its own that
systemd starts when it is needed (`vmpire-helper.socket`, which starts with
`vmpired`) and that ends two minutes after. It runs as root, but the tools
that open the disks run as `vmpire-tools`, an account without rights. What
it does is in `journalctl -u vmpire-helper`.

A template keeps the VM's hardware (CPUs, memory, firmware, TPM, disk and
network card models); each VM made from it gets its own UUID, MAC
addresses, UEFI variables and TPM.

Templates can also be **imported from disk images** (the *Import* tab
on the Templates page), such as the cloud images Linux distributions
publish: uploaded, or downloaded by VMpire on the host (administrators).
The image waits as a hidden file in the ISO folder, so that needs room for
it; the helper service checks it with `qemu-img` and converts it into the
template store. VMs from cloud images are set up by cloud-init. The
package requires `qemu-img` and `curl` for this. The User's Guide explains
it, cloud-init included.

### VMs from templates

On the **New VM** page, *From a template* (or **New VM** on the Templates
page) makes a VM in a moment: each of its disks is a qcow2 overlay on the
template's base image, holding only what the VM changes. The VM's page
says which template it was made from, and **Reset to template** (for
those who manage it, while it is shut off) throws those changes away;
its size, any disks added later, UEFI variables and TPM are kept. A
template cannot be deleted while VMs use it, and a VM made from a
template cannot itself become one.

## Pools

A **pool** (the **Pools** page, administrators only) is a set of numbered
VMs made from one template in one step: a pool named `lab` with 10 VMs
has `lab-01` to `lab-10`. Give users or groups a role on the pool and
they have it on every VM in it (a class gets the group `lab` with *use*,
for example); single pool VMs can still be assigned on their own pages.
The pool's page:

- starts, shuts down or forces off all its VMs, and resets the shut-off
  ones to the template;
- sets its size: growing adds VMs with the lowest free numbers (filling
  gaps), shrinking deletes the highest-numbered ones with their disks
  (they must be shut off);
- deletes the pool with all its VMs and their disks (all shut off).

A template cannot be deleted while a pool uses it.

## VMs that existed before VMpire

VMpire lists and manages every VM libvirt has on the system connection,
including ones created with virt-manager or Cockpit. Disks outside
VMpire's storage are never deleted by VMpire, even when a VM is deleted
with its disks.

## Upgrading and removing

`vmpire-admin update` tells whether a newer package is on GitHub;
`vmpire-admin update --download` downloads the one for this host into the
current folder, checks its SHA-256 checksum, and shows the `dnf` command to
install it with. It installs nothing itself.

Upgrading the package restarts vmpired if it runs. Removing it stops the
service; VMs, their disks and the storage pools stay (they belong to
libvirt). VMpire's
accounts and certificate stay in `/var/lib/vmpire`: delete it, and
`/etc/vmpire`, if you are done with them.

## Troubleshooting

- **"authentication unavailable" or "permission denied" connecting to
  libvirt:** the `vmpire` account must be in the `libvirt` group
  (`id vmpire`). If you added it by hand, restart vmpired.
- **The console says it cannot connect:** the VM must be running. The
  console needs the `novnc` package; vmpired warns in its log when it is
  missing.
- **Creating a Windows 11 VM fails:** it needs UEFI firmware with Secure
  Boot (`edk2-ovmf` or `ovmf`) and `swtpm`.
- **ISO uploads fail:** the ISO folder must belong to the `vmpire` user
  (`ls -ld /var/lib/libvirt/images/vmpire-iso`).
