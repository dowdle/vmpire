<p align="center"><img src="../data/logo/vmpire-wordmark-flat.png" alt="VMpire" width="520"></p>

# VMpire User's Guide

Version 0.7.0 · December 2026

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
10. [Troubleshooting](#10-troubleshooting)
11. [How it works](#11-how-it-works)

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
| **vmpire-admin** | Manages accounts and groups from a shell. |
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

[Section 11](#11-how-it-works) explains all of this in more depth.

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
| **Fedora** | `vmpire-0.6.1-1.fc45.x86_64.rpm` | Fedora 45 |
| **Enterprise Linux 10** (RHEL 10, AlmaLinux 10, Rocky Linux 10) | `vmpire-0.6.1-1.el10.x86_64.rpm` | AlmaLinux 10.3 |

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
sudo dnf install ./vmpire-0.6.1-1.fc45.x86_64.rpm
```

**Enterprise Linux 10** (turn on EPEL first, for noVNC):

```
sudo dnf install epel-release
sudo dnf install ./vmpire-0.6.1-1.el10.x86_64.rpm
```

The package manager installs libvirt, QEMU, OVMF, swtpm and noVNC with
it. The package creates the `vmpire` account, which the service runs as,
and puts it in the `libvirt` group, which lets it manage VMs.

The commands it installs have man pages: `man vmpire-admin`, `man vmpired`,
`man vmpire-helper`, `man vmpire-simulate-use`, and `man vmpire.conf` for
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

### 4.2 Around the pages

The bar at the top has the pages you may use, the host's name, your user
name (it opens **My account**) and **Log out**. The penguin and the name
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

### 4.3 Your account

**My account** (click your name) shows your level and whether you can
create VMs, and changes your password. Changing it logs you out
everywhere else.

![My account](images/account.png)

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

![A running VM's page](images/vm-top.png)

At the top are the VM's state and buttons: **Console**, **Shut down**
(asks the guest to shut down, like a power button), **Reboot**,
**Pause** (freezes it; **Resume** continues), and **Force off** (pulls
the plug; unsaved work in the VM is lost). A shut-off VM has **Start**.
If someone else has the VM's console or desktop open, the buttons that
stop it say so and ask first.

Below them:

- **Use:** the CPU, memory, disks and network the VM uses now, and graphs
  of the last hour, day and month; point at a graph for the values at a
  time. Those who manage the VM also see who has it open. The memory is
  what the VM takes from the host, which is often more than its programs
  use at the moment.
- **Ways in** and **Guest:** what VMpire learns about the running guest
  ([section 5.5](#55-guest-information-and-ways-in)).
- **Overview:** the operating system type, firmware, machine type, TPM
  and UUID; for a clone, the template it was made from.
- **CPUs and memory**, and the **CPU type**
  ([section 5.2](#52-creating-a-vm)), with **Start this VM when the host starts**
  (autostart), and how it shares memory
  ([section 5.16](#516-sharing-memory-between-vms)).
- **Disks and CD:** each disk's file, size and space used. **Grow to**
  makes a disk bigger (grow the partition inside the guest afterwards);
  **Add disk** adds one; **Remove** detaches one. The CD drive takes any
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

![Hardware settings](images/hardware.png)

On a running VM, the CD and adding a virtio disk take effect at once;
CPU and memory changes, and most others, when the VM is next started
(shut down and started: a reboot from inside the guest is not enough).
VMpire's message after each change says which. A network card can be
removed from a running VM too, if its system lets go of it; otherwise the
VM keeps the card until it is next started, and the message says so.

A shut-off VM's page can also make a template of it
([section 6.2](#62-making-a-template)) and **Delete VM**, which can also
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

When the **QEMU guest agent** runs inside a VM, the **Guest** section
shows what the guest itself reports: its operating system and version,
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
- Change a user's level, whether they can create VMs, or set a new
  password (**Set**) in their row. A new password ends that user's
  sessions.
- **Remove** deletes an account. The last administrator cannot be
  removed or made a user.

### 5.7 Groups

The **Groups** page makes groups and adds and removes their members.
Give a group a role on a VM or a pool, and every member has it.

![Groups](images/groups.png)

### 5.8 Access to a VM

A VM's **Access** section lists who uses or manages it, and assigns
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
| `vmpire-admin groups` | lists the groups and their members |
| `vmpire-admin group add NAME` | makes a group |
| `vmpire-admin group remove NAME` | deletes a group (its members keep their accounts) |
| `vmpire-admin group join GROUP USER` | puts a user in a group |
| `vmpire-admin group leave GROUP USER` | takes a user out of a group |
| `vmpire-admin storage` | lists the storage locations ([section 5.12](#512-storage-locations)) |
| `vmpire-admin storage add NAME FOLDER` | adds one |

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
- account names after `passwd`, `remove` and `level`, and only users
  (not administrators) after `can-create`;
- `admin user` after `level NAME`, and `yes no` after `can-create NAME`;
- `--user` and `--can-create` after `add NAME`, each once;
- group names after `group remove`, `join` and `leave`; after
  `group join GROUP` the accounts not in that group, and after
  `group leave GROUP` its members.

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
disks moved. Administrators can move a template from the Templates page,
but only one that no VM was made from: clones' disks name the template's
file.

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
- **Use of the host:** graphs of the last hour, day and month.
- **Latest activity**, from the log.

**Current activity** shows who is doing what now:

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

---

## 6. Templates, clones and pools

A **template** is a VM turned into read-only disk images, or a disk
image imported from elsewhere, such as a distribution's cloud image
([section 6.7](#67-templates-from-disk-images)). VMs made from it, called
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

A template cannot be deleted while VMs use it.

**Disk size**, left empty, gives the VM a first disk as large as the
template's. A larger size gives it more room: a guest from a cloud image
grows its file system to fill it at the first start
([section 6.8](#68-cloud-init-explained)); in other guests, grow the
partition and file system yourself, as after **Grow to** on a VM's page
([section 5.3](#53-a-vms-page)).

**Setting up the guest.** Tick **Set up the guest before its first start**
to give a Linux VM what makes it its own, without logging in to it:

| Setting | What it does |
|---|---|
| Host name | The VM's name, unless you type another. Characters that host names cannot have become hyphens: `web_1` becomes `web-1`. |
| Time zone | Such as `Europe/London`. |
| User in the guest | Whose password and SSH keys are set: `root`, or a user the template has. |
| New password | For that user. VMpire does not keep it. |
| SSH public keys | Added to those the user has, one on a line. |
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
again, and a script runs again only when its text is changed. **Forget the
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

The pool's page controls all its VMs together:

![A pool's page](images/pool.png)

- **Start all**, **Shut down all**, **Force off all**, and **Reset all to
  template** (the shut-off ones).
- **Use:** what the running VMs use, together and each, and who is on
  them: their consoles and desktops, and users logged in inside them.
- **Size:** growing adds VMs with the lowest free numbers (filling gaps);
  shrinking deletes the highest-numbered ones with their disks (they must
  be shut off).
- **Memory:** **Give memory they have freed back to the host** and **Never
  share their memory with other VMs**
  ([section 5.16](#516-sharing-memory-between-vms)) for all its VMs at
  once, and for those added later. Running VMs take it at their next full
  start: shut down, then start; a restart from inside is not enough.
- **CD drive:** **No CD drive in its VMs** takes the drive out of the
  shut-off VMs and of those added later (ISO images are kept). Running VMs
  keep theirs: shut them down and click the button again. Unticked, VMs
  added later have the template's drive; one VM gets one back with **Add
  CD drive** on its page.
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

Setting up guests takes some seconds for each VM. The page shows how far it
is; you can leave it meanwhile.

### 6.6 Example: a classroom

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
5. For one VM per person, assign each student their own VM on its page
   instead (`lab-01` to carol, `lab-02` to dave, …).
6. After the course, **Shut down all** and **Reset all to template**: the
   next class starts fresh.
7. When the software needs updating, make `class-desktop-v2` from a clone
   ([section 6.4](#64-changing-a-template)) and the next pool from that.

Each student also needs an account **inside** the VMs to log in to the
desktop (VMpire's accounts are separate from the guests' accounts): put
the accounts in the template, or use central logins (FreeIPA, LDAP,
Active Directory) in the template.

### 6.7 Templates from disk images

A template does not have to start as one of your VMs. It can also be made
from a **disk image** with a system already installed:

- a **cloud image**: a small, ready-to-run Linux system that a
  distribution publishes for clouds and VM hosts, with no passwords and no
  users of its own. It sets itself up the first time it starts, with
  **cloud-init** ([section 6.8](#68-cloud-init-explained));
- a **VM's disk from another host**: from virt-manager, VirtualBox,
  VMware or Hyper-V, say.

This skips the installer: a cloud image becomes a template in a minute,
and VMs from it are ready to log in to about half a minute after they
first start.

**Where to get cloud images.** Each distribution has a download page with
the images and a file of checksums. Take the image for **x86_64** (also
called amd64) in **qcow2** format (Ubuntu's `.img` files are qcow2 too):

| Distribution | Download page | The file to take |
|---|---|---|
| Fedora | `fedoraproject.org/cloud/download` | *Cloud Base Generic*, qcow2 |
| Debian | `cloud.debian.org/images/cloud/` | `debian-13-genericcloud-amd64.qcow2` (in `trixie/latest/`) |
| Ubuntu | `cloud-images.ubuntu.com` | `noble-server-cloudimg-amd64.img` (in `noble/current/`) |
| AlmaLinux | `almalinux.org/get-almalinux/` (Cloud images) | `AlmaLinux-10-GenericCloud-latest.x86_64.qcow2` |
| Rocky Linux | `rockylinux.org/download` (Cloud images) | the *GenericCloud* qcow2 |
| CentOS Stream | `cloud.centos.org/centos/` | the *GenericCloud* qcow2 |

Debian's `genericcloud` image leaves out drivers for real hardware, which
VMs do not need; its `generic` image works too.

**Importing one.** On the **Templates** page, click **Import a disk
image** (administrators, and users who can create VMs; only administrators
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
| It is a cloud image | Tick it for cloud images: their VMs are set up by cloud-init. Untick it for anything else. |
| Download it from | *Administrators:* the image's address. VMpire downloads it on the host itself, which is usually much faster than through your browser. |
| Checksum | Optional, and recommended with a download: the image's SHA-256 or SHA-512 checksum from the same page. You can paste the whole line from the `SHA256SUMS`, `SHA512SUMS` or `CHECKSUM` file. A download that does not match it is refused. |
| Upload it | Or choose the image file on your computer. |

Click **Import**. The Templates page shows how far it is, while VMpire
downloads (or receives) the image and converts it; you can leave the page
meanwhile. A cloud image of 300 to 600 MiB takes well under a minute on a
fast connection.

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
- a cloud image imported *without* cloud-init cannot be logged in to and
  often has no network: its cloud-init finds no settings and turns itself
  off. Always tick **It is a cloud image** for cloud images.

### 6.8 cloud-init, explained

**cloud-init** is a program in nearly every Linux cloud image. It runs
early each time the system starts. The **first** time a system starts as a
new VM (cloud-init calls it a new *instance*), it reads settings from a
*data source* and sets the system up:

- it makes the users, with their passwords and SSH keys, and gives them
  `sudo`;
- it grows the disk's partition and file system to fill the disk, however
  large the VM's disk is (this it does at every start, so a disk made
  larger later with **Grow to** is used after the next start too);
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
| Packages to install | Installed by cloud-init at the first start, over the VM's own network. |
| Script to run | Written to `/var/lib/vmpire/script` and run once as root (`runcmd`), at the end of the first start, after the packages. |

**SSH and passwords.** Whether the SSH server takes passwords is the
image's choice, and most cloud images take only keys (Debian's has
`PasswordAuthentication no`). The password works on the console, in a
desktop session and for `sudo`. To log in over SSH, give an SSH key.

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
  manage (in the Access section);
- **makes templates** from the VMs they manage, clones included, and
  deletes the templates they made;
- **imports disk images** as templates, by uploading them
  ([section 6.7](#67-templates-from-disk-images));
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

A user sees the VM's ways in, guest information and hardware, without
the controls for changing them:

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

Do this in a template's VM before making the template, and every VM made
from it has Entanglement.

### 9.2 Finding it in VMpire

While the VM runs, its **Ways in** section shows **Entanglement** with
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

## 10. Troubleshooting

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
  one ([section 6.7](#67-templates-from-disk-images)). "There is no
  cloud-init in this image": untick **It is a cloud image**. A download
  that fails says what the server answered; the address must be the
  image itself, not its download page.
- **Cannot log in to a VM from a cloud image:** wait until cloud-init is
  done (packages take minutes). Over SSH, use the key you gave: most cloud
  images refuse passwords over SSH. Log in as the user given in **Set up
  the guest**, not as the image's usual user (`fedora`, `debian`, …),
  which is not made. On the console, `cloud-init status --long` and
  `/var/log/cloud-init.log` say what happened
  ([section 6.8](#68-cloud-init-explained)).
- **A VM from a cloud image has no network:** the network must hand out
  addresses by DHCP. If the template was imported without cloud-init, its
  VMs get no network setup at all: import it again with **It is a cloud
  image** ticked.
- **Who did that?** See the Log page ([section 5.13](#513-the-activity-log)).
- **Logs:** `journalctl -u vmpired`, and libvirt's own logs in
  `/var/log/libvirt/qemu/` for a VM that will not start.

---

## 11. How it works

This section explains what happens behind the pages, for administrators
who want to know.

### 11.1 The pieces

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

### 11.2 A click, from browser to VM

1. The browser sends the request with the login cookie and a token that
   protects against cross-site requests.
2. vmpired finds the session and works out the user's role on that VM:
   the strongest of their own role, their groups' roles and the roles on
   a pool the VM belongs to. Administrators manage everything.
3. If the role allows it, vmpired asks libvirt (through its local socket)
   to start, stop or change the VM; QEMU does the work.
4. The page section is sent back and replaced in place; other people's
   VM lists show the change within a few seconds.

### 11.3 Storage, templates and clones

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
([section 6.8](#68-cloud-init-explained)).

### 11.4 The console

Each VM has a VNC display that QEMU serves only to libvirt: it listens on
no network port. When you open the console, the browser's noVNC opens a
WebSocket to vmpired; vmpired checks your role on that VM and the page's
origin, asks libvirt for a direct connection to the VM's display, and
passes the data back and forth. The picture travels inside VMpire's HTTPS
connection.

### 11.5 Guest information and Ways in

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

### 11.6 Figures and activity

vmpired reads the host's `/proc` and asks libvirt for all VMs' counters
every ten seconds, once for everyone looking. The last hour is kept in
memory and averages in the database, where they take a fixed space per VM
and go when they are too old. Who is logged in inside VMs (from the guest
agent) and on the host (from systemd's `loginctl`) is asked once a minute,
and only while someone looks at the dashboard or a pool.

### 11.7 Security in brief

- Accounts are VMpire's own; passwords are stored as Argon2 hashes, and
  a session cookie is stored only as a hash.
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
