# What to test in VMpire 0.8.1

For test versions, the Release notes page shows this list. Lines with [x]
have passed already. Change this file with the version.

## my-vms: people's own VMs, on the host

New in 0.6.test. Choose someone who has a VM, and whose VMpire account logs in with the host's password (an account of the host itself will do).

- [ ] As root on the host, `my-vms --user NAME` shows that person's VMs, and nobody else's.
- [ ] Logged in to the host as that person, `my-vms` shows the same list, and the `ssh` command it shows works.
- [ ] Set `my_vms_user = root` and `my_vms_text = Hello` in `/etc/vmpire/vmpire.conf` and run `sudo systemctl restart vmpired`. The commands say `root@`, and your text is below the list.
- [ ] For a person without a VM, `my-vms --login` prints nothing.

## Moving the disk of a shut-off VM

Needs a host with two storage locations. Use a VM you can do without: the last step erases its changes.

- [ ] Make a VM from a template, start it, change something in it and shut it down. On its **Hardware** tab, move its disk to the other storage location.
- [ ] The Templates page still names the VM under **Used by**. The VM starts, and your change is still there.
- [ ] Shut it down. **Reset to template** works, and the change is gone.

## The Templates page

New in 0.6.test.

- [ ] Open Templates in one browser tab, and delete the last VM of a template in another. Back in the first, **Delete** can be used without a reload.
- [ ] For a template in use, the reason is beside its greyed-out **Delete** button, and the pointer over it is no spinning circle.

## Fixed addresses of deleted VMs

- [ ] Delete a pool with fixed addresses whose VMs were just running, run `sudo systemctl restart vmpired`, and make a pool with the same addresses at once. No address is said to be taken.

## After an upgrade

- [ ] The Virtual machines page has its filter box and folded pools without Ctrl+Shift+R.
- [ ] The dashboard shows the whole version, such as `0.8.1-0.7.test.el10`.

## Passed already

- [x] A template made with **Generalize**, of a VM that has the package `NetworkManager-config-server`: the VMs of a pool made from it get their fixed addresses.
- [x] **Rename** is a button beside **Start** on a VM's page.
