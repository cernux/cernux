import { compareVersions, manifest, notesFor } from "./updater-manifest.mjs";

const FILES = [
  "Cernux_0.2.1_x64-setup.exe",
  "Cernux_0.2.1_x64_en-US.msi",
  "Cernux_0.2.1_amd64.AppImage",
  "Cernux_0.2.1_amd64.deb",
  "Cernux-0.2.1-1.x86_64.rpm",
  "Cernux_0.2.1_aarch64.app.tar.gz",
  "Cernux_0.2.1_x64.app.tar.gz",
  "Cernux_0.2.1_aarch64.dmg",
  "Cernux_0.2.1_x64.dmg",
];
const sigs = (files) => Object.fromEntries(files.map((f) => [f, `sig of ${f}\n`]));
const base = { version: "0.2.1", tag: "v0.2.1", repo: "cernux/cernux", notes: "n", date: "2026-12-01T00:00:00Z" };

describe("update manifest", () => {
  it("lists every installer under the updater's target names, with its signature", () => {
    const m = manifest({ ...base, files: FILES, signatures: sigs(FILES) });
    expect(m.version).toBe("0.2.1");
    expect(Object.keys(m.platforms).sort()).toEqual(
      [
        "darwin-aarch64",
        "darwin-aarch64-app",
        "darwin-x86_64",
        "darwin-x86_64-app",
        "linux-x86_64",
        "linux-x86_64-appimage",
        "linux-x86_64-deb",
        "linux-x86_64-rpm",
        "windows-x86_64",
        "windows-x86_64-msi",
        "windows-x86_64-nsis",
      ].sort(),
    );
    expect(m.platforms["windows-x86_64-msi"]).toEqual({
      signature: "sig of Cernux_0.2.1_x64_en-US.msi",
      url: "https://github.com/cernux/cernux/releases/download/v0.2.1/Cernux_0.2.1_x64_en-US.msi",
    });
    expect(m.platforms["linux-x86_64"].url).toMatch(/AppImage$/);
    expect(m.platforms["windows-x86_64"].url).toMatch(/setup\.exe$/);
    expect(m.platforms["linux-x86_64-rpm"].url).toMatch(/Cernux-0\.2\.1-1\.x86_64\.rpm$/);
  });

  it("stops when a package, a signature or the right version is missing", () => {
    const noMsi = FILES.filter((f) => !f.endsWith(".msi"));
    expect(() => manifest({ ...base, files: noMsi, signatures: sigs(noMsi) })).toThrow(/msi/);
    const unsigned = sigs(FILES);
    delete unsigned["Cernux_0.2.1_amd64.deb"];
    expect(() => manifest({ ...base, files: FILES, signatures: unsigned })).toThrow(/no signature for Cernux_0.2.1_amd64.deb/);
    const old = FILES.map((f) => f.replace("0.2.1", "0.2.0"));
    expect(() => manifest({ ...base, files: old, signatures: sigs(old) })).toThrow(/not version 0.2.1/);
    expect(() => manifest({ ...base, version: "0.2.1-rc1", files: FILES, signatures: sigs(FILES) })).toThrow(/not a release version/);
    const twice = [...FILES, "Cernux_0.2.1_x64_pt-PT.msi"];
    expect(() => manifest({ ...base, files: twice, signatures: sigs(twice) })).toThrow(/found 2/);
  });

  it("takes the release notes from the CHANGELOG section of the version", () => {
    const log = "# Changelog\n\n## Unreleased\n\n## 0.2.1 — 2026-12-05\n**Fixed:** the `thing`.\n* more\n\n## 0.2.0 — 2026-11-30\nold\n";
    expect(notesFor(log, "0.2.1")).toBe("Fixed: the thing.\n* more");
    expect(notesFor(log, "0.2.0")).toBe("old");
    expect(notesFor(log, "0.2")).toBe("");
    expect(notesFor(log, "0.3.0")).toBe("");
    expect(notesFor(log, "0.2.1", "0.2.0")).toBe("Fixed: the thing.\n* more");
  });

  // Every local build bumps the version (scripts/bump-version.sh), so a release can follow versions
  // that were never published: their sections belong to the release notes too.
  const LOG = [
    "# Changelog",
    "",
    "## Unreleased",
    "",
    "## 0.2.6 — 2026-12-09",
    "",
    "## 0.2.5 — 2026-12-08",
    "**New:** five.",
    "",
    "## 0.2.4 — 2026-12-07",
    "Fixed: four.",
    "",
    "## 0.2.3 — 2026-12-02",
    "Published before.",
    "",
    "## 0.2.2 — 2026-12-01",
    "Older.",
    "",
  ].join("\n");

  it("includes every section since the previous published version, which is left out", () => {
    expect(notesFor(LOG, "0.2.6", "0.2.3")).toBe("0.2.5 — 2026-12-08\nNew: five.\n\n0.2.4 — 2026-12-07\nFixed: four.");
    expect(notesFor(LOG, "0.2.5", "0.2.3")).toBe("0.2.5 — 2026-12-08\nNew: five.\n\n0.2.4 — 2026-12-07\nFixed: four.");
    // One section with text (the others were empty local builds): no heading, as for one version.
    expect(notesFor(LOG, "0.2.5", "0.2.4")).toBe("New: five.");
    expect(notesFor(LOG, "0.2.6", "0.2.5")).toBe("");
    // No published release yet: the version's own section only.
    expect(notesFor(LOG, "0.2.4")).toBe("Fixed: four.");
  });

  it("stops when the previous release is not older or not in the CHANGELOG", () => {
    expect(() => notesFor(LOG, "0.2.3", "0.2.3")).toThrow(/not higher than the latest release 0.2.3/);
    expect(() => notesFor(LOG, "0.2.3", "0.2.10")).toThrow(/not higher/);
    expect(() => notesFor(LOG, "0.2.6", "0.1.9")).toThrow(/no section for the previous release 0.1.9/);
    expect(() => notesFor(LOG, "0.2.6", "0.2.x")).toThrow(/not a release version/);
  });

  it("stops when the release has no notes", () => {
    expect(() => manifest({ ...base, notes: notesFor(LOG, "0.2.6", "0.2.5"), files: FILES, signatures: sigs(FILES) })).toThrow(
      /no release notes for 0.2.1/,
    );
    expect(() => manifest({ ...base, notes: " \n", files: FILES, signatures: sigs(FILES) })).toThrow(/no release notes/);
  });

  it("compares release versions numerically", () => {
    expect(compareVersions("0.2.10", "0.2.9")).toBe(1);
    expect(compareVersions("0.2.9", "0.10.0")).toBe(-1);
    expect(compareVersions("1.0.0", "1.0.0")).toBe(0);
    expect(() => compareVersions("1.0", "1.0.0")).toThrow(/not a release version/);
  });
});
