# Zabbix

If Zabbix already monitors your servers, Cernux can list them for you. Each monitored host
appears in the sidebar with its name and address, and the list follows Zabbix: new hosts show up
by themselves, and hosts Zabbix no longer has are marked for you to review (never deleted on
their own).

Cernux only reads from Zabbix. It never changes anything there.

**Tested with:** real Zabbix 7.0 LTS and 6.0 LTS servers. Zabbix 5.4 and later should work (API
tokens appeared in 5.4).

## Setting it up

1. **Create an API token in Zabbix.** Log in to the Zabbix web interface, open *User settings ›
   API tokens › Create API token*, give it a name ("Cernux") and, if you like, an expiry date.
   Copy the token: Zabbix shows it only once.

   The token acts as the user who created it. A user who can *read* the host groups you want is
   enough; it does not need to be an administrator.

2. **Add Zabbix in Cernux.** Open *Settings › Lists › + Zabbix* and fill in:
   * **Server address:** the address of the Zabbix web interface, for example
     `https://zabbix.example.com/zabbix`. (The full API address, ending in `api_jsonrpc.php`,
     works too.)
   * **API token:** the token from step 1.
   * **Only these host groups** (optional): for example `Linux servers, Web`. Leave it empty to
     list every host you can see.
   * **Keep in sync:** how often Cernux asks Zabbix again while it is unlocked.
   * **Show the hosts in:** a new list (and its context), or an existing one.

3. Click **Test connection**. Cernux shows how many hosts it found and a few of their names. Then
   click **Save**.

## Which address does Cernux use?

For each *monitored* host (disabled hosts are left out), Cernux takes the host's default
interface: the agent interface first, then SNMP, IPMI and JMX. If that interface connects by IP,
you get the IP; if it connects by DNS name, you get the name. Interfaces that only point to the
machine itself (`127.0.0.1`) are skipped, and counted as "without an address".

The host's visible name in Zabbix becomes its name in Cernux. If you rename a host in Cernux, your
name stays; Cernux only updates names it set itself.

## Self-signed certificates

If your Zabbix server uses a certificate your computer does not trust yet (self-signed, or from
your company's own certificate authority), **Test connection** tells you so and shows the
certificate's SHA-256 fingerprint. Compare it with the real one (ask the Zabbix administrator, or
look at the certificate in your browser). Only if they are identical, click **They are
identical: trust this certificate**. Cernux then trusts exactly that certificate for this
server, and warns you if it ever changes.

If you have your company's CA certificate as a file, you can select it instead in **CA certificate
file**. Certificates already trusted by your operating system work without anything to do.

Plain `http://` is only accepted for a Zabbix running on your own computer: the token would
otherwise travel across the network in the clear.

## Where the token lives

The token is stored inside Cernux's encrypted data, like everything else. It is never shown in
the window again, never written to logs, and sent only to the server you configured. If you
change the server address, the CA file or the certificate you confirmed, the token is deleted
and Cernux asks for it again, so it can never end up at another server by mistake. Backups made "without credentials" leave it out.

## When something goes wrong

| What you see | What to do |
|---|---|
| "Zabbix refused the API token" | The token is wrong, expired or disabled. Create a new one and edit the source. |
| "No Zabbix API at …" | Check the address: it is the web interface's address, usually ending in `/zabbix`. |
| "Zabbix has no host group named …, or the token may not see it." | Nothing was changed. Check the spelling of that group (it must match exactly), and that the token's user can read it. One missing group is enough: the list would otherwise lose its hosts. |
| "… is too old" | API tokens need Zabbix 5.4 or later. |
| Some hosts are "without an address" | Their default interface has no usable IP or DNS name. |
| "The server listed no hosts this time" | Nothing was changed. Check the token's permissions (the user's host groups) and the filter. |

## How it works (for the curious)

Cernux calls three read-only methods of the Zabbix JSON-RPC API: `apiinfo.version`,
`hostgroup.get` (only when you filter by group) and `host.get`. From Zabbix 6.4 the token goes in
the `Authorization: Bearer` header, before 6.4 in the request itself, as each version expects.

## Validation

- [x] Zabbix 7.0.32 and 6.0.49 in Docker: hosts listed, group filter, disabled hosts left out,
  DNS interfaces, wrong token reported, self-signed certificate confirmed by its fingerprint
  (`scripts/test-sources-integration.sh`)
- [ ] A real production Zabbix (please report)
- [ ] Zabbix 7.2 and later (the token can only go in the header there, which Cernux does)
