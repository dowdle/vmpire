# VMpire roadmap

The order of the work. VMs come first; containers and clustering wait until
the VM side is reasonably complete.

## Stage 1: single-host VM management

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
5. **Packaging** (done). systemd service, RPM and .deb, firewall notes, a short
   guide.

## Stage 2: users and permissions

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

## Stage 3: groups, templates and pools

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

## Stage 4: guest awareness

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

## Later

- **LXC containers** (to be decided), once the VM side is reasonably
  complete.
- **Connection broker** (if decided), like VMware Horizon: users log in to
  VMpire and are connected to a desktop VM from their pools (assigned or
  next free), with VMs started on demand and sessions tracked. It would
  hand out Entanglement or RDP connections.
- **RDP in the browser** for Windows VMs through Apache Guacamole (much
  later; linked from VMpire, not rebuilt).
- **Cluster manager** for several VM hosts: offline and online (live)
  migration of VMs, and perhaps containers.
