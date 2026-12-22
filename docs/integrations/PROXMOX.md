# Proxmox VE

Cernux can list the virtual machines and containers of your Proxmox VE servers, each with its
name and IP address, and keep the list in sync. New guests appear by themselves; guests that
disappear are marked for you to review, never deleted on their own.

Cernux only reads from Proxmox. It never starts, stops or changes anything.

**Tested with:** a simulated Proxmox VE API that answers like the documented one (no real
Proxmox was available). Please tell us how it works with yours.

## Setting it up

1. **Create an API token in Proxmox.** In the Proxmox web interface, open *Datacenter ›
   Permissions › API Tokens › Add*:
   * pick a user (for example a dedicated `cernux@pve` user) and a token ID (for example `sync`);
   * copy the **secret**: Proxmox shows it only once.

2. **Give the token read-only permissions.** In *Datacenter › Permissions › Add › API Token
   Permission*, give the token the **PVEAuditor** role on `/`. That lets it see the guests and
   their configuration, nothing more.

   For the addresses of *virtual machines*, Proxmox asks the QEMU guest agent running inside
   them. Reading that needs one more privilege: **VM.GuestAgent.Audit** on Proxmox VE 9, or
   **VM.Monitor** on Proxmox VE 8. (Containers do not need the agent.)

3. **Add Proxmox VE in Cernux.** Open *Settings › Lists › + Proxmox VE* and fill in:
   * **Server address:** `https://your-server:8006` (any node of the cluster).
   * **Token ID:** `user@realm!tokenid`, for example `cernux@pve!sync`.
   * **Token secret:** the secret from step 1.
   * **Only these tags or pools** (optional): for example `web, prod` (guests with any of these
     tags) or `pool:infra` (guests of that pool). Leave it empty for every guest you can see.
   * **Keep in sync** and **Show the hosts in**, as you prefer.

4. Click **Test connection**. A fresh Proxmox install uses a self-signed certificate: see below.
   Then click **Save**.

## The certificate of a fresh install

Proxmox creates its own certificate when it is installed, so your computer does not know it.
**Test connection** shows its SHA-256 fingerprint. Compare it with the one Proxmox shows: select
the node, then *System › Certificates*, and look at `pve-ssl.pem` (or at your own certificate if
you installed one). Only if they are identical, click **They are identical: trust this
certificate**. Cernux then trusts exactly that certificate for this server, and warns you if it
ever changes (a renewal, or someone in between).

## Which address does Cernux use?

* **Running virtual machines:** the addresses reported by the QEMU guest agent. Install
  `qemu-guest-agent` in the VM and enable *QEMU Guest Agent* in its options.
* **Running containers:** the addresses of their network interfaces.
* **Otherwise** (stopped guests, or no agent): the static address in the configuration, the
  cloud-init `ipconfig` of a VM or the `ip=` of a container's network device. DHCP has no
  address to read.
* **Still listed, but no address now** (stopped with DHCP, agent not answering, node offline):
  the last address Cernux saw, so the guest stays in the list. It is not used once another guest
  has that address, nor for a new guest that got the number of a deleted one. Guests on a node
  that is not online are not asked.
* **Two guests report the same address:** a guest says its own address, so one could claim
  another's. The guest that had it at the last sync keeps it, and the other one is not listed. If
  that does not settle it (both are new, or both had it), the host shows both names: "a or b".

Cernux prefers IPv4, and ignores loopback, link-local and container-engine interfaces
(`docker0`, `br-…`, `veth…`). Templates are never listed. Guests with no address at all are
counted as "without an address".

The guest's name in Proxmox becomes its name in Cernux. If you rename it in Cernux, your name
stays.

## Where the token lives

Exactly as for Zabbix: inside Cernux's encrypted data, never shown again, sent only to the
configured server, deleted if you change the server, the token ID, the CA file or the
certificate you confirmed (after confirming a renewed certificate, enter the token again), and
left out of backups made without credentials.

## When something goes wrong

| What you see | What to do |
|---|---|
| "Proxmox refused the API token" | Check the token ID (`user@realm!tokenid`) and the secret, and that the token has not expired. |
| "The token may not list the guests" | Give it the PVEAuditor role on `/`. |
| Many guests "without an address" | Install and enable the QEMU guest agent, and give the token VM.GuestAgent.Audit (9) or VM.Monitor (8). |
| "No Proxmox VE API at …" | Check the address and the port (usually 8006). |
| "The server listed no hosts this time" | Nothing was changed. Check the token's permissions and the filter. |
| "… did not give the guests' addresses within 10 minutes" | Nothing was changed. Use a filter (tags or `pool:name`) or check the nodes. |

## How it works (for the curious)

Cernux reads `/api2/json/cluster/resources?type=vm` (this also works on a single node), then, for
each guest, `agent/network-get-interfaces` (VMs), `interfaces` (containers) or `config`, eight at
a time, skipping guests of nodes that `/cluster/resources?type=node` shows as not online. Every
call is a GET with the `Authorization: PVEAPIToken=…` header. A guest whose call fails keeps its
last known address; if more than half fail, the sync fails and nothing changes.

## Validation

- [x] Simulated API: VMs with the guest agent, containers, stopped VM with a cloud-init address,
  VM without an address, templates skipped, tag filter, wrong token, self-signed certificate,
  last known addresses, offline node, a failing guest, most guests failing, the 10-minute limit
  (unit tests, and the GUI test "Settings > Lists: Proxmox VE")
- [ ] A real Proxmox VE 8 cluster (please report)
- [ ] A real Proxmox VE 9 cluster (please report)
