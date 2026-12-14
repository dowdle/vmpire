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

## Stage 3: templates and pools

- Turn a VM into a template (its disk becomes a read-only base image).
- Create pools of VMs from a template, each VM a qcow2 overlay on the base.
- Assign pools, or VMs within them, to users and groups.

## Stage 4: guest awareness

- Read guest information through the QEMU guest agent (via libvirt): OS
  and version, hostname, IP addresses.
- Report to a VM's managers whether Entanglement web access, SSH or RDP is
  available in the guest.
- In Entanglement: a small unauthenticated "about" reply from
  entanglement-web (name, version) so VMpire can recognize it.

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
