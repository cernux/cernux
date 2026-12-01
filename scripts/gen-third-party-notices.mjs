// Generates public/licenses/THIRD-PARTY.txt: the license notices of the third-party code shipped
// in Cernux. Run it through scripts/gen-third-party-notices.sh (build image, offline, with the
// project's cargo cache); never edit the output by hand.
//
// Included:
//  * Rust crates: every package reachable from the cernux crate through normal or build
//    dependencies (dev-dependencies excluded) for each shipped target, per
//    `cargo metadata --locked --offline --filter-platform <target>`, deduplicated. Build-only
//    crates and proc macros are listed too (over-inclusive on purpose).
//  * npm: the runtime dependencies bundled by vite (package-lock.json entries that are neither
//    dev nor dev-optional), plus the build tools whose runtime helpers end up in the bundle.
// For each package: name, version, declared license, repository, and its license/notice files
// (LICENSE*, LICENCE*, COPYING*, NOTICE*, COPYRIGHT*, UNLICENSE*, the manifest's license-file
// and LICENSES/ directories). Identical texts (ignoring whitespace) are printed once and
// referenced by number, which keeps the file small. Packages that ship no license file point to
// the standard text of their declared license(s), taken from a reference crate of the same graph.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";

const ROOT = resolve(dirname(new URL(import.meta.url).pathname), "..");
const MANIFEST = join(ROOT, "src-tauri/Cargo.toml");
const OUT = join(ROOT, "public/licenses/THIRD-PARTY.txt");
// The platforms release.yml and build-in-docker.sh ship.
const TARGETS = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc", "aarch64-apple-darwin", "x86_64-apple-darwin"];
// Build tools whose own code is emitted into dist/ (vite's modulepreload polyfill, rolldown's
// module interop helpers).
const NPM_BUNDLED_TOOLS = ["vite", "rolldown"];
const LICENSE_FILE = /^(licen[cs]e|copying|notice|copyright|unlicense)([-_. ].*)?$/i;
const LICENSE_DIR = /^licen[cs]es?$/i;
const MAX_TEXT = 512 * 1024;
// Standard license texts (no project-specific copyright line) for the packages that ship no
// license file: SPDX id -> [reference crate in the dependency graph, file].
const STANDARD_TEXTS = {
  "Apache-2.0": ["serde", "LICENSE-APACHE"],
  MIT: ["serde", "LICENSE-MIT"],
  "MPL-2.0": ["cssparser", "LICENSE"],
  "BSL-1.0": ["error-code", "LICENSE"],
  // alloc-stdlib (no file) comes from the same repository and authors as alloc-no-stdlib.
  "BSD-3-Clause": ["alloc-no-stdlib", "LICENSE"],
};

function cargo(args) {
  return execFileSync("cargo", args, { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 30, stdio: ["ignore", "pipe", "pipe"] });
}

function metadata(target) {
  const args = ["metadata", "--locked", "--offline", "--format-version", "1", "--filter-platform", target, "--manifest-path", MANIFEST];
  try {
    return JSON.parse(cargo(args));
  } catch (err) {
    // Crate sources missing from the cache (e.g. a new macOS-only dependency never built here,
    // or a fresh CI runner): download exactly the locked versions of all targets (cargo
    // metadata reads every locked manifest; checksums come from Cargo.lock), then retry offline.
    console.error(`cargo metadata offline failed for ${target}; fetching the locked crates:\n${err.stderr ?? err}`);
    execFileSync("cargo", ["fetch", "--locked", "--manifest-path", MANIFEST], { cwd: ROOT, stdio: "inherit" });
    return JSON.parse(cargo(args));
  }
}

// --- Rust crates ------------------------------------------------------------------------------
const crates = new Map(); // id -> package
const crateTargets = new Map(); // id -> Set(target)
for (const target of TARGETS) {
  const meta = metadata(target);
  const pkgs = new Map(meta.packages.map((p) => [p.id, p]));
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const root = meta.resolve.root;
  const seen = new Set([root]);
  const queue = [root];
  while (queue.length) {
    const node = nodes.get(queue.shift());
    for (const dep of node.deps) {
      if (!dep.dep_kinds.some((k) => k.kind !== "dev")) continue;
      if (seen.has(dep.pkg)) continue;
      seen.add(dep.pkg);
      queue.push(dep.pkg);
    }
  }
  for (const id of seen) {
    const p = pkgs.get(id);
    if (!p.source) continue; // this project (path/workspace packages)
    crates.set(id, p);
    if (!crateTargets.has(id)) crateTargets.set(id, new Set());
    crateTargets.get(id).add(target);
  }
}

// --- npm packages -----------------------------------------------------------------------------
const lock = JSON.parse(readFileSync(join(ROOT, "package-lock.json"), "utf8"));
const npm = [];
for (const [path, entry] of Object.entries(lock.packages)) {
  if (!path.startsWith("node_modules/")) continue;
  const name = path.slice(path.lastIndexOf("node_modules/") + "node_modules/".length);
  const runtime = !entry.dev && !entry.devOptional;
  if (!runtime && !NPM_BUNDLED_TOOLS.includes(name)) continue;
  const dir = join(ROOT, path);
  if (!existsSync(join(dir, "package.json"))) {
    throw new Error(`${path} is not installed: run npm ci (or a build) first`);
  }
  const pj = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
  const repo = typeof pj.repository === "string" ? pj.repository : pj.repository?.url;
  npm.push({
    name,
    version: entry.version ?? pj.version,
    license: entry.license ?? pj.license ?? "(not declared)",
    repository: repo,
    dir,
    note: runtime ? "" : "build tool; its runtime helpers are emitted into the bundle",
  });
}

// --- license texts ----------------------------------------------------------------------------
const texts = new Map(); // dedupe key -> { n, text }
function textId(raw) {
  const text = raw.replace(/\r\n?/g, "\n").split("\n").map((l) => l.replace(/\s+$/, "")).join("\n").replace(/^\n+|\n+$/g, "");
  const key = createHash("sha256").update(text.replace(/\s+/g, " ").trim()).digest("hex");
  if (!texts.has(key)) texts.set(key, { n: texts.size + 1, text });
  return texts.get(key).n;
}

function licenseFiles(dir, extra) {
  const found = new Set();
  for (const name of readdirSync(dir).sort()) {
    const full = join(dir, name);
    const st = statSync(full);
    if (st.isFile() && LICENSE_FILE.test(name)) found.add(full);
    if (st.isDirectory() && LICENSE_DIR.test(name)) {
      for (const sub of readdirSync(full).sort()) {
        if (statSync(join(full, sub)).isFile()) found.add(join(full, sub));
      }
    }
  }
  if (extra && existsSync(extra) && statSync(extra).isFile()) found.add(extra);
  const out = [];
  for (const file of [...found].sort()) {
    const buf = readFileSync(file);
    if (buf.length === 0 || buf.length > MAX_TEXT || buf.includes(0)) continue;
    out.push({ name: relative(dir, file), id: textId(buf.toString("utf8")) });
  }
  return out;
}

// Locale-independent ordering, so the output is identical on every machine.
const cmp = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
function cmpVersion(a, b) {
  const pa = a.split(/(\d+)/), pb = b.split(/(\d+)/);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const x = pa[i] ?? "", y = pb[i] ?? "";
    const d = i % 2 ? Number(x || -1) - Number(y || -1) : cmp(x, y);
    if (d) return d;
  }
  return 0;
}
const byName = (a, b) => cmp(a.name, b.name) || cmpVersion(a.version, b.version);
const shortTarget = { "x86_64-unknown-linux-gnu": "Linux", "x86_64-pc-windows-msvc": "Windows", "aarch64-apple-darwin": "macOS", "x86_64-apple-darwin": "macOS" };

const rustEntries = [...crates.entries()].map(([id, p]) => {
  const dir = dirname(p.manifest_path);
  const platforms = [...new Set([...crateTargets.get(id)].map((t) => shortTarget[t]))];
  return {
    name: p.name,
    version: p.version,
    license: p.license ?? (p.license_file ? `see ${p.license_file}` : "(not declared)"),
    repository: p.repository,
    platforms: platforms.length === 3 ? "" : platforms.join(", "),
    files: licenseFiles(dir, p.license_file ? join(dir, p.license_file) : null),
  };
}).sort(byName);
const npmEntries = npm.map((p) => ({ ...p, files: licenseFiles(p.dir, null) })).sort(byName);

const standard = new Map(); // SPDX id -> text number
for (const [spdx, [crate, file]] of Object.entries(STANDARD_TEXTS)) {
  const p = [...crates.values()].filter((c) => c.name === crate).sort((a, b) => cmpVersion(b.version, a.version))[0];
  const path = p && join(dirname(p.manifest_path), file);
  if (path && existsSync(path)) standard.set(spdx, textId(readFileSync(path, "utf8")));
}
const warnings = [];
for (const e of [...rustEntries, ...npmEntries]) {
  if (e.files.length) continue;
  const ids = e.license.split(/\s+(?:OR|AND|WITH)\s+|[()/]/).map((x) => x.trim()).filter(Boolean);
  e.standard = ids.filter((id) => standard.has(id)).map((id) => `${id} [T${standard.get(id)}]`);
  const anyOf = / OR |\//.test(e.license);
  if (anyOf ? e.standard.length === 0 : e.standard.length < ids.length) warnings.push(`${e.name} ${e.version} (${e.license})`);
}

// --- output -----------------------------------------------------------------------------------
const lines = [];
const rule = (s, c) => [s, c.repeat(s.length)];
lines.push(
  ...rule("Third-party software in Cernux", "="),
  "",
  "Cernux is licensed under the GNU General Public License, version 3 or later (GPL-3.0.txt).",
  "It includes the open-source packages listed below, each under its own license. Part 1",
  "lists every package with its version, declared license, source repository and the",
  "license/notice files shipped with it; part 2 contains those texts, each printed once and",
  "referenced as [Tn]. A package that ships no license file refers to the standard text of",
  "its declared license. The fonts are described in fonts.txt.",
  "",
  "Generated by scripts/gen-third-party-notices.sh from src-tauri/Cargo.lock and",
  "package-lock.json; do not edit by hand. Rust targets:",
  ...TARGETS.map((t) => `  ${t}`),
  "",
);

function section(title, entries) {
  lines.push(...rule(`${title} (${entries.length})`, "-"), "");
  for (const e of entries) {
    const head = [`${e.name} ${e.version}`, e.license];
    if (e.platforms) head.push(`only on ${e.platforms}`);
    if (e.note) head.push(e.note);
    lines.push(head.join(" | "));
    if (e.repository) lines.push(`    ${e.repository}`);
    lines.push(e.files.length
      ? `    ${e.files.map((f) => `${f.name} [T${f.id}]`).join(", ")}`
      : `    no license file in the package; standard text: ${e.standard.join(", ") || "(none available)"}`);
  }
  lines.push("");
}

const licenseCounts = new Map();
for (const e of [...rustEntries, ...npmEntries]) licenseCounts.set(e.license, (licenseCounts.get(e.license) ?? 0) + 1);
lines.push(...rule("Declared licenses", "-"), "");
for (const [lic, n] of [...licenseCounts.entries()].sort((a, b) => b[1] - a[1] || cmp(a[0], b[0]))) {
  lines.push(`${String(n).padStart(5)}  ${lic}`);
}
lines.push("", ...rule("PART 1: PACKAGES", "="), "");
section("Rust crates", rustEntries);
section("npm packages", npmEntries);
lines.push(...rule("PART 2: LICENSE AND NOTICE TEXTS", "="), "");
for (const { n, text } of [...texts.values()].sort((a, b) => a.n - b.n)) {
  lines.push(...rule(`[T${n}]`, "-"), "", text, "");
}
const output = lines.join("\n");
writeFileSync(OUT, output);

const missing = [...rustEntries, ...npmEntries].filter((e) => e.files.length === 0);
console.log(`${relative(ROOT, OUT)}: ${rustEntries.length} crates, ${npmEntries.length} npm packages, ${texts.size} distinct texts, ${(Buffer.byteLength(output) / 1024).toFixed(0)} KiB`);
console.log(`${missing.length} packages ship no license file and refer to the standard text of their license`);
if (warnings.length) {
  console.error(`WARNING: no standard text for the license of: ${warnings.join(", ")} (add it to STANDARD_TEXTS)`);
  process.exitCode = 1;
}
