#!/usr/bin/env node
// latest.json, the update manifest Cernux reads (DECISIONS D40), from the release files and their
// minisign signatures (made by `tauri signer sign` in the release workflow's "sign" job).
//
//   node scripts/updater-manifest.mjs <files dir> <signatures dir> <tag> <owner/repo> [CHANGELOG.md]
//
// Every package type below must be present exactly once with its signature: a manifest that
// forgets a platform would leave its users without updates, so the release stops instead.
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

/** The CHANGELOG section of a version ("## 0.2.1 — date" up to the next "## "), as plain text. */
export function notesFor(changelog, version) {
  const lines = changelog.split(/\r?\n/);
  const start = lines.findIndex((l) => new RegExp(`^## ${version.replace(/\./g, "\\.")}(\\s|$)`).test(l));
  if (start < 0) return "";
  const end = lines.findIndex((l, i) => i > start && l.startsWith("## "));
  return lines
    .slice(start + 1, end < 0 ? undefined : end)
    .join("\n")
    .replace(/\*\*/g, "")
    .replace(/`/g, "")
    .trim();
}

/** The manifest object. `signatures`: file name -> content of its .sig file. */
export function manifest({ files, signatures, version, tag, repo, notes, date }) {
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error(`not a release version: ${version}`);
  if (!/^[\w.-]+\/[\w.-]+$/.test(repo)) throw new Error(`not a repository: ${repo}`);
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

function main([filesDir, sigDir, tag, repo, changelogPath]) {
  if (!filesDir || !sigDir || !tag || !repo) {
    console.error("usage: updater-manifest.mjs <files dir> <signatures dir> <tag> <owner/repo> [CHANGELOG.md]");
    process.exit(2);
  }
  const files = readdirSync(filesDir).sort();
  const signatures = {};
  for (const s of readdirSync(sigDir).filter((n) => n.endsWith(".sig"))) signatures[s.slice(0, -4)] = readFileSync(join(sigDir, s), "utf8");
  const version = tag.replace(/^v/, "");
  const notes = changelogPath ? notesFor(readFileSync(changelogPath, "utf8"), version) : "";
  const m = manifest({ files, signatures, version, tag, repo, notes, date: new Date().toISOString().replace(/\.\d+Z$/, "Z") });
  process.stdout.write(JSON.stringify(m, null, 2) + "\n");
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) main(process.argv.slice(2));
