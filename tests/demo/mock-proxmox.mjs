// Simulated Proxmox VE node for the demo video (fictitious guests), on https://10.20.0.8:8006
// with the self-signed certificate made by gui.sh. Checks the demo API token.
import https from "node:https";
import { readFileSync } from "node:fs";

const TOKEN = "PVEAPIToken=cernux@pve!demo=7d1c2a90-5b3e-4f6a-9c8d-1e2f3a4b5c6d";
const agent = (ip) => ({ data: { result: [{ name: "lo", "ip-addresses": [{ "ip-address": "127.0.0.1" }] }, { name: "ens18", "ip-addresses": [{ "ip-address": ip }] }] } });
const routes = {
  "/api2/json/cluster/resources?type=vm": { data: [
    { type: "qemu", vmid: 301, name: "stg-web01", node: "pve1", status: "running", tags: "staging;web" },
    { type: "qemu", vmid: 302, name: "stg-db01", node: "pve1", status: "running", tags: "staging;db" },
    { type: "lxc", vmid: 401, name: "stg-cache01", node: "pve1", status: "running", tags: "staging" },
    { type: "qemu", vmid: 9000, name: "debian-12-template", node: "pve1", status: "stopped", template: 1 },
  ] },
  "/api2/json/nodes/pve1/qemu/301/agent/network-get-interfaces": agent("10.30.0.11"),
  "/api2/json/nodes/pve1/qemu/302/agent/network-get-interfaces": agent("10.30.0.21"),
  "/api2/json/nodes/pve1/lxc/401/interfaces": { data: [{ name: "eth0", inet: "10.30.0.31/24" }] },
};
https
  .createServer({ cert: readFileSync(process.env.PVE_CERT), key: readFileSync(process.env.PVE_KEY) }, (req, res) => {
    const ok = req.headers.authorization === TOKEN;
    const body = ok ? routes[req.url] : null;
    res.writeHead(!ok ? 401 : body ? 200 : 404, { "content-type": "application/json" });
    res.end(JSON.stringify(body ?? { data: null }));
  })
  .listen(8006, "10.20.0.8");
