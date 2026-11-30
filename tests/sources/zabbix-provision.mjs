// Fills a disposable Zabbix (scripts/test-sources-integration.sh) with fictitious hosts and
// prints an API token for them. Talks to http://127.0.0.1:8080 inside the test network only.
const URL = process.env.ZBX_HTTP ?? "http://127.0.0.1:8080/api_jsonrpc.php";
let id = 0;
let session = null;
let headerAuth = true;
async function call(method, params, auth = true) {
  const body = { jsonrpc: "2.0", method, params, id: ++id };
  const headers = { "content-type": "application/json-rpc" };
  if (auth && session) {
    if (headerAuth) headers.authorization = `Bearer ${session}`;
    else body.auth = session;
  }
  const r = await fetch(URL, { method: "POST", headers, body: JSON.stringify(body) });
  const j = await r.json();
  if (j.error) throw new Error(`${method}: ${j.error.message} ${j.error.data}`);
  return j.result;
}
// The frontend answers once the database schema exists.
for (let i = 0; ; i++) {
  try {
    const v = await call("apiinfo.version", [], false);
    const [maj, min] = v.split(".").map(Number);
    headerAuth = maj > 6 || (maj === 6 && min >= 4);
    console.error(`Zabbix ${v}`);
    break;
  } catch (e) {
    if (i > 120) throw e;
    await new Promise((r) => setTimeout(r, 2000));
  }
}
session = await call("user.login", { username: "Admin", password: "zabbix" }, false);
const web = (await call("hostgroup.create", { name: "Web IT" })).groupids[0];
const linux = (await call("hostgroup.create", { name: "Linux IT" })).groupids[0];
const iface = (ip, dns) => [{ type: 1, main: 1, useip: ip ? 1 : 0, ip: ip ?? "", dns: dns ?? "", port: "10050" }];
await call("host.create", { host: "web01", name: "Web 01", groups: [{ groupid: web }, { groupid: linux }], interfaces: iface("10.20.0.11") });
await call("host.create", { host: "db01", groups: [{ groupid: linux }], interfaces: iface(null, "db01.example.test") });
await call("host.create", { host: "old01", status: 1, groups: [{ groupid: linux }], interfaces: iface("10.20.0.99") });
const tokenid = (await call("token.create", { name: "cernux-it", userid: "1" })).tokenids[0];
const token = (await call("token.generate", [tokenid]))[0].token;
process.stdout.write(token);
