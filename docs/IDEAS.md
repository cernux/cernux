# Ideas

Features that could come next. Nothing here is promised or scheduled: each one is picked (or
dropped) when its turn comes, and gets its line in `DECISIONS.md` then. Some carry a priority
(high, medium, low, later): the order they are likely to be looked at, not a date.

## Host addresses (Proxmox VE, Zabbix and other sources)

Today a source gives one address per machine: for Proxmox VE the first usable one (IPv4 first, in
interface order, container bridges ignored), for Zabbix the host's main interface. A machine whose
address changes becomes a new host, and the old one is only flagged.

* **Persistent host identity** (high; the items below build on it): each source names its
  machines by its own identifier, so a machine whose address changes keeps its port, user,
  password-manager entry, key, sudo and AI settings.
  * Proxmox VE: source + VMID + the VM's SMBIOS UUID (`smbios1`, which changes on a clone), so a
    VMID given again after a deletion is told apart. Containers have no UUID: source + VMID +
    name, and a name and an address that change together are asked about.
  * Zabbix: source + `hostid` (never reused). A host deleted and created again gets a new one;
    its technical name (`host`) only suggests the match.
  * Files: context + address (the port is the host's own setting, not the file's). A file has no
    stable identifier, so a changed address can only be noticed through the server key.
  * A host listed by several sources keeps each one's identifier; sources that disagree on its
    address are asked about.
  * Server key: checked at the next connection, not during the sync. The same key as at the old
    address is accepted; a different one blocks like any changed key. Clones of a template may
    share a key, so the key alone never proves the identity: it only lets Cernux ask "is this
    the same machine as X?" for a host flagged as gone in the same context.
  * Confirmation is asked when the new address already belongs to another host, when the name
    and the address change together, or when sources disagree. AI permissions never move to
    another machine without it.
  * Open question: password-manager entries are only given for an address they name. After a
    change Cernux could say which entry to update (the current rule), or also accept the earlier
    addresses of a host whose server key was confirmed.
* **Choosing the address by hand** when a machine has several (high).
* **Preferred networks by CIDR** (for example `10.20.0.0/16` before anything else) (high).
* **Remembering the chosen address of each machine** across syncs, so a choice made by hand or by
  a rule stays put (high).
* **Excluded networks by CIDR** (storage, backup or cluster networks never used for SSH) (medium).
* **Preferred network interfaces** (for example `ens18` before `ens19`) (medium).

## Terminal and connections

* **Local terminal** (low): a tab with a shell on this computer (PowerShell on Windows, the account's
  shell elsewhere), with the same themes, search and separate windows; AI assistants get no access
  to it. As root or administrator: `sudo -i` on Linux and macOS (you type your password in the
  tab); on Windows only through Windows' own `sudo` (Windows 11 24H2 or later, "inline" mode) or an
  elevated window outside Cernux, never a helper running as administrator that Cernux drives.
* **Jump host (ProxyJump)**: reach internal servers through a bastion; each hop's server key is
  checked and its credential chosen as for any other host.
* **Local port forwarding (`-L`)** (high, next): on 127.0.0.1 only, shown on the tab with a Stop button.
* **Snippets**: saved commands, kept in the vault, pasted into the current tab with the usual
  safe-paste checks.
* **Host names from inventories and `~/.ssh/config`**: shown next to the address (display only).
* **RDP connections** to Windows machines (later).

## Cloud (AWS, Azure, Google Cloud)

Through the official command-line tools you are already signed in to (`aws`, `az`, `gcloud`), as
Cernux already does with `bw` and `op`: sign-in, MFA and company single sign-on stay with the
provider; Cernux asks the tool for a short-lived token, keeps it in memory only and stores no
cloud secret. Listing machines needs read-only permissions. AI assistants never see cloud tokens.

* **Cloud host sources**: EC2 instances in every region, Azure VMs in every subscription (Resource
  Graph), Compute Engine instances in each project; names, addresses and tags, grouped by account,
  region, subscription or project, and refreshed like Zabbix and Proxmox VE.
* **Short-lived logins**: EC2 Instance Connect (a temporary key accepted for 60 seconds),
  Microsoft Entra ID login for Linux VMs (a short-lived SSH certificate), Google OS Login (a key
  added to your account with an expiry date).
* **Machines without a public address**: AWS Session Manager or EC2 Instance Connect Endpoint,
  Azure Bastion (Standard or Premium tier), Google IAP TCP forwarding. Best built together with the
  jump host, which needs the same change (SSH through a tunnel instead of a direct connection).

## Security and credentials

* **Quick unlock with the system** after the inactivity lock: Windows Hello, Touch ID or the
  Linux keyring (the master password is still asked after a restart).
* **SSH certificates**: host certificates checked against a CA, logging in with user
  certificates.
* **Hardware security keys** (FIDO2, such as a YubiKey: `sk-*` keys) (medium).
* **Server keys checked through DNS**: SSHFP records signed with DNSSEC, as a second check next
  to the confirmation on first connection (low).
* **Passbolt accounts with MFA.**
* **More secret stores**: HashiCorp Vault, Azure Key Vault, AWS Secrets Manager, KeePassRPC.

## Distribution

* **Code-signed macOS app** (an Apple Developer ID), so Gatekeeper stops warning; it costs money
  every year. (Windows is done, D51.)

## Out of scope

* VNC, serial connections and X11 forwarding.
* Typing the same commands on many servers at once (mass execution).
* Accounts or cloud sync: everything stays on your computer (an encrypted backup moves it).
* Agent forwarding and dynamic (SOCKS) forwarding: they let a server use your keys or reach your
  network.
