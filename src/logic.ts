// Pure UI logic (unit-tested in logic.test.ts).
import type { Association, Host, Inventory, Profile, ProviderResult } from "./types";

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

/** Natural sort for IPs (10.0.0.2 before 10.0.0.10). */
export function compareAddress(a: string, b: string): number {
  const pa = a.split(/[.:]/).map((x) => parseInt(x, 16));
  const pb = b.split(/[.:]/).map((x) => parseInt(x, 16));
  const isV4 = (s: string) => s.includes(".") && !s.includes(":");
  if (isV4(a) && isV4(b)) {
    const na = a.split(".").map(Number);
    const nb = b.split(".").map(Number);
    for (let i = 0; i < 4; i++) if (na[i] !== nb[i]) return na[i] - nb[i];
    return 0;
  }
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const d = (pa[i] ?? -1) - (pb[i] ?? -1);
    if (d) return d;
  }
  return a.localeCompare(b);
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

export function associationSummary(as: Association[]): string {
  const n = as.filter((a) => a.status === "confirmed" || a.status === "found").length;
  return n === 0 ? "" : `${n} known credential${n > 1 ? "s" : ""}`;
}

/** Text pasted into a terminal or copied by a program on the server (OSC 52): control characters
 * are removed (tab, line feed and carriage return are kept). Pasted text can then never carry
 * escape sequences, e.g. the end-of-paste marker ESC[201~ that would make the shell run the rest
 * as if it had been typed, or a DEL that erases what was shown. */
export function sanitizePaste(text: string): string {
  // eslint-disable-next-line no-control-regex
  return text.replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]/g, "");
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
