#!/usr/bin/env node
// latest.json, the update manifest Cernux reads (DECISIONS D40), from the release files and their
// minisign signatures (made by `tauri signer sign` in the release workflow's "sign" job).
//
//   node scripts/updater-manifest.mjs <files dir> <signatures dir> <tag> <owner/repo> CHANGELOG.md [previous version]
//
// Every package type below must be present exactly once with its signature: a manifest that
// forgets a platform would leave its users without updates, so the release stops instead.
// The release notes are every CHANGELOG section since the previous published version (the latest
// release, which the release workflow reads from GitHub): local builds bump the version too, so a
// release can follow versions that were never published. No notes: the release stops.
// The keys are the updater's "{os}-{arch}-{installer}" targets (the installer the running copy
// was installed with), plus "{os}-{arch}" as a fallback.
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

export const PACKAGES = [
  { re: /_x64-setup\.exe$/, keys: ["windows-x86_64-nsis", "windows-x86_64"] },
  { re: /_x64_[A-Za-z-]+\.msi$/, keys: ["windows-x86_64-msi"] },
  { re: /_amd64\.AppImage$/, keys: ["linux-x86_64-appimage", "linux-x86_64"] },
  { re: /_amd64\.deb$/, keys: ["linux-x86_64-deb"] },
  { re: /\.x86_64\.rpm$/, keys: ["linux-x86_64-rpm"] },
  { re: /_aarch64\.app\.tar\.gz$/, keys: ["darwin-aarch64-app", "darwin-aarch64"] },
  { re: /_x64\.app\.tar\.gz$/, keys: ["darwin-x86_64-app", "darwin-x86_64"] },
];

const RELEASE = /^\d+\.\d+\.\d+$/;

/** -1, 0 or 1: how release version `a` ("X.Y.Z") compares with `b`. */
export function compareVersions(a, b) {
  const [x, y] = [a, b].map((v) => {
    if (!RELEASE.test(v)) throw new Error(`not a release version: ${v}`);
    return v.split(".").map(Number);
  });
  for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] < y[i] ? -1 : 1;
  return 0;
}

const plain = (text) => text.replace(/\*\*/g, "").replace(/`/g, "").trim();

/**
 * The release notes of `version`, as plain text: its CHANGELOG section ("## 0.2.1 — date" up to
 * the next "## "), and with `previous` (the latest published version) every version section down
 * to that one, which is left out. Sections without text (versions of local builds) are skipped;
 * when several remain, each keeps its heading.
 */
export function notesFor(changelog, version, previous) {
  if (previous && compareVersions(version, previous) <= 0) throw new Error(`${version} is not higher than the latest release ${previous}`);
  const lines = changelog.split(/\r?\n/);
  const heading = (v) => new RegExp(`^## ${v.replace(/\./g, "\\.")}(\\s|$)`);
  const start = lines.findIndex((l) => heading(version).test(l));
  if (start < 0) return "";
  let end = lines.findIndex((l, i) => i > start && l.startsWith("## "));
  if (previous) {
    end = lines.findIndex((l, i) => i > start && heading(previous).test(l));
    if (end < 0) throw new Error(`CHANGELOG.md has no section for the previous release ${previous}`);
  }
  if (end < 0) end = lines.length;
  const sections = [];
  for (let i = start; i < end; ) {
    let j = i + 1;
    while (j < end && !lines[j].startsWith("## ")) j++;
    const body = plain(lines.slice(i + 1, j).join("\n"));
    if (body && /^## \d+\.\d+\.\d+(\s|$)/.test(lines[i])) sections.push({ title: lines[i].slice(3).trim(), body });
    i = j;
  }
  if (sections.length === 1) return sections[0].body;
  return sections.map((x) => `${x.title}\n${x.body}`).join("\n\n");
}

/** The manifest object. `signatures`: file name -> content of its .sig file. */
export function manifest({ files, signatures, version, tag, repo, notes, date }) {
  if (!RELEASE.test(version)) throw new Error(`not a release version: ${version}`);
  if (!/^[\w.-]+\/[\w.-]+$/.test(repo)) throw new Error(`not a repository: ${repo}`);
  if (!notes?.trim()) throw new Error(`no release notes for ${version}: write them in CHANGELOG.md`);
  const platforms = {};
  for (const p of PACKAGES) {
    const found = files.filter((f) => p.re.test(f));
    if (found.length !== 1) throw new Error(`expected one file matching ${p.re}, found ${found.length}: ${found.join(", ")}`);
    const [file] = found;
    if (!file.includes(`_${version}_`) && !file.includes(`-${version}-`)) throw new Error(`${file} is not version ${version}`);
    const signature = signatures[file]?.trim();
    if (!signature) throw new Error(`no signature for ${file}`);
    const url = `https://github.com/${repo}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(file)}`;
    for (const k of p.keys) platforms[k] = { signature, url };
  }
  return { version, notes, pub_date: date, platforms };
}

function main([filesDir, sigDir, tag, repo, changelogPath, previous]) {
  if (!filesDir || !sigDir || !tag || !repo || !changelogPath) {
    console.error("usage: updater-manifest.mjs <files dir> <signatures dir> <tag> <owner/repo> CHANGELOG.md [previous version]");
    process.exit(2);
  }
  const files = readdirSync(filesDir).sort();
  const signatures = {};
  for (const s of readdirSync(sigDir).filter((n) => n.endsWith(".sig"))) signatures[s.slice(0, -4)] = readFileSync(join(sigDir, s), "utf8");
  const version = tag.replace(/^v/, "");
  const notes = notesFor(readFileSync(changelogPath, "utf8"), version, previous?.replace(/^v/, "") || undefined);
  const m = manifest({ files, signatures, version, tag, repo, notes, date: new Date().toISOString().replace(/\.\d+Z$/, "Z") });
  process.stdout.write(JSON.stringify(m, null, 2) + "\n");
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) main(process.argv.slice(2));
