import { autoPick, compareAddress, filterHosts, hostBadge, passwordStrength } from "./logic";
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
    const inv = [{ id: "i1", context_id: "c", name: "Cliente-A", sources: [], created_at: 0, updated_at: 0 }];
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
    expect(
      hostBadge(host({ associations: [{ provider_instance_id: "p", credential_ref: "r", status: "stale", last_verified_at: null }] }), false),
    ).toBe("error");
  });
});
