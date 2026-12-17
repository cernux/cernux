// Pure UI logic (unit-tested in logic.test.ts).
import type { AiConfig, Host, Inventory, Profile, ProfileAuth, ProviderKind, ProviderResult } from "./types";

/**
 * Entry to try directly (no search) when connecting: the host's remembered choice, or the
 * entry stored on a manual connection. Only for a normal click (mode "auto"); "pick"/"all"
 * always show the choice.
 */
export function rememberedCredential(
  mode: "auto" | "pick" | "all",
  host?: Host,
  profile?: Profile,
): { provider_id: string; credential_ref: string } | null {
  if (mode !== "auto") return null;
  if (host) return host.preferred_reference ?? null;
  if (profile?.auth.type === "provider_ref" && profile.auth.provider_id && profile.auth.credential_ref)
    return { provider_id: profile.auth.provider_id, credential_ref: profile.auth.credential_ref };
  return null;
}

/** Managers whose own window may ask the user when they are searched. */
export const asksOnScreen = (kind: ProviderKind): boolean => kind === "keepassxc" || kind === "keepass2_natmsg" || kind === "onepassword";

/** Local-only strength estimate (no external lookups). Returns 0..4. */
export function passwordStrength(pw: string): { score: number; label: string } {
  if (!pw) return { score: 0, label: "" };
  let pool = 0;
  if (/[a-z]/.test(pw)) pool += 26;
  if (/[A-Z]/.test(pw)) pool += 26;
  if (/[0-9]/.test(pw)) pool += 10;
  if (/[^a-zA-Z0-9]/.test(pw)) pool += 33;
  const chars = [...pw];
  const unique = new Set(chars).size;
  // Penalize repetition: effective length grows with unique characters.
  const effLen = Math.min(chars.length, unique * 2.5);
  const bits = effLen * Math.log2(Math.max(pool, 2));
  const score = bits < 40 ? 0 : bits < 55 ? 1 : bits < 70 ? 2 : bits < 90 ? 3 : 4;
  return { score, label: ["very weak", "weak", "fair", "strong", "very strong"][score] };
}

export type HostBadge = "never" | "associated" | "error" | "connected" | "missing";

export function hostBadge(h: Host, connected: boolean): HostBadge {
  if (connected) return "connected";
  if (h.missing) return "missing";
  if (h.associations.some((a) => a.status === "confirmed" || a.status === "found")) return "associated";
  if (h.associations.some((a) => a.status === "stale" || a.status === "not_matching" || a.status === "provider_removed"))
    return "error";
  return "never";
}

export interface QuickTarget {
  username: string;
  address: string;
  /** null: the default port. */
  port: number | null;
}

/**
 * `[ssh://][user@]host[:port]` typed in the sidebar search (quick connect), or null. IPv6 with a
 * port in brackets (`[fe80::1]:2222`). A plain word (no dot, colon, user or port) is a search.
 */
export function parseQuickTarget(text: string): QuickTarget | null {
  let s = text.trim();
  if (!s || /\s/.test(s)) return null;
  s = s.replace(/^ssh:\/\//i, "").replace(/\/$/, "");
  let username = "";
  const at = s.lastIndexOf("@");
  if (at >= 0) {
    username = s.slice(0, at);
    s = s.slice(at + 1);
    // As the backend accepts it (validate_username).
    // eslint-disable-next-line no-control-regex
    if (!username || username.length > 128 || username.startsWith("-") || /[\x00-\x1f\x7f]/.test(username)) return null;
  }
  let address = s;
  let port: number | null = null;
  const v6 = /^\[([0-9A-Fa-f:.]+)\](?::(\d{1,5}))?$/.exec(s);
  if (v6) {
    address = v6[1];
    port = v6[2] ? Number(v6[2]) : null;
  } else if ((s.match(/:/g) ?? []).length === 1) {
    const [a, p] = s.split(":");
    if (!/^\d{1,5}$/.test(p)) return null;
    address = a;
    port = Number(p);
  } else if (s.includes(":") && !/^[0-9A-Fa-f:.]+$/.test(s)) return null;
  if (port !== null && (port < 1 || port > 65535)) return null;
  const isV6 = address.includes(":");
  if (isV6 ? !/^[0-9A-Fa-f:.]{2,45}$/.test(address) : !/^[A-Za-z0-9]([A-Za-z0-9-]{0,62})(\.[A-Za-z0-9]([A-Za-z0-9-]{0,62}))*\.?$/.test(address))
    return null;
  if (!username && port === null && !isV6 && !address.includes(".")) return null;
  return { username, address: address.replace(/\.$/, ""), port };
}

/** Filter hosts by IP, hostname, label, username or inventory name (case-insensitive). */
export function filterHosts(hosts: Host[], inventories: Inventory[], q: string): Host[] {
  const s = q.trim().toLowerCase();
  if (!s) return hosts;
  const invNames = new Map(inventories.map((i) => [i.id, i.name.toLowerCase()]));
  return hosts.filter(
    (h) =>
      h.address.toLowerCase().includes(s) ||
      (h.hostname ?? "").toLowerCase().includes(s) ||
      (h.label ?? "").toLowerCase().includes(s) ||
      (h.entry_title ?? "").toLowerCase().includes(s) ||
      (h.username ?? "").toLowerCase().includes(s) ||
      h.inventory_ids.some((id) => (invNames.get(id) ?? "").includes(s)),
  );
}

/** Manual connection matching the search: its name, address, username or list (as filterHosts). */
export function profileMatches(p: Pick<Profile, "name" | "address" | "username">, listName: string, q: string): boolean {
  const s = q.trim().toLowerCase();
  return !s || [p.name, p.address, p.username, listName].some((x) => x.toLowerCase().includes(s));
}

/** The port typed in a field, or null when it is not one (1 to 65535). */
export function portNumber(text: string): number | null {
  const n = /^\d{1,5}$/.test(text.trim()) ? Number(text) : 0;
  return n >= 1 && n <= 65535 ? n : null;
}

/** What an editor changed in the assistants' settings since it was opened (undefined: nothing).
 * Only these are sent: the user may answer an assistant's question while the editor is open. An
 * assistant back to the default has no entry in `now`: its default is sent. */
export function changedAi(was: Record<string, AiConfig>, now: Record<string, AiConfig>): Record<string, AiConfig> | undefined {
  const same = (a?: AiConfig, b?: AiConfig) =>
    (a?.access ?? "ask") === (b?.access ?? "ask") && (a?.tab ?? "none") === (b?.tab ?? "none") && !!a?.root === !!b?.root;
  const out: Record<string, AiConfig> = {};
  for (const id of new Set([...Object.keys(was), ...Object.keys(now)]))
    if (!same(was[id], now[id])) out[id] = now[id] ?? { access: "ask", tab: "none" };
  return Object.keys(out).length ? out : undefined;
}

/** Will a connection keep the password saved in Cernux with this way of logging in? (As the
 * backend's `keeps_saved_password`, for the same server account.) */
export function authKeepsPassword(was: ProfileAuth, now: ProfileAuth, username: string): boolean {
  if (now.type === "saved_password" || now.type === "key_file" || now.type === "agent") return true;
  if (was.type !== "provider_ref" || now.type !== "provider_ref") return false;
  return (was.provider_id === now.provider_id && was.credential_ref === now.credential_ref) || !!username.trim();
}

/** Hostnames: natural order ("web2" before "web10"), case-insensitive. */
const hostCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

/** IPv4 "a.b.c.d" -> 32-bit number, or null. */
function parseIPv4(s: string): number | null {
  const m = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(s);
  if (!m) return null;
  let n = 0;
  for (let i = 1; i <= 4; i++) {
    const v = Number(m[i]);
    if (v > 255) return null;
    n = n * 256 + v;
  }
  return n;
}

/** IPv6 (with "::", an embedded IPv4 tail, brackets or a %zone) -> 32 hex digits, or null. */
function ipv6Hex(s: string): string | null {
  let a = s.startsWith("[") && s.endsWith("]") ? s.slice(1, -1) : s;
  const zone = a.indexOf("%");
  if (zone >= 0) a = a.slice(0, zone);
  if (!a.includes(":")) return null;
  const lastColon = a.lastIndexOf(":");
  const last = a.slice(lastColon + 1);
  if (last.includes(".")) {
    const v4 = parseIPv4(last);
    if (v4 === null) return null;
    a = `${a.slice(0, lastColon + 1)}${Math.floor(v4 / 65536).toString(16)}:${(v4 % 65536).toString(16)}`;
  }
  const halves = a.split("::");
  if (halves.length > 2) return null;
  const head = halves[0] ? halves[0].split(":") : [];
  const tail = halves.length === 2 && halves[1] ? halves[1].split(":") : [];
  let groups: string[];
  if (halves.length === 1) groups = head;
  else {
    const fill = 8 - head.length - tail.length;
    if (fill < 1) return null;
    groups = [...head, ...Array<string>(fill).fill("0"), ...tail];
  }
  if (groups.length !== 8) return null;
  let out = "";
  for (const g of groups) {
    if (!/^[0-9a-fA-F]{1,4}$/.test(g)) return null;
    out += g.toLowerCase().padStart(4, "0");
  }
  return out;
}

/** Sort key of an address: IPv4 first (numerically), then IPv6 (numerically), then names. */
interface AddressKey {
  /** 0 = IPv4, 1 = IPv6, 2 = hostname / anything else. */
  kind: 0 | 1 | 2;
  /** Fixed-width hex for IPs (compared as text = numerically); the name otherwise. */
  key: string;
  raw: string;
}

function addressKey(address: string): AddressKey {
  const a = address.trim();
  const v4 = parseIPv4(a);
  if (v4 !== null) return { kind: 0, key: v4.toString(16).padStart(8, "0"), raw: address };
  const v6 = ipv6Hex(a);
  if (v6 !== null) return { kind: 1, key: v6, raw: address };
  return { kind: 2, key: a, raw: address };
}

const cmpText = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

/** Total order on address keys (transitive, never NaN). */
function compareAddressKeys(a: AddressKey, b: AddressKey): number {
  if (a.kind !== b.kind) return a.kind - b.kind;
  const d = a.kind === 2 ? hostCollator.compare(a.key, b.key) : cmpText(a.key, b.key);
  return d || cmpText(a.raw, b.raw);
}

/** Natural sort for addresses (10.0.0.2 before 10.0.0.10, IPv6 numerically, then names). For
 * sorting lists use sortByAddress (keys computed once). */
export function compareAddress(a: string, b: string): number {
  return compareAddressKeys(addressKey(a), addressKey(b));
}

/** A sorted copy of `items` by address; each item's key is computed once. */
export function sortByAddress<T>(items: readonly T[], address: (item: T) => string): T[] {
  return items
    .map((item) => ({ item, k: addressKey(address(item)) }))
    .sort((x, y) => compareAddressKeys(x.k, y.k))
    .map((x) => x.item);
}

/**
 * Decide whether to connect directly (spec §4.1: exactly one, previously confirmed
 * match, complete answer) or show the picker.
 */
export function autoPick(results: ProviderResult[]): { provider_id: string; credential_ref: string } | null {
  const all = results.flatMap((r) => r.candidates.map((c) => ({ r, c })));
  if (all.length !== 1) return null;
  const { r, c } = all[0];
  if (!c.confirmed) return null; // first association: always ask
  if (results.some((x) => !x.complete)) return null;
  return { provider_id: r.provider_id, credential_ref: c.credential_ref };
}

/** Text pasted into a terminal or copied by a program on the server (OSC 52): control characters
 * are removed (tab, line feed and carriage return are kept). Pasted text can then never carry
 * escape sequences, e.g. the end-of-paste marker ESC[201~ that would make the shell run the rest
 * as if it had been typed, or a DEL that erases what was shown. */
export function sanitizePaste(text: string): string {
  // eslint-disable-next-line no-control-regex
  return text.replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]/g, "");
}

/** Lines of a paste that a program without bracketed paste would run one by one (0: nothing to
 * ask, a single line or a program that takes the paste as a whole). */
export function pasteLines(text: string, bracketed: boolean): number {
  if (bracketed) return 0;
  const n = text.split(/\r\n|\r|\n/).filter((l) => l.trim()).length;
  return n > 1 ? n : 0;
}

/** OSC 52 payload limit (base64 characters, ~1 MiB of text). */
const OSC52_MAX = 1_400_000;

/** OSC 52 data "<selection>;<base64>" -> text without control characters (sanitizePaste).
 * null: clipboard query ("?"), empty, too large, not base64 or not UTF-8. */
export function decodeOsc52(data: string): string | null {
  const i = data.indexOf(";");
  if (i < 0) return null;
  const b64 = data.slice(i + 1).trim();
  if (!b64 || b64 === "?" || b64.length > OSC52_MAX) return null;
  try {
    const bin = atob(b64);
    const text = sanitizePaste(new TextDecoder("utf-8", { fatal: true }).decode(Uint8Array.from(bin, (c) => c.charCodeAt(0))));
    return text || null;
  } catch {
    return null;
  }
}

/** Bracketed paste markers (sent around a paste when the shell asked for bracketed paste). */
export const PASTE_START = "\u001b[200~";
export const PASTE_END = "\u001b[201~";
/** Largest piece of terminal input sent at once (the backend refuses more than 1 MiB). */
export const INPUT_CHUNK_BYTES = 256 * 1024;

/** Split text into pieces of at most `maxBytes` UTF-8 bytes, never inside a surrogate pair. */
export function splitUtf8(text: string, maxBytes: number): string[] {
  const out: string[] = [];
  let start = 0;
  let bytes = 0;
  for (let i = 0; i < text.length; ) {
    const c = text.charCodeAt(i);
    let units = 1;
    let size: number;
    if (c < 0x80) size = 1;
    else if (c < 0x800) size = 2;
    else if (c >= 0xd800 && c <= 0xdbff && i + 1 < text.length) {
      const d = text.charCodeAt(i + 1);
      if (d >= 0xdc00 && d <= 0xdfff) {
        size = 4;
        units = 2;
      } else size = 3;
    } else size = 3; // other BMP characters (a lone surrogate is sent as U+FFFD: 3 bytes)
    if (bytes + size > maxBytes && i > start) {
      out.push(text.slice(start, i));
      start = i;
      bytes = 0;
    }
    bytes += size;
    i += units;
  }
  if (start < text.length) out.push(text.slice(start));
  return out;
}

/**
 * Input made only of the terminal's answers to queries (cursor position, device attributes and
 * status, mode reports, OSC/DCS replies), never of keys the user typed: dropped while old output
 * is replayed (those queries were answered when they happened).
 */
// eslint-disable-next-line no-control-regex
const REPORT = /^(?:\x1b\[[0-9;?>=]*[Rcn]|\x1b\[\??[0-9;]*\$y|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1bP[^\x1b]*\x1b\\)+$/;
export function isTerminalReport(data: string): boolean {
  return REPORT.test(data);
}

/**
 * Terminal input (keys, or a whole paste as xterm.js sends it) in pieces small enough for the
 * backend, sent one after the other. A bracketed paste keeps its start marker in the first piece
 * and its end marker in the last one, so the shell sees one paste.
 */
export function splitInput(data: string, maxBytes = INPUT_CHUNK_BYTES): string[] {
  // Fast path: fits even at 3 bytes per UTF-16 unit (the most UTF-8 needs).
  if (data.length * 3 <= maxBytes) return [data];
  const bracketed = data.length >= PASTE_START.length + PASTE_END.length && data.startsWith(PASTE_START) && data.endsWith(PASTE_END);
  if (!bracketed) return splitUtf8(data, maxBytes);
  const body = data.slice(PASTE_START.length, data.length - PASTE_END.length);
  const parts = splitUtf8(body, maxBytes - PASTE_START.length - PASTE_END.length);
  if (!parts.length) return [data];
  parts[0] = PASTE_START + parts[0];
  parts[parts.length - 1] += PASTE_END;
  return parts;
}

/** Characters that are invisible or reorder text (bidi controls, zero-width, tags...). The emoji /
 * text presentation selectors (U+FE0E, U+FE0F) are common and left as they are. */
// eslint-disable-next-line no-misleading-character-class
const INVISIBLE =
  /[\u00AD\u034F\u061C\u115F\u1160\u17B4\u17B5\u180B-\u180F\u200B-\u200F\u2028-\u202E\u2060-\u206F\u3164\uFE00-\uFE0D\uFEFF\uFFA0\uFFF0-\uFFFB]|\uDB40[\uDC00-\uDFFF]|\uD834[\uDD73-\uDD7A]/g;

/** Number of characters (code points) of `text`, and where the first `max` of them end. */
function codePoints(text: string, max: number): { count: number; cut: number } {
  let count = 0;
  let cut = text.length;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff && i + 1 < text.length) {
      const d = text.charCodeAt(i + 1);
      if (d >= 0xdc00 && d <= 0xdfff) i++;
    }
    count++;
    if (count === max) cut = i + 1;
  }
  return { count, cut };
}

/** Number of characters (code points, not UTF-16 units). */
export function countChars(text: string): number {
  return codePoints(text, Infinity).count;
}

/**
 * Preview of text a program on the server wants to copy (OSC 52): at most `max` characters, with
 * invisible and direction-changing characters shown as ⟨U+202E⟩, so the preview shows what would
 * really be pasted later.
 */
export function clipboardPreview(text: string, max = 400): { text: string; chars: number; truncated: boolean; hidden: number } {
  const { count, cut } = codePoints(text, max);
  const truncated = count > max;
  let hidden = 0;
  const shown = (truncated ? text.slice(0, cut) : text).replace(INVISIBLE, (c) => {
    hidden++;
    return `⟨U+${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}⟩`;
  });
  return { text: shown, chars: count, truncated, hidden };
}

export interface NameFilter {
  match: (name: string) => boolean;
  /** Set when a regular expression is invalid (then everything is shown). */
  error: string | null;
}

/**
 * SFTP name filter, case-insensitive. Plain text: names containing it. With * (any characters)
 * or ? (one character): a wildcard pattern for the whole name ("*cli*", "*.log", "cli?.txt").
 * Between slashes: a regular expression ("/^cli.*\.log$/", at most 200 characters).
 */
export function nameFilter(text: string): NameFilter {
  const t = text.trim();
  if (!t) return { match: () => true, error: null };
  if (t.length > 2 && t.startsWith("/") && t.endsWith("/")) {
    const body = t.slice(1, -1);
    if (body.length > 200) return { match: () => true, error: "Regular expression too long" };
    try {
      const re = new RegExp(body, "i");
      return { match: (n) => re.test(n), error: null };
    } catch {
      return { match: () => true, error: "Invalid regular expression" };
    }
  }
  if (/[*?]/.test(t)) {
    const src = [...t].map((c) => (c === "*" ? ".*" : c === "?" ? "." : c.replace(/[.+^${}()|[\]\\]/g, "\\$&"))).join("");
    const re = new RegExp(`^${src}$`, "i");
    return { match: (n) => re.test(n), error: null };
  }
  const f = t.toLowerCase();
  return { match: (n) => n.toLowerCase().includes(f), error: null };
}

/** File types whose default application runs a program, installs software or changes system
 * settings (Windows, macOS, Linux desktops, script interpreters). */
const RUNS_PROGRAMS = new Set(
  (
    "exe com scr pif cpl dll ocx sys msi msp mst msix msixbundle appx appxbundle appinstaller application appref-ms " +
    "bat cmd ps1 psm1 psd1 ps1xml psc1 vb vbs vbe js jse wsf wsh wsc ws hta sct shb shs lnk url scf inf reg chm hlp " +
    "msc mof gadget diagcab library-ms settingcontent-ms search-ms xbap xll website iso img vhd vhdx " +
    "jar jnlp py pyw pyz pyzw pyc pl rb " +
    "sh bash zsh ksh csh fish run bin appimage desktop deb rpm snap flatpakref flatpakrepo " +
    "command tool app pkg mpkg dmg terminal workflow action"
  ).split(" "),
);

/**
 * SFTP "Open" (D45): the name's type runs a program (or installs one, or changes settings) when
 * opened with its default application, so the window asks first. The extension is what Windows
 * would see (trailing dots and spaces dropped, case ignored).
 */
export function opensAsProgram(name: string): boolean {
  const n = name.replace(/[. ]+$/, "").toLowerCase();
  const dot = n.lastIndexOf(".");
  return dot >= 0 && RUNS_PROGRAMS.has(n.slice(dot + 1));
}

/** Control characters (C0, DEL, C1) or bidirectional-text controls, which can hide or reorder
 * text: SFTP "Copy path" refuses names with them. */
export function hasControlChars(text: string): boolean {
  return /[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/.test(text);
}
