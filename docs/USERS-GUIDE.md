<p align="center"><img src="../data/logo/vmpire-wordmark-flat.png" alt="VMpire" width="520"></p>

# VMpire User's Guide

Version 0.8.0 · December 2026

VMpire is free software under the GNU General Public License, version 3
or later.

**Contents**

1. [Introduction](#1-introduction)
2. [Installing VMpire](#2-installing-vmpire)
3. [Firewalls and networks](#3-firewalls-and-networks)
4. [Using the web interface](#4-using-the-web-interface)
5. [Administrators](#5-administrators)
6. [Templates, clones and pools](#6-templates-clones-and-pools)
7. [Users who can create VMs](#7-users-who-can-create-vms)
8. [Users who use VMs](#8-users-who-use-vms)
9. [Remote desktops with Entanglement](#9-remote-desktops-with-entanglement)
10. [A VM for each person: classes and labs](#10-a-vm-for-each-person-classes-and-labs)
11. [Troubleshooting](#11-troubleshooting)
12. [How it works](#12-how-it-works)
13. [Release notes](#13-release-notes)
14. [Roadmap](#14-roadmap)

---

## 1. Introduction

VMpire manages **KVM virtual machines** on a Linux server from a web
browser. It is made for two kinds of machines: **server VMs** that
administrators and developers run, and **desktop VMs** that people work in
day to day, such as a classroom's or a team's Linux desktops.

The name puts "VM" and "Empire" together. Its mascot, a penguin wearing
an emperor's laurel wreath, holds the letters KVM: the Linux kernel's
virtual machines are what VMpire rules over.

### 1.1 What VMpire does

- **Creates and runs VMs** from the browser: start, shut down, reboot,
  pause, force off and delete; change their CPUs, memory, disks, CD and
  network cards.
- **Shows each VM's screen in the browser** (the *console*), from the
  moment it is switched on: firmware, installers, and VMs whose network is
  not working.
- **Has its own accounts:** administrators, users who may create VMs, and
  users who only use the VMs given to them. Groups make it easy to give a
  whole class or team the same VMs.
- **Turns a VM into a template** and makes new VMs from it in a moment
  (*clones*), each storing only its own changes. A clone can be changed
  and made into a new template.
- **Imports disk images,** such as the cloud images Linux distributions
  publish, as templates. Their VMs are set up at their first start by
  **cloud-init**: the user to log in as, SSH keys, packages, and a disk
  that grows to the size you choose.
- **Puts VMs on your network:** on a libvirt network, or straight on one
  of the host's bridges, so that they get addresses on your LAN.
- **Makes pools:** numbered sets of VMs from one template (`lab-01`,
  `lab-02`, …) handed out together, for a class or a team.
- **Knows what runs inside a VM** through the QEMU guest agent: its
  operating system, host name, addresses and who is logged in.
- **Finds the ways in:** whether a VM offers an **Entanglement** remote
  desktop, SSH or Windows Remote Desktop, with a link or command for each.

### 1.2 What VMpire is built from

VMpire adds a web interface and permissions to the standard Linux
virtualization stack. Every piece apart from VMpire itself comes from your
distribution:

| Piece | What it does |
|---|---|
| **KVM** | The Linux kernel's virtualization: VMs run at nearly the speed of the hardware. |
| **QEMU** | Runs each VM as a process on the host: its virtual hardware, disks and screen. |
| **libvirt** | Defines, starts and stops VMs and looks after their storage and networks. It is the record of the VMs: other tools such as `virsh`, virt-manager and Cockpit see the same VMs. |
| **OVMF** and **swtpm** | UEFI firmware (with Secure Boot) and a software TPM, which Windows 11 needs. |
| **vmpired** | VMpire's service, written in Rust. It serves the web interface over HTTPS, checks who may do what, and talks to libvirt. |
| **SQLite** | VMpire's own small database, inside vmpired: accounts, groups, roles, templates and pools. |
| **noVNC** | Shows a VM's screen in the browser (the console). |
| **vmpire-admin** | Manages accounts and groups from a shell, and looks for newer versions of VMpire. |
| **QEMU guest agent** | Runs inside a VM and tells VMpire about the guest. Optional. |
| **Entanglement** | A remote desktop for Linux, installed inside desktop VMs. Optional; a separate project. |

### 1.3 How it works, in short

You log in to VMpire's web page on the host (port 9443). VMpire asks
libvirt for the VMs and shows you the ones you may see; when you click a
button, VMpire checks your role on that VM and asks libvirt to do it. The
console comes to your browser through VMpire, so a VM's screen is never
open on the network.

Inside a VM, people work as on any computer: they log in to its desktop
through **Entanglement** (or Remote Desktop for Windows, or SSH), straight
to the VM. VMpire shows them where to connect.

Templates are read-only disk images; a VM made from one gets a small disk
of its own that stores only what it changes. A pool is a set of such VMs.

[Section 12](#12-how-it-works) explains all of this in more depth.

### 1.4 Who does what

VMpire has three kinds of people, and this guide has a section for each:

- **Administrators** ([section 5](#5-administrators)) see and manage every
  VM, the ISO images, the accounts, groups, templates and pools.
- **Users who can create VMs** ([section 7](#7-users-who-can-create-vms)),
  such as developers, make VMs (from ISO images or templates) and manage
  them, decide who else may use them, and make templates from them.
- **Users** ([section 8](#8-users-who-use-vms)), such as students, see
  only the VMs given to them. They start and stop them, open their console
  and connect to their desktops.

On each VM, a user either **uses** it or **manages** it:

| Role | May |
|---|---|
| **uses it** | open the console; start, shut down, reboot, pause, resume and force off the VM |
| **manages it** | all of that, and change its hardware and CD, reset it to its template, delete it, and choose who uses it; make a template from it, if they may create VMs |

Roles can be given to a user or to a **group**; a user's role is the
strongest of their own and their groups'. A role on a **pool** is that
role on every VM in it.

### 1.5 System requirements

**The host** (the computer that runs the VMs and VMpire):

- A 64-bit x86 processor (Intel or AMD) with virtualization turned on in
  its firmware (Intel VT-x or AMD-V). `ls /dev/kvm` should show the
  device.
- Memory for the host (about 2 GiB) plus what the VMs are given. A Linux
  desktop VM is comfortable with 4 GiB, a small server VM with 1 to 2 GiB,
  Windows 11 with 4 to 8 GiB.
- Disk space under `/var/lib/libvirt/images` for VM disks, templates and
  ISO images. Disks are qcow2 files that grow as they are used, and VMs
  made from a template share its image: a pool of 20 desktops needs the
  template's size plus each VM's changes, not 20 full copies.
- About 15 MB for VMpire itself; the package manager installs libvirt,
  QEMU, OVMF, swtpm and noVNC.

**The people using it:** a current web browser (Firefox, Chrome,
Chromium, Edge or Safari). Nothing is installed on their computers. For
remote desktops they use Entanglement's web page or its client (see
[section 9](#9-remote-desktops-with-entanglement)).

### 1.6 Supported systems

| System | Package | Tested |
|---|---|---|
| **Fedora** | `vmpire-0.8.0-1.fc45.x86_64.rpm` | Fedora 45 |
| **Enterprise Linux 10** (RHEL 10, AlmaLinux 10, Rocky Linux 10) | `vmpire-0.8.0-1.el10.x86_64.rpm` | AlmaLinux 10.3 |

Enterprise Linux 10 needs **EPEL** for noVNC. Enterprise Linux 9,
Debian and Ubuntu are not supported as hosts (0.3.0 was the last release
with a `.deb`); all of them are fine inside VMs. The packages are
on the project's releases page:
https://github.com/dowdle/vmpire/releases

---

## 2. Installing VMpire

Install VMpire on the host. All commands run as an administrator of the
host, with `sudo`.

### 2.1 Install the package

**Fedora:**

```
sudo dnf install ./vmpire-0.8.0-1.fc45.x86_64.rpm
```

**Enterprise Linux 10** (turn on EPEL first, for noVNC):

```
sudo dnf install epel-release
sudo dnf install ./vmpire-0.8.0-1.el10.x86_64.rpm
```

The package manager installs libvirt, QEMU, OVMF, swtpm and noVNC with
it. The package creates the `vmpire` account, which the service runs as,
and puts it in the `libvirt` group, which lets it manage VMs.

The commands it installs have man pages: `man vmpire-admin`, `man vmpired`,
`man vmpire-helper`, `man vmpire-login`, `man vmpire-simulate-use`, and `man vmpire.conf` for
the settings.

### 2.2 Make sure libvirt runs

Turn libvirt on:

```
sudo systemctl enable --now virtqemud.socket virtstoraged.socket virtnetworkd.socket
```

libvirt's **default** network (NAT, `192.168.122.0/24`) gives VMs
internet access through the host. Start it, and have it start with the
host:

```
sudo virsh net-start default
sudo virsh net-autostart default
```

(On Fedora and Enterprise Linux it is in the package
`libvirt-daemon-config-network`, which VMpire's package suggests.)

### 2.3 Create the first administrator

VMpire's accounts are its own; they have nothing to do with the host's
Linux accounts. Create the first administrator from a shell:

```
sudo vmpire-admin add alice
```

It asks for the password twice. Later accounts can be made in the web
interface (*Users*), or with `vmpire-admin` ([section 5.9](#59-vmpire-admin-and-tab-completion)).

### 2.4 Start VMpire

```
sudo systemctl enable --now vmpired
```

On its first start, vmpired:

- creates three libvirt storage pools: **vmpire-images** for VM disks
  (`/var/lib/libvirt/images/vmpire`), **vmpire-iso** for installation ISO
  images (`/var/lib/libvirt/images/vmpire-iso`) and **vmpire-templates**
  for templates (`/var/lib/libvirt/images/vmpire-templates`);
- makes a **self-signed certificate** for its web page (in
  `/var/lib/vmpire`), unless you give it your own
  ([section 5.10](#510-settings)).

Check that it runs:

```
systemctl status vmpired
journalctl -u vmpired
```

The log says which libvirt it connected to, how many VMs it found, and
the address it listens on.

### 2.5 Upgrading and removing

Upgrading the package restarts vmpired if it runs; VMs keep running. Its
database is upgraded on the first start.

To see whether a newer package is on the project's releases page, and to
download it into the current folder:

```
vmpire-admin update
vmpire-admin update --download
```

The first only looks. The second picks the package for this host (Fedora or
Enterprise Linux), compares its SHA-256 checksum with the release's, and
shows the `dnf` command that installs it. It installs nothing itself:
upgrade when it suits you, or put the package in your own repository. To
download into another folder, name it after `--download`. Neither needs
root, and VMpire never looks for new versions by itself. The packages are
not signed: the checksum tells that the download is what GitHub has, not who
made it.

A host that gets VMpire from a repository of yours can go on doing so; the
command then tells whether that repository is behind. It says so too when
the installed version is newer than the published one, such as a test build.

Removing the package stops the service. VMs, their disks and the storage
pools stay: they belong to libvirt. VMpire's accounts and certificate
stay in `/var/lib/vmpire`: delete it, and `/etc/vmpire`, if you are done
with them.

---

## 3. Firewalls and networks

### 3.1 Open VMpire's port

VMpire's web interface is on **TCP port 9443** (HTTPS).

The package includes a
firewalld service called `vmpire`. The first reload makes firewalld see
newly installed services:

```
sudo firewall-cmd --reload
sudo firewall-cmd --permanent --add-service=vmpire
sudo firewall-cmd --reload
```

Port 9443 is all that VMpire's pages and the consoles need: the console's
picture comes through VMpire's own connection, and no VNC port is opened.

**Open desktop** ([section 9.3](#93-connecting)) needs more ports, one for
each VM whose desktop is opened, from 9500 to 9599. Open them if people
should reach desktops through the host:

```
sudo firewall-cmd --reload
sudo firewall-cmd --permanent --add-service=vmpire-desktops
sudo firewall-cmd --reload
```

With ufw: `sudo ufw allow 9500:9599/tcp`

### 3.2 How people reach the VMs

The console needs nothing more. Neither does **Open desktop**, which
brings Entanglement's web page to people **through the host**, so it also
works for VMs on the default NAT network. For everything else (the
Entanglement client, SSH, Remote Desktop) people connect **straight to the
VM**, so the VM must be reachable from their computers. That depends on its
network card:

| Network | VMs get | Reachable from |
|---|---|---|
| **libvirt's default network** (NAT) | an address on `192.168.122.0/24`, internet access through the host | the host only; desktops from anywhere the host can be reached, with **Open desktop** |
| **A bridged network** (see below) | an address on your LAN from its DHCP server | the whole LAN |
| **User-mode (passt)** | outgoing access only, with no setup | nowhere, **Open desktop** included: use the console |

So desktop VMs can stay on the default network when people use them in the
browser. Use a **bridged network** when people need the Entanglement
client, SSH or Remote Desktop from their own computers.

### 3.3 A bridged network

A bridge connects VMs to the host's network as if they were plugged into
the same switch. Make it once, as root, on the host. With
NetworkManager (Fedora, Enterprise Linux; the network
card here is `enp3s0`):

```
sudo nmcli connection add type bridge ifname br0 con-name br0 stp no
sudo nmcli connection add type bridge-slave ifname enp3s0 master br0
sudo nmcli connection up br0
```

The host's address moves to `br0` (from DHCP, as before, or set it on
`br0`). Do this from the host's own console, not over SSH: the network
drops for a moment.

That is all: VMpire's network choices now include **Host bridge: br0**.
Pick it for new VMs, or add a card on it to existing ones. (VMpire offers
the host's bridges that have a network card, bond or VLAN in them; not the
private bridges of container engines.) Anyone who may create VMs, or
manages one, can choose it.

If you would rather give the bridge a name of its own, define it as a
libvirt network, here called `lan`:

```
cat > lan.xml <<'EOF'
<network>
  <name>lan</name>
  <forward mode="bridge"/>
  <bridge name="br0"/>
</network>
EOF
sudo virsh net-define lan.xml
sudo virsh net-autostart lan
sudo virsh net-start lan
```

VMpire then offers **Virtual network: lan** in place of the bridge.

### 3.4 Firewalls inside the VMs

A VM's own firewall must allow what people connect to: Entanglement's
web page (8443/tcp), SSH (22/tcp) or Remote Desktop (3389/tcp). For
example, in a Fedora VM with firewalld:

```
sudo firewall-cmd --permanent --add-port=8443/tcp --add-service=ssh
sudo firewall-cmd --reload
```

Entanglement's own guide lists everything its server and clients need.

---

### 3.5 Reaching VMs by name from the host

VMpire shows each VM's address, but the host itself does not know the VMs'
names. libvirt has a module that teaches them to it, for VMs on libvirt's own
networks, such as `default`. It is optional, and VMpire does not need it. On
Fedora and Enterprise Linux 10:

```
sudo dnf install libvirt-nss
sudo authselect enable-feature with-libvirt
```

Then programs on the host find the VMs by name, with nothing to maintain as VMs
come and go:

```
getent hosts kvm-101
ssh root@kvm-101
```

The name is the host name set in the VM or, failing that, the VM's name.
`sudo authselect disable-feature with-libvirt` turns it off again.

- **Only this host** learns the names, not other computers.
- **VMs on a bridge** are not included: their addresses come from your
  network's DHCP server, so your network's DNS has to know them.
- **The address must come from libvirt's DHCP server.** The fixed addresses
  VMpire gives do; one typed in inside the guest does not.
- **`dig` and `host` do not use it,** because they ask DNS servers directly.
  Test with `getent`.
- **If `authselect current` finds no profile,** put `libvirt libvirt_guest`
  after `files` in the `hosts:` line of `/etc/nsswitch.conf` instead.

Without the module, `sudo virsh net-dhcp-leases default` lists the addresses
and names. libvirt's own DNS server also knows the VMs that gave it their name,
as most Linux systems do: `dig +short @192.168.122.1 kvm-101`, with the
address the host has on that network.

## 4. Using the web interface

### 4.1 Logging in

Browse to the host's name or address on port 9443:

**`https://vmhost.example.org:9443/`**

With the self-signed certificate, the browser warns the first time that
the connection is not private. Check the certificate's fingerprint against
the one on the host before accepting it:

```
sudo openssl x509 -in /var/lib/vmpire/vmpire.crt -noout -fingerprint -sha256
```

A certificate browsers trust (from Let's Encrypt or your organization)
avoids the warning: see [section 5.10](#510-settings).

<p align="center"><img src="images/login.png" alt="The login page" width="420"></p>

Enter your VMpire user name and password and click **Log in**. VMpire
remembers the login in this browser until you log out. Administrators
start with the **Dashboard** ([section 5.14](#514-the-dashboard)), others
with their VMs.

After five wrong passwords for a name from one computer, VMpire refuses
that name from there, even with the right password, and says how many
minutes to wait: at most 15. An administrator can end the wait by giving the user a
new password ([section 5.6](#56-users)); restarting vmpired ends all of them.

### 4.2 Around the pages

The bar at the top has the pages you may use, your user name (it opens
**My account**) and **Log out**. The penguin and the name
VMpire go back to the page you started with.

![The VM list, as an administrator sees it](images/vms.png)

- **Virtual machines:** the VMs you may see, with their state and buttons
  to control them. Click a VM's name for its page.
- **Dashboard**, **Pools**, **Templates**, **ISO images**, **Storage**,
  **Users**, **Groups** and **Log**: for
  administrators; users who can create VMs see Templates and ISO images
  too.

The VM list updates itself every few seconds: a VM that someone else
starts turns green without reloading.

The VMs of a pool share one row, which says how many there are and how many
are running, shut off, paused or crashed. Click the row to see them, and
again to close it; **Open all** and **Close all** do it for every pool. Your
browser remembers which pools are open. Who may see only one VM of a pool
has it in the list like any other VM.

**Filter by name** shows only the VMs whose names contain what you type, and
opens their pools meanwhile. Empty it to see all of them again.

### 4.3 Your account

**My account** (click your name) shows your level and whether you can
create VMs, your profile and notes, and changes your password. Changing
it logs you out everywhere else.

![My account](images/account.png)

- **Profile:** **Change the profile** sets your full name, an email
  address and a few words about yourself, and uploads a picture (PNG,
  JPEG or WebP, at most 2 MiB; a square one looks best). The picture also
  shows beside your name at the top of every page. VMpire sends no mail
  to the address: it is there for the administrators to reach you.
- **Notes:** a text you share with VMpire's administrators. Both of you
  can read and change it: ask for something, and find the answer there.
  Below it is who changed it last, and when.
- If someone else saved the notes while you were writing, your save is
  refused rather than overwriting theirs: their text is shown, and yours
  stays below it to copy from. The same goes for any other reason a save
  fails.
- Only you and the administrators see your profile and notes. The
  activity log records that they changed, never what they say.

---

## 5. Administrators

Administrators see every VM on the host, including ones made with
virt-manager, Cockpit or `virsh`, and can do everything.

### 5.1 ISO images

Installation media live on the **ISO images** page. **Upload an ISO**
sends one from your computer (it can take a while for large images); an
administrator can also copy ISO files straight into
`/var/lib/libvirt/images/vmpire-iso` on the host. **Delete** removes one.

![ISO images](images/isos.png)

**Downloading an ISO.** Administrators can have VMpire download an ISO
on the host itself, which is usually much faster than downloading it
through the browser and uploading it again. Both ways are on the **Add
one** tab:

![Adding an ISO image: uploading or downloading it](images/iso-add.png)

- **Download an ISO** takes the ISO's address and, optionally, its
  checksum: the SHA-256 or SHA-512 value, its line from the distribution's
  `SHA256SUMS`, `SHA512SUMS` or `CHECKSUM` file, or that file's own
  `https://` address, which VMpire then reads for the ISO's line. A
  download that does not match is refused. The ISO keeps the address's
  file name.
- The ISO page shows the download's progress while it runs; you can leave
  the page meanwhile. Only a complete ISO image is added to the list.
- **Cancel**, beside the progress, stops the download and removes what was
  downloaded so far.

**Where to get installer ISOs.** This tab of the ISO page lists the
newest x86_64 installers of Fedora (Workstation, KDE Plasma Desktop and
Server), Debian (netinstall), Ubuntu LTS (Desktop and Server), AlmaLinux
and Rocky Linux (DVD and Minimal) and CentOS Stream (DVD and Boot), with
links to each ISO, its checksum file and the distribution's page:

![Where to get installer ISOs](images/iso-images.png)

- **Download** (administrators) downloads one with its checksum file, as
  above. An ISO that is already there says so instead.
- **Check for newer ISOs** (administrators) asks the distributions'
  servers for their newest releases, as **Check for newer images** does
  for cloud images ([section 6.6](#66-templates-from-disk-images)). The
  list is kept in `/var/lib/vmpire/iso-images.json`.
- **Windows 11** is only a link to Microsoft's download page, which makes
  a download link for each visitor: download it there and upload it.
- **VirtIO drivers for Windows** is the ISO of drivers and guest tools a
  Windows VM needs for VirtIO disks and network cards and for guest
  information ([section 5.5](#55-guest-information-and-ways-in)): give it
  to the VM as a second CD, or after installing. Its makers publish no
  checksum for it.
- Users who can create VMs but are not administrators see the list with
  its links, and upload what they download.

### 5.2 Creating a VM

**New VM** on the Virtual machines page opens the form:

<p align="center"><img src="images/new-vm.png" alt="The New VM form, for a Windows 11 VM on the host's bridge" width="560"></p>

- **Name:** letters, digits and `. _ -`.
- **Operating system** picks suitable virtual hardware:
  - **Linux:** virtio disk, network and video (fast, and built into
    Linux).
  - **Windows 11 / Server 2025:** UEFI with Secure Boot and a TPM 2.0,
    always; Hyper-V enlightenments; a SATA disk, an e1000e network card
    and VGA video, which Windows installs without extra drivers.
  - **Windows 10 / older Windows Server:** the same without the TPM
    requirement.
  - **Other:** plain, widely supported hardware.
- **Firmware:** UEFI, UEFI with Secure Boot, or BIOS (legacy).
- **CPUs**, **Memory** and **Disk** (GiB). The disk is a qcow2 file that
  grows as it is used.
- **CPU type:** the processor the VM sees. Only those this host can run
  are offered:
  - **Host model** (recommended): the closest processor QEMU knows, plus
    the host's extra features. As fast as the host's own.
  - **Host passthrough:** the host's exact processor, for software that
    needs it.
  - **Compatible baseline:** `x86-64-v2`, `v3` or `v4` (with AES), which
    hosts with different processors share. Choose the highest all of
    them offer, if the VM will move between them. It lacks the
    processor's newer security features, so prefer the host model
    otherwise.
  - **Specific model:** a named processor, for special cases. Old ones
    may lack what the guest needs: Enterprise Linux 10 needs at least
    `x86-64-v3`, and Enterprise Linux 9 `x86-64-v2`.
- **Network:** one of libvirt's networks (**Virtual network: default**),
  one of the host's bridges (**Host bridge: br0**), user-mode (passt), or
  none. It decides who can reach the VM
  ([section 3.2](#32-how-people-reach-the-vms)); a bridge is never chosen
  for you.
- **Install from:** an ISO image, or none.
- **Add a TPM 2.0** (for other systems that want one) and **Start it
  after creating**.
- **Give memory it has freed back to the host** and **Never share its
  memory with other VMs**: see
  [section 5.16](#516-sharing-memory-between-vms).

**Create VM** makes it and opens its page. Open the console to run the
installer.

The same page has **From a template** at the top once there are
templates ([section 6](#6-templates-clones-and-pools)).

### 5.3 A VM's page

Click a VM's name to open its page:

![A running VM's page, on its Overview tab](images/vm-top.png)

At the top are the VM's state and buttons: **Console**, **Shut down**
(asks the guest to shut down, like a power button), **Reboot**,
**Pause** (freezes it; **Resume** continues), and **Force off** (pulls
the plug; unsaved work in the VM is lost). A shut-off VM has **Start**.
If someone else has the VM's console or desktop open, the buttons that
stop it say so and ask first.

Below them are tabs. Each shows one part of the page, and only those you
may use are there. The page's address keeps the tab, so a link or bookmark
opens it again. Changing tabs keeps what you have typed but not saved.

- **Rename**, beside **Start**, gives a shut-off VM another name (for those
  who manage it). Access, notes, fixed addresses and history stay with it.
  Its disk files keep the old name, and a new VM may take that name. The
  host name inside the guest does not change: that is under **Guest
  settings**. The VMs of a pool are named by their numbers and cannot be
  renamed.
- **Notes:** what the VM is for, and anything worth knowing about it as
  it ages: what was changed or upgraded, and who to ask. Those who manage
  the VM change them; those who use it read them. Below them is who
  changed them last, and when. As with a user's notes
  ([section 4.3](#43-your-account)), a save over someone else's newer one
  is refused and keeps your text. Notes stay through restarts, hardware
  changes and **Reset to template**, and are deleted with the VM.

  ![A VM's notes](images/vm-notes.png)

- **Use:** the CPU, memory, disks and network the VM uses now, and graphs
  of the last hour, day and month; point at a graph for the values at a
  time. Those who manage the VM also see who has it open. The memory is
  what the VM takes from the host, which is often more than its programs
  use at the moment.

  ![What a VM uses: the Use tab](images/vm-use.png)

- **Overview:** **Ways in** and **Guest**, what VMpire learns about the
  running guest
  ([section 5.5](#55-guest-information-and-ways-in)); and the operating
  system type, firmware, machine type, TPM and UUID, and for a clone, the
  template it was made from.
- **Hardware:** the next three.
- **CPUs and memory**, and the **CPU type**
  ([section 5.2](#52-creating-a-vm)), with **Start this VM when the host starts**
  (autostart), and how it shares memory
  ([section 5.16](#516-sharing-memory-between-vms)).
- **Disks and CD:** each disk's file, size and space used. **Grow to**
  makes a disk bigger. While the VM is shut off, **partition and file
  system too** also grows the last partition of a Linux guest and its file system (ext4,
  XFS or Btrfs, also on LVM) to fill it; where something is in the way,
  such as swap space after it, only the disk grows and VMpire says why.
  Without it, everything on the disk stays as it is, and you can grow or
  add partitions inside the guest when you like. In a guest with
  cloud-init, which would fill the disk at the next start, VMpire switches
  that off first ([section 6.7](#67-cloud-init-explained)). While the VM
  runs there is no such choice: shut it down first if cloud-init must not
  grow the file system.
  **Compact**, while the VM is shut off, gives space the guest has freed
  on a disk back to the host. Most guests do that by themselves (TRIM),
  so it is for those that do not. Have a backup of anything important
  before either. Both need `guestfs-tools` on the host.
  **Export disk**, while the VM is shut off, makes a file of a disk to
  download, for another host or program: qcow2 (KVM), VMDK (VMware
  Workstation, VirtualBox; for ESXi, convert it there with
  `vmkfstools -i`) or VHDX (Hyper-V). It holds everything on the disk,
  for a linked clone also what it shares with its template. The VM cannot
  be started until the file is made. The file waits in the ISO folder,
  which needs room for it; only those who manage the VM can download it,
  and it goes after a day, when VMpire restarts, when another disk of the
  VM is exported, or with **Remove**. **Add disk** adds one; **Remove** detaches one. The CD drive takes any
  ISO image (**Insert**, **Eject**). **Boot from** chooses the disk or
  the CD first. While the VM is shut off, **Remove** takes the CD drive
  away once the system is installed (never the ISO image), and **Add CD
  drive** puts one back. With more than one storage location, **Move
  disk** moves a disk to another ([section 5.12](#512-storage-locations)).
- **Network:** the VM's network cards, with **Add** and **Remove**. To
  move a VM to another network, add a card on the new one, then remove
  the old card.
- **Access:** who uses or manages it ([section 5.8](#58-access-to-a-vm)).
- **Activity:** what was done with the VM lately, and by whom, for those
  who manage it ([section 5.13](#513-the-activity-log)).

![The Hardware tab](images/hardware.png)

On a running VM, the CD and adding a virtio disk take effect at once;
CPU and memory changes, and most others, when the VM is next started
(shut down and started: a reboot from inside the guest is not enough).
VMpire's message after each change says which. A network card can be
removed from a running VM too, if its system lets go of it; otherwise the
VM keeps the card until it is next started, and the message says so.

The **Template and delete** tab of a shut-off VM can make a template of it
([section 6.2](#62-making-a-template)) and has **Delete VM**, which can also
delete its disk images (only those in VMpire's storage; disks elsewhere
are never deleted).

### 5.4 The console

**Console** opens the VM's screen in a new browser tab. Click into it to
type; the bar at the top has **Ctrl+Alt+Del**, **Scale to window**,
**Full screen** and **Reconnect**.

![The console of a desktop VM at its login screen](images/console.jpg)

The console works from power-on, so it shows firmware, installers, and
VMs whose network is not working. It is a console, not a remote desktop:
it has no sound and no clipboard, and it shows the VM's own screen (a
desktop VM's login screen). For working in a desktop, use Entanglement
([section 9](#9-remote-desktops-with-entanglement)). Server VMs without a
desktop show their text console:

![A server VM's console](images/console-server.png)

### 5.5 Guest information and Ways in

When the **QEMU guest agent** runs inside a VM, the **Guest** part
of its **Overview** tab shows what the guest itself reports: its operating system and version,
kernel, host name, time zone, who is logged in, and its network
addresses.

![Guest information](images/guest.png)

VMs that VMpire creates have the agent's channel; install the agent in
the guest:

- **Linux:** `sudo dnf install qemu-guest-agent` or `sudo apt install
  qemu-guest-agent`, then `sudo systemctl enable --now qemu-guest-agent`
  (most cloud and live images have it already).
- **Windows:** the virtio-win guest tools, which include the agent.

Without the agent, addresses come from libvirt's DHCP leases when the VM
is on one of libvirt's NAT networks.

**Ways in** looks, from the host, at the guest's addresses for
**Entanglement**'s web page (port 8443), **SSH** (22) and **Remote
Desktop** (3389), and shows **Open desktop** and a direct link for
Entanglement with its version, the `ssh` command, or a `.rdp` file to download. It looks again every minute.

![Ways in: Entanglement and SSH found in a desktop VM](images/ways-in.png)

Entanglement without its web access is found through the guest agent
instead, and shown with the command for its client
([section 9.2](#92-finding-it-in-vmpire)).

VMpire only looks at addresses on the subnet the host itself has on the
VM's network or bridge, and never at the host's own addresses: the guest
reports its addresses itself, and must not be able to make VMpire look
at other machines. Guests on user-mode (passt) networking cannot be
reached from the host at all.

### 5.6 Users

The **Users** page lists the accounts, their groups and VMs, and adds
new ones:

![Users](images/users.png)

- **Add a user:** a user name, a password, the **level** (Administrator
  or User) and, for users, **Can create VMs**.
- **Filter by name, group or VM,** above the list, shows only the users who
  have what you type in their user name, full name, groups or VMs.
- Change a user's level, whether they can create VMs, or set a new
  password (**Set**) in their row. A new password ends that user's
  sessions.
- **Remove** deletes an account, with its profile and notes. The last
  administrator with a VMpire password cannot be removed or made a user.
- **A user's name** opens their profile: their picture, name, email
  address and description, which you can change for them, and the notes
  you share with them ([section 4.3](#43-your-account)). Leave a user a
  note there, such as which VMs are theirs; they answer in the same text.

![A user's profile and notes](images/user-profile.png)

### 5.7 Groups

The **Groups** page makes groups and adds and removes their members.
Give a group a role on a VM or a pool, and every member has it.

![Groups](images/groups.png)

### 5.8 Access to a VM

A VM's **Access** tab lists who uses or manages it, and assigns
users and groups. Here `carol` uses `carol-desktop`:

![Access](images/access.png)

Administrators may give either role. A user who manages a VM may give
others the **uses it** role. A VM that belongs to a pool can still be
assigned on its own page, for one person's desktop, for example.

### 5.9 vmpire-admin and tab completion

`vmpire-admin` manages accounts and groups from a shell on the host. Run
it as root (`sudo`); it works on vmpired's database as the `vmpire`
user, while the service runs.

| Command | Does |
|---|---|
| `vmpire-admin list` | lists the accounts |
| `vmpire-admin add NAME` | adds an administrator (asks for the password) |
| `vmpire-admin add NAME --user [--can-create]` | adds a user (who may create VMs, with `--can-create`) |
| `vmpire-admin passwd NAME` | sets a new password and ends that user's sessions |
| `vmpire-admin level NAME LEVEL` | makes an account an administrator (`admin`) or a user (`user`) |
| `vmpire-admin can-create NAME yes` | lets a user create VMs (`no` stops them) |
| `vmpire-admin remove NAME` | deletes an account |
| `vmpire-admin host-login`, `test-login` | logins with the host's password ([section 10.5](#105-logging-in-with-the-hosts-password)) |
| `vmpire-admin groups` | lists the groups and their members |
| `vmpire-admin group add NAME` | makes a group |
| `vmpire-admin group remove NAME` | deletes a group (its members keep their accounts) |
| `vmpire-admin group join GROUP USER` | puts a user in a group |
| `vmpire-admin group leave GROUP USER` | takes a user out of a group |
| `vmpire-admin storage` | lists the storage locations ([section 5.12](#512-storage-locations)) |
| `vmpire-admin storage add NAME FOLDER` | adds one |
| `vmpire-admin update` | tells whether a newer package of VMpire is out ([section 2.5](#25-upgrading-and-removing)); needs no root |
| `vmpire-admin update --download [FOLDER]` | downloads it, and shows how to install it |

The password is read from the terminal, or from standard input when that
is not a terminal, which allows scripts:

```
printf '%s\n' 'a long password' | sudo vmpire-admin add dave --user
```

`--config FILE` (anywhere on the line) uses another settings file.

**Tab completion.** The package installs bash completion for
`vmpire-admin` (with the `bash-completion` package, which most systems
have). Press **Tab** twice to see what can come next: first the
commands, then, after a command, its choices:

![Tab completion: the commands, then the group commands](images/tab-completion.png)

It completes:

- the commands and `--config` (with file names after it);
- account names after `passwd`, `remove`, `level`, `host-login` and
  `test-login`, and only users
  (not administrators) after `can-create`;
- `admin user` after `level NAME`, and `yes no` after `can-create NAME`
  and `host-login NAME`;
- `--user`, `--can-create` and `--host` after `add NAME`, each once;
- group names after `group remove`, `join` and `leave`; after
  `group join GROUP` the accounts not in that group, and after
  `group leave GROUP` its members;
- `--download` after `update`, and then folders.

Account and group names come from VMpire's database, which only root can
read, so they are completed in a root shell (`sudo -i`). With `sudo
vmpire-admin`, the shell completes as you, and offers the commands and
options only.

### 5.10 Settings

`/etc/vmpire/vmpire.conf` lists every setting with its default. After
changing it, `sudo systemctl restart vmpired`.

- **Your own certificate:** set `certificate` and `key` to PEM files the
  `vmpire` user can read.
- **Another port or address:** `port` and `listen`. Ports below 1024 are
  not allowed for the service's account.
- **Ports for desktops:** `desktop_ports`, the range for **Open desktop**
  (default `9500-9599`), or `off`. Each VM whose desktop is opened keeps a
  port, so the range limits how many VMs can have one. The firewalld
  service `vmpire-desktops` has the default range; for another, open the
  ports yourself.
- **Other storage folders:** `images_dir`, `iso_dir` and `templates_dir`.
  They become the storage pools the first time vmpired starts with them.
  QEMU must be able to reach them, and with SELinux they need the label
  for VM images (folders under `/var/lib/libvirt/images` have it). An
  existing pool keeps its folder: to move one, remove the pool first
  (`virsh pool-destroy vmpire-iso; virsh pool-undefine vmpire-iso`).
  To add a disk for VMs, use a storage location instead
  ([section 5.12](#512-storage-locations)).
- **Logins with the host's passwords:** `host_logins` (off;
  [section 10.5](#105-logging-in-with-the-hosts-password)).
- **People's VMs, on the host:** `my_vms`, `my_vms_user` and `my_vms_text`
  ([section 10.6](#106-my-vms-on-the-host)).
- **The activity log:** `log_days`, the days it keeps (default 90).
- **libvirt:** `libvirt_uri` (default `qemu:///system`).

### 5.11 VMs that existed before VMpire

VMpire lists and manages every VM libvirt has on the system connection,
including ones made with virt-manager or Cockpit. Only administrators
see them until someone is given a role. VMpire never deletes disks
outside its own storage, even when such a VM is deleted with its disks.

### 5.12 Storage locations

VMpire starts with one storage location, **main**: the folder
`/var/lib/libvirt/images/vmpire`, which is often on the host's root file
system. To keep VMs on a disk of their own, add a location.

**Adding one.** A location is an empty or new folder on any mounted ext4,
XFS or Btrfs file system. The disk may have other files on it already:
VMpire uses, and labels, only its own folder.

```
sudo vmpire-admin storage add big /srv/data/vmpire
```

VMpire does not format or mount anything. For a new disk, do that first
(here `/dev/sdb`, whose contents are lost):

```
sudo mkfs.xfs /dev/sdb
sudo mkdir /srv/vms
echo "UUID=$(sudo blkid -s UUID -o value /dev/sdb) /srv/vms xfs nofail 0 0" | sudo tee -a /etc/fstab
sudo systemctl daemon-reload
sudo mount /srv/vms
sudo vmpire-admin storage add big /srv/vms
```

The command makes the folders
`images` and `templates` in it, labels them for SELinux (with `semanage`,
from `policycoreutils-python-utils`), and tells libvirt about them.
Folders under `/home`, `/root`, `/run` and `/tmp` are refused, since
VMpire's service has no access there, and so are folders whose parent
folders other users cannot enter.

**The Storage page** shows each location's free space and what is on it:

![The Storage page](images/storage.png)

- **Make it the default:** new disks go there unless another is chosen.
- **Open to users:** users who create VMs may choose it. A new location
  is for administrators only until then.
- **Rename**, and **Remove** for an empty one. The folder stays on the
  host, and the first location cannot be removed.
- **Disks may grow to** is the total size of the disks there. It may be
  more than the disk has, since qcow2 files start small: watch the free
  space. Administrators see a warning on the Virtual machines page when a
  location is nearly full.

**Choosing one.** With more than one location, the forms for a new VM, a
new disk, a template and a pool ask where to keep it. A VM's disks may be
in different locations, and a clone need not be beside its template. A
pool's later VMs go where its first ones did.

**Moving a disk.** On the VM's page, choose the disk and the location and
click **Move**. The VM may be running: it goes on working, and changes to
the copy when that is complete. Meanwhile its hardware cannot be changed.
If the VM is stopped, the new disk fills up or VMpire is restarted before
the end, the disk stays where it was. A VM with snapshots cannot have its
disks moved.

**Moving a template.** Administrators choose the location on the Templates
page and click **Move**; the page shows the progress. VMs made from the
template (clones) follow it: their disks are changed to use its new file.
All of them must be shut off, without snapshots or a saved state, and they
cannot be started until the move is done. VMpire copies the template,
compares the copy with it, changes the VMs' disks and only then deletes
the old file. If something fails, or VMpire is restarted before the end,
the template stays where it was and VMpire tidies up by itself. Have a
backup first. If VMs use the template, this needs `guestfs-tools` on the
host. Disks outside VMpire's storage that were made from the template by
hand are not seen, and would lose it.

**A missing disk.** VMpire remembers where a location's disk was mounted.
When nothing is mounted there, the location is shown as **missing**,
nothing is written to the empty folder (which would fill the root file
system), and VMs with disks on it do not start. Mount the disk again, and
within half a minute the location is back.

ISO images stay in one folder, `iso_dir`.

### 5.13 The activity log

VMpire records who did what, when, from which address, and whether it
worked. Administrators see it on the **Log** page:

![The activity log](images/log.png)

It has logins, failed logins and logouts; what was done to VMs,
templates, pools, storage and ISO images; consoles and desktops opened
and closed, with how long they were open; changes to accounts, groups and
access; and what was changed with `vmpire-admin`, under the host's name
for that person.

- **Search** by user, kind, dates, and the name of a VM or any words in
  an entry. Searching for a pool's VM, such as `lab-03`, finds what was
  done to the whole pool too.
- **Download CSV** saves everything the search finds, for a spreadsheet.
- A VM's page shows the latest about that VM to those who manage it.
  Only administrators see addresses.

Entries are kept for 90 days (`log_days` in `vmpire.conf`), and stay when
the user or VM they name is deleted. No page changes or deletes them.
Each also goes to the systemd journal, which keeps it by its own rules:

```
journalctl -u vmpired -g 'log:'
journalctl -t vmpire-admin
```

Good to know:

- Passwords are never recorded. A failed login with a name that is no
  account's is shown as *(unknown name)*, since people sometimes type
  their password there.
- Failed logins of one name from one address within ten minutes are one
  entry with a count (× 3). The journal has each of them.
- Only what is done through VMpire is in the log: not VMs started with
  `virsh` or by the host at boot, nor a guest shutting itself down.
- Behind a reverse proxy, the address is the proxy's.

### 5.14 The dashboard

Administrators start here: the host and its VMs at a glance. The page
updates itself.

![The dashboard](images/dashboard.png)

- **Needs attention:** a storage location that is missing or nearly full,
  a host with less than a tenth of its memory free, VMs that crashed.
- **CPU, memory, network, virtual machines:** the host now. *Running VMs
  may take* is the memory given to the running VMs; they can all grow to
  that, so more than the host has is a risk. Below it is whether the host
  merges identical memory, and how much that saves
  ([section 5.16](#516-sharing-memory-between-vms)).
- **Busiest VMs**, **Pools** and **Storage**. A VM's disk files start
  small: *may grow to* is how much the disks in a location take when full.
- **Use of the host**, on the **Graphs** tab: graphs of the last hour, day
  and month.
- **Latest activity**, from the log, on a tab of its own.

![The dashboard's graphs](images/dashboard-graphs.png)

**Current activity**, on the **Who is on** tab, shows who is doing what now:

![Current activity](images/activity.png)

- **Logged in to VMpire**, from where, since when and last active.
  **End login** logs that browser out; consoles and desktops opened with
  the login close within half a minute. (It does not stop the person
  logging in again: for that, change their password or remove the account.)
- **Consoles and desktops open:** who is connected to which VM.
- **Logged in inside VMs:** the guests' own accounts, from guests that
  run the QEMU guest agent.
- **Logged in to the host:** over SSH, at its desktop or a text console.

Good to know:

- The last hour's graphs start again when VMpire does. The day's and
  month's have an average for every five minutes and every two hours.
- The network traffic of VMs with a user-mode (passt) card is not
  counted: libvirt does not tell it.
- People who connect to a VM directly, over SSH or with Entanglement's
  own client, are only seen as users logged in inside it.
- The dashboard shows; it does not send alarms.

### 5.15 Monthly reports

When a month is over, VMpire writes a report of it: the VMs that ran, for
how many hours and what they used; how full the storage got; who logged in
and how often; and the VMs, templates, pools, accounts and access that
were made, changed or deleted. Reports are kept for five years, longer
than the log, under **Monthly reports** on the Log page:

![A monthly report](images/report.png)

**Report on this month so far** makes one at any time; the one made when
the month is over replaces it.

**By mail.** To have them mailed, set in `/etc/vmpire/vmpire.conf`:

```
report_to = root
```

and restart VMpire (`sudo systemctl restart vmpired`). `report_to` is a
user on the host, such as `root`, or one mail address. Other settings:

- `report_log = yes` attaches the month's whole log, as a CSV file.
- `report_from` is the sender, `vmpire@` the host's name unless set.
- `mail_server` is `localhost:25` unless set.

This needs a mail server that takes mail from the host without a password.
Postfix on the host itself does, for the host's own users
(`sudo dnf install postfix`, `sudo systemctl enable --now postfix`); to
reach other addresses, set it up to pass mail on to your provider's or
organization's server. VMpire itself sends without encryption or a
password, so let it talk only to the host or a server on your own network.

**Mail now** on the Monthly reports page tries it at once. A report that
cannot be mailed is tried again every hour for two weeks, and the
dashboard says why it failed.

### 5.16 Sharing memory between VMs

VMs made from one template have much the same in memory. The host's kernel
can find identical pieces and keep them once (*kernel samepage merging*,
KSM). In a test with three idle KDE desktops from one template, about a
third of their memory was identical; desktops in use, and VMs that differ
more, share less.

**Turning it on** is up to the host's administrator, since it has a price:

```
sudo dnf install ksmtuned
sudo systemctl enable --now ksm ksmtuned
```

`ksmtuned` merges only when memory runs short: with its usual settings,
when the running VMs take more than about four fifths of the host's. Until
then the dashboard says that merging *starts when memory runs short*, and
after that how much it saves, with a graph.

- **Worth it** on a host that is short of memory and runs many similar VMs,
  such as a classroom's pool.
- **Not worth it** where there is memory to spare: looking for identical
  memory takes CPU time, and VMs can run a little slower.
- **Do not count on the savings.** They shrink as VMs change what is in
  their memory, when all are updated at once, say. Keep enough free
  memory or swap for that.
- **Not for VMs whose users must not learn anything about each other:**
  a VM can find out whether another one has the same data in memory.

To stop, and undo all merging (the VMs need that memory back at once):

```
sudo systemctl disable --now ksmtuned ksm
echo 2 | sudo tee /sys/kernel/mm/ksm/run
```

**For each VM**, in the New VM form and under **CPUs and memory** on its
page (both take effect when the VM is next started):

- **Never share its memory with other VMs** leaves the VM out of merging:
  for sensitive data.
- **Give memory it has freed back to the host.** Without it, memory a VM
  has used once stays taken until the VM is shut down, even when its
  programs have ended. It is on for new VMs. VMs made before VMpire 0.6.0
  do not have it: tick it on their pages. Linux does this by itself;
  Windows needs the virtio balloon driver. Files the guest keeps in memory
  (its cache) are not freed memory and stay.

VMs made from a template get both choices from the template.

To see what both do on a new host before people use it, simulate some use
([section 5.17](#517-trying-out-a-host-simulated-use)).

### 5.17 Trying out a host: simulated use

`vmpire-simulate-use` stands in for people, to see how a new host and its
pools do before real ones arrive. It is run on the host, and logs in to
every running VM of a pool over SSH. There it opens web pages in Firefox,
makes LibreOffice documents, works with files, computes, keeps some memory
of its own, and pauses in between. Watch the host on the dashboard
meanwhile, and each VM on the pool's page.

For the pool *Lab*, whose VMs have the account *student*:

```
sudo vmpire-simulate-use start Lab --user student
sudo vmpire-simulate-use status Lab --user student
sudo vmpire-simulate-use stop Lab --user student
```

**Tab** completes the commands, the options and the names of running pools
and VMs.

It asks for the account's password once and uses it for all the VMs. Names
of single VMs work in place of the pool's. `status` tells what each VM is
doing, or, after the end, how it went: how many things it did and how many
went wrong.

**The VMs need** Python 3, an SSH server that lets the account log in (not
root), and a network the host can reach: not a user-mode (passt) one.
Firefox and LibreOffice are used where they are installed.

| Option | What it does |
|---|---|
| `--level light` | Longer pauses, less memory. `normal` is the usual; `heavy` hardly pauses and keeps all of the VM's CPUs busy at times. |
| `--minutes 120` | How long; an hour unless set. |
| `--web https://example.org/` | Opens this page in Firefox instead of made-up ones; may be given more than once. |

Good to know:

- It stops by itself when the time is over, and deletes its files, except
  a small log that the next start or `stop` removes.
- There are no windows: nothing shows on the VMs' desktops or consoles,
  and **Who is on it** stays empty.
- Nothing goes to the internet unless `--web` says so.
- It does not check the VMs' SSH host keys, so use it only for VMs on the
  host's own networks.

### 5.18 Distribution icons

A small icon says which Linux distribution, or Windows, a VM runs: next
to its name on its page and in the VM list, and next to templates, ISOs
and the download lists.

How VMpire knows, best first:

1. **The guest says so.** When the guest agent runs, it reports the
   distribution (the `ID` in the guest's `/etc/os-release`). VMpire keeps
   it, so the icon stays while the VM is shut off, and nothing below can
   change it.
2. **What the VM came from:** the template it was made from (which got
   its own from the image it was imported from, or from the VM it was
   made of), or the ISO in its CD drive, by the file's name
   (`Fedora-…`, `debian-…`, `ubuntu-…`, `AlmaLinux-…`, `Rocky-…`,
   `CentOS-…`, `Win…`).
3. **Its operating system type:** a penguin for Linux, a window for
   Windows, until it learns better.

A template's name counts as well: `fedora-45-server` gets Fedora's icon.

#### VMpire's badges, and adding real logos

Most distributions' logos are trademarks that may only be used with
permission, so VMpire ships its own simple badges instead: a colored
square with a letter. Debian's is the exception: Debian's *open use
logo* may be used by anyone, so VMpire shows it.

To see the distributions' own logos, put logo files in
`/etc/vmpire/logos` on the host, named after the distribution:

| File | Distribution |
|---|---|
| `fedora.svg` | Fedora |
| `debian.svg` | Debian |
| `ubuntu.svg` | Ubuntu |
| `almalinux.svg` | AlmaLinux |
| `rocky.svg` | Rocky Linux |
| `centos.svg` | CentOS |
| `rhel.svg` | Red Hat Enterprise Linux |
| `opensuse.svg` | openSUSE |
| `arch.svg` | Arch Linux |
| `mint.svg` | Linux Mint |
| `windows.svg` | Windows |
| `linux.svg` | any other Linux |

```
sudo mkdir -p /etc/vmpire/logos
sudo cp fedora-logo.svg /etc/vmpire/logos/fedora.svg
```

- `.svg`, `.png`, `.webp` and `.jpg` files work; SVG looks sharpest. A
  square logo (just the symbol, without the name) fits best: it is shown
  18 pixels across in lists and 32 on a VM's page. At most 1 MiB.
- No restart is needed. Browsers keep icons for an hour, so a reload with
  the cache cleared (Ctrl+Shift+R) shows a new one at once.
- Remove the file to get VMpire's badge back.
- Getting the logos, and whether you may use them, is up to you: they are
  for showing on your own server. Each distribution's website has its
  logo files, usually on a "brand", "logo" or "press" page, with the
  rules for using them.

---

## 6. Templates, clones and pools

A **template** is a VM turned into read-only disk images, or a disk
image imported from elsewhere, such as a distribution's cloud image
([section 6.6](#66-templates-from-disk-images)). VMs made from it, called
**clones** here, start as exact copies of it, are ready in a moment, and
store only their own changes. A **pool** is a numbered set of clones
handed out together.

### 6.1 Preparing a VM to become a template

Install and set up the VM as every copy should be: updates, software,
Entanglement for desktops ([section 9.1](#91-entanglement-in-a-vm-or-template)),
the guest agent. Every copy must then get an identity of its own (machine
ID, SSH host keys, Windows' security identifier), so the template is
**generalized**:

- **Linux:** VMpire does it while it makes the template
  ([section 6.2](#62-making-a-template)). Just shut the VM down.
- **Windows:** run `C:\Windows\System32\Sysprep\sysprep.exe /generalize
  /oobe /shutdown` inside the VM. It shuts down when it is done. Each copy
  runs Windows' first-start setup.

### 6.2 Making a template

On the shut-off VM's page, type a **Template name** and click one of:

- **Make a template, keep the VM:** the VM stays as it is, with its own
  disks. That takes the disk space of both.
- **Turn the VM into a template:** the VM and its disks go once the
  template is made.

![Making a template from a shut-off VM](images/make-template.png)

**Generalize the template**, on for Linux VMs, clears what the copies must
not share: the machine ID and SSH host keys (each copy makes new ones when
it first starts), logs, command histories, DHCP leases, mail and temporary
files, a Red Hat subscription, and the rest of what `virt-sysprep` removes.
Accounts, passwords and installed software stay. These go too, unless you
tick them under **Keep**:

- **users' .ssh folders:** their keys, and who may log in with a key;
- **network connections** stored by NetworkManager, such as a fixed
  address, which copies should not share;
- **users' cron jobs.**

**If an IP address was typed in inside the VM,** leave **Generalize** ticked
and **network connections** unticked. Otherwise every copy has that same
address: the copies get in each other's way, and never ask for the fixed
addresses VMpire has for them ([section 10.4](#104-fixed-addresses)). In the
place of the connections it removes, VMpire puts a plain one, *DHCP (VMpire)*,
with which each copy asks for its address by DHCP. If a removed connection had
IPv6 turned off, it is off in this one too. It is used only for network cards
that have no other connection.

It is done to the template's copy of the disks, in a few seconds; a VM you
keep stays as it was. It needs the package `guestfs-tools` on the host,
which is normally installed along with VMpire; without it the page says so.
Guests on Btrfs need `btrfs-progs` on the host too (Fedora and AlmaLinux
hosts). It cannot be done for guests on Btrfs on a RHEL host, whose kernel
has no Btrfs, nor for encrypted disks. For those, untick the box, and
before shutting the VM down do it by hand inside it: empty
`/etc/machine-id` and remove `/etc/ssh/ssh_host_*`.

VMpire copies the VM's disks into the template store as read-only base
images (compacting them on the way). The template keeps the VM's
hardware: CPUs and their type, memory, firmware, TPM, disk and network
card models, and whether it has a CD drive.

**Step by step,** for a Linux VM:

1. Set the VM up, then shut it down from inside, or with **Shut down** on
   its page.
2. On its page, type a **Template name**, leave **Generalize the template**
   ticked, and tick what to keep.
3. Click **Make a template, keep the VM**. The page waits while the disks
   are copied, which can take minutes for large ones, and opens the
   Templates page when the template is ready.
4. Make two VMs from it ([section 6.3](#63-vms-from-a-template-clones)) and
   start them.
5. In each, run `cat /etc/machine-id` and
   `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`. Both must differ
   between the two VMs.

If generalizing fails, the page says why, no template is made and the VM is
left as it was. Untick the box to make the template without it. More is in
the host's journal: `sudo journalctl -u vmpire-helper`.

Administrators can do this with any VM; users who can create VMs, with
VMs they manage. The **Templates** page lists the templates, their
hardware and which VMs use them:

![Templates](images/templates.png)

**Delete** removes a template that no VM uses (administrators may delete
any; others the ones they made).

**Notes.** Below a template's name is a short note: what to know when making
VMs from it, such as who can log in. Templates made from an image of VMpire's
list of cloud images have one from the start. **Change the note** (or **Add a
note**) is for those who may delete the template, and takes up to 500
characters. The note is also shown where a template is chosen for a new VM
or pool.

### 6.3 VMs from a template (clones)

**New VM** on the Templates page, or **From a template** on the New VM
page, makes a VM from a template:

![A new VM from a template](images/new-from-template.png)

It is ready in a moment, whatever the template's size: each of its disks
is a small qcow2 file on top of the template's image, holding only what
this VM changes. It gets its own UUID, MAC addresses, UEFI variables and
TPM. Its page says which template it was made from:

![A clone's page, with Reset to template](images/clone-top.png)

**Reset to template** (for those who manage the VM, while it is shut
off) throws away the VM's changes to its template disks and gives it the
template's state again; its size, any disks added later, its UEFI
variables and TPM are kept. That is handy for classrooms, tests and
demonstrations.

A template cannot be deleted while VMs or a pool use it: the button is
greyed out then, and the text below it says what to delete first.

**Rename**, under a template's name, gives it another one (for those who may
delete it). VMs and pools made from it go on as before, also running ones,
and show the new name. The files of its images keep the old name.

**Disk size**, left empty, gives the VM a first disk as large as the
template's. A larger size gives it more room: a guest from a cloud image
grows its file system to fill it at the first start
([section 6.7](#67-cloud-init-explained)); in other guests, grow the
partition and file system yourself, as after **Grow to** on a VM's page
([section 5.3](#53-a-vms-page)).

**Setting up the guest.** Tick **Set up the guest before its first start**
to give a Linux VM what makes it its own, without logging in to it:

| Setting | What it does |
|---|---|
| Host name | The VM's name, unless you type another. Characters that host names cannot have become hyphens: `web_1` becomes `web-1`. The name is also added to the guest's `/etc/hosts` (as `127.0.1.1`) if it is not there, so that the guest can look itself up. Guests with `myhostname` in `/etc/nsswitch.conf`, as Fedora, Debian's cloud images and Enterprise Linux have, do that without such a line, with their real address, and get none. |
| Time zone | Such as `Europe/London`. |
| User in the guest | Whose password and SSH keys are set: `root`, or a user the template has. |
| New password | For that user. VMpire does not keep it. |
| SSH public keys | Added to those the user has, one on a line. |
| Allow SSH logins with a password | Makes the guest's SSH server take passwords (`PasswordAuthentication yes`). Needed for Entanglement with a password in VMs from most cloud images. Not ticked, the SSH server stays as it is. |
| Packages to install | Their names in the guest's distribution. Installed when the VM first starts, over its own network. |
| Script to run | Administrators only. Runs once as root inside the VM at its first start, after the packages; without a `#!` line, with `sh`. It can also write files. |

Leave empty what should stay as the template has it. This takes some
seconds more. If it fails, the form says why and no VM is made.

Packages and the script take a while after the VM has started, and need
systemd in the guest. If the packages cannot be installed, because the VM
has no network yet, it tries again for a few minutes and then at the next
start. To follow it, inside the VM: `journalctl -u vmpire-first-start`.

VMpire keeps these settings, except the password, and applies them again
after **Reset to template**. If a password was set, there is a field for it
beside that button; left empty, the user has the template's password.
VMpire stores the script as you typed it, so do not put passwords in it.

**Guest settings** on a shut-off VM's page shows them and changes them
later. It works for any Linux VM whose disks are in VMpire's storage, also
one not made from a template. Packages already given are not installed
again, and a script runs again only when its text is changed. Taking the
tick from **Allow SSH logins with a password** does not turn them off again
in the guest; delete `/etc/ssh/sshd_config.d/00-vmpire.conf` there. **Forget the
settings** leaves the guest as it is, and a reset then gives the template's
state alone.

![Guest settings on a shut-off VM's page](images/vm-guest-settings.png)

All of this needs `guestfs-tools` on the host, like generalizing, with the
same limits ([section 6.2](#62-making-a-template)). Windows guests are not
set up this way.

### 6.4 Changing a template

A template's images are never changed, because its clones read from them.
To get a changed template, make a new one from a clone:

1. Make a VM from the template ([section 6.3](#63-vms-from-a-template-clones)),
   start it and make the changes.
2. Generalize it again ([section 6.1](#61-preparing-a-vm-to-become-a-template))
   and shut it down.
3. On its page, make a template with a new name. Here `server-update`,
   a clone of `fedora-45-server`, becomes `fedora-45-server-v2`:

![Making a new template from a clone](images/clone-template.png)

VMpire merges the clone's changes with the old template's images into new,
complete images, so the new template does not need the old one. That takes
the disk space of a full template. If you turn the VM itself into the
template, a VM of a pool leaves its pool.

![The Templates page with the old and the new template](images/templates-two.png)

VMs and pools made from the old template stay on it: make new ones from
the new template, and delete the old template when no VM uses it.

### 6.5 Pools

A **pool** (the **Pools** page, administrators only) makes a numbered
set of clones in one step: a pool named `lab` with 3 VMs has `lab-01`,
`lab-02` and `lab-03`.

![Making a pool of 3 VMs](images/pool-new.png)

Choose a name, a template, how many VMs and whether to start them, and
click **Create pool**. The Pools page lists the pools:

![Pools](images/pools.png)

The pool's page controls all its VMs together. Its tabs are **VMs**,
**Use**, **People** (one person for each VM, and Access), **Settings**
(Size, CPUs and memory, Memory sharing, Fixed addresses and CD drive), **Guest settings** and
**Delete**:

![A pool's page, on its VMs tab](images/pool.png)

- **Start all**, **Shut down all**, **Force off all**, and **Reset all to
  template** (the shut-off ones).
- **Use:** what the running VMs use, together and each, and who is on
  them: their consoles and desktops, and users logged in inside them.
- **Size:** growing adds VMs with the lowest free numbers (filling gaps);
  shrinking deletes the highest-numbered ones with their disks (they must
  be shut off).
- **CPUs and memory:** **Apply to all its VMs** gives every VM of the pool
  the same number of CPUs and amount of memory, and those added later too.
  They can be chosen when the pool is made as well; left empty, they are the
  template's. What was set for a single VM on its own page is replaced.
  Running VMs take it at their next full start. The message says how much
  memory they need with all of them running.
- **Memory sharing:** **Give memory they have freed back to the host** and **Never
  share their memory with other VMs**
  ([section 5.16](#516-sharing-memory-between-vms)) for all its VMs at
  once, and for those added later. Running VMs take it at their next full
  start: shut down, then start; a restart from inside is not enough.
- **CD drive:** **No CD drive in its VMs** takes the drive out of the
  shut-off VMs and of those added later (ISO images are kept). Running VMs
  keep theirs: shut them down and click the button again. Unticked, VMs
  added later have the template's drive; one VM gets one back with **Add
  CD drive** on its page.

  ![A pool's settings](images/pool-settings.png)

- **Guest settings:** what each VM's guest is given before its first start
  ([section 6.3](#63-vms-from-a-template-clones)); they can be chosen when
  the pool is made, too. Every VM gets its own name as its host name
  (`lab-01`). A change here is for VMs added from then on, and for the
  others when they are reset. With **Ask for this user's password each
  time**, there is a field for it beside **Reset all to template** and
  under Size. Settings given to one VM on its own page last until it is
  reset.
- **Access:** a role on the pool is that role on each of its VMs. Here
  the group `class` uses every VM in `lab`. Single pool VMs can still be
  assigned on their own pages.
- **Delete pool** deletes the pool with all its VMs and their disks (all
  shut off).
- **Filter by VM or person,** above the VMs, finds a VM by its name, or by the
  user name or full name of the person it belongs to. The buttons for the
  whole pool, such as **Reset all to template**, still act on every VM.

Setting up guests takes some seconds for each VM. The page shows how far it
is; you can leave it meanwhile.

For a class or a lab, a pool can also give each person a VM of their own, at
a fixed address: see [chapter 10](#10-a-vm-for-each-person-classes-and-labs).

### 6.6 Templates from disk images

A template does not have to start as one of your VMs. It can also be made
from a **disk image** with a system already installed:

- a **cloud image**: a small, ready-to-run Linux system that a
  distribution publishes for clouds and VM hosts, with no passwords and no
  users of its own. It sets itself up the first time it starts, with
  **cloud-init** ([section 6.7](#67-cloud-init-explained));
- a **VM's disk from another host**: from virt-manager, VirtualBox,
  VMware or Hyper-V, say.

This skips the installer: a cloud image becomes a template in a minute,
and VMs from it are ready to log in to about half a minute after they
first start.

**Where to get cloud images.** Each distribution has a download page with
its images and a file of checksums. The image to take is the one for
**x86_64** (also called amd64) in **qcow2** format (Ubuntu's `.img` files
are qcow2 too). The **Cloud images** tab of VMpire's **Templates** page lists the newest of
each, and says of each whether it has cloud-init
([images without it](#images-without-cloud-init)):

![Where to get cloud images, on the Templates page](images/cloud-images.png)

- Below each image is what is good to know about it: who can log in, whether
  it has the guest agent, what it does by itself.
- The distribution's name links to its page about cloud images; the
  image's and the checksum file's names link to the files themselves.
- **Use this image** (administrators) opens the **Import** tab with the
  image's address, its checksum file's address and a template name, such
  as `rocky-10-cloud`, filled in, and ticks **It has cloud-init** if the image does. Check the rest and click
  **Import**: VMpire reads the checksum file, downloads the image on the
  host and compares the two.
- **Check for newer images** (administrators) asks each distribution's
  download server for its newest release and build, which takes a few
  seconds, and says what is newer. The list shows when it was last checked.
  Until the first check, it is the list as it was when this version of
  VMpire was made. A server that cannot be reached, or whose pages have
  changed, is named, and its line stays as it was. Only the list changes:
  templates already made stay as they are, and a newer image becomes a
  template only when imported.
- Users who can create VMs but are not administrators see the same list,
  without the buttons: they download the image through their browser and
  upload it.

The list, with the files it had when this version was made:

| Distribution | Image | Checksum file |
|---|---|---|
| [Fedora 45](https://fedoraproject.org/cloud/download) | `Fedora-Cloud-Base-Generic-45-1.4.x86_64.qcow2` | `Fedora-Cloud-45-1.4-x86_64-CHECKSUM` |
| [Debian 13](https://cloud.debian.org/images/cloud/) | `debian-13-generic-amd64.qcow2` (in `trixie/latest/`) | `SHA512SUMS` |
| [Ubuntu 26.04 LTS](https://cloud-images.ubuntu.com/) | `resolute-server-cloudimg-amd64.img` (in `resolute/current/`) | `SHA256SUMS` |
| [AlmaLinux 10](https://almalinux.org/get-almalinux/) | `AlmaLinux-10-GenericCloud-latest.x86_64.qcow2` | `CHECKSUM` |
| [Rocky Linux 10](https://rockylinux.org/download) | `Rocky-10-GenericCloud-Base.latest.x86_64.qcow2` | the image's name followed by `.CHECKSUM` |
| [CentOS Stream 10](https://www.centos.org/download/) | `CentOS-Stream-GenericCloud-10-latest.x86_64.qcow2` | the image's name followed by `.SHA256SUM` |

Images named "latest" keep their name when a new build comes out, so the
same address always gives the newest build. Of Debian's
images, take `generic`. Its `genericcloud` image is smaller, but has a
kernel without graphics, USB and mouse drivers: enough for a server, not
for a desktop ([chapter 11](#11-troubleshooting)).

**Importing one.** Use the **Import** tab of the **Templates**
page (administrators, and users who can create VMs; only administrators
can have VMpire download an image):

![Importing a cloud image](images/import-image.png)

| Field | What to give |
|---|---|
| Template name | Such as `debian-13-cloud`. |
| Operating system | Picks the virtual hardware, as for a new VM ([section 5.2](#52-creating-a-vm)). Choose Windows for a Windows image: it gets SATA disks and an Intel (e1000e) network card, which Windows knows without extra drivers. |
| Firmware | UEFI suits current cloud images; most start with BIOS too. A VM's disk from another host needs the firmware it was installed with (Hyper-V "generation 1" VMs: BIOS; "generation 2": UEFI). |
| CPUs, Memory | What VMs made from it get. They can be changed on each VM later. |
| Disk | The size of the template's disk, at least the image's own. Cloud images have small disks (Fedora's and Debian's are 3 to 5 GiB): give the size VMs should have, such as 20 GiB. It costs no space: a disk takes only what is written to it. |
| Network | What VMs made from it are connected to. It must hand out addresses by DHCP, as libvirt's `default` network does. |
| Keep it in | The storage location, if there are several ([section 5.12](#512-storage-locations)). |
| It has cloud-init | Tick it for images with cloud-init, as most Linux cloud images are: it then sets up their VMs. Untick it for anything else. |
| Download it from | *Administrators:* the image's address. VMpire downloads it on the host itself, which is usually much faster than through your browser. |
| Checksum | Optional, and recommended with a download: the image's SHA-256 or SHA-512 checksum from the same page. You can paste the whole line from the `SHA256SUMS`, `SHA512SUMS` or `CHECKSUM` file, or give the checksum file's address (`https://…`), as **Use this image** does: VMpire then reads it and takes the line for the image's file name. A download that does not match it is refused. |
| Upload it | Or choose the image file on your computer. |

Click **Import**. The Templates tab shows how far it is, while VMpire
downloads (or receives) the image and converts it; you can leave the page
meanwhile. A cloud image of 300 to 600 MiB takes well under a minute on a
fast connection. **Cancel**, beside the progress, stops the import and
removes what was downloaded; if the image is already being converted, that
step ends first. You can cancel your own imports, and administrators
anyone's.

![The Templates page during an import](images/import-progress.png)

When it is done, the template is in the list, marked **cloud image** (as
`debian-13-cloud` and `fedora-45-cloud` in the picture in
[section 6.2](#62-making-a-template)), and the Log page has the import.

**Formats.** VMpire takes qcow2, raw (`.img`, `.raw`), VMDK (VMware and
VirtualBox), VHD and VHDX (Hyper-V), and converts each into a qcow2 image.
Compressed files and archives must be unpacked first, on your computer:

- `.xz`, as Fedora's raw images: `unxz Fedora-Cloud-Base-…raw.xz`;
- `.gz`: `gunzip file.gz`; `.zip`: `unzip file.zip`;
- `.ova` (a VM exported from VirtualBox or VMware) is a tar archive:
  `tar xf vm.ova` gives a `.vmdk` file to import.

VMpire says so when it is given one of these.

**What VMpire checks.** An image from elsewhere is not trusted: it could
have been made to read other files on the host. VMpire's helper service
looks at it with `qemu-img`, as an account without rights, before it is
converted, and refuses:

- formats other than those above;
- an image that is based on another image (a *backing file*), or that
  keeps its data in other files, such as a VMDK split in several files
  (*extents*). Convert those to a single file first, with
  `qemu-img convert -O qcow2 in.vmdk out.qcow2` on your computer;
- encrypted images, and disks larger than 64 TiB;
- an image that does not fit: the download (or upload) waits in the ISO
  folder, and the converted image needs room in the template store.

**VMs from it.** They are made like VMs from any template
([section 6.3](#63-vms-from-a-template-clones)), and pools of them too
([section 6.5](#65-pools)). For a cloud image, **Set up the guest** is
required: give the user to log in as, with a password or an SSH key or
both. The **Disk size** field makes a VM's disk larger than the
template's; cloud-init grows the guest's file system to fill it.

![A VM from a cloud image](images/new-from-cloud.png)

**Images without cloud-init** are used as they are, like a template made
from a VM. Mind that:

- an imported VM's disk is **not generalized**: if several VMs will be
  made from it, generalize it before you export it from the other host
  ([section 6.1](#61-preparing-a-vm-to-become-a-template)), or they share
  its machine ID and SSH host keys. A Windows image must have been
  prepared with sysprep;
- **Set up the guest** works as for other templates: the user must
  already exist in the image;
- an image that has cloud-init, imported with the box unticked, cannot be logged in to and
  often has no network: its cloud-init finds no settings and turns itself
  off. Always tick **It has cloud-init** for those.

#### Images without cloud-init

cloud-init does a good deal by itself, such as growing the file system
whenever the disk is larger. If you would rather have a system that stays
as you set it up, two distributions make an image without it, and the
**Cloud images** tab lists them with **No** under *cloud-init*:

| Image | What it is like |
|---|---|
| [Debian 13](https://cloud.debian.org/images/cloud/) `debian-13-nocloud-amd64.qcow2` | A small Debian with only `root`, and no SSH server or guest agent. Debian says of it that it "does not run cloud-init". It gets its network by DHCP. The partition and file system stay as they are when the disk is larger. |
| [Fedora 45 Server](https://docs.fedoraproject.org/en-US/fedora-server/virtualization/vm-install-diskimg-fedoraserver/) `Fedora-Server-Guest-Generic-45-1.4.x86_64.qcow2` | Fedora Server as its installer would make it, with the SSH server, Cockpit and the guest agent, on LVM. At the first start it asks on the console for a user and password. The last **partition** grows at every start to fill the disk, by `systemd-repart`, but the logical volume and file system do not. Growing a shut-off VM's disk without **partition and file system too** stops that. |

The other distributions in the list make none that we know of (December
2026): the cloud images of Ubuntu (the minimal ones too), Rocky Linux and
CentOS Stream have cloud-init, as AlmaLinux's GenericCloud does. AlmaLinux's
OpenNebula image has OpenNebula's `one-context` instead, which does the same
kind of work. For these, install one VM from an ISO image
([section 5.2](#52-creating-a-vm)) and make a template from it
([section 6.2](#62-making-a-template)): it has no cloud-init either.

**Using one.** Import it, and make a VM from the template. Then:

- **Debian:** tick **Set up the guest**, and give `root` a new password. For
  SSH, add `openssh-server` under **Packages to install**, and an SSH key
  for `root`: Debian's SSH server refuses root's password. Without a
  password for `root`, Debian asks its setup questions on the console at the
  first start.
- **Fedora Server:** start it, open the console, and answer the questions
  (choose the time zone, create a user, then `c` to continue). The
  questions come in every VM made from this template, also with **Set up the
  guest**; the host name given there stays, but the time zone becomes the
  one chosen in the questions (New York, if left alone).

To have copies that ask nothing, set one VM up as you like it, with your
user and software, and **turn it into a template**, generalized
([section 6.2](#62-making-a-template)). VMs from that one start ready to
use, with a new machine ID and SSH host keys, and **Set up the guest**
can give each its host name and password.

### 6.7 cloud-init, explained

VMpire has a short version of this section, with what differs in VMs with
and without cloud-init: **About cloud-init**, linked from the Templates page
and the forms.

**cloud-init** is a program in nearly every Linux cloud image. It runs
early each time the system starts. The **first** time a system starts as a
new VM (cloud-init calls it a new *instance*), it reads settings from a
*data source* and sets the system up:

- it makes the users, with their passwords and SSH keys, and gives them
  `sudo`;
- it grows the disk's partition and file system to fill the disk, however
  large the VM's disk is (this it does at every start, so a disk made
  larger later with **Grow to** is used after the next start too, unless
  you grew it without **partition and file system too**: VMpire then
  switches this off, with the files
  `/etc/cloud/cloud.cfg.d/91-vmpire-no-grow.cfg` and
  `/etc/growroot-disabled` in the guest, until you grow a disk with it. In
  guests where `systemd-repart` grows the partition, it puts the files in
  `/etc/repart.d` aside too);
- it makes new SSH host keys, so that no two VMs share them;
- it configures the network (DHCP on the first network card);
- it installs packages and runs commands.

At later starts it does almost nothing: what it set up stays as it is,
and changes you make inside the VM are not undone.

**Where the settings come from.** In a public cloud, cloud-init asks the
cloud's metadata service over the network. A VMpire host has none, so
VMpire uses cloud-init's **NoCloud** data source, which reads two files
from the VM's own disk, in `/var/lib/cloud/seed/nocloud/`:

- **meta-data**: which instance this is, and its host name;
- **user-data**: what to set up, as a `#cloud-config` document (YAML).

VMpire's helper service writes both into the new VM's own disk before
the VM first starts, from what was given in **Set up the guest**. They are
never written into the template, which all its VMs share. When the image
is imported, VMpire writes one more file into the template,
`/etc/cloud/cloud.cfg.d/90-vmpire.cfg`, which tells cloud-init to look
there and nowhere else (Fedora's cloud-init, for one, would otherwise find
no data source it knows and turn itself off):

```
# Written by VMpire when this image was imported as a template.
# cloud-init reads this VM's settings from the files VMpire puts in
# /var/lib/cloud/seed/nocloud (the NoCloud data source), and looks
# nowhere else: there is no cloud here to ask.
datasource_list: [ NoCloud, None ]

# VMpire sets the host name itself (here, not in user-data: cloud-init
# sets it early, before it has read user-data).
preserve_hostname: true
```

**An example.** The VM `web-02` in the picture above, made from
`debian-13-cloud`, got this **meta-data**:

```
instance-id: "fb1060bb-8992-40ba-b4bc-6823d51cf296"
local-hostname: "web-02"
```

The *instance ID* is the VM's UUID. It is how cloud-init tells a new VM
from one that has started before. And this **user-data**:

```
#cloud-config
# Written by VMpire when this VM was made (or reset). cloud-init reads it
# once, the first time the VM starts. See "cloud-init" in VMpire's
# User's Guide; what cloud-init did is in /var/log/cloud-init.log and
# /var/log/cloud-init-output.log.

# VMpire sets the host name itself.
preserve_hostname: true

# The user to log in as. The image's usual user (such as fedora or debian)
# is not made.
users:
  - name: "ann"
    shell: /bin/bash
    # sudo asks for the user's password
    sudo: "ALL=(ALL) ALL"
    lock_passwd: false
    hashed_passwd: "$6$LjPVKMhC5yME7Crz$QRaqMScLJ65A43wJRYnX0ewSt…"
    ssh_authorized_keys:
      - "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKObRWvY5PP7gVk5… ann@laptop"

# Installed at the first start, from the network.
packages:
  - "nginx"
```

**What each setting becomes** for a VM from a cloud image:

| Setting | What happens |
|---|---|
| Host name | VMpire writes it into the guest, as for any Linux VM, and into meta-data; cloud-init is told to leave the host name alone. |
| Time zone | VMpire writes it into the guest, as for any Linux VM. |
| User in the guest | Made by cloud-init, with a home folder, `bash` and `sudo`. It cannot be `root`: cloud images do not let root log in. The image's usual user (`fedora`, `debian`, `ubuntu`, `almalinux`, …) is not made. |
| New password | Only its SHA-512 hash goes into user-data (`hashed_passwd`), as `/etc/shadow` keeps it: the VM never gets the password itself, and VMpire does not keep it. `sudo` asks for it. Without a password, the user's password is locked: they log in with an SSH key only, and `sudo` asks for no password. |
| SSH public keys | Put in the user's `~/.ssh/authorized_keys`. |
| Allow SSH logins with a password | `ssh_pwauth: true` in user-data: cloud-init makes the SSH server take passwords. |
| Packages to install | Installed by cloud-init at the first start, over the VM's own network. |
| Script to run | Written to `/var/lib/vmpire/script` and run once as root (`runcmd`), at the end of the first start, after the packages. |

**SSH and passwords.** Whether the SSH server takes passwords is the
image's choice, and most cloud images take only keys (Debian's has
`PasswordAuthentication no`). The password works on the console, in a
desktop session and for `sudo`. To log in over SSH, give an SSH key, or
tick **Allow SSH logins with a password**.

**Entanglement logs in over SSH**, so with a password it works only when
that is ticked. For a VM that was made without it: shut it off, tick it
under **Guest settings** on the VM's page, save, and start the VM. Or, inside
the VM:

```
echo 'PasswordAuthentication yes' | sudo tee /etc/ssh/sshd_config.d/00-passwords.conf
sudo systemctl restart sshd        # Debian and Ubuntu: ssh
```

Where an SSH server takes passwords, anyone who can reach it can try to
guess them: use good ones, above all on a bridged network.

**Following it in the VM.** The first start takes a little longer than
later ones, and installing packages takes minutes more. Log in on the
console, or over SSH as soon as the VM has an address, and:

- `cloud-init status --wait` waits until cloud-init is done, then says
  `status: done`. With `--long` it says more, and lists warnings and
  errors (`extended_status: degraded done` means there were warnings);
- `/var/log/cloud-init-output.log` has the output of the packages and
  the script; `/var/log/cloud-init.log` has every step in detail;
- `sudo cat /var/lib/cloud/seed/nocloud/user-data` shows what VMpire gave
  it. Only root may read it, because of the password hash;
- `cloud-id` says `nocloud`.

**Reset and later changes.**

- **Reset to template** gives the VM a fresh disk, and VMpire writes
  meta-data and user-data again: cloud-init sets the VM up from scratch at
  its next start, with the settings VMpire kept. Passwords are not kept:
  type it again in the field beside **Reset to template**, or the user
  gets none (and then needs an SSH key). A VM with neither is not reset.
- **Guest settings** on a shut-off VM's page change it later, as for any
  Linux VM ([section 6.3](#63-vms-from-a-template-clones)): cloud-init
  has already done its work, so VMpire writes the changes into the guest
  itself, and the user must exist (the one cloud-init made). A new host
  name goes into meta-data too.
- Editing user-data inside the VM changes nothing: cloud-init read it at
  the first start. (`sudo cloud-init clean --reboot` makes it start over
  as a new instance, for those who know what they are doing.)

**Turning it off.** Once a VM has started and you can log in, it needs
cloud-init no more. Inside the VM:

```
sudo touch /etc/cloud/cloud-init.disabled /etc/growroot-disabled
```

It then stays off from the next start on; the network keeps its settings.
The second file is for Debian's and Ubuntu's images, where a script of its own
also grows the partition. Delete both to turn it on again. **Reset to
template** starts over, with cloud-init on.

To learn more about cloud-init, its documentation is at
`docs.cloud-init.io`.

---

## 7. Users who can create VMs

A user an administrator has allowed to **create VMs** (*Can create VMs*
on the Users page, or `vmpire-admin can-create NAME yes`) gets the **New
VM** button and the **Templates** and **ISO images** pages. Here `bob`,
a developer, has made `web-01` from a template:

![bob's VMs](images/bob-vms.png)

Such a user:

- **creates VMs**, from ISO images or templates
  ([section 5.2](#52-creating-a-vm) and [section 6.3](#63-vms-from-a-template-clones)),
  and **manages** each VM they create;
- **uploads ISO images**;
- changes the hardware of the VMs they manage, resets them to their
  template and deletes them;
- gives other users or groups the role **uses it** on the VMs they
  manage (on the Access tab);
- **makes templates** from the VMs they manage, clones included, and
  deletes the templates they made;
- **imports disk images** as templates, by uploading them
  ([section 6.6](#66-templates-from-disk-images));
- puts their VMs on any network VMpire offers, the host's bridges (and so
  your LAN) included.

They see only their own VMs and those assigned to them; not other
people's VMs, the accounts, or pools.

---

## 8. Users who use VMs

Most people only **use** VMs: the ones an administrator (or a VM's
manager) has given them, directly, through a group or through a pool.
After logging in, carol sees her desktop VM and the class's pool VMs, and
nothing else:

![carol's VMs](images/carol-vms.png)

### 8.1 Starting and stopping

The buttons on each row, and on the VM's page, **Start**, **Shut down**,
**Reboot**, **Pause** and **Force off** the VM. Use **Shut down** when
you can: it asks the system inside to shut down cleanly. **Force off**
is for a VM that does not respond.

### 8.2 The VM's page

A user sees the VM's ways in and guest information (**Overview**), what it
uses (**Use**), its hardware and its notes, without the controls for
changing them. The notes are where those who manage the VM say what it is
for.

![A VM's page, for a user who uses it](images/carol-vm.png)

### 8.3 Connecting

- **The console** (**Console**): the VM's screen in the browser, always
  available while it runs ([section 5.4](#54-the-console)). Good for
  starting up and for problems; not for daily work.
- **Entanglement:** **Open desktop** under **Ways in** opens the VM's
  Entanglement web page through the host; log in with your account **on the VM** and your
  desktop opens in the browser ([section 9](#9-remote-desktops-with-entanglement)).
  With the Entanglement client, connect to the VM's own address, if your
  computer can reach it. When Ways in
  shows a command instead of a link, such as `entanglement
  192.168.122.142`, only the client can be used.
- **SSH:** the command under Ways in, such as `ssh 192.168.122.142`.
- **Remote Desktop** (Windows VMs): download the `.rdp` file under Ways
  in and open it with a Remote Desktop client.

Your VMpire password and your account inside the VM are separate, unless
your administrator set them up to match.

---

## 9. Remote desktops with Entanglement

**Entanglement** is a remote desktop for Linux, a separate free software
project by the same authors: each person gets their own GNOME or KDE
Plasma desktop on a Linux computer, from its client or a web browser, with
sound, copy and paste, shared folders and resizing. Installed in desktop
VMs, it is how people work in them; VMpire finds it and links to it.

### 9.1 Entanglement in a VM or template

Inside the VM (a Linux desktop VM with GNOME or KDE Plasma, Fedora,
Enterprise Linux or Debian), install the Entanglement server and,
optionally, its web access, and start the SSH server, which Entanglement
uses for logins:

```
sudo dnf install ./entanglement-server-0.2.1-1.fc45.x86_64.rpm \
                 ./entanglement-web-0.2.1-1.fc45.x86_64.rpm
sudo systemctl enable --now sshd entanglement-web
```

Open its ports in the VM's firewall ([section 3.4](#34-firewalls-inside-the-vms))
and install the guest agent ([section 5.5](#55-guest-information-and-ways-in)).
Entanglement's User's Guide has the details for each system.

In a VM from a **cloud image**, the SSH server usually takes only keys, and
Entanglement then refuses every password. Tick **Allow SSH logins with a
password** when making the VM, or later under its **Guest settings**
([section 6.7](#67-cloud-init-explained)).

Do this in a template's VM before making the template, and every VM made
from it has Entanglement.

### 9.2 Finding it in VMpire

While the VM runs, **Ways in** on its Overview tab shows **Entanglement** with
the address of its web page and its version (VMpire asks Entanglement's
web service for its `/about.json`). Older Entanglement versions show
without a version.

![Ways in shows Entanglement 0.2.1](images/ways-in.png)

Web access (`entanglement-web`) is optional. Without it, nothing on the
network shows that Entanglement is there, because its client connects over
SSH; VMpire then asks the VM's guest agent whether the Entanglement server
is installed, and shows the command for the client, without
a version:

![Ways in with the command for the Entanglement client](images/ways-in-client.png)

This needs the guest agent and a running SSH server in the VM. If only SSH
is missing, Ways in says so.

### 9.3 Connecting

Click **Open desktop**. Entanglement's page opens in a new tab, through the
host; log in with an account **on the VM**:

<p align="center"><img src="images/entanglement-login.jpg" alt="Entanglement's login page in the VM" width="300"></p>

Your desktop opens in the browser tab and follows the size of the window:

![carol's GNOME desktop in carol-desktop, through Entanglement](images/entanglement-session.jpg)

The session keeps running when you close the tab, and the Entanglement
client (`entanglement USER@ADDRESS`) connects to the same session at the
VM's address. Entanglement's User's Guide explains its client, menu, sound,
clipboard and shared folders.

**Open desktop** works from anywhere VMpire itself does, whatever network
the VM is on (except user-mode networking). Each VM has a port of its own
on the host, such as `https://vmhost.example.org:9500/`, which it keeps, so
the address can be bookmarked. It only works while you are logged in to
VMpire in the same browser and have a role on the VM; when you log out or
lose the role, an open desktop closes within half a minute, and its
session goes on in the VM. With VMpire's self-signed certificate, the
browser may warn once for each port. The VM needs Entanglement's web access
(`entanglement-web`).

The **direct** link beside it goes straight to the VM, and so does the
Entanglement client. They work only where the VM can be reached: anywhere
on the LAN for a VM on a bridged network, only on the host itself for one
on the default NAT network ([section 3.2](#32-how-people-reach-the-vms)).

### 9.4 Windows VMs

Entanglement is for Linux. Windows VMs use the console and Windows' own
**Remote Desktop**: turn it on in the VM (*Settings → System → Remote
Desktop*; Windows Pro, Enterprise or Server), and **Ways in** offers an
`.rdp` file.

---

## 10. A VM for each person: classes and labs

This chapter is for hosts where many people each get a VM of their own, such
as a course in which every student runs a server. **You can skip it
otherwise:** everything in it is optional, and nothing changes until you turn
it on.

### 10.1 A course server, from start to end

Students log in to the host with SSH, with their directory account, and go on
to their own VM from there. They can also open VMpire, with the same
password, to start their VM or use its console.

1. Make a VM with what the course needs and make it a template
   ([chapter 6](#6-templates-clones-and-pools)).
2. Let people log in to VMpire with the host's password
   ([section 10.5](#105-logging-in-with-the-hosts-password)), and try it with
   `vmpire-admin test-login`.
3. Make a pool, for example `kvm`, with a VM for each student:
   - **First number** 101 and **Fixed address of the first VM**
     `192.168.122.101`, so that `kvm-101` is always at `.101`
     ([section 10.4](#104-fixed-addresses));
   - **Each VM belongs to one person**
     ([section 10.2](#102-a-pool-with-one-person-for-each-vm));
   - for `root` logins over SSH, **Set up the guests** with **Allow SSH
     logins with a password**. Leave the VMs shut off.
4. Upload the list of students, with a starting password for each VM
   ([section 10.3](#103-people-from-a-list)).
5. Students log in to the host, where `my-vms` shows them the command for
   their VM ([section 10.6](#106-my-vms-on-the-host)), such as
   `ssh root@192.168.122.101`. In the VM they change the starting password.
6. A student's VM is broken: an administrator resets it, or the student
   repairs it on its console. Students cannot reset it themselves.
7. After the course, click **Take back all** and upload the next list, or
   delete the pool. Make a new pool if the template has changed.

### 10.2 A pool with one person for each VM

Tick **Each VM belongs to one person** when making a pool, or later on its
page. A role of **use the VMs** on
the pool has no effect. Instead, each person is assigned one VM of the pool:
they open its console and desktop and start, stop, reboot and pause it, and
do not see the others. They cannot reset it, change its hardware or delete
it: that is for administrators, and for those with the role **manage the
VMs** on the pool.

- **Assign** gives a user the next free VM, or the one you choose. For a
  group, every member who has none yet gets the next free one; if there are
  too few, nobody gets any. Add VMs under **Size** first. People who join
  the group later get theirs when you click it again.
- **Take back** ends it: an open console or desktop closes within half a
  minute. Tick **Reset it to the template** to remove what they changed
  (the VM must be shut off; disks added to it later are not reset). Accounts
  inside the VM are separate: without a reset, they still work.
- **Take back all**, when a class is over, does that for everyone at once.
  To give the VMs to the next class, upload its list
  ([section 10.3](#103-people-from-a-list)) with a password for each
  person: that resets the VMs it gives out, so there is no need to reset
  them here too. Without a new list, tick **Reset them to the
  template**; that also resets VMs that somebody had earlier.
- The list shows whose each VM is. When somebody's VM is taken back, or
  their VMpire account removed, without a reset, it says who had it: their
  files are still there. Such a VM is never the next free one until it is
  reset; you can still choose it by name.
- Shrinking the pool stops at VMs that belong to someone. Take them back
  first. **Reset all to template** resets everyone's, after a warning.

VMpire cannot tell who used a pool's VMs before you ticked this: reset them
first if others did. Unticking it brings back the pool's own roles for all
its VMs.

### 10.3 People from a list

**People from a list…** on the pool's page gives VMs to many people at once,
each with a starting password of their own, from a CSV file (any spreadsheet
saves one):

```
username,password
a12b345,01234567
```

**One line is one person, and each person gets one VM of the pool.** The first
line names the columns, and those decide what people get. There are two kinds
of list:

| | People get root | People get a user of their own |
|---|---|---|
| For | classes in system administration: each person looks after a whole system, and makes users as part of the work | people who only use the system: programming, databases, desktops |
| Columns | `username,password` | `username,user_password,sudo` |
| In the VM | the password is for `root`, or for another user of the template that the pool's **Guest settings** name | a user with the person's name is made, with that password |
| `sudo` | | `yes`: they can also do what root can. `no`, or left out: they cannot |
| Template | any Linux; with cloud-init, the pool must name the user, not `root` | Linux without cloud-init; for `sudo`, with sudo installed and its usual rule for the group `wheel` or `sudo` |
| Sample | `sample-people.csv` | `sample-people-users.csv` |

With both `password` and `user_password`, each person has root's password and
a user of their own. A list with only `user_password` leaves root as it is in
the template: make sure that people do not know that password.

Only `username` is needed. Columns you can add to either kind:

- `full_name` and `email`: for the person's profile in VMpire. The name is
  also given to their own user in the VM. VMpire sends nothing to the
  address.
- `vm_number`: who gets which VM, such as 101 for `kvm-101`. Without it, or
  where it is empty, people get the pool's free VMs in the order of the list,
  the lowest number first.

Columns with other names are left out. The user made in a VM is named as the
account in VMpire, in lower case and without a directory's `@domain`. The
name must be one that Linux takes: starting with a letter, and not one the
system uses itself, such as `bin`. The user is made once: a reset removes it
with all else, for the next class.

The samples to try, or to start your own from, are in
`/usr/share/doc/vmpire/`, with the passwords `password01`, `password02` and so
on. They are for testing only, as anyone can guess those. The first has 20
people and the second 5. They have no VM numbers or addresses, as the pool has
them: with **First number** 101 and a **Fixed address of the first VM** that
ends in 101, `user1` gets the VM 101 at the address that ends in 101.

1. Make the pool with enough VMs, and leave them shut off. If the
   list's `password` is not for `root`, name the user it is for in the pool's
   **Guest settings**. (Putting them
   in turns on **Set up the guests** and **Ask for this user's password each
   time** there, so a later reset by hand asks for a password.)
2. Choose the file and click **Show what would be done**. This changes
   nothing. It shows who gets which VM and which accounts are made, and
   points out mistakes, such as a name twice, a VM that is taken, or a
   password shorter than the rest: spreadsheets drop leading zeros, so
   format that column as text.
3. Click **Do this**. The accounts are made and the VMs given out at once.
   Putting the passwords in takes some seconds for each VM, and goes on if
   you leave the page.

Good to know:

- **There are two passwords.** The one in the list is for the user inside
  the VM. It does not open VMpire's own web pages. For those, choose what
  accounts without a password get: the password people have on the host
  ([section 10.5](#105-logging-in-with-the-hosts-password)), a random one
  that is shown to you once, or nothing until you set one on the Users page.
- **A password is put in by resetting the VM to its template.** Normally
  that is done only for people who get a VM by this list. **For everyone in
  it** also resets VMs that people have already, and their work is lost: for
  that, use a list of only those who need it.
- **A newer list** gives VMs to the new people and leaves the others as they
  are. It shows who has a VM but is not in the list, and removes nobody.
- **Both kinds on one pool:** put both passwords in one list. A second list
  with new names is for more people, who need free VMs of their own; it cannot
  add users to VMs that belong to someone. Make those inside the VM
  (`useradd` and `passwd`). To give people who have a VM a user as well, list
  them under the same names with **both** passwords and choose **for everyone
  in it**: that resets their VMs, and without `password` root has the
  template's password again.
- VMpire does not keep the starting passwords. Keep the file somewhere safe,
  or delete it. Numbers such as a student ID are easy to guess: have people
  change the password when they first log in (`passwd`).
- For logging in with SSH, tick **Allow SSH logins with a password** too. To
  log in as `root`, the template's SSH server must also allow that
  (`PermitRootLogin yes`); most do not by themselves.

### 10.4 Fixed addresses

On libvirt's default network, a VM gets any free address, and may get
another one later. Administrators can give it one that stays the same, for
VMs that people reach by address from the host:

- **One VM:** type the address under **Network** on its page and click
  **Set**. Empty makes it automatic again.
- **A pool:** give the first VM's number and address when making it. A
  pool `kvm` with the **First number** 101 and the address `192.168.122.101`
  has `kvm-101` at `.101`, `kvm-102` at `.102` and so on. **Fixed
  addresses** on the pool's page changes them later, for all its VMs.

VMpire reserves the address in libvirt's DHCP server, so there is nothing to
set in the guest: it must use DHCP, as most do. A template with an address
typed in inside it does not ([section 6.2](#62-making-a-template)). The address stays through
**Reset to template** and goes when the VM is deleted. Other VMs are not
interrupted.

Good to know:

- A running guest takes a new address when it next asks for one, at the
  latest at its next start.
- When a pool's addresses are moved, a VM whose new address another VM of
  the pool still has gets a different one until that one has moved too.
  Shutting all of them down, waiting an hour and starting them avoids it.
- VMpire refuses an address that is not on the network, is another VM's, or
  is in use. The DHCP server keeps an address for up to an hour after its
  VM is shut off. VMs of a new pool take over those of VMs deleted
  before it without waiting.
- It works on libvirt's own networks only. On a bridged network, the LAN's
  DHCP server gives out the addresses: reserve them there, by the card's
  MAC address.
- It does not stop someone who is root in a VM from setting another
  address there by hand.

### 10.5 Logging in with the host's password

People can log in to VMpire with the name and password they have on the host
itself, whatever they come from: Active Directory or FreeIPA (a host joined
with `realm join`), LDAP, or the host's own users. VMpire asks the host's
login system (PAM), as SSH does. It never keeps these passwords.

**Not yet tested with Microsoft's Active Directory.** It was tried with a
Samba Active Directory domain and with the host's own users. If your domain
is Microsoft's, test it as below before you rely on it.

**Turn it on** in `/etc/vmpire/vmpire.conf`, then
`sudo systemctl restart vmpired`:

```
host_logins = sshd
```

This uses the rules of the host's SSH server: whoever may log in to the host
with a password there can log in here, **if they also have a VMpire account
that is set to it**. Nobody else can, and VMpire makes no accounts by itself.
`host_logins = yes` uses rules of VMpire's own instead, in
`/etc/pam.d/vmpire`. On a host joined to Active Directory, SSSD refuses
services it does not know, so those also need this line in the domain's part
of `/etc/sssd/sssd.conf`, and a restart of `sssd`:

```
ad_gpo_map_remote_interactive = +vmpire
```

**Try it** before anyone needs it, with any account of the host. This
changes nothing, and says what is wrong if it does not work:

```
sudo vmpire-admin test-login a12b345@student.example.org
```

**Accounts.** The name in VMpire must be the one `whoami` shows on the host.
After `realm join`, that is usually the long form, with the domain. At the
login page, the part before the `@` is enough, unless two accounts share it.

- **From a list:** choose **the password they have on the host**
  ([section 10.3](#103-people-from-a-list)).
- **One at a time:** tick **Logs in with the host's password** when adding a
  user, or click **Use the host's** in their row of the Users page.
  **Change** there goes back to a VMpire password. They keep their VMs either
  way. On the host: `vmpire-admin add NAME --user --host`, and
  `vmpire-admin host-login NAME yes` (or `no`).

Good to know:

- VMpire's own passwords keep working beside these. There is always one
  administrator with a VMpire password, for when the directory cannot be
  reached. `root` cannot log in with the host's password.
- **Wrong passwords** count in the directory too, and many directories lock
  an account after five. VMpire passes on at most three for an account in
  half an hour, or four where someone has logged in from that computer
  before, and then refuses more until the time is up. So nobody can lock
  others out of the directory through VMpire. Those passed on do add to
  mistakes made elsewhere.
- A password that has expired, or must be changed first, is refused with a
  message that says so. Change it elsewhere, such as with SSH.
- Logins that need a code as well as a password do not work here.
- Someone whose account is closed on the host cannot log in again, but stays
  logged in here while they keep using VMpire. Remove their VMpire account
  to end that at once.

**If a login is refused,** run `vmpire-admin test-login NAME` and look at
what it says:

| It says | Do this |
|---|---|
| none called NAME on this host | Use the name exactly as `whoami` shows it there, usually with the domain |
| logs in with a VMpire password | `vmpire-admin host-login NAME yes` |
| the password is right, but the host does not let this account in | Set `host_logins = sshd`, or add the `sssd.conf` line above. With `sshd` already set, the host's own rules keep them out (`realm list` shows who is permitted) |
| the password is right, but has expired | Change it elsewhere first |
| wrong user name or password | Check whether the same name and password work with SSH |
| no answer | `systemctl status vmpire-login.socket` |

If the test works but the login page still refuses, the limit on wrong
passwords may be the reason. The page says so, and how long to wait.

**How it is done.** The web service has no right to check passwords. For each
login, systemd starts a small program as root, `vmpire-login`, which asks PAM,
answers only yes or no and why, and ends. It answers only VMpire, and only
while `host_logins` is on. What it refuses is in the journal:
`journalctl -t vmpire-login`.

### 10.6 My VMs, on the host

People who log in to the host itself, such as with SSH, list their own VMs
there with `my-vms`:

```
$ my-vms
VM       STATE     ADDRESS          CONNECT WITH
kvm-101  running   192.168.122.101  ssh root@192.168.122.101

Problems? Write to helpdesk@example.org
```

- **Who can use it:** anyone with a VMpire account that logs in with the
  host's password ([section 10.5](#105-logging-in-with-the-hosts-password)).
  Each person sees only the VMs given to them or to their groups. Accounts
  with a VMpire password are left out, as someone else on the host could have
  the same name.
- **It shows no passwords** and cannot start or stop VMs. For a VM that is
  shut off, people use VMpire's pages.
- **To see what someone else would see,** as root: `my-vms --user NAME`.

**Settings** in `/etc/vmpire/vmpire.conf`, followed by
`sudo systemctl restart vmpired`:

```
my_vms_user = root
my_vms_text = Problems? Write to helpdesk@example.org
```

`my_vms_user` is whom the commands log in as: a user in the VMs such as `root`,
or `own` for the person's own name, if your list made users in the VMs. Without
it, the user in the VM's or pool's guest settings is shown, if there is one.
`my_vms = no` turns the command off.

**At each login.** To show the list to people when they log in with SSH, make
the file `/etc/profile.d/my-vms.sh` with this line. People who have no VMs see
nothing:

```
[ -n "$SSH_CONNECTION" ] && [ -t 1 ] && my-vms --login
```

**Names instead of addresses.** Once the host knows the VMs' names
([section 3.5](#35-reaching-vms-by-name-from-the-host)), the commands use them:
`ssh root@kvm-101`.

**In one step from their own computer,** people can go through the host with
SSH's `-J`, without logging in there first. The name or address is the one that
works on the host:

```
ssh -J a12b345@vmhost.example.org root@192.168.122.101
```

A directory's name with its domain works there too, such as
`-J a12b345@student.example.org@vmhost.example.org`: SSH takes what follows the
last `@` as the host.

### 10.7 Simpler: one pool that a class shares

When it does not matter who uses which VM, none of the above is needed:

1. Make a desktop VM, install Entanglement and the class's software, and
   generalize it ([section 6.1](#61-preparing-a-vm-to-become-a-template)).
2. Make it a template called `class-desktop`.
3. Make a group `class` with the students (**Groups** page, or
   `vmpire-admin group add class` and `group join`).
4. Make a pool `lab` from `class-desktop`, one VM per student, and give
   the group `class` the role **use the VMs**. The default NAT network will
   do: students use **Open desktop** ([section 9.3](#93-connecting)), and
   only the host needs an address they can reach. Open its ports for
   desktops ([section 3.1](#31-open-vmpires-port)).
5. After the course, **Shut down all** and **Reset all to template**: the
   next class starts fresh.
6. When the software needs updating, make `class-desktop-v2` from a clone
   ([section 6.4](#64-changing-a-template)) and the next pool from that.

Each student also needs an account **inside** the VMs to log in to the
desktop (VMpire's accounts are separate from the guests' accounts): put
the accounts in the template, or use central logins (FreeIPA, LDAP,
Active Directory) in the template.

---

## 11. Troubleshooting

- **"authentication unavailable" or "permission denied" connecting to
  libvirt:** the `vmpire` account must be in the `libvirt` group
  (`id vmpire`). If you added it by hand, restart vmpired.
- **The page does not open:** is vmpired running (`systemctl status
  vmpired`), and is port 9443 open in the host's firewall
  ([section 3.1](#31-open-vmpires-port))?
- **The console says it cannot connect:** the VM must be running. The
  console needs the `novnc` package; vmpired warns in its log when it is
  missing. A black console with "Display output is not active" is a guest
  that has blanked its screen: press a key in it.
- **Creating a Windows 11 VM fails:** it needs UEFI firmware with Secure
  Boot (`edk2-ovmf`) and `swtpm`.
- **"does not support video model 'virtio'" (Enterprise Linux):** QEMU's
  virtio display packages are missing; the EL10 package requires
  `qemu-kvm-device-display-virtio-vga` and `-virtio-gpu`. If you
  installed them by hand, restart libvirt (`sudo systemctl restart
  virtqemud`).
- **ISO uploads fail:** the ISO folder must belong to the `vmpire` user
  (`ls -ld /var/lib/libvirt/images/vmpire-iso`).
- **Guest shows nothing:** the guest agent is not running in the VM
  ([section 5.5](#55-guest-information-and-ways-in)). It starts a minute
  or so after the guest boots.
- **Ways in finds nothing:** the service must listen in the guest and its
  firewall must allow it; the VM must be on a libvirt network or bridge
  (not user-mode); and VMpire must know an address (the guest agent, or
  DHCP on a NAT network).
- **Open desktop does not open:** if the browser cannot connect at all,
  the ports for desktops are not open in the host's firewall
  ([section 3.1](#31-open-vmpires-port)). Otherwise the page says what is
  wrong, such as a VM that is still starting.
- **The desktop is black:** GNOME blanks and locks the screen when nobody
  has used it for five minutes. Move the mouse or press a key, and log in
  with the account's password on the VM.
- **Ways in finds Entanglement, but the direct link does not open:** your
  computer cannot reach the VM's address; a VM on the default NAT network
  is reachable only from the host ([section 3.2](#32-how-people-reach-the-vms)).
  Use **Open desktop**.
- **Ways in shows only SSH, but Entanglement is installed:** without its
  web access VMpire has to ask the guest agent, which must be running in
  the VM ([section 5.5](#55-guest-information-and-ways-in)).
- **Entanglement refuses the right password:** the VM's SSH server may take
  only keys, as in most cloud images. Turn on **Allow SSH logins with a
  password** ([section 6.7](#67-cloud-init-explained)).
- **A bridge is not among the network choices:** it must have a network
  card, bond or VLAN of the host in it. A bridge that a running
  libvirt network uses is offered under that network's name
  ([section 3.3](#33-a-bridged-network)).
- **A storage location is missing:** its disk is not mounted. Look at
  `findmnt` and `/etc/fstab`, and mount it ([section 5.12](#512-storage-locations)).
- **Making a template fails:** the VM must be shut off, its disks must be
  in VMpire's storage, and there must be room for a full copy of them.
- **Importing a disk image fails:** the Templates page says why. Unpack
  compressed files first, and convert images made of several files into
  one ([section 6.6](#66-templates-from-disk-images)). "There is no
  cloud-init in this image": untick **It has cloud-init**. A download
  that fails says what the server answered; the address must be the
  image itself, not its download page.
- **Check for newer images could not check a distribution:** the host
  must reach that distribution's server over HTTPS (try
  `curl -sI https://cloud.debian.org/` on the host). If it can, the
  server's pages may have changed so that VMpire no longer finds the
  image in them; its line keeps the image found before, and the
  distribution's page (the link on its name) still has the newest one.
  A checksum file's address in the Checksum field must start with
  `https://`, and the file must name the image's file.
- **Cannot log in to a VM from a cloud image:** wait until cloud-init is
  done (packages take minutes). Over SSH, use the key you gave: most cloud
  images refuse passwords over SSH. Log in as the user given in **Set up
  the guest**, not as the image's usual user (`fedora`, `debian`, …),
  which is not made. On the console, `cloud-init status --long` and
  `/var/log/cloud-init.log` say what happened
  ([section 6.7](#67-cloud-init-explained)).
- **The mouse does not work in a Debian desktop, or GNOME uses X11 instead
  of Wayland:** the VM has Debian's cloud kernel (`uname -r` ends in
  `-cloud-amd64`), which has no drivers for either. It comes with the
  `genericcloud` image, which VMpire offered until version 0.7.1. Install the
  standard kernel in the VM, as root, remove the other, and restart:

  ```
  apt install linux-image-amd64
  apt purge 'linux-image-*cloud-amd64'
  reboot
  ```

  If it asks whether to abort removing the running kernel, answer **No**.
  VMs made later from the same template need this too: do it in the
  template's next version, or import the `generic` image.
- **A VM from a cloud image has no network:** the network must hand out
  addresses by DHCP. If the template was imported without cloud-init, its
  VMs get no network setup at all: import it again with **It is a cloud
  image** ticked.
- **VMs do not get their fixed addresses, or all have the same one:** the
  template probably has an address typed in inside it. `ip -4 addr` in one of
  the VMs shows it. Make the template again without it
  ([section 6.2](#62-making-a-template)), and the VMs from the new one.
- **VMs from a template have no network, and `nmcli device` says
  "disconnected":** the template was generalized by VMpire 0.8.0 or earlier,
  and has the package `NetworkManager-config-server`, as many Enterprise
  Linux servers do. Make the template again with a newer version. In a VM
  that is to stay, `sudo nmcli device connect enp1s0` (with its card's name)
  helps.
- **Who did that?** See the Log page ([section 5.13](#513-the-activity-log)).
- **Logs:** `journalctl -u vmpired`, and libvirt's own logs in
  `/var/log/libvirt/qemu/` for a VM that will not start.

---

## 12. How it works

This section explains what happens behind the pages, for administrators
who want to know.

### 12.1 The pieces

![How the pieces fit together](images/architecture.png)

**vmpired** is a single Rust program. It runs as the `vmpire` user, which
is in the `libvirt` group; systemd starts it with a strict sandbox (no
new privileges, a read-only system, only the folders it needs). It
serves:

- the **web pages**, built on the server (axum and askama) and updated in
  place with htmx, over HTTPS (rustls); there is no JavaScript framework
  and no separate web server;
- a **WebSocket** for each open console.

**libvirt** is the record of the VMs: their definitions, state, storage
pools and networks. VMpire reads them from libvirt each time and keeps no
copy, so VMs changed with `virsh`, virt-manager or Cockpit show their
current state. VMpire adds a little metadata to the VMs it makes (in
libvirt's own XML: the template a clone came from).

**VMpire's database** (`/var/lib/vmpire/vmpire.db`, SQLite) holds only
what libvirt does not: accounts (with Argon2 password hashes), login
sessions, groups, roles on VMs and pools, templates and pools, and the
settings for guests, without their passwords.

### 12.2 A click, from browser to VM

1. The browser sends the request with the login cookie and a token that
   protects against cross-site requests.
2. vmpired finds the session and works out the user's role on that VM:
   the strongest of their own role, their groups' roles and the roles on
   a pool the VM belongs to. Administrators manage everything.
3. If the role allows it, vmpired asks libvirt (through its local socket)
   to start, stop or change the VM; QEMU does the work.
4. The page section is sent back and replaced in place; other people's
   VM lists show the change within a few seconds.

### 12.3 Storage, templates and clones

Every VM disk is a **qcow2** file. A new VM's disk starts almost empty
and grows as the guest writes.

Each storage location is two libvirt storage pools of the plain folder
kind (`dir`), for example `vmpire-images-2` and `vmpire-templates-2`. A
shut-off VM's disk is moved by libvirt; a running one's by QEMU's block
copy, which keeps both files the same until the VM changes over.

**Making a template** copies each disk, compacted, into the templates
folder of a location (`/var/lib/libvirt/images/vmpire-templates` for the
first) and makes the copy read-only.
**A clone's disk** is a new qcow2 file whose *backing file* is the
template's image: reads of unchanged data come from the template, and
every write goes to the clone's own small file. QEMU opens the template
image read-only, and libvirt's SELinux or AppArmor protection allows the
clone only to read it. **Reset to template** replaces the clone's file
with a new empty one on the same backing file. **A template made from a
clone** is a copy of both files merged into one, with no backing file.

So a pool of 20 VMs from a 10 GiB template uses 10 GiB plus what the 20
VMs have changed, and is made in seconds.

**Importing a disk image** puts the upload, or the download (made by
vmpired with `curl`), in the ISO folder as a hidden file
(`.image-…`). vmpired then asks the helper service to look at it with
`qemu-img info` and to convert it with `qemu-img convert` into a new,
read-only qcow2 image in the template store, which libvirt makes empty
first; the hidden file is deleted afterwards, whatever happened. For a
cloud image, the helper also writes `90-vmpire.cfg` into the image with
`virt-customize`, and, for each VM made from it, meta-data and user-data
into the VM's own disk, before it first starts
([section 6.7](#67-cloud-init-explained)).

### 12.4 The console

Each VM has a VNC display that QEMU serves only to libvirt: it listens on
no network port. When you open the console, the browser's noVNC opens a
WebSocket to vmpired; vmpired checks your role on that VM and the page's
origin, asks libvirt for a direct connection to the VM's display, and
passes the data back and forth. The picture travels inside VMpire's HTTPS
connection.

### 12.5 Guest information and Ways in

The **guest agent** talks to QEMU over a private channel (a virtio
serial port), not the network. VMpire asks libvirt for the guest's
operating system, host name, time zone, users and network addresses. To
find Entanglement without its web access, it asks the agent to open the
file `/usr/bin/entanglement-agent` and close it again, which shows whether
it is there; nothing in it is read. (libvirt may note in its log that the
VM is *tainted* by a custom agent command; that is harmless.) VMpire never
asks the agent to run commands in the guest.

**Ways in** connects from the host to the guest's addresses: for
Entanglement it fetches `https://ADDRESS:8443/about.json`, which
Entanglement answers with its name and version; for SSH it reads the
server's greeting; for Remote Desktop it sends the first message of the
RDP protocol and looks for the answer. Because the guest reports its own
addresses, VMpire only connects to addresses on the subnet the host has
on that VM's network or bridge, and never to the host's own.

### 12.6 Figures and activity

vmpired reads the host's `/proc` and asks libvirt for all VMs' counters
every ten seconds, once for everyone looking. The last hour is kept in
memory and averages in the database, where they take a fixed space per VM
and go when they are too old. Who is logged in inside VMs (from the guest
agent) and on the host (from systemd's `loginctl`) is asked once a minute,
and only while someone looks at the dashboard or a pool.

### 12.7 Security in brief

- Accounts are VMpire's own; passwords are stored as Argon2 hashes, and
  a session cookie is stored only as a hash.
- Passwords cannot be guessed at length. Over any 15 minutes, VMpire takes
  5 failed logins for a name from one address, 20 for a name from anywhere
  and 100 from one address (an IPv6 /64 counts as one), and refuses more
  until that time has passed. Someone who has logged in from an address since vmpired
  started is not kept out there by failures from elsewhere. Behind a
  reverse proxy, everyone has the proxy's address.
- Every change needs the login cookie and a per-session token, so other
  web sites cannot act for a logged-in user. Pages use a strict content
  security policy.
- Every request checks the user's role on the VM or pool it concerns;
  users cannot see VMs they have no role on.
- The console is relayed through VMpire after the same check, which is
  repeated every half minute while it is open; VNC is not on the network.
- **Open desktop** checks the login and the role on every request, and
  every half minute while a desktop is open. VMpire's login cookie is never
  passed on to the VM, and cookies from the VM are not passed back.
  What people type there, their password on the VM included, passes through
  vmpired on the host. VMpire does not check the VM's own certificate.
- vmpired runs as an ordinary user with a systemd sandbox. Its power over
  VMs comes from the `libvirt` group: treat the VMpire administrator
  accounts as having full control of the host's VMs.
- VMpire does not run commands inside running guests.
- `my-vms` asks vmpired on a socket that everyone on the host may use. vmpired
  learns from the kernel who is asking, and answers only about the VMpire
  account that belongs to that user of the host. It takes no other requests
  there, and only a few at a time.
- Work on the disks of shut-off VMs is done by a service of its own,
  `vmpire-helper`, which starts when it is needed. It takes only a short
  list of requests from vmpired, on images it looks up itself, never a path
  or a command. The tools that open a guest's disks (`guestfs-tools`) run
  in a small VM, as an account without rights (`vmpire-tools`) that owns
  only those images while it works on them. Passwords for guests go to it in
  the request, never on a command line, and are not stored or logged. It has
  no network: packages are installed by the VM itself.
- An imported disk image is not trusted. It is checked by `qemu-img` as the
  same account without rights, and refused if it refers to any other file
  (a backing image, a separate data file, VMDK extents), which converting
  would read; the format found is then given to the conversion explicitly.
  A cloud image's VM gets its password only as a SHA-512 hash, in a file
  only root can read in the guest.
- **Check for newer images** and **Check for newer ISOs** read directory
  listings and checksum files from fixed download servers, over HTTPS only. Names taken from them
  must be plain file and folder names before they become part of an
  address, and nothing from them is downloaded until an administrator
  imports it.
- `vmpire-admin update` asks GitHub for VMpire's releases, over HTTPS, only
  when it is run. It downloads packages from the project's own releases
  only, and deletes one whose checksum is not the release's.

---

## 13. Release notes

What each version brought, newest first. Every version so far is a
pre-release. The packages are on GitHub, at
https://github.com/dowdle/vmpire/releases, with SHA-256 checksums in
`SHA256SUMS`; they are not signed. Upgrading restarts VMpire, but VMs keep
running. How to install or upgrade is in [chapter 2](#2-installing-vmpire).

### 0.8.1

- **My VMs, on the host:** people who log in to the host, such as with SSH, run
  `my-vms` to list their own VMs with the `ssh` command for each. It can also
  be shown at every login ([section 10.6](#106-my-vms-on-the-host)).
- **The Templates page** brings its list up to date when you come back to it.
  The reason a template cannot be deleted is beside its **Delete** button,
  and greyed-out buttons no longer look busy.
- **Fixed:** moving the disk of a shut-off VM made from a template to another
  storage location turned it into a full copy, which took more space and could
  no longer be reset to its template. A VM whose disk was moved that way with
  an earlier version stays a full copy.
- **Fixed:** a new pool could not take over the fixed addresses of VMs deleted
  within the last hour if VMpire had been restarted since, such as by an
  upgrade.
- **Fixed:** VMs from a generalized template could be without any network, and
  so without their fixed addresses, if the template had the package
  `NetworkManager-config-server`, as many Enterprise Linux servers do.
  Generalizing now leaves a connection that uses DHCP. Templates made before
  have to be made again.
- **Rename** is a button beside **Start** on a VM's page. It is always there for
  those who manage the VM, and says why it cannot be used.
- **Fixed:** after an upgrade, browsers could show the new pages with the old
  style and scripts for up to an hour, so that a pool's VMs were not folded
  away and filters were missing.
- **Release notes** are a page in VMpire. The dashboard shows VMpire's whole
  version, such as `0.8.1-1.fc45`; click it to open them. In a test version,
  that page also lists what to test, to be ticked off.
- **In this guide:** how the host can reach VMs by name
  ([section 3.5](#35-reaching-vms-by-name-from-the-host)), and what
  becomes of an address typed in inside a VM when a template is made of it
  ([section 6.2](#62-making-a-template)).

### 0.8.0 (December 2026)

- **A VM for each person,** for classes and labs: pools whose VMs each belong
  to one person, people and starting passwords from a list, for root or for
  a user of their own in the VM (samples are installed), **Take back all** for when a class is over, fixed addresses,
  and logging in to VMpire with the host's password, such as Active
  Directory's. All of it is optional, and has a chapter of its own
  ([chapter 10](#10-a-vm-for-each-person-classes-and-labs)). Logins with
  Active Directory accounts were tried with a Samba domain, but **not yet
  with Microsoft's own**
  ([section 10.5](#105-logging-in-with-the-hosts-password)).
- **VMs and templates can be renamed** ([section 5.3](#53-a-vms-page),
  [section 6.2](#62-making-a-template)), and the Templates page says why a
  template cannot be deleted yet.
- **The VM list puts the VMs of a pool in one row** that opens and closes,
  and has a filter for names ([section 4.2](#42-around-the-pages)). The Users
  page and a pool's page have a filter too.
- **CPUs and memory for a whole pool,** at once
  ([section 6.5](#65-pools)).
- **Disks:** growing a shut-off VM's disk can grow its last partition and
  file system too (Linux), and **Compact** gives space the guest has freed
  back to the host. **Export disk** makes a qcow2, VMDK or VHDX file of a
  disk to download ([section 5.3](#53-a-vms-page)).
- **Templates that VMs use can be moved** to another storage location, while
  those VMs are shut off.
- **Images without cloud-init:** the list of cloud images says which have
  cloud-init, and offers Debian's and Fedora Server's, which do not
  ([section 6.6](#images-without-cloud-init)).
- **Notes about templates and images** say what to know before using them,
  such as an image without an SSH server
  ([section 6.2](#62-making-a-template)).
- **About cloud-init:** a page in VMpire says what it does, what VMpire does
  about it, and how to turn it off. The forms for new VMs and pools show what
  is so for the template you choose.
- **A VM can look up its own name:** setting a host name also adds it to the
  guest's `/etc/hosts`, unless the guest finds itself without that
  ([section 6.3](#63-vms-from-a-template-clones)).
- **Growing only a disk** also works for guests that grow their partition
  with `systemd-repart`, as Fedora Server does.
- **`vmpire-admin update`** tells whether a newer package of VMpire is on
  GitHub, and with `--download` fetches the one for the host and checks it.
  Installing it is left to you ([section 2.5](#25-upgrading-and-removing)).
- **VMs with a saved state** (from `virsh managedsave`): **Guest settings**
  now refuses to change their disks, which would damage the guest's file
  systems when it resumes.
- **Tabs on the long pages:** the dashboard and the pages of VMs, pools, ISO
  images, templates, new VMs and your account show one part at a time. A
  tab has an address of its own, so it can be bookmarked and linked to.
- **The Templates page** has the cloud images and the import form as tabs,
  and says how to get a first template when there is none.
- **Cancel** stops the download of an ISO image or the import of a template,
  and removes what was downloaded.
- **Users and Groups:** the form to add one is above the list, however long
  that gets.
- **Debian cloud images that can run a desktop:** the list now offers
  Debian's `generic` image instead of `genericcloud`, whose kernel has no
  graphics, USB or mouse drivers. VMs made from the old one can be repaired
  ([chapter 11](#11-troubleshooting)).

### 0.7.1 (December 18, 2026)

- **SSH logins with a password:** **Allow SSH logins with a password**, in the
  settings for a guest, turns them on in the VM. Most cloud images take
  only SSH keys, so that Entanglement refused every password. It works for
  new VMs, for shut-off ones under **Guest settings**, and for pools
  ([§6.3](#63-vms-from-a-template-clones), [§6.7](#67-cloud-init-explained)).
- **A limit on failed logins:** after five wrong passwords for a name from one
  computer, VMpire refuses more for up to 15 minutes
  ([§4.1](#41-logging-in)). Before, passwords could be tried without end.

### 0.7.0 (December 17, 2026)

- **Templates from disk images:** **Import a disk image** on the Templates
  page makes a template from a disk image instead of from an installed VM
  ([§6.6](#66-templates-from-disk-images)). Users who can create VMs upload
  one; administrators can also give an address for VMpire to download, with
  its SHA-256 or SHA-512 checksum compared. qcow2, raw, VMDK, VHD and VHDX
  images are checked by `qemu-img` as an account without rights, and
  converted to qcow2. Images that refer to other files, and encrypted ones,
  are refused. Compressed files and ISO images are recognized, and the
  message says how to unpack them. Progress shows on the Templates page.
- **Cloud images, set up by cloud-init:** the ready-made images of Fedora,
  Debian, Ubuntu, AlmaLinux and others. Each VM made from one gets its
  user, password, SSH keys, packages and script through cloud-init at its
  first start, and its disk grows to the size chosen. The guide explains
  cloud-init ([§6.7](#67-cloud-init-explained)).
- **Where to get cloud images:** the import page lists the newest x86_64
  cloud image of Fedora, Debian, Ubuntu, AlmaLinux, Rocky Linux and
  CentOS Stream, with links to the image, its checksum file and the
  distribution's page. **Fill in** puts one into the form, and **Check for
  newer images** asks the distributions' servers for newer releases and
  builds. The Checksum field also takes a checksum file's address.
- **Distribution icons:** VMs, templates and ISOs show which distribution
  (or Windows) they run, learned from the guest agent, the template or
  ISO they came from, or the OS type. VMpire ships its own badges, and
  administrators can put the real logos in `/etc/vmpire/logos`
  ([§5.18](#518-distribution-icons)).
- **VM notes:** each VM's page has notes on what it is for and how it
  has changed, kept by those who manage it and read by those who use it
  ([§5.3](#53-a-vms-page)).
- **Profiles and notes:** each user has a profile (picture, full name,
  email, description) and notes shared with the administrators, both on
  **My account**; administrators open them from the Users page
  ([§4.3](#43-your-account), [§5.6](#56-users)).
- **Installer ISOs:** administrators can have VMpire download an ISO on
  the host, from an address, with its checksum compared
  ([§5.1](#51-iso-images)). The ISO page lists the newest installers of
  the same distributions, plus the VirtIO drivers for Windows and a link
  to Windows 11, with **Download** and **Check for newer ISOs**.
- **Disk size for VMs from templates:** a VM made from any template can
  have a larger first disk than the template's.
- **Windows images** get SATA disks and an e1000e network card, which need
  no extra drivers.

**Good to know:** the packages now require `qemu-img` and `curl`. A cloud
image must be imported with **It has cloud-init** ticked: without
cloud-init, most have no network and no way to log in. VMs made from a
cloud template need a user other than root, with a password or an SSH key.

### 0.6.1 (December 17, 2026)

A small release after 0.6.0.

- **Man pages** for every command and the settings file:
  `vmpire-admin(8)`, `vmpired(8)`, `vmpire-helper(8)`,
  `vmpire-simulate-use(8)` and `vmpire.conf(5)`. The last describes every
  setting, its default and the values allowed.
- **`vmpire-admin --help` and `--version`** now work for any user, without
  the database. Before, they failed with "cannot open
  /var/lib/vmpire/vmpire.db" unless run as root. With no command it shows
  the usage. Bash completion offers both.
- **Fixed:** on the dashboard, Latest activity broke user names in the
  middle ("alic e"). Activity log tables now keep names whole and wrap only
  the details.
- **Fixed:** the SSH public keys box was two lines tall and wrapped a key
  over three lines, cutting it off. It is now three lines tall, with one
  key on each line.

### 0.6.0 (December 17, 2026)

- **Guest settings:** a Linux VM made from a template can be set up before
  its first start: host name (the VM's name unless changed), time zone, a
  user's password, SSH public keys, packages to install and, for
  administrators, a script run once at the first start. VMpire keeps the
  settings (never the password) and applies them again after **Reset to
  template**. A shut-off VM's page shows and changes them, also for Linux
  VMs not made from a template.
- **Pools:** the same guest settings for all of a pool's VMs, each with its
  own name as host name, chosen when the pool is made or later. Pools can
  also take the CD drive out of their VMs, and set the memory choices below
  for all of them.
- **Generalized templates:** making a template from a Linux VM clears the
  copy's machine ID, SSH host keys, logs, leases and the like, as
  `virt-sysprep` does, with choices for what to keep. A VM that is kept
  stays as it was. Works on Btrfs guests on AlmaLinux hosts too.
- **Helper service:** `vmpire-helper` does this work on the disks of
  shut-off VMs. systemd starts it when needed; it takes only a fixed list
  of requests and runs the tools as `vmpire-tools`, an account without
  rights. It needs `guestfs-tools` on the host (recommended by the
  package); without it the pages say what to install.
- **Memory sharing:** the dashboard shows whether the host merges identical
  memory (KSM) and what that saves, with a graph. A VM can be left out of
  merging, and gives memory it has freed back to the host (on for new VMs).
- **`vmpire-simulate-use`** stands in for people using a pool's VMs, to try
  out a host before they do.
- **0.6.0-2** added man pages for `vmpire-admin`, `vmpired`,
  `vmpire-helper` and `vmpire-simulate-use`; the programs were unchanged.

**Good to know:** packages and the script are installed and run inside the
VM at its first start, over its own network: follow them with
`journalctl -u vmpire-first-start` in the guest. They need systemd in the
guest. Upgrading converts VMpire's database; to be able to go back, copy
`/var/lib/vmpire` first. Windows guests are not set up or generalized this
way; they still need sysprep.

### 0.5.0 (December 15, 2026)

- **Dashboard:** administrators now start on a page that shows the host at
  a glance and updates itself: what needs attention, CPU, memory, network,
  storage, the busiest VMs and pools, and graphs of the last hour, day and
  month. Each VM's and pool's page shows its own figures too.
- **Current activity:** who is logged in to VMpire, to the host and inside
  the VMs, and who has which console or desktop open. Administrators can
  end a login. Shutting down a VM that someone else has open asks first.
- **Activity log:** who did what, when and from which address, kept for 90
  days, with search and CSV download.
- **Monthly reports:** VMs' hours and use, storage growth, logins and
  changes, kept for five years. They are mailed if you set `report_to` in
  `vmpire.conf`; that needs a mail server on the host, such as Postfix.
- **Storage locations:** keep VM disks and templates on more than one disk.
  `sudo vmpire-admin storage add NAME FOLDER` adds an empty or new folder
  on any mounted ext4, XFS or Btrfs disk, which may have other files on it.
  VM disks can be moved between locations while the VM runs; a template
  can be moved while no VM uses it.
- **Changed:** an open console now closes within half a minute when its
  login ends or the user loses access to the VM, as desktops did already.

**Good to know:** upgrading converts VMpire's database; to be able to go
back, copy `/var/lib/vmpire` first. Network traffic of VMs with a user-mode
(passt) network card is not counted, because libvirt does not report it.

### 0.4.0 (December 15, 2026)

- **No more `.deb` packages:** VMpire's hosts are now Fedora and Enterprise
  Linux 10 only. 0.3.0 was the last release for Debian and Ubuntu. They
  still work as guests.
- **CPU type:** choose the processor a VM sees, in the New VM form or on
  the VM's page. Only those the host can run are offered: host model (the
  default, as before) or host passthrough; a compatible baseline,
  `x86-64-v2`, `v3` or `v4` (with AES), for VMs that will move between
  hosts with different processors; or a named model. A change takes effect
  when the VM is shut down and started again.
- **Remove the CD drive** of a shut-off VM, and add one back later. ISO
  images are never deleted.
- **Keep the VM when making a template.** Until now the VM was always
  deleted; now there is a button for each.
- **Fixed:** a shut-off VM's page cleared a template name while it was
  being typed.

### 0.3.0 (December 14, 2026)

- **Open desktop:** people can use a VM's Entanglement desktop in the
  browser through the VM host, also when the VM is on a NAT network that
  only the host can reach. The button is under **Ways in** on the VM's
  page. The VM needs Entanglement's web access (`entanglement-web`).
    - Each VM whose desktop is opened keeps a port of its own on the host,
      from 9500 to 9599. `desktop_ports` in `/etc/vmpire/vmpire.conf` changes
      the range, or turns the feature off.
    - VMpire checks the login and the role on the VM for every request, and
      closes an open desktop within 30 seconds when either is gone. Its login
      cookie is not passed to the VM.
    - It is for the browser. The Entanglement client, SSH and Remote Desktop
      still need a direct route to the VM.
- **Corrected: preparing a Linux template.** The `virt-sysprep` command in
  earlier guides can leave every copy of a template with the same machine
  ID. Use `sudo virt-sysprep -d NAME --operations defaults,-customize`.
  Templates made with the old command should be made again.
- **Corrected: firewalld.** It sees a newly installed service only after a
  reload, so the guides now reload first.

**Good to know:** to let people use Open desktop, open its ports (the
package does not): reload firewalld, then
`sudo firewall-cmd --permanent --add-service=vmpire-desktops` and reload
again.

### 0.2.3 (December 14, 2026)

- **Changing a template:** a VM made from a template can become a template
  itself. Make a VM from the template, change it, shut it down, and use
  **Make a template** with a new name. Its changes are merged with the old
  template's images into new, complete ones; the old template is not
  changed, and VMs made from it stay on it.
- **The User's Guide** covers what is new since 0.2.1, has two more
  troubleshooting entries, and has new screenshots.

### 0.2.2 (December 14, 2026)

- **Host bridges as networks:** a VM can be put on one of the host's own
  bridges, and so on your LAN, by choosing **Host bridge** for a new VM or
  an added network card. Defining a libvirt network first is no longer
  needed. A bridge that a running libvirt network already uses is offered
  as that network.
- **Fixed: removing a network card** works for cards on virtual networks
  and bridges. Before, only user-mode cards could be removed. VMpire also
  says when a running VM has not released the card yet.
- **Ways in finds Entanglement without its web access:** with only
  `entanglement-server` in the VM, VMpire asks the guest agent whether it
  is installed, and shows the command for the Entanglement client.
- **The logo** is in the web interface: login page, header, console and
  browser tab.

### 0.2.1 (December 14, 2026)

- **User's Guide** with screenshots, as a PDF and as `docs/USERS-GUIDE.md`
  in the repository.
- **Fixed: Ways in** now works in the installed service. Before, the
  service's sandbox kept it from reading the host's own addresses, so it
  never found Entanglement, SSH or Remote Desktop in a VM.
- **Bash completion** for `vmpire-admin`: commands and options, and in a
  root shell account and group names too.
- **Enterprise Linux 10 packages:** they require QEMU's virtio display
  packages, which Linux VMs need there, and have libvirt look at QEMU again
  after installing. (Enterprise Linux 9 is not supported.)
- **A logo:** a penguin with an emperor's laurel wreath, holding KVM.

### 0.2.0 (December 14, 2026)

The first version published on GitHub, with packages for Fedora and
Debian 13.

- **Users and groups:** VMpire accounts are administrators or users. Users
  see only the VMs assigned to them, to *use* (console and power) or to
  *manage* (also hardware, deleting, and choosing who uses them). Users can
  be allowed to create VMs and upload ISOs. Groups can be given roles too.
- **Templates:** a shut-off VM can become a template, with read-only base
  images.
- **VMs from templates:** linked clones made in a moment, each with its own
  UUID, MAC addresses, UEFI variables and TPM. **Reset to template** throws
  away a clone's changes.
- **Pools:** numbered VMs (`NAME-01`, `NAME-02`, …) made from one template
  and assigned together. Pools grow and shrink, and can start, stop or
  reset all their VMs at once.
- **Guest information** from the QEMU guest agent: operating system,
  kernel, host name, time zone, logged-in users and addresses.
- **Ways in:** VMpire looks from the host for Entanglement (8443), SSH (22)
  and Remote Desktop (3389) in each running VM. It shows a link, the `ssh`
  command, or a `.rdp` file to download.

**Good to know:** upgrading from 0.1.0 keeps accounts and sessions; the
database is migrated on start.

### 0.1.0 (December 13, 2026)

The first packages, not published: VMs created, started, stopped and
deleted from the web; hardware editing; ISO uploads; the console in the
browser (noVNC); administrator accounts, made with `vmpire-admin`.

---

## 14. Roadmap

What is planned, and how much of it is done: a copy of `ROADMAP.md` in
VMpire's repository, as it was for this version. Done parts name the
version that brought them, from 0.6.0 on; the release notes in
[chapter 13](#13-release-notes) say more about each. Plans change as the
work goes on.

The order of the work. VMs come first; containers and clustering wait until
the VM side is reasonably complete.

**Now and next:** a page for each template (stage 6 part 7), first after
0.8.1; then snapshots and backups (stage 8).

### 14.1 Stage 1: single-host VM management

- Web interface and service on one KVM host.
- Create, start, stop, reboot, pause and delete VMs; edit CPU, memory,
   disks, network and boot media.
- qcow2 disk images; install from ISO.
- A console for each VM in the browser (for installing and for VMs without
   a desktop).

Parts:

1. **Service skeleton** (done). Rust workspace; `vmpired` (axum, askama, htmx)
    over HTTPS (self-signed certificate made once, or a configured one);
    config file; SQLite database; administrator accounts with a login page
    (created with `vmpire-admin`; stage 2 adds the other levels); VM list
    with state, CPUs and memory; start, shut down, force off, reboot,
    pause/resume, live state updates.
2. **Creating VMs** (done). A libvirt storage pool of qcow2 images and one of ISO
    files under `/var/lib/vmpire`; ISO upload from the browser; a New VM
    form (name, OS type, firmware BIOS/UEFI, CPUs, memory, disk size,
    network, ISO); delete a VM with or without its disks.
3. **Console** (done). noVNC (from the system's novnc package) in the browser;
    `vmpired` relays the WebSocket to the VM's display from libvirt
    (`virDomainOpenGraphicsFD`), no VNC port on the network.
4. **Editing hardware** (done). CPUs and memory; add, remove and grow disks;
    change or eject the CD; network interfaces; boot order; autostart.
5. **Packaging** (done). systemd service, RPMs, firewall notes, a short
    guide.

### 14.2 Stage 2: users and permissions

Two account levels: **administrators** (everything: all VMs, accounts,
ISO images) and **users** (only the VMs assigned to them). A user's role
on a VM is either:

- **uses it:** sees it, opens its console, starts, shuts down, reboots,
   pauses and forces it off;
- **manages it:** all of that, plus changing its hardware and CD,
   deleting it, and choosing who uses it.

**Can create VMs** is a permission an administrator gives a user; the
user manages the VMs they create and may upload ISO images.

1. **Accounts** (done). Levels and the create permission in the database; a
    Users page for administrators (add, change level and permission, set
    a password, remove); a My account page (change your own password);
    vmpire-admin learns levels. The last administrator cannot be removed
    or demoted. Until part 2, users see no VMs.
2. **VM access** (done). Assignments (uses / manages) kept by VM UUID; every
    page, action and console checks them; the VM list shows only a user's
    VMs; an Access section on each VM's page (administrators assign either
    role, managers assign users); VMs a user creates are theirs to manage;
    assignments go when a VM is deleted.

### 14.3 Stage 3: groups, templates and pools

1. **Groups** (done). Administrators make groups of users (a Groups page, and
    vmpire-admin). A group can be given either role on a VM, like a user;
    a user's role is the strongest of their own and their groups'. Access
    sections offer groups as well as users (managers let groups use their
    VMs).
2. **Templates** (done). A shut-off VM becomes a template: its disks move to a
    read-only template store (the `vmpire-templates` pool) and the VM is
    no longer listed or startable. Administrators can make a template of
    any VM; users who can create VMs, of VMs they manage. A Templates page
    lists them (with their hardware and size) and deletes unused ones.
    Guests should be generalized first (Windows: sysprep; Linux:
    virt-sysprep or clearing machine-id): the guide says how.
3. **VMs from templates** (done). The New VM form can start from a template:
    the VM gets the template's hardware and a qcow2 overlay on its base
    (a linked clone, made in a moment), fresh UEFI variables, TPM and MAC
    addresses. A VM made this way can be **reset** to the template
    (its overlay replaced). A template stays while VMs use it.
4. **Pools** (done). Administrators create a pool from a template: N VMs named
    `PREFIX-01`... in one go. A pool is assigned to users and groups (a
    role on the pool is a role on each of its VMs), and single pool VMs
    can be assigned too. The pool's page grows or shrinks it, starts or
    shuts down all its VMs, resets them, and deletes it with its VMs.

### 14.4 Stage 4: guest awareness

1. **Guest information** (done). A Guest section on a running VM's page, read
    through the QEMU guest agent (libvirt's guest-info call, no raw agent
    commands): operating system and version, kernel, host name, time
    zone, who is logged in, and network interfaces with their addresses.
    Without the agent, addresses come from libvirt's DHCP leases, and the
    page says how to install `qemu-guest-agent` (Linux) or the virtio-win
    guest tools (Windows). It loads separately and refreshes, so a slow
    or missing agent never holds the page up.
2. **Ways in** (done). VMpire checks from the host whether the guest answers on
    Entanglement's web port (8443), SSH (22) and RDP (3389), and shows
    what it finds: a link to Entanglement's page, the `ssh` command, and
    a `.rdp` file to download. Guests on user-mode (passt) networking
    cannot be reached from the host; the page says so.
3. **Entanglement "about"** (done, Entanglement 0.2.1). entanglement-web answers `/about.json`
    (name and version, no login) so VMpire can tell it apart from any
    other web server on 8443, and show its version.
4. **Open desktop** (done, 0.3.0). A VM's Entanglement web page opened
    through the host, also for VMs on a NAT network: each VM gets a port
    of its own on the host (`desktop_ports`), where VMpire checks the
    login and the role, and goes on checking while the desktop is open.

### 14.5 Stage 5: hardware, dashboard, storage and activity

1. **CPU type** (done). A choice in the New VM form and on a VM's hardware page;
    before, every VM got libvirt's `host-model`. The choices:
    - **Host model** (default): the closest named model plus the host
      CPU's extra features.
    - **Host passthrough:** the host's exact CPU.
    - **Compatible baseline:** the x86-64-v2, v3 or v4 level, for moving
      VMs between hosts with different CPUs.
    - **Specific model** (advanced): a named model, from a list of only
      those this host can run.

    A change takes effect at the VM's next full start. VMs made from a
    template, pool VMs included, get the template's CPU type.

2. **Removing the CD drive** (done). **Remove** for a CD drive, as disks have,
    once the guest is installed, and **Add CD drive** to put one back.
    Both need the VM shut off (the drive is SATA, which cannot be
    unplugged from a running VM). Removing the drive never deletes the
    ISO image, and if the VM was set to boot from the CD first, it boots
    from its disk. Templates made from a VM without a CD drive, and the
    VMs made from them, have none either.

3. **Keep the VM when making a template** (done): a choice beside turning
    the VM into one. VMpire always copied the VM's disks into the
    template store, but then deleted the VM.

4. **Dashboard** (done). The page administrators land on after logging in: the
    state of the host and its VMs at a glance, updating by itself. Users
    still land on their VMs.
    - **Host:** CPU use and load, memory (used, and promised to running
      VMs against what the host has), swap, network traffic, uptime, and
      the versions of VMpire, libvirt, QEMU and the kernel.
    - **Storage:** used and free space where the VMs' disks are (of each
      storage location, once part 5 is done), and how
      far the disks on it could still grow (qcow2 files start small, so
      the VMs' disks together can be larger than the disk they are on).
    - **VMs:** how many are running, paused and shut off; the busiest by
      CPU, memory, disk and network, each linking to its page.
    - **Needs attention:** a location that is missing or low on space,
      memory nearly used up, VMs that crashed. Nothing to report shows
      as just that. (Stage 8 adds backups.)
    - **Graphs** of the last hour first, kept in memory; then of the last
      day and month, in a small fixed amount of database space.
    - **On each VM's page,** the same figures for that VM, for everyone
      who can see it. **On each pool's page,** the pool's totals and a
      line for each of its VMs; the dashboard lists pools by use too.
    - Figures come from libvirt and the host's `/proc`, read once for
      everyone looking, not once per browser. It shows and links; it is
      not a monitoring system (no alerts by mail, only the
      monthly report of part 8; no agents). The same
      figures are to be available from the JSON API (stage 9), for tools
      that are.

5. **Storage locations** (done). Several folders for VM disks, such as one on a
    separate large disk, instead of only `images_dir`. (They are libvirt
    storage pools of qcow2 files; VMpire calls them storage locations,
    since its pools are pools of VMs.)
    - **Adding one:** a command run as root on the host, `vmpire-admin
      storage add NAME FOLDER`, makes the folder, gives it the SELinux
      label for VM images where needed, and defines the libvirt pool;
      the web service has no rights to do this. The disk is formatted
      and mounted by the administrator beforehand.
    - **A Storage page** for administrators: each location's folder, size,
      free space and the VMs and templates on it; choose the default
      for new VMs; rename one; remove an empty one. The folders set
      now become the first location.
    - **Choosing one:** in the New VM form, when adding a disk, making a
      template or a pool, and (stage 8) restoring a backup. Administrators
      choose which locations users who create VMs may use. A VM's disks
      may be in different locations, and a linked clone need not be
      beside its template.
    - **Moving a disk** to another location, with its progress, with the
      VM shut off or running. A template moves only while no VM is linked
      to it: the linked VMs' disks name its file, and changing that needs
      rights to the disks, which the helper service of stage 6 will have.
      Moving templates in use (all linked VMs shut off) is added there.
    - **Safety:** if a location's disk is not mounted, VMpire shows it as
      missing and neither writes there (which would fill the root file
      system) nor starts VMs that need it. It warns when a location
      runs low on space.
    - ISO images stay in one folder (`iso_dir`).

6. **Current activity** (done). A section of the dashboard, updating by itself:
    who is doing what now.
    - **Web interface:** who is logged in to VMpire, from which address,
      since when and last active; administrators can end a login.
    - **Connected to VMs:** who has which VM's console or desktop (Open
      desktop) open, and since when. VMpire passes these connections
      on, so it knows the VMpire user for certain.
    - **Logged in inside VMs:** the guests' own users, from the guest
      agent where there is one. These are the guest's accounts, not
      VMpire's.
    - **Entanglement connections** made straight to a VM, not through
      VMpire, can only be reported by Entanglement itself. That needs a
      small addition to it, which must not tell just anyone who asks;
      until then only connections through Open desktop are shown.
    - **Host:** who is logged in to the host itself (SSH, desktop or
      text console), from systemd-logind.
    - The same on each VM's page (who is connected to it) for those who
      manage it, and on each pool's page (which of its VMs are in use).
      Shutting down, resetting or deleting a VM or pool in use says who
      is connected.

7. **Activity log** (done). Who did what, and when, kept in VMpire's database.
    - **What:** logins, failed logins and logouts; VMs started, stopped,
      made, changed, reset and deleted; consoles and desktops opened and
      closed; changes to accounts, groups, access, templates, pools,
      storage and ISO images; and what `vmpire-admin` did. Each with the
      user, their address, the VM and whether it worked. Never
      passwords or tokens.
    - **A Log page** for administrators: search by user, VM, kind and
      date, and download as CSV. A VM's page shows its own log to those
      who manage it. The dashboard (part 4) will show the latest entries.
    - Entries are kept for a set time (90 days unless changed), and also
      go to the systemd journal, for keeping elsewhere. They outlive
      the VM or user they are about, and cannot be edited from the web
      pages.
    - Later stages add their own: preparing guests, disk operations,
      snapshots, backups and the JSON API.

8. **Monthly report** (done) by mail, as a history kept outside VMpire and
    beyond the log's 90 days.
    - **To** root on the host, or another address set in the
      configuration; off until turned on. It goes through the mail
      server on the host (SMTP on localhost) or another one that is
      set; VMpire's service may not run `sendmail` itself. Without a mail
      server the report cannot be sent, and the dashboard says so.
    - **What:** a plain-text summary of the month: VMs and pools made and
      deleted, hours run and use of CPU, memory and disk; storage used
      and how it grew; logins and failed logins for each user; changes
      to accounts and access; and (stage 8) backups made and failed.
      The month's whole log is attached as CSV, if wanted.
    - The last reports are also kept on the host, to read or download
      from the Log page, and one can be made at any time. A report that
      could not be sent is tried again.

9. **Memory sharing** (done). The kernel can merge identical memory pages of
    VMs (KSM), which helps most with pools. In a test with three idle KDE
    desktops made from one template, about a third of their memory was
    identical: the most that merging could save. Turning it on stays with
    the host's administrator (the `ksmtuned` service, which merges only
    when memory runs short); the User's Guide says how, and when it is
    not worth it.
    - **On the dashboard:** whether merging is on, how much memory it
      saves now, and that the savings can shrink at any time, as VMs
      write to merged pages. Memory promised to VMs is still counted in
      full.
    - **Never share this VM's memory:** a choice in the New VM form and on
      a VM's hardware page, off by default, for VMs with sensitive data:
      merging can let one VM learn what is in another's memory. It takes
      effect at the VM's next full start. VMs made from a template, pool
      VMs included, get the template's choice.
    - **Returning unused memory:** memory that a guest has freed goes back
      to the host (free page reporting, in the VM's memory balloon
      device), with or without merging. On for new VMs: in tests with
      Fedora's and Enterprise Linux 10's QEMU, a guest that had used and
      freed 1.5 GiB ended up holding 0.7 GiB of the host's memory instead
      of 2.2 GiB, at the same speed.
    - **Simulated use** of a pool's VMs, to try out a host before people
      use it: the command `vmpire-simulate-use`.
      Bash completes its commands, options and the names of running pools
      and VMs.

### 14.6 Stage 6: guest preparation

What until now is done by hand on the host with `virt-sysprep`,
`virt-customize` and `qemu-img`, from the web pages.

1. **Helper service** (done, 0.6.0). The web service has no access to the VMs' disks,
    so a small separate service with the rights to them runs the tools.
    It takes only a VM, template or uploaded image and settings from a
    fixed list, never a path or command line, and only while the VM is shut off. Scripts
    run in the tools' own small VM, not on the host. Progress and errors
    show on the page.
    - The tools (`guestfs-tools`) are recommended by the packages, not required; without them the page says what to
      install.

2. **Generalize while making a template** (Linux guests; done, 0.6.0): on by
    default, done to the template's copy of the disks, so a VM that is
    kept stays as it was. It clears the machine ID, SSH host keys,
    logs, DHCP leases and the rest of what `virt-sysprep` removes,
    with choices for what people may want to keep (users' `.ssh`
    folders, network connections), and has new SSH host keys made at
    the first start on distributions that do not do so themselves.
    - **Windows** guests still run sysprep inside Windows. Later,
      perhaps: an answer file (`unattend.xml`) filled in for each VM with
      its name and settings.

3. **Customize a new VM made from a template** (Linux guests; done, 0.6.0), before
    its first start: host name (the VM's name unless changed), time
    zone, a user's or root's password, SSH public keys, packages to
    install, and, for administrators, a script (which can write files). For a pool,
    the same settings for all its VMs, each with its own host name.
    The same for an existing VM while it is shut off.
    - The changes go into the VM's own overlay, never the template's
      images. Reset to template undoes them, so VMpire keeps the
      settings and applies them again, except passwords, which it does
      not store and asks for.
    - Passwords never appear on a command line.
    - Packages are installed and scripts run inside the VM at its first
      start, over its own network: the helper service has none.

4. **VMs from disk images** (done, 0.7.0), such as the cloud images of
    Fedora, Debian, Ubuntu and AlmaLinux: an installed system without
    running an installer.
    - **Bringing one in:** uploaded from the browser, or, for
      administrators, downloaded by VMpire (`curl`) from an address, with
      its SHA-256 or SHA-512 checksum compared if given. It waits as a
      hidden file in the ISO folder. qcow2, raw, VMDK, VHD and VHDX images
      are converted to qcow2; compressed files and archives are recognized
      and refused with how to unpack them.
    - **It becomes a template** with the hardware chosen in the form and a
      disk at least as large as asked, from which VMs and pools are made
      and customized as in part 3. A VM from any template can have a
      larger first disk.
    - **Safety:** images are untrusted. `qemu-img` looks at them as the
      tools' account; one that refers to other files (a backing file, a
      separate data file, VMDK extents) is refused, as are encrypted ones
      and disks over 64 TiB; the format found is given to the conversion
      explicitly, and the converted image must fit.
    - **Where to get cloud images:** the import page lists the newest
      x86_64 cloud image of Fedora, Debian, Ubuntu, AlmaLinux, Rocky Linux
      and CentOS Stream, with links. **Fill in** puts one into the form, its
      checksum file's address as the checksum; **Check for newer images**
      (administrators) reads the distributions' listings for newer
      releases and builds, kept in `cloud-images.json`.
    - **Installer ISOs** the same way, on the ISO images page: downloaded
      by VMpire from an address (administrators), with their checksum
      compared, and a list of the distributions' newest installers, the
      VirtIO drivers and a link to Windows 11, kept in `iso-images.json`.
    - **Also in 0.7.0:** user profiles (picture, name, email, about) and
      notes shared between a user and the administrators; notes on each VM;
      distribution icons (VMpire's own badges, Debian's open-use logo, and
      logos an administrator puts in `/etc/vmpire/logos`), learned from the
      guest agent, the template or ISO a VM came from, or its OS type.
    - **Windows images** (from VMware or Hyper-V) get SATA disks and an
      e1000e network card, which need no extra drivers.
    - **cloud-init** sets up the VMs of cloud images. The template's image
      gets `90-vmpire.cfg` (the NoCloud data source only, and the host name
      left to VMpire); each new or reset VM gets meta-data (its UUID as
      instance ID, its host name) and user-data (the user, a SHA-512
      password hash, SSH keys, packages, the script) in
      `/var/lib/cloud/seed/nocloud` on its own disk. Host name and time
      zone are set by `virt-customize` as for other VMs, and so are later
      changes. The user's guide explains cloud-init.
    - **Later, perhaps:** a single VM with its own full disk from an
      image, for moving one VM here from another system; uploads resumed
      after a broken connection; images compressed with xz unpacked by
      VMpire.

5. **Disk operations** (done) on a VM's hardware page, run by the
    helper service of part 1, with their progress. Those that change a disk need the
    VM shut off, and say to have a backup first.
    - **Moving a template in use** (done) to another storage location, with
      all the VMs linked to it shut off: their disks are pointed to its new
      file (`qemu-img rebase -u`), after comparing that with the old one. A
      move that fails or is interrupted is undone.
    - **Compact** (done): gives space the guest has freed back to the host
      (`virt-sparsify --in-place`, so a linked clone stays one). VMpire's disks already pass on the guest's
      own discards (TRIM), so this is for guests that do not trim, and
      disks made elsewhere.
    - **Grow the partition too** (done) when growing a disk: the last partition
      and its file system (ext4, XFS, Btrfs, and LVM on it) in Linux
      guests. Where the layout does not allow it, such as a partition
      in the way, VMpire says so and changes only the disk.
      Without it the guest is left alone; cloud-init, which would fill the
      disk at the next start, is told not to.
    - **Export** (done) a disk as qcow2, VMDK or VHDX, to download, for those
      who manage the VM. (Importing one is part 4.)
      Export of a linked clone's disk includes what it shares with its template.
      The file is made in the ISO folder and kept for a day.
    - **Later, perhaps:** cancelling an export.

6. **Exporting a template** (planned for after 0.8.0), to have the same one
    on several hosts, or a copy kept elsewhere. Today that takes a VM made
    from it, whose disk is then exported.
    - **Export** on the template's page (part 7) makes a file to download, as for a
      VM's disk, without a VM in between. The template's own disk is only
      read, so its VMs may run meanwhile. With cloud-init, the copy is clean
      too: a VM's disk would have its first-start settings in it.
    - **What the file leaves out:** the settings that importing asks for
      (operating system, firmware, CPUs, memory, whether it has cloud-init)
      and the note. To decide: a small file beside the disk that fills in
      the Import tab, or one file with both.
    - To decide: templates with several disks. An import takes one.
7. **A page for each template** (planned, the first thing after 0.8.1). The
    list of templates holds everything about each, which does not scale: a
    note makes a tall, narrow row, names wrap, and a pool's VMs are all named
    in one cell.
    - **The list** has a short row for each template: its name, which does
      not wrap and leads to its page, operating system, size, how many VMs
      use it, and New VM. The start of its note is on one line below. It has
      a filter like the VM list's.
    - **The page** is like a VM's: New VM, Rename and Delete at the top (with
      the reason when it cannot be deleted), and tabs for an overview, the
      notes at full width, the VMs that use it by pool, and where it is
      stored, with Move. Export (part 6) goes there too.
    - The lists of pools and storage locations are checked for the same
      problem.

### 14.7 Stage 7: assigned VMs and host logins

For hosts where many people each have a VM of their own: staff desktops,
developers' VMs, a class. Every part is optional and changes nothing for
those who do not use it; pools shared by a group stay as they are.

1. **Fixed addresses** (done). A VM on one of libvirt's own NAT or routed
    networks can be given an address that stays the same, also after a
    reset.
    - It is a DHCP reservation in the libvirt network, for the VM's MAC
      address: nothing is set up inside the guest, which only has to use
      DHCP. It goes when the VM is deleted. The network and its VMs are
      not interrupted, and the address may be in the network's DHCP range.
    - **For a pool:** the first VM's number and address are chosen, and
      the rest follow, so that a pool `kvm` starting at 101 has `kvm-101`
      at 192.168.122.101, `kvm-102` at .102 and so on. VMpire refuses
      addresses that are outside the network, already taken or in use.
    - The DHCP server keeps a deleted VM's address for up to an hour; a
      new pool's VM takes over its MAC address to have it at once.
    - Not on bridged networks, where the LAN's own DHCP server gives out
      the addresses.
    - **Later, perhaps:** stopping a guest from taking another VM's
      address (libvirt's network filters).

2. **Assigned pools** (done). A choice for a pool: each of its VMs belongs
    to one person, instead of everyone with a role on the pool having all
    of them.
    - The person uses their VM (console, power, ways in) and sees no
      others. Resetting it, changing its hardware and deleting it stay
      with those who manage the pool.
    - The pool's page lists who has which VM. Administrators assign the
      next free VM or a certain one, or one to each member of a group,
      and take it back, with the choice of resetting it for the next
      person. Nothing is reset or deleted by itself.
    - A VM that somebody had is not given to the next person by itself
      until it is reset, as their files are in it.

3. **People from a list** (done). Administrators upload a CSV file: user
    name, and optionally full name, e-mail, VM number and starting password.
    - **A preview first:** what would be made, and what looks wrong, such
      as a user name twice, a VM number that is taken, or a password
      shorter than all the others (spreadsheets drop leading zeros).
    - It makes the accounts that are missing and assigns the VMs, the
      next free one where no number is given. A newer list adds the new
      people and shows who is no longer on it; it removes nobody by
      itself.
    - **Starting passwords** are for a user inside the VM, a different
      one for each VM, where pools now have one for all. VMpire uses them
      once and does not keep them, not even hashed, since short ones are
      quickly guessed from a hash. After a reset they are given again:
      typed, or from the same file for several VMs at once. The guide
      advises changing them at the first login.
    - **A user of their own:** a list can also make a user with the person's
      name in their VM, who may use `sudo` or not, instead of giving them
      root or as well. A reset removes that user.
    - They do not open VMpire's own pages. New accounts have no password
      for those, or a random one that is shown once.

4. **My VMs, on the host** (done, 0.8.1). For hosts where people log in with SSH and go
    on to their VM from there:
    - **A command,** `my-vms`, for anyone logged in to the host, which lists their
      own VMs with state and address and the `ssh` command for each, and
      a line of text the administrator can set. It asks vmpired, which
      knows from the system who is asking; it can be run at login. It
      shows no passwords.
    - **VM names** that work on the host, such as `ssh root@kvm-101`, through
      libvirt's module for it (`libvirt-nss`), which the guide explains.
    - The guide explains reaching a VM through the host in one step
      (`ssh -J`).
    - It is for VMpire accounts that log in with the host's password (part 5),
      as only those are sure to belong to a user of the host.

5. **Host logins** (done). People log in to VMpire with the account they have on
    the host, whatever it comes from: Active Directory or FreeIPA (through
    SSSD, as set up by `realm join`), LDAP, or the host itself. VMpire asks
    the host's login system (PAM) and knows nothing of directories.
    - **Both kinds of account, side by side.** VMpire's own accounts, with
      a VMpire password, stay and remain the default; each account is one
      kind or the other, and levels, groups and roles are the same for
      both. Administrators can change an account from one kind to the
      other, and it keeps its VMs and notes. An administrator with a
      VMpire password can log in when the directory cannot be reached.
    - **Off by default.** This is a change to the decision that VMpire's
      accounts are separate from the host's: they still are, unless an
      administrator turns this on.
    - **Who may log in:** only people who have a VMpire account marked for
      host login, such as those from a list (part 3); later, perhaps,
      members of chosen host groups, whose accounts are made at their
      first login. Levels and roles are always VMpire's own. Root never
      logs in this way.
    - VMpire never stores these passwords.
    - **The limit on failed logins** (0.7.1) holds for these too, and is
      set below the directory's own, so that nobody can lock others out
      of their directory accounts through VMpire.
    - A small separate service, `vmpire-login`, asks PAM, so that the web
      service needs no more rights. Tried with SELinux enforcing, names with
      a domain, and a Samba Active Directory domain; not yet with
      Microsoft's own.

The guide's chapter on this then shows all of it together: a course
server that students reach with SSH, and from there their own VMs.

### 14.8 Stage 8: snapshots and backups

1. **Snapshots.** A Snapshots section on a VM's page, for those who
    manage it: take one (name and description), list them with their
    dates, go back to one, delete one. A snapshot is a quick way back
    before a risky change; it lives with the VM's disks and is not a
    backup.
    - **First, snapshots of a shut-off VM:** its disks, hardware
      settings, UEFI variables and TPM. **Then, of a running VM,** with
      its memory, so that going back resumes it where it was.
    - Going back loses everything since the snapshot, so the page asks
      first, and offers to take a snapshot of the present state.
    - **With the rest of VMpire:** snapshots work on linked clones and
      pool VMs. Reset to template deletes a VM's snapshots, after
      saying so; so does deleting the VM, with its disks. A VM with
      snapshots cannot become a template, and its disks cannot be
      grown, compacted, moved or removed, until they are deleted.
    - A limit on the snapshots of each VM, set by administrators, since
      they can fill the host's disk.
    - **To settle first,** by testing on every supported system: libvirt's
      internal snapshots (inside the qcow2 file) or external ones (a new
      overlay each). UEFI and TPM VMs decide it.

2. **Backup and restore.** Full copies of a VM, kept apart from its
    disks, that can be restored on this host or another one.
    - **What is in a backup:** the VM's disks as compressed qcow2 files,
      its hardware settings, UEFI variables and TPM, and a manifest with
      checksums. It is complete in itself: a linked clone's or pool VM's
      backup includes what it shares with its template. Snapshots and
      ISO images are not included.
    - **Where:** a backup folder set by the administrator, best on
      another disk or a mounted network share. VMpire does not mount
      shares itself, and warns if the folder is on the same file system
      as the VMs' disks.
    - **First, by hand:** back up now, shut off or running (through
      libvirt's backup job, with the guest's file systems frozen for a
      moment if it has the guest agent), with its progress.
    - **Restore** as a new VM (new UUID and MAC addresses), or in place of
      the VM it came from, which must be shut off; its snapshots go,
      after saying so. A restored VM is no longer linked to a template.
    - **Templates** are backed up too, by administrators: their disks,
      hardware settings and VMpire's record of them. A template never
      changes, so one backup is enough; the Templates page shows which
      have none. If a template is lost, restoring it puts its disks back
      under the same names, so VMs linked to it whose own disks survived
      work again. On another host it is restored as a new template, for
      making new VMs and pools. Restoring never overwrites a template
      that is still there.
    - **Then, schedules:** daily or weekly for chosen VMs and pools, how
      many backups to keep, and failures shown plainly in the web
      interface.
    - **Who:** those who manage a VM back it up and restore in its place;
      restoring as a new VM also needs permission to create VMs.
      Schedules, the folder and backups of deleted VMs are for
      administrators.
    - **VMpire's own data** (accounts, groups, assignments, pools, template
      records and settings) is backed up to the same folder, readable by
      administrators only, with a `vmpire-admin` command to restore it.
    - Full backups only at first; incremental ones may come later. **To
      settle first:** copying a running VM's UEFI variables and TPM
      safely, and backing up a running VM that has snapshots.

3. **Dashboard: snapshots and backups.** Space taken by snapshots; the
    last backup of each VM; and under Needs attention, failed or overdue
    backups and templates without one.

### 14.9 Stage 9: JSON API

For scripts, monitoring tools, a command-line tool and later the cluster
manager, under `/api/v1/` on the same HTTPS port.

1. **Read-only.** VMs with their state, hardware, guest
    information and figures; for administrators also the host's
    figures, storage locations, templates, pools, snapshots and
    backups.
    - **Tokens:** users make their own on the My account page, with a name
      and an end date, and can revoke them; a token is shown once and
      only its hash is kept. It can do no more than its user can, with
      the same checks as the web pages. Administrators see and revoke
      everyone's, and can turn the API off.
    - Documented in the User's Guide, with an OpenAPI description. Within
      `v1`, things are added but not changed or removed.

2. **Actions.** Start, shut down and the other power actions,
    then snapshots and backups, then creating, changing and deleting
    VMs. Tokens are read-only unless made otherwise. Long jobs (a
    backup, moving a disk) answer at once with a job to ask about.

### 14.10 Later

- **LXC containers** (to be decided), once the VM side is reasonably
   complete.
- **Connection broker** (if decided), like VMware Horizon: users log in to
   VMpire and are connected to a desktop VM from their pools (assigned,
   as in stage 7, or next free), with VMs started on demand and sessions
   tracked. It would hand out Entanglement or RDP connections.
- **RDP in the browser** for Windows VMs through Apache Guacamole (much
   later; linked from VMpire, not rebuilt).
- **Cluster manager** for several VM hosts: offline and online (live)
   migration of VMs, and perhaps containers.
