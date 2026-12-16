import {
  parseQuickTarget,
  authKeepsPassword,
  autoPick,
  changedAi,
  clipboardPreview,
  compareAddress,
  countChars,
  decodeOsc52,
  INPUT_CHUNK_BYTES,
  isTerminalReport,
  hasControlChars,
  nameFilter,
  opensAsProgram,
  PASTE_END,
  PASTE_START,
  pasteLines,
  sanitizePaste,
  filterHosts,
  hostBadge,
  passwordStrength,
  portNumber,
  profileMatches,
  rememberedCredential,
  sortByAddress,
  splitInput,
  splitUtf8,
} from "./logic";
import { hopped } from "./components/sftp/model";
import type { Host, ProfileAuth, ProviderResult } from "./types";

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
  sudo: { enabled: false, source: { type: "same_password" }, method: "sudo_i" },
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
    const inv = [{ id: "i1", context_id: "c", name: "Cliente-A", sources: [], created_at: 0, updated_at: 0, source_files: [], live_sources: [] }];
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
  it("sorts IPv6 numerically (\"::\" expanded), after IPv4 and before names", () => {
    const list = ["web10", "2001:db8::10", "::1", "fe80::1%eth0", "10.0.0.1", "2001:db8::2", "web2", "::ffff:10.0.0.1", "2001:db8:0:0:0:0:0:3", "Web1"];
    expect([...list].sort(compareAddress)).toEqual([
      "10.0.0.1",
      "::1",
      "::ffff:10.0.0.1",
      "2001:db8::2",
      "2001:db8:0:0:0:0:0:3",
      "2001:db8::10",
      "fe80::1%eth0",
      "Web1",
      "web2",
      "web10",
    ]);
  });
  it("is a consistent total order (antisymmetric, transitive, never NaN)", () => {
    const xs = ["::", "::1", "1::", "a::b", "1:2:3:4:5:6:7:8", "1::8", "::ffff:1.2.3.4", "1.2.3.4", "10.0.0.1", "300.1.1.1", ":::", "1:::2", "host", "Host", "a.b", "[::2]", "", "fe80::1%1"];
    for (const a of xs)
      for (const b of xs) {
        const d = compareAddress(a, b);
        expect(Number.isNaN(d)).toBe(false);
        expect(Math.sign(d)).toBe(-Math.sign(compareAddress(b, a)) || 0);
        if (a !== b) expect(d).not.toBe(0);
        for (const c of xs) if (d < 0 && compareAddress(b, c) < 0) expect(compareAddress(a, c)).toBeLessThan(0);
      }
  });
  it("sortByAddress sorts a copy by the address of each item", () => {
    const items = [{ a: "10.0.0.10" }, { a: "::2" }, { a: "10.0.0.9" }];
    const sorted = sortByAddress(items, (x) => x.a);
    expect(sorted.map((x) => x.a)).toEqual(["10.0.0.9", "10.0.0.10", "::2"]);
    expect(items[0].a).toBe("10.0.0.10");
  });
});

describe("isTerminalReport (answers dropped during a replay, keys kept)", () => {
  it("recognises answers to queries", () => {
    for (const r of ["\x1b[12;40R", "\x1b[?1;2c", "\x1b[>0;276;0c", "\x1b[0n", "\x1b[?2004;1$y", "\x1b]11;rgb:0000/0000/0000\x1b\\", "\x1b]10;rgb:ffff/ffff/ffff\x07", "\x1bP1$r0m\x1b\\", "\x1b[1;1R\x1b[0n"])
      expect(isTerminalReport(r), JSON.stringify(r)).toBe(true);
  });
  it("lets the user's keys through", () => {
    for (const k of ["a", "ls\r", "\r", "\x03", "\x1b[A", "\x1b[3~", "\x1bOP", "\x1b[200~text\x1b[201~", "\x1b", "n", "R", "\x1b[1;5C"])
      expect(isTerminalReport(k), JSON.stringify(k)).toBe(false);
  });
});

describe("splitInput (pastes larger than the backend accepts at once)", () => {
  const utf8 = (s: string) => new TextEncoder().encode(s).length;
  it("leaves normal input alone", () => {
    expect(splitInput("ls -la\r")).toEqual(["ls -la\r"]);
    const big = "x".repeat(INPUT_CHUNK_BYTES);
    expect(splitInput(big)).toEqual([big]);
  });
  it("splits by UTF-8 size, never inside a surrogate pair, without losing anything", () => {
    const text = "a😀é€".repeat(100_000);
    const parts = splitInput(text);
    expect(parts.length).toBeGreaterThan(1);
    expect(parts.join("")).toBe(text);
    for (const p of parts) {
      expect(utf8(p)).toBeLessThanOrEqual(INPUT_CHUNK_BYTES);
      const first = p.charCodeAt(0);
      const last = p.charCodeAt(p.length - 1);
      expect(first >= 0xdc00 && first <= 0xdfff).toBe(false);
      expect(last >= 0xd800 && last <= 0xdbff).toBe(false);
    }
    expect(splitUtf8("😀😀😀", 4)).toEqual(["😀", "😀", "😀"]);
    expect(splitUtf8("😀", 2)).toEqual(["😀"]);
    expect(splitUtf8("", 10)).toEqual([]);
  });
  it("keeps a bracketed paste's start marker in the first piece and its end marker in the last", () => {
    const body = "echo hi\r".repeat(100_000);
    const parts = splitInput(PASTE_START + body + PASTE_END);
    expect(parts.length).toBeGreaterThan(2);
    expect(parts[0].startsWith(PASTE_START)).toBe(true);
    expect(parts[parts.length - 1].endsWith(PASTE_END)).toBe(true);
    expect(parts.slice(1).some((p) => p.includes(PASTE_START))).toBe(false);
    expect(parts.slice(0, -1).some((p) => p.includes(PASTE_END))).toBe(false);
    expect(parts.join("")).toBe(PASTE_START + body + PASTE_END);
    for (const p of parts) expect(utf8(p)).toBeLessThanOrEqual(INPUT_CHUNK_BYTES);
  });
});

describe("clipboardPreview (OSC 52)", () => {
  it("shows invisible and direction-changing characters", () => {
    const p = clipboardPreview("ls\u202E txt.exe\u200B \uFEFFx\u2066y\u2069 \u{E0041}");
    expect(p.text).toBe("ls⟨U+202E⟩ txt.exe⟨U+200B⟩ ⟨U+FEFF⟩x⟨U+2066⟩y⟨U+2069⟩ ⟨U+E0041⟩");
    expect(p.hidden).toBe(6);
    expect(p.truncated).toBe(false);
  });
  it("leaves ordinary text, emoji and accents alone", () => {
    const t = "olá — ✓ ❤️ 日本\tend\n";
    expect(clipboardPreview(t)).toEqual({ text: t, chars: countChars(t), truncated: false, hidden: 0 });
  });
  it("says when it is truncated and counts characters, not UTF-16 units", () => {
    const p = clipboardPreview("😀".repeat(500), 400);
    expect(p.chars).toBe(500);
    expect(p.truncated).toBe(true);
    expect(countChars(p.text)).toBe(400);
    expect(countChars("a😀b")).toBe(3);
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
      sudo: { enabled: false, source: { type: "same_password" as const }, method: "sudo_i" as const },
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

describe("parseQuickTarget (quick connect from the search)", () => {
  it("reads user, address and port", () => {
    expect(parseQuickTarget("root@10.0.0.5")).toEqual({ username: "root", address: "10.0.0.5", port: null });
    expect(parseQuickTarget(" ssh://deploy@web01.example.com:2222 ")).toEqual({ username: "deploy", address: "web01.example.com", port: 2222 });
    expect(parseQuickTarget("10.0.0.5:22")).toEqual({ username: "", address: "10.0.0.5", port: 22 });
    expect(parseQuickTarget("[fe80::1]:2200")).toEqual({ username: "", address: "fe80::1", port: 2200 });
    expect(parseQuickTarget("admin@fe80::1")).toEqual({ username: "admin", address: "fe80::1", port: null });
    expect(parseQuickTarget("me@corp.local@jump.example")).toEqual({ username: "me@corp.local", address: "jump.example", port: null });
    expect(parseQuickTarget("pi@raspberrypi")).toEqual({ username: "pi", address: "raspberrypi", port: null });
  });
  it("leaves searches alone", () => {
    for (const q of ["web", "prod db", "", "-x@host.a", "host:99999", "host:ab", "a@", "@host.a", "bad_host.example", "x;y.com"])
      expect(parseQuickTarget(q)).toBeNull();
  });
});


describe("opensAsProgram", () => {
  it("asks for types that run programs", () => {
    for (const n of ["setup.exe", "Run.BAT", "x.ps1", "a.lnk", "evil.txt.exe", "tool.exe. ", "s.sh", "app.desktop", "pkg.deb", "y.py", "z.jar", "d.iso", "go.command", ".hidden.vbs"])
      expect(opensAsProgram(n), n).toBe(true);
  });
  it("not for documents, logs, configuration or names without an extension", () => {
    for (const n of ["notes.txt", "app.log", "nginx.conf", "photo.JPG", "report.pdf", "Makefile", "exe", "bashrc", ".bashrc", "data.json", "exe.txt"])
      expect(opensAsProgram(n), n).toBe(false);
  });
});

describe("hasControlChars", () => {
  it("finds line breaks, escapes and bidi controls", () => {
    for (const t of ["a\nb", "a\rb", "x\u001b[201~", "tab\there", "\u0085", "evil\u202Etxt.exe", "\u2066x"]) expect(hasControlChars(t), JSON.stringify(t)).toBe(true);
  });
  it("accepts ordinary paths", () => {
    for (const t of ["/home/u/notes.txt", "C:\\Users\\u\\a b.txt", "résumé (1).pdf", "日本語.log"]) expect(hasControlChars(t), t).toBe(false);
  });
});

describe("manual connections in the search", () => {
  const p = { name: "Router", address: "10.1.1.1", username: "admin" };
  it("trims the text and looks in the list's name, as for hosts", () => {
    expect(profileMatches(p, "Client B", " router ")).toBe(true);
    expect(profileMatches(p, "Client B", "client b")).toBe(true);
    expect(profileMatches(p, "", "client b")).toBe(false);
    expect(profileMatches(p, "", "  ")).toBe(true);
  });
});

describe("portNumber", () => {
  it("accepts 1 to 65535 only", () => {
    expect(["22", " 2222 ", "65535"].map(portNumber)).toEqual([22, 2222, 65535]);
    expect(["", "0", "65536", "99999", "123456", "a"].map(portNumber)).toEqual([null, null, null, null, null, null]);
  });
});

describe("changedAi", () => {
  it("only the assistants changed in the editor; a removed setting is the default", () => {
    const was = { a: { access: "approve", tab: "read" }, b: { access: "free", tab: "none", root: true } } as const;
    expect(changedAi(was, was)).toBeUndefined();
    expect(changedAi({}, { c: { access: "ask", tab: "none" } })).toBeUndefined();
    expect(changedAi(was, { a: was.a })).toEqual({ b: { access: "ask", tab: "none" } });
    expect(changedAi(was, { a: was.a, b: { access: "free", tab: "none" } })).toEqual({ b: { access: "free", tab: "none" } });
  });
});

describe("authKeepsPassword", () => {
  const entry = (credential_ref: string): ProfileAuth => ({ type: "provider_ref", provider_id: "kp", credential_ref });
  it("as the backend: ways that use it, or the same manager login", () => {
    expect(authKeepsPassword({ type: "saved_password" }, { type: "agent", fingerprint: null }, "")).toBe(true);
    expect(authKeepsPassword({ type: "saved_password" }, { type: "ask_password" }, "u")).toBe(false);
    expect(authKeepsPassword({ type: "saved_password" }, entry("1"), "u")).toBe(false);
    expect(authKeepsPassword(entry("1"), entry("1"), "")).toBe(true);
    expect(authKeepsPassword(entry("1"), entry("2"), "")).toBe(false);
    expect(authKeepsPassword(entry("1"), entry("2"), "u")).toBe(true);
  });
});

describe("SFTP folder history", () => {
  it("back, forward and several steps at once keep every folder", () => {
    let h = hopped({ back: [], fwd: [] }, "/a", "push");
    h = hopped(h, "/b", "push");
    expect(h).toEqual({ back: ["/a", "/b"], fwd: [] }); // now in /c
    expect(hopped(h, "/c", { dir: "back", n: 1 })).toEqual({ back: ["/a"], fwd: ["/c"] });
    const two = hopped(h, "/c", { dir: "back", n: 2 }); // now in /a
    expect(two).toEqual({ back: [], fwd: ["/c", "/b"] });
    expect(hopped(two, "/a", { dir: "fwd", n: 2 })).toEqual({ back: ["/a", "/b"], fwd: [] });
    expect(hopped(two, "/a", "push")).toEqual({ back: ["/a"], fwd: [] });
  });
});

test("a paste of several lines is asked about only where each line would run", () => {
  expect(pasteLines("a\nb", false)).toBe(2);
  expect(pasteLines("a\r\nb\rc\n", false)).toBe(3);
  expect(pasteLines("a\nb", true)).toBe(0);
  expect(pasteLines("a\n", false)).toBe(0);
  expect(pasteLines("\n a \n\n", false)).toBe(0);
});
