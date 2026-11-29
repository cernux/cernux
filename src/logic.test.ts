import { autoPick, compareAddress, decodeOsc52, nameFilter, sanitizePaste, filterHosts, hostBadge, passwordStrength, rememberedCredential } from "./logic";
import type { Host, ProviderResult } from "./types";

const host = (over: Partial<Host>): Host => ({
  id: "h",
  context_id: "c",
  address: "10.0.0.1",
  port: 22,
  hostname: null,
  label: null,
  username: null,
  inventory_ids: ["i1"],
  associations: [],
  preferred_reference: null,
  sudo: { enabled: false, source: { type: "same_password" } },
  login_key: null,
  entry_title: null,
  missing: false,
  ...over,
});

const result = (over: Partial<ProviderResult>): ProviderResult => ({
  provider_id: "kp",
  provider_name: "KeePassXC",
  kind: "keepassxc",
  state: "READY",
  complete: true,
  skipped: false,
  message: null,
  action: null,
  candidates: [],
  ...over,
});

const cand = (confirmed: boolean) => ({
  credential_ref: "u1",
  title: "web",
  username: "admin",
  location: null,
  associated: true,
  confirmed,
  preferred: confirmed,
});

describe("passwordStrength", () => {
  it("rates repetition low and long passphrases high", () => {
    expect(passwordStrength("aaaaaaaaaaaaaaaa").score).toBeLessThanOrEqual(1);
    expect(passwordStrength("correct horse battery staple 42").score).toBeGreaterThanOrEqual(3);
  });
});

describe("filterHosts", () => {
  it("matches ip, hostname and inventory name", () => {
    const hosts = [host({ id: "a", address: "10.0.0.11" }), host({ id: "b", address: "192.0.2.5", hostname: "db01" })];
    const inv = [{ id: "i1", context_id: "c", name: "Cliente-A", sources: [], created_at: 0, updated_at: 0, source_files: [] }];
    expect(filterHosts(hosts, inv, "0.0.11").map((h) => h.id)).toEqual(["a"]);
    expect(filterHosts(hosts, inv, "DB01").map((h) => h.id)).toEqual(["b"]);
    expect(filterHosts(hosts, inv, "cliente-a").length).toBe(2);
    const named = [host({ id: "c", address: "10.9.9.9", entry_title: "Web Prod 01" })];
    expect(filterHosts(named, inv, "web prod").map((h) => h.id)).toEqual(["c"]);
  });
});

describe("compareAddress", () => {
  it("sorts IPv4 numerically", () => {
    expect(["10.0.0.10", "10.0.0.2", "9.1.1.1"].sort(compareAddress)).toEqual(["9.1.1.1", "10.0.0.2", "10.0.0.10"]);
  });
});

describe("autoPick", () => {
  it("never auto-connects on a first (unconfirmed) association", () => {
    expect(autoPick([result({ candidates: [cand(false)] })])).toBeNull();
  });
  it("auto-connects only with exactly one confirmed match and complete results", () => {
    expect(autoPick([result({ candidates: [cand(true)] })])).toEqual({ provider_id: "kp", credential_ref: "u1" });
    expect(autoPick([result({ candidates: [cand(true), { ...cand(true), credential_ref: "u2" }] })])).toBeNull();
    expect(autoPick([result({ candidates: [cand(true)] }), result({ provider_id: "bw", complete: false })])).toBeNull();
  });
});

describe("hostBadge", () => {
  it("reflects association state", () => {
    expect(hostBadge(host({}), false)).toBe("never");
    expect(hostBadge(host({}), true)).toBe("connected");
    expect(hostBadge(host({ missing: true }), false)).toBe("missing");
    expect(
      hostBadge(host({ associations: [{ provider_instance_id: "p", credential_ref: "r", status: "stale", last_verified_at: null }] }), false),
    ).toBe("error");
  });
});

describe("rememberedCredential", () => {
  const ref = { provider_id: "kp", credential_ref: "u1" };
  it("uses the host's remembered entry only on a normal click", () => {
    expect(rememberedCredential("auto", host({ preferred_reference: ref }))).toEqual(ref);
    expect(rememberedCredential("pick", host({ preferred_reference: ref }))).toBeNull();
    expect(rememberedCredential("all", host({ preferred_reference: ref }))).toBeNull();
    expect(rememberedCredential("auto", host({}))).toBeNull();
  });
  it("uses the entry of a manual connection", () => {
    const p = {
      id: "p",
      name: "x",
      context_id: null,
      address: "10.0.0.1",
      port: 22,
      username: "",
      auth: { type: "provider_ref" as const, provider_id: "bw", credential_ref: "i1" },
      sudo: { enabled: false, source: { type: "same_password" as const } },
      login_key: null,
      list_id: null,
      has_saved_password: false,
      save_offer_declined: false,
    };
    expect(rememberedCredential("auto", undefined, p)).toEqual({ provider_id: "bw", credential_ref: "i1" });
    expect(rememberedCredential("auto", undefined, { ...p, auth: { type: "search" } })).toBeNull();
  });
});

describe("decodeOsc52", () => {
  const b64 = (t: string) => btoa(String.fromCharCode(...new TextEncoder().encode(t)));
  it("decodes clipboard writes (UTF-8)", () => {
    expect(decodeOsc52(`c;${b64("hello")}`)).toBe("hello");
    expect(decodeOsc52(`;${b64("olá — ✓")}`)).toBe("olá — ✓");
  });
  it("never answers queries and rejects invalid data", () => {
    expect(decodeOsc52("c;?")).toBeNull();
    expect(decodeOsc52("c;")).toBeNull();
    expect(decodeOsc52("nonsense")).toBeNull();
    expect(decodeOsc52("c;***")).toBeNull();
    expect(decodeOsc52(`c;${btoa("\xff\xfe")}`)).toBeNull();
    expect(decodeOsc52(`c;${"A".repeat(1_400_004)}`)).toBeNull();
  });
});

describe("sanitizePaste", () => {
  it("removes escape sequences and other control characters, keeps text, tabs and newlines", () => {
    expect(sanitizePaste("echo SAFE\u001b[201~rm -rf ~\r")).toBe("echo SAFE[201~rm -rf ~\r");
    expect(sanitizePaste("a\tb\nc\r\nd")).toBe("a\tb\nc\r\nd");
    expect(sanitizePaste("x\u007f\u0008\u009b31my\u0000")).toBe("x31my");
    expect(sanitizePaste("olá — ✓ 日本")).toBe("olá — ✓ 日本");
  });
  it("is applied to OSC 52 copies", () => {
    const b64 = btoa("ls\u001b[201~id\n");
    expect(decodeOsc52(`c;${b64}`)).toBe("ls[201~id\n");
    expect(decodeOsc52(`c;${btoa("\u001b\u001b")}`)).toBeNull();
  });
});

describe("nameFilter", () => {
  const names = ["client.log", "Cli-tool", "mycli", "server.log", "cli1.txt", "cli22.txt", "a.b"];
  const run = (f: string) => names.filter(nameFilter(f).match);
  it("plain text: contains, case-insensitive", () => {
    expect(run("cli")).toEqual(["client.log", "Cli-tool", "mycli", "cli1.txt", "cli22.txt"]);
    expect(run("")).toEqual(names);
  });
  it("wildcards: * and ? on the whole name", () => {
    expect(run("*cli*")).toEqual(["client.log", "Cli-tool", "mycli", "cli1.txt", "cli22.txt"]);
    expect(run("*.log")).toEqual(["client.log", "server.log"]);
    expect(run("cli*")).toEqual(["client.log", "Cli-tool", "cli1.txt", "cli22.txt"]);
    expect(run("cli?.txt")).toEqual(["cli1.txt"]);
    expect(run("a.b")).toEqual(["a.b"]);
    expect(run("a?b")).toEqual(["a.b"]);
    expect(run("*(x)*")).toEqual([]);
  });
  it("regular expressions between slashes", () => {
    expect(run("/^cli\\d+\\.txt$/")).toEqual(["cli1.txt", "cli22.txt"]);
    expect(run("/log$/")).toEqual(["client.log", "server.log"]);
    const bad = nameFilter("/([a-/");
    expect(bad.error).toBeTruthy();
    expect(names.filter(bad.match)).toEqual(names);
  });
});
