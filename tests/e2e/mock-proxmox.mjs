// Simulated Proxmox VE API for the GUI tests (fictitious guests). HTTPS with the self-signed
// certificate given in PVE_CERT / PVE_KEY, on 127.0.0.1:PVE_PORT. Checks the API token header.
import https from "node:https";
import { readFileSync } from "node:fs";

const TOKEN = "PVEAPIToken=cernux@pve!e2e=0f0e0d0c-0b0a-0908-0706-050403020100";
const routes = {
  "/api2/json/cluster/resources?type=vm": { data: [
    { type: "qemu", vmid: 101, name: "pve-web01", node: "pve1", status: "running" },
    { type: "lxc", vmid: 201, name: "pve-dns01", node: "pve1", status: "running" },
    { type: "qemu", vmid: 900, name: "template", node: "pve1", status: "stopped", template: 1 },
  ] },
  "/api2/json/nodes/pve1/qemu/101/agent/network-get-interfaces": { data: { result: [
    { name: "lo", "ip-addresses": [{ "ip-address": "127.0.0.1" }] },
    { name: "ens18", "ip-addresses": [{ "ip-address": "198.51.100.21" }] },
  ] } },
  "/api2/json/nodes/pve1/lxc/201/interfaces": { data: [{ name: "eth0", inet: "198.51.100.53/24" }] },
};
https
  .createServer({ cert: readFileSync(process.env.PVE_CERT), key: readFileSync(process.env.PVE_KEY) }, (req, res) => {
    if (req.headers.authorization !== TOKEN) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end('{"data":null}');
    }
    const body = routes[req.url];
    res.writeHead(body ? 200 : 404, { "content-type": "application/json" });
    res.end(JSON.stringify(body ?? { data: null }));
  })
  .listen(Number(process.env.PVE_PORT ?? 18006), "127.0.0.1", () => console.log("mock proxmox ready"));
