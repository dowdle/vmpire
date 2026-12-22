<p align="center"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="data/logo/vmpire-wordmark-dark.png">
  <img src="data/logo/vmpire-wordmark-flat.png" alt="VMpire" width="440">
</picture></p>

# VMpire

A web-based manager for KVM virtual machines, built for two kinds of
machines: **server VMs** and **end-user desktop VMs**. The name puts "VM"
and "Empire" together.

VMpire is a companion to [Entanglement](https://github.com/dowdle/entanglement), which provides
the remote graphical access: to desktop VMs, and to server VMs that have a
graphical environment installed.

Inspirations: Proxmox Virtual Environment and Cockpit's Machines add-on.

**Status: early development (stage 1 done; packages for Fedora
and Enterprise Linux 10: see [docs/INSTALL.md](docs/INSTALL.md); stage 2 done:
administrators and users, each user seeing only the VMs assigned to them,
to use or to manage; stage 3 done: groups, templates, VMs from templates, pools; stage 4 done: guest information, ways in, Entanglement's version from its /about.json).** The service runs,
logs in administrators, and creates, starts, stops, reboots, pauses,
resumes and deletes VMs; ISO images can be uploaded from the browser; each
running VM has a console in the browser (noVNC); a VM's CPUs, memory,
disks, CD, network cards, boot order and autostart can be changed from its
page (live where QEMU allows it, otherwise at its next start). See [ROADMAP.md](ROADMAP.md) for the order of the work.

## Goals

### Virtual machines (first focus)

- **Web-based management of KVM VMs on a host:** create, start, stop,
  reboot, pause, delete, and edit settings (CPU, memory, disks, network,
  boot media).
- **qcow2 disk images** for all VM storage. No advanced disk or storage
  management like Proxmox VE has; a VM's disks are qcow2 files.
  They can be in several storage locations: folders on the host's mounted
  file systems (ext4, XFS, Btrfs), such as a disk just for VMs.
- **Server VMs and desktop VMs** are both first-class. Desktop VMs are meant
  for end users to work in day to day.
- **A graphical console in the browser** for every VM, usable from
  power-on (installers, broken networks).
- **Remote desktop through Entanglement** for Linux desktop VMs, and for
  server VMs with a graphical environment, set up by the VM's manager if
  wanted; VMpire reports whether it is available, and **Open desktop** brings
  it to the browser through the host, also for VMs on a NAT network.

### Users and permissions

- **VMpire's own user accounts,** with levels ranging from administrators
  down to ordinary users.
- **Users are assigned to VMs:** the VMs they can use (connect to,
  start/stop), and separately the VMs they manage, if any.
- **Creating VMs is a permission:** a user who has it can make new VMs.

### Templates and pools

- **Any VM can be turned into a template** by a user with permission.
- **Disk images become templates too,** such as the cloud images Linux
  distributions publish (uploaded, or downloaded by VMpire with their
  checksum checked); their VMs are set up at the first start by
  cloud-init: a user, SSH keys, packages, and a disk of the size chosen.
- **Pools of VMs from a template:** each pool VM gets a small qcow2 overlay
  on top of the template's read-only base image (KVM backing files), so a
  pool is quick to create and uses little space.
- Pools are the natural way to hand out desktop VMs to groups of users.

### Later

- **LXC containers** (not yet decided). Only once the VM side is reasonably
  fleshed out and close to feature complete.
- **A connection broker** (if decided), like VMware Horizon: VMpire
  connects its users to desktop VMs from their pools, rather than leaving
  remote access entirely to each VM's manager. Stages 2 and 3 should keep
  this possible: users, pools and assignments already live in VMpire's
  database.
- **A cluster manager** for multiple VM hosts, for offline and online (live)
  migration of VMs, and perhaps of containers.

## Not goals

- Advanced storage management (LVM, ZFS, Ceph or the other storage types
  of Proxmox VE). qcow2 files are enough, in one or more folders, which
  may be on separate disks (see the roadmap's stage 5).
- Building its own remote-display protocol. Entanglement does that.

## Decisions

- **Written in Rust,** like Entanglement.
- **libvirt** manages KVM/QEMU; VMpire does not drive QEMU directly.
- **License: GPL-3.0-or-later** (see [LICENSE](LICENSE)).
- **Accounts are internal to VMpire,** separate from the host's operating
  system accounts. A VMpire user has no Linux login on the host. If an
  administrator turns it on, chosen accounts can log in with the password
  they have on the host, such as a directory's.
- **SQLite database** for VMpire's own data: accounts, levels, VM and pool
  assignments, templates and settings. It is embedded in the service, so
  there's no separate database server to install or run. libvirt remains the
  record of the VMs themselves; VMpire's database holds only what libvirt
  doesn't (who may use or manage what, pools, templates).

- **Web framework: axum** (tokio-based, like Entanglement's networking;
  WebSockets built in for the console relay).
- **Pages built on the server:** askama templates plus htmx for live
  updates; no JavaScript build chain. A JSON API alongside for scripts,
  a command-line tool and later the cluster manager.

## Graphical access: two ways in

1. **Console (out-of-band), always available.** Each VM has a libvirt VNC
   display, served by QEMU on the host. It shows the VM from power-on:
   firmware, graphical installers, and a VM whose network is down or not
   set up yet. The browser shows it with noVNC (as Proxmox VE and Cockpit
   Machines do). VMpire's service relays the WebSocket to the VM's display
   after checking that the user may use that VM; it gets the display
   straight from libvirt (`virDomainOpenGraphicsFD`), so no VNC port is
   opened on the network. Optionally a text serial console (xterm.js) for
   server VMs without graphics.
2. **Remote desktop inside the VM, set up by the VM's manager if wanted.**
   This is not a built-in VMpire feature. For Linux VMs it is Entanglement:
   entanglement-server (and optionally entanglement-web) installed inside
   the VM, for example in a desktop template, gives full remote desktop
   sessions with sound, resizing, clipboard and H.264. For Windows VMs it
   is Windows' own Remote Desktop (RDP).

### What VMpire reports about each VM

VMpire shows the people who manage a VM what it can find out, without
logging in to the guest:

- **From the QEMU guest agent** (qemu-guest-agent in the VM), through
  libvirt: the guest's operating system and version, hostname and IP
  addresses. Works for Linux and Windows guests.
- **Entanglement web access:** whether entanglement-web answers on its
  port (8443 by default). A small addition to Entanglement, an
  unauthenticated "about" reply with its name and version, would let
  VMpire recognize it for certain.
- **SSH and RDP:** whether port 22 or 3389 is open. An open SSH port alone
  does not prove Entanglement is installed.
- VMpire does not run commands inside guests (guest-agent exec): many
  distributions disable it, and it gives the host too much power inside
  the guest.

### Windows VMs

Entanglement can't reasonably be extended to Windows: its server side is
built on Linux Wayland desktops, PipeWire and Linux logins, so a Windows
version would be a separate product (and multi-user Windows sessions run
into Microsoft licensing). Windows VMs use the noVNC console and RDP.
A much later option: RDP in the browser through Apache Guacamole, linked
from VMpire rather than rebuilt.


## Installing

The **User's Guide** ([docs/USERS-GUIDE.md](docs/USERS-GUIDE.md), and as a
PDF, [docs/VMpire-Users-Guide-0.7.1.pdf](docs/VMpire-Users-Guide-0.7.1.pdf)) covers
installing, firewalls and networks, the web interface for administrators,
users who create VMs and users who use them, templates, clones and pools,
Entanglement in VMs, and how VMpire works.
[docs/INSTALL.md](docs/INSTALL.md) is the short version: installing the
package, creating the first administrator, the firewall and the settings.
`docs/build-pdf.py` rebuilds the PDF (python3-markdown and Google Chrome
or Chromium). The
packages (Fedora and Enterprise Linux 10) are built from this tree:

```
packaging/build-rpm.sh     # Fedora, Enterprise Linux 10: target/packages/*.rpm
```

## Trying it (development)

Needs Rust, `libvirt-devel`, a running libvirt and the `novnc` package
(for the console).

```
cargo build
cp data/vmpire.conf my.conf          # set state_dir to a folder you can write,
                                     # libvirt_uri to qemu:///session or test:///default,
                                     # images_dir and iso_dir to folders you can write
target/debug/vmpire-admin --config my.conf add admin
target/debug/vmpired --config my.conf
```

Then open `https://HOST:9443/` (the certificate is self-signed until you
configure your own). `cargo test` uses libvirt's built-in test driver and
touches no real VMs.
