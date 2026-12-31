# VMpire roadmap

The order of the work. VMs come first; containers and clustering wait until
the VM side is reasonably complete.

**Now and next:** a page for each template (stage 6 part 7), first after
0.8.1; then snapshots and backups (stage 8).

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
5. **Packaging** (done). systemd service, RPMs, firewall notes, a short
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
4. **Open desktop** (done, 0.3.0). A VM's Entanglement web page opened
   through the host, also for VMs on a NAT network: each VM gets a port
   of its own on the host (`desktop_ports`), where VMpire checks the
   login and the role, and goes on checking while the desktop is open.

## Stage 5: hardware, dashboard, storage and activity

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

## Stage 6: guest preparation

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

## Stage 7: assigned VMs and host logins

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

## Stage 8: snapshots and backups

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

## Stage 9: JSON API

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

## Later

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
