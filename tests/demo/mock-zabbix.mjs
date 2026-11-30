// Simulated Zabbix API for the demo video (fictitious hosts), on https://10.20.0.7/zabbix with a
// certificate from the demo CA that the demo image trusts. Answers like Zabbix 7.0 (JSON-RPC,
// token in the Authorization header). Runs in the "servers" container (root, port 443).
import https from "node:https";
import { readFileSync } from "node:fs";

const TOKEN = "Bearer 3f9a1c7e5b2d4f6081a3c5e7f9b1d3f5a7c9e1b3d5f7a9c1e3b5d7f9a1c3e5b7";
const host = (id, name, ip) => ({ hostid: String(id), host: name, name, interfaces: [{ ip, dns: "", useip: "1", main: "1", type: "1" }] });
const HOSTS = [host(10501, "web01", "10.20.0.11"), host(10502, "web02", "10.20.0.12"), host(10503, "web03", "10.20.0.13"), host(10511, "db01", "10.20.0.21"), host(10521, "cache01", "10.20.0.31")];
https
  .createServer({ cert: readFileSync("/etc/cernux-demo/zbx.crt"), key: readFileSync("/etc/cernux-demo/zbx.key") }, (req, res) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => {
      let q = {};
      try {
        q = JSON.parse(body);
      } catch {}
      const reply = (r) => {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ jsonrpc: "2.0", id: q.id ?? null, ...r }));
      };
      if (req.url !== "/zabbix/api_jsonrpc.php") return res.writeHead(404).end();
      if (q.method === "apiinfo.version") return reply({ result: "7.0.6" });
      if (req.headers.authorization !== TOKEN) return reply({ error: { code: -32602, message: "Invalid params.", data: "Not authorized." } });
      if (q.method === "host.get") return reply({ result: HOSTS });
      if (q.method === "hostgroup.get") return reply({ result: [] });
      reply({ error: { code: -32601, message: "Method not found.", data: "" } });
    });
  })
  .listen(443, "10.20.0.7");
