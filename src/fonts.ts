// Terminal fonts bundled with the app (DECISIONS D30). Generated list of the woff2 files used
// (only regular and bold, only the subsets below); registered with the FontFace API, so no font
// CSS (with its duplicate .woff copies) is bundled and the files load from the app itself (CSP
// font-src 'self'). Licences: SIL Open Font License 1.1 (public/licenses/fonts.txt).
//   Cascadia Mono: latin, latin-ext, box drawing / blocks (symbols2), braille, cyrillic, greek. It
//     follows every other font in the stack, so terminal borders and blocks always look right
//     (the Google Fonts builds of JetBrains Mono and Source Code Pro have no box drawing).
//   JetBrains Mono, Source Code Pro: latin, latin-ext. Fira Code: + symbols2. Maple Mono: all.
import r_cascadia_mono from "@fontsource/cascadia-mono/unicode.json";
import r_jetbrains_mono from "@fontsource/jetbrains-mono/unicode.json";
import r_fira_code from "@fontsource/fira-code/unicode.json";
import r_source_code_pro from "@fontsource/source-code-pro/unicode.json";
import f0 from "@fontsource/cascadia-mono/files/cascadia-mono-latin-400-normal.woff2?url";
import f1 from "@fontsource/cascadia-mono/files/cascadia-mono-latin-700-normal.woff2?url";
import f2 from "@fontsource/cascadia-mono/files/cascadia-mono-latin-ext-400-normal.woff2?url";
import f3 from "@fontsource/cascadia-mono/files/cascadia-mono-latin-ext-700-normal.woff2?url";
import f4 from "@fontsource/cascadia-mono/files/cascadia-mono-symbols2-400-normal.woff2?url";
import f5 from "@fontsource/cascadia-mono/files/cascadia-mono-symbols2-700-normal.woff2?url";
import f6 from "@fontsource/cascadia-mono/files/cascadia-mono-braille-400-normal.woff2?url";
import f7 from "@fontsource/cascadia-mono/files/cascadia-mono-braille-700-normal.woff2?url";
import f8 from "@fontsource/cascadia-mono/files/cascadia-mono-cyrillic-400-normal.woff2?url";
import f9 from "@fontsource/cascadia-mono/files/cascadia-mono-cyrillic-700-normal.woff2?url";
import f10 from "@fontsource/cascadia-mono/files/cascadia-mono-cyrillic-ext-400-normal.woff2?url";
import f11 from "@fontsource/cascadia-mono/files/cascadia-mono-cyrillic-ext-700-normal.woff2?url";
import f12 from "@fontsource/cascadia-mono/files/cascadia-mono-greek-400-normal.woff2?url";
import f13 from "@fontsource/cascadia-mono/files/cascadia-mono-greek-700-normal.woff2?url";
import f14 from "@fontsource/jetbrains-mono/files/jetbrains-mono-latin-400-normal.woff2?url";
import f15 from "@fontsource/jetbrains-mono/files/jetbrains-mono-latin-700-normal.woff2?url";
import f16 from "@fontsource/jetbrains-mono/files/jetbrains-mono-latin-ext-400-normal.woff2?url";
import f17 from "@fontsource/jetbrains-mono/files/jetbrains-mono-latin-ext-700-normal.woff2?url";
import f18 from "@fontsource/fira-code/files/fira-code-latin-400-normal.woff2?url";
import f19 from "@fontsource/fira-code/files/fira-code-latin-700-normal.woff2?url";
import f20 from "@fontsource/fira-code/files/fira-code-latin-ext-400-normal.woff2?url";
import f21 from "@fontsource/fira-code/files/fira-code-latin-ext-700-normal.woff2?url";
import f22 from "@fontsource/fira-code/files/fira-code-symbols2-400-normal.woff2?url";
import f23 from "@fontsource/fira-code/files/fira-code-symbols2-700-normal.woff2?url";
import f24 from "@fontsource/source-code-pro/files/source-code-pro-latin-400-normal.woff2?url";
import f25 from "@fontsource/source-code-pro/files/source-code-pro-latin-700-normal.woff2?url";
import f26 from "@fontsource/source-code-pro/files/source-code-pro-latin-ext-400-normal.woff2?url";
import f27 from "@fontsource/source-code-pro/files/source-code-pro-latin-ext-700-normal.woff2?url";
import f28 from "@fontsource/maple-mono/files/maple-mono-latin-400-normal.woff2?url";
import f29 from "@fontsource/maple-mono/files/maple-mono-latin-700-normal.woff2?url";

interface Face {
  family: string;
  weight: 400 | 700;
  url: string;
  range: string | undefined;
}

const FACES: Face[] = [
  { family: "Cascadia Mono", weight: 400, url: f0, range: r_cascadia_mono["latin"] },
  { family: "Cascadia Mono", weight: 700, url: f1, range: r_cascadia_mono["latin"] },
  { family: "Cascadia Mono", weight: 400, url: f2, range: r_cascadia_mono["latin-ext"] },
  { family: "Cascadia Mono", weight: 700, url: f3, range: r_cascadia_mono["latin-ext"] },
  { family: "Cascadia Mono", weight: 400, url: f4, range: r_cascadia_mono["symbols2"] },
  { family: "Cascadia Mono", weight: 700, url: f5, range: r_cascadia_mono["symbols2"] },
  { family: "Cascadia Mono", weight: 400, url: f6, range: r_cascadia_mono["braille"] },
  { family: "Cascadia Mono", weight: 700, url: f7, range: r_cascadia_mono["braille"] },
  { family: "Cascadia Mono", weight: 400, url: f8, range: r_cascadia_mono["cyrillic"] },
  { family: "Cascadia Mono", weight: 700, url: f9, range: r_cascadia_mono["cyrillic"] },
  { family: "Cascadia Mono", weight: 400, url: f10, range: r_cascadia_mono["cyrillic-ext"] },
  { family: "Cascadia Mono", weight: 700, url: f11, range: r_cascadia_mono["cyrillic-ext"] },
  { family: "Cascadia Mono", weight: 400, url: f12, range: r_cascadia_mono["greek"] },
  { family: "Cascadia Mono", weight: 700, url: f13, range: r_cascadia_mono["greek"] },
  { family: "JetBrains Mono", weight: 400, url: f14, range: r_jetbrains_mono["latin"] },
  { family: "JetBrains Mono", weight: 700, url: f15, range: r_jetbrains_mono["latin"] },
  { family: "JetBrains Mono", weight: 400, url: f16, range: r_jetbrains_mono["latin-ext"] },
  { family: "JetBrains Mono", weight: 700, url: f17, range: r_jetbrains_mono["latin-ext"] },
  { family: "Fira Code", weight: 400, url: f18, range: r_fira_code["latin"] },
  { family: "Fira Code", weight: 700, url: f19, range: r_fira_code["latin"] },
  { family: "Fira Code", weight: 400, url: f20, range: r_fira_code["latin-ext"] },
  { family: "Fira Code", weight: 700, url: f21, range: r_fira_code["latin-ext"] },
  { family: "Fira Code", weight: 400, url: f22, range: r_fira_code["symbols2"] },
  { family: "Fira Code", weight: 700, url: f23, range: r_fira_code["symbols2"] },
  { family: "Source Code Pro", weight: 400, url: f24, range: r_source_code_pro["latin"] },
  { family: "Source Code Pro", weight: 700, url: f25, range: r_source_code_pro["latin"] },
  { family: "Source Code Pro", weight: 400, url: f26, range: r_source_code_pro["latin-ext"] },
  { family: "Source Code Pro", weight: 700, url: f27, range: r_source_code_pro["latin-ext"] },
  { family: "Maple Mono", weight: 400, url: f28, range: undefined },
  { family: "Maple Mono", weight: 700, url: f29, range: undefined },
];

export interface TermFontDef {
  id: string;
  label: string;
  /** Bundled family; null = the operating system's monospace font. */
  family: string | null;
}

/** Chosen from usage data (Google Fonts popularity, GitHub stars, editor/terminal defaults). */
export const TERM_FONTS: TermFontDef[] = [
  { id: "cascadia", label: "Cascadia Mono (default)", family: "Cascadia Mono" },
  { id: "jetbrains", label: "JetBrains Mono (ligatures)", family: "JetBrains Mono" },
  { id: "fira", label: "Fira Code (ligatures)", family: "Fira Code" },
  { id: "source", label: "Source Code Pro", family: "Source Code Pro" },
  { id: "maple", label: "Maple Mono (ligatures)", family: "Maple Mono" },
  { id: "system", label: "System font (Consolas / Menlo / DejaVu Sans Mono)", family: null },
];

const SYSTEM_STACK = '"DejaVu Sans Mono", Menlo, Consolas, "Liberation Mono", monospace';

function termFontDef(id: string): TermFontDef {
  return TERM_FONTS.find((f) => f.id === id) ?? TERM_FONTS[0];
}

/** CSS font-family for the terminal: the font, then Cascadia Mono (box drawing), then the system. */
export function termFontStack(id: string): string {
  const f = termFontDef(id);
  if (!f.family) return SYSTEM_STACK;
  return f.family === "Cascadia Mono" ? `"Cascadia Mono", ${SYSTEM_STACK}` : `"${f.family}", "Cascadia Mono", ${SYSTEM_STACK}`;
}

let registered = false;
/** Make the bundled fonts known to this window (nothing is downloaded until a font is used:
 * terminals, the .mono text, the font preview in Settings). */
export function registerTermFonts() {
  if (registered || typeof FontFace === "undefined") return;
  registered = true;
  for (const f of FACES) {
    const desc: FontFaceDescriptors = { weight: String(f.weight), style: "normal", display: "block" };
    if (f.range) desc.unicodeRange = f.range;
    document.fonts.add(new FontFace(f.family, `url("${f.url}") format("woff2")`, desc));
  }
}

/** Text that pulls in the subsets a terminal needs (letters, accents, box drawing, blocks). */
const SAMPLE = "aÃç─│╭█⠋";

/**
 * Load the font (regular and bold) before a terminal measures its characters: xterm.js sizes its
 * cells once, with whatever font is available at that moment. Never rejects.
 */
export async function loadTermFont(id: string): Promise<void> {
  registerTermFonts();
  const f = termFontDef(id);
  if (!f.family) return;
  const families = f.family === "Cascadia Mono" ? [f.family] : [f.family, "Cascadia Mono"];
  await Promise.all(
    families.flatMap((fam) => [400, 700].map((w) => document.fonts.load(`${w} 16px "${fam}"`, SAMPLE).catch(() => []))),
  );
}
