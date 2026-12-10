// Interface preferences (theme, scale, sidebar width, terminal font, OSC 52). Not secret: kept in localStorage so the
// lock screen and detached windows use them before unlock; changes propagate between windows
// through the "storage" event. Every access is guarded (storage may be unavailable).
import type { ITheme } from "@xterm/xterm";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { LOGO_VARS, logoPalette, type LogoPalette } from "./brand";
import { loadTermFont, TERM_FONTS, termFontStack } from "./fonts";

/** Interface colours of a theme (CSS custom properties on <html>). */
interface UiColors {
  bg: string;
  panel: string;
  panel2: string;
  hover: string;
  border: string;
  text: string;
  muted: string;
  accent: string;
  /** Text on accent-coloured buttons. */
  onAccent: string;
  ok: string;
  warn: string;
  bad: string;
  /** Terminal background/foreground: must equal the terminal theme's (seamless frame). */
  term: string;
  termText: string;
  missing: string;
}

export interface ThemeDef {
  id: string;
  label: string;
  scheme: "light" | "dark";
  ui: UiColors;
  terminal: ITheme;
}

export const THEMES: ThemeDef[] = [
  {
    // The official Cernux palette ("Celtic green", brand/cernux-identity.md): background #101915,
    // hosts #97D8A7, credentials #DCC18D, face #E4EFE6, face fill #17231D. Default dark theme.
    id: "cernux",
    label: "Cernux (official, Celtic green)",
    scheme: "dark",
    ui: {
      bg: "#101915", panel: "#17231d", panel2: "#1d2c24", hover: "#24352b", border: "#2d4034", text: "#e4efe6", muted: "#93a99a",
      accent: "#97d8a7", onAccent: "#101915", ok: "#8fd49f", warn: "#dcc18d", bad: "#ef8273", term: "#0d1511", termText: "#dfeae1", missing: "#bfa3e6",
    },
    terminal: {
      background: "#0d1511", foreground: "#dfeae1", cursor: "#97d8a7", selectionBackground: "#2b4535",
      black: "#17231d", red: "#ef8273", green: "#97d8a7", yellow: "#dcc18d", blue: "#82b8d9", magenta: "#c9a6e3", cyan: "#7fd1c3", white: "#c9d7cd",
      brightBlack: "#577261", brightRed: "#f59f92", brightGreen: "#b6e6c1", brightYellow: "#ead6ad", brightBlue: "#a5cce6", brightMagenta: "#dbc0ee", brightCyan: "#a4e1d7", brightWhite: "#f1f7f2",
    },
  },
  {
    id: "light",
    label: "Light",
    scheme: "light",
    ui: {
      bg: "#f3f5f8", panel: "#ffffff", panel2: "#eef1f5", hover: "#e6ebf1", border: "#d5dbe3", text: "#1d2430", muted: "#5d6b7c",
      accent: "#0969da", onAccent: "#ffffff", ok: "#1a7f37", warn: "#9a6700", bad: "#cf222e", term: "#fbfcfd", termText: "#1f2328", missing: "#8250df",
    },
    terminal: {
      background: "#fbfcfd", foreground: "#1f2328", cursor: "#0969da", selectionBackground: "#b6d7ff",
      black: "#24292f", red: "#cf222e", green: "#116329", yellow: "#7d4e00", blue: "#0969da", magenta: "#8250df", cyan: "#1b7c83", white: "#6e7781",
      brightBlack: "#57606a", brightRed: "#a40e26", brightGreen: "#1a7f37", brightYellow: "#633c01", brightBlue: "#218bff", brightMagenta: "#a475f9", brightCyan: "#3192aa", brightWhite: "#8c959f",
    },
  },
  {
    id: "mint",
    label: "Mint (light green)",
    scheme: "light",
    ui: {
      bg: "#eef6f1", panel: "#fbfefc", panel2: "#e3f0e8", hover: "#d8eadf", border: "#c3dccd", text: "#1d2b24", muted: "#587064",
      accent: "#1f8a5b", onAccent: "#ffffff", ok: "#2f7d32", warn: "#9a6a00", bad: "#c62828", term: "#fbfefc", termText: "#1d2b24", missing: "#7b4fa0",
    },
    terminal: {
      background: "#fbfefc", foreground: "#1d2b24", cursor: "#1f8a5b", selectionBackground: "#bfe3cf",
      black: "#1d2b24", red: "#c62828", green: "#1f7a45", yellow: "#8a6100", blue: "#1f5f9a", magenta: "#8a3f8a", cyan: "#17808a", white: "#587064",
      brightBlack: "#44584d", brightRed: "#d84343", brightGreen: "#2a9459", brightYellow: "#a07400", brightBlue: "#2f76b5", brightMagenta: "#a25aa2", brightCyan: "#239aa5", brightWhite: "#7d9488",
    },
  },
  {
    id: "sepia",
    label: "Sepia (warm light)",
    scheme: "light",
    ui: {
      bg: "#f1e8d2", panel: "#faf4e4", panel2: "#ece1c6", hover: "#e5d7b6", border: "#d6c49b", text: "#3b3022", muted: "#75664f",
      accent: "#9c4f26", onAccent: "#ffffff", ok: "#4a7424", warn: "#8f6200", bad: "#b3261e", term: "#faf4e4", termText: "#3b3022", missing: "#7b4fa0",
    },
    terminal: {
      background: "#faf4e4", foreground: "#3b3022", cursor: "#9c4f26", selectionBackground: "#e6d2a3",
      black: "#3b3022", red: "#b3261e", green: "#4a7424", yellow: "#865c00", blue: "#2f5f8a", magenta: "#8a3f7a", cyan: "#2a7a72", white: "#75664f",
      brightBlack: "#5e5040", brightRed: "#c9442f", brightGreen: "#5c8a2f", brightYellow: "#9c6d00", brightBlue: "#3f74a3", brightMagenta: "#a3568f", brightCyan: "#358c83", brightWhite: "#948467",
    },
  },
  {
    id: "dark",
    label: "Dark",
    scheme: "dark",
    ui: {
      bg: "#0f141a", panel: "#161c24", panel2: "#1d2530", hover: "#222c39", border: "#2a3441", text: "#d6dde6", muted: "#8b98a8",
      accent: "#4b9eff", onAccent: "#ffffff", ok: "#57ab5a", warn: "#d6a33a", bad: "#e5534b", term: "#0d1117", termText: "#d1d7e0", missing: "#a371f7",
    },
    terminal: { background: "#0d1117", foreground: "#d1d7e0", cursor: "#6cb6ff", selectionBackground: "#2d4f7c" },
  },
  {
    id: "graphite",
    label: "Graphite (neutral grey)",
    scheme: "dark",
    ui: {
      bg: "#18181b", panel: "#1f1f23", panel2: "#28282d", hover: "#303036", border: "#3a3a41", text: "#e4e4e7", muted: "#a1a1aa",
      accent: "#f0a030", onAccent: "#18181b", ok: "#4ade80", warn: "#fbbf24", bad: "#f87171", term: "#141416", termText: "#e4e4e7", missing: "#c084fc",
    },
    terminal: {
      background: "#141416", foreground: "#e4e4e7", cursor: "#f0a030", selectionBackground: "#44444c",
      black: "#27272a", red: "#f87171", green: "#4ade80", yellow: "#facc15", blue: "#60a5fa", magenta: "#c084fc", cyan: "#22d3ee", white: "#d4d4d8",
      brightBlack: "#5c5c66", brightRed: "#fca5a5", brightGreen: "#86efac", brightYellow: "#fde047", brightBlue: "#93c5fd", brightMagenta: "#d8b4fe", brightCyan: "#67e8f9", brightWhite: "#fafafa",
    },
  },
  {
    id: "midnight",
    label: "Midnight (dark blue)",
    scheme: "dark",
    ui: {
      bg: "#0b0f1c", panel: "#121a2e", panel2: "#18213a", hover: "#1f2a48", border: "#26304d", text: "#c8d3f5", muted: "#7f8bb5",
      accent: "#82aaff", onAccent: "#0b0f1c", ok: "#8fd69d", warn: "#ffc777", bad: "#ff757f", term: "#0f1424", termText: "#c8d3f5", missing: "#c099ff",
    },
    terminal: {
      background: "#0f1424", foreground: "#c8d3f5", cursor: "#82aaff", selectionBackground: "#2f3b5c",
      black: "#1b1d2b", red: "#ff757f", green: "#c3e88d", yellow: "#ffc777", blue: "#82aaff", magenta: "#c099ff", cyan: "#86e1fc", white: "#828bb8",
      brightBlack: "#444a73", brightRed: "#ff8d94", brightGreen: "#c7fb6d", brightYellow: "#ffd8ab", brightBlue: "#9ab8ff", brightMagenta: "#caabff", brightCyan: "#b2ebff", brightWhite: "#c8d3f5",
    },
  },
  {
    id: "ocean",
    label: "Ocean (dark teal)",
    scheme: "dark",
    ui: {
      bg: "#0b1a1e", panel: "#102328", panel2: "#152c32", hover: "#1b363d", border: "#23444c", text: "#cfe7ea", muted: "#85a8ae",
      accent: "#2ec4c4", onAccent: "#0b1a1e", ok: "#6fcf97", warn: "#f2c94c", bad: "#ff7b72", term: "#0a171b", termText: "#cfe7ea", missing: "#b392f0",
    },
    terminal: {
      background: "#0a171b", foreground: "#cfe7ea", cursor: "#2ec4c4", selectionBackground: "#1f4a52",
      black: "#142a30", red: "#ff7b72", green: "#6fcf97", yellow: "#f2c94c", blue: "#56b6f2", magenta: "#b392f0", cyan: "#2ec4c4", white: "#bcd6da",
      brightBlack: "#4a6c73", brightRed: "#ffa198", brightGreen: "#93e0b2", brightYellow: "#f7da7c", brightBlue: "#84cdf7", brightMagenta: "#cbb2f6", brightCyan: "#6ee0e0", brightWhite: "#ecf8f9",
    },
  },
  {
    id: "forest",
    label: "Forest (dark green)",
    scheme: "dark",
    ui: {
      bg: "#0f1a14", panel: "#14221a", panel2: "#1a2b21", hover: "#213529", border: "#2a4033", text: "#d5e6da", muted: "#8fa898",
      accent: "#5fc48a", onAccent: "#0f1a14", ok: "#7bd88f", warn: "#e6c062", bad: "#ef7a6d", term: "#0d1711", termText: "#d5e6da", missing: "#b79ce0",
    },
    terminal: {
      background: "#0d1711", foreground: "#d5e6da", cursor: "#5fc48a", selectionBackground: "#2a4a36",
      black: "#1a2a20", red: "#ef7a6d", green: "#7bd88f", yellow: "#e6c062", blue: "#6fb3d2", magenta: "#c29be0", cyan: "#6fd1c0", white: "#c8d8cc",
      brightBlack: "#52705d", brightRed: "#f59a8f", brightGreen: "#9be8aa", brightYellow: "#f0d488", brightBlue: "#92c7e0", brightMagenta: "#d4b5ec", brightCyan: "#93e0d3", brightWhite: "#eef6f0",
    },
  },
  {
    id: "plum",
    label: "Plum (dark purple)",
    scheme: "dark",
    ui: {
      bg: "#1a1320", panel: "#21182a", panel2: "#2a1f35", hover: "#33263f", border: "#40304f", text: "#e6dcef", muted: "#a796b8",
      accent: "#c792ea", onAccent: "#1a1320", ok: "#9ece6a", warn: "#e0af68", bad: "#f7768e", term: "#17111d", termText: "#e6dcef", missing: "#7dcfff",
    },
    terminal: {
      background: "#17111d", foreground: "#e6dcef", cursor: "#c792ea", selectionBackground: "#45325a",
      black: "#2a1f35", red: "#f7768e", green: "#9ece6a", yellow: "#e0af68", blue: "#7aa2f7", magenta: "#c792ea", cyan: "#7dcfff", white: "#cfc3dc",
      brightBlack: "#655278", brightRed: "#ff94a8", brightGreen: "#b5e08a", brightYellow: "#f0c88c", brightBlue: "#9db9fb", brightMagenta: "#dbb2f2", brightCyan: "#a3dcff", brightWhite: "#f5effa",
    },
  },
  {
    id: "ember",
    label: "Ember (dark red)",
    scheme: "dark",
    ui: {
      bg: "#1a1212", panel: "#221717", panel2: "#2b1d1d", hover: "#352424", border: "#442d2d", text: "#ecdcd8", muted: "#a88e88",
      accent: "#ff7a45", onAccent: "#1a1212", ok: "#8cc47a", warn: "#f2b35b", bad: "#ff5c6a", term: "#170f0f", termText: "#ecdcd8", missing: "#c9a0f0",
    },
    terminal: {
      background: "#170f0f", foreground: "#ecdcd8", cursor: "#ff7a45", selectionBackground: "#4a2a26",
      black: "#2b1d1d", red: "#ff5c6a", green: "#8cc47a", yellow: "#f2b35b", blue: "#7fa7e0", magenta: "#d68fd0", cyan: "#6ec4c0", white: "#d9c8c4",
      brightBlack: "#6e5450", brightRed: "#ff8a94", brightGreen: "#a8d896", brightYellow: "#f7ca83", brightBlue: "#a1bfea", brightMagenta: "#e5addf", brightCyan: "#92d6d2", brightWhite: "#f7ece9",
    },
  },
  {
    id: "taupe",
    label: "Taupe (dark grey-brown)",
    scheme: "dark",
    ui: {
      bg: "#1c1916", panel: "#24201c", panel2: "#2d2823", hover: "#36302a", border: "#433b34", text: "#e3dbd1", muted: "#a39686",
      accent: "#d4a373", onAccent: "#1c1916", ok: "#9fbf7f", warn: "#e0b45e", bad: "#e07a6a", term: "#1e1a17", termText: "#ddd3c7", missing: "#c49ad6",
    },
    terminal: {
      background: "#1e1a17", foreground: "#ddd3c7", cursor: "#d4a373", selectionBackground: "#4a4038",
      black: "#2a2420", red: "#d9776b", green: "#a3be8c", yellow: "#e5c07b", blue: "#8fa9c4", magenta: "#c49ad6", cyan: "#8fbcbb", white: "#cfc4b8",
      brightBlack: "#6b5f55", brightRed: "#e8907f", brightGreen: "#b8d19e", brightYellow: "#f0d49a", brightBlue: "#a9c0d8", brightMagenta: "#d4b0e3", brightCyan: "#a6d0cf", brightWhite: "#ede4da",
    },
  },
];
export type ThemeName = string;

const KEY = { theme: "ui.theme", zoom: "ui.zoom", sidebar: "ui.sidebarWidth" };
export const ZOOM_MIN = 0.6;
export const ZOOM_MAX = 2.0;
export const SIDEBAR_MIN = 200;
export const SIDEBAR_MAX = 600;

function read(k: string): string | null {
  try {
    return localStorage.getItem(k);
  } catch {
    return null;
  }
}

function write(k: string, v: string) {
  try {
    localStorage.setItem(k, v);
  } catch {
    /* storage unavailable: preference only lasts for this window */
  }
}

/** Until a theme is chosen: the system's light/dark preference (dark: the official Cernux theme). */
export function getTheme(): ThemeName {
  const t = read(KEY.theme);
  if (t && THEMES.some((x) => x.id === t)) return t;
  return window.matchMedia?.("(prefers-color-scheme: light)").matches ? "light" : "cernux";
}

function themeDef(): ThemeDef {
  const id = getTheme();
  return THEMES.find((x) => x.id === id) ?? THEMES[0];
}

/** Logo colours of a theme (D35). */
export function themeLogo(def: ThemeDef): LogoPalette {
  return logoPalette(def.ui);
}

let lastIcon = "";

/** The native icons are recoloured by the main window and the dialog windows (Settings changes the
 * theme) only: the backend refuses brand_apply from terminal and SFTP windows. */
function mayApplyBrand(): boolean {
  try {
    const label = getCurrentWebview().label;
    return label === "main" || label.startsWith("dlg-");
  } catch {
    return false;
  }
}

/** "#rrggbb" + alpha -> "rgba(r, g, b, a)". */
function rgba(hex: string, a: number): string {
  const n = parseInt(hex.slice(1, 7), 16);
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${a})`;
}

export function terminalTheme(): ITheme {
  const def = themeDef();
  // Scrollbar like the rest of the app: thin, theme text colour at low opacity, lighter on hover.
  return {
    ...def.terminal,
    scrollbarSliderBackground: rgba(def.ui.termText, 0.24),
    scrollbarSliderHoverBackground: rgba(def.ui.termText, 0.4),
    scrollbarSliderActiveBackground: rgba(def.ui.termText, 0.5),
    overviewRulerBorder: "rgba(0, 0, 0, 0)",
  };
}

const cssName = (k: string) => "--" + k.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());

function applyTheme() {
  const def = themeDef();
  const root = document.documentElement;
  root.dataset.theme = def.id;
  for (const [k, v] of Object.entries(def.ui)) root.style.setProperty(cssName(k), v);
  root.style.colorScheme = def.scheme;
  // Logo and icon colours: inline SVGs follow these properties at once; the backend recolours the
  // native icons (window, taskbar, tray, Dock) with the same palette.
  const logo = themeLogo(def);
  for (const [k, name] of Object.entries(LOGO_VARS)) root.style.setProperty(name, logo[k as keyof LogoPalette]);
  const key = JSON.stringify(logo);
  if (key !== lastIcon && mayApplyBrand()) {
    lastIcon = key;
    invoke("brand_apply", { palette: logo }).catch(() => {
      lastIcon = "";
    });
  }
  window.dispatchEvent(new Event("ui-theme"));
}

export function setTheme(t: ThemeName) {
  write(KEY.theme, t);
  applyTheme();
}

export function getZoom(): number {
  const z = parseFloat(read(KEY.zoom) ?? "1");
  return Number.isFinite(z) ? Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, z)) : 1;
}

function applyZoom() {
  getCurrentWebview()
    .setZoom(getZoom())
    .catch(() => {});
  // Settings shows the scale (changed with Ctrl +/- in any window).
  window.dispatchEvent(new Event("ui-zoom"));
}

export function setZoom(z: number) {
  const v = Math.round(Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, z)) * 10) / 10;
  write(KEY.zoom, String(v));
  applyZoom();
}

export function getSidebarWidth(): number {
  const w = parseInt(read(KEY.sidebar) ?? "280", 10);
  return Number.isFinite(w) ? Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, w)) : 280;
}

export function setSidebarWidth(w: number) {
  write(KEY.sidebar, String(Math.round(Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, w)))));
}

/** Ctrl + / Ctrl - / Ctrl 0: returns true if the key was a zoom shortcut (and applied it). */
function handleZoomKey(e: KeyboardEvent): boolean {
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return false;
  if (e.key === "+" || e.key === "=" || e.code === "NumpadAdd") setZoom(getZoom() + 0.1);
  else if (e.key === "-" || e.code === "NumpadSubtract") setZoom(getZoom() - 0.1);
  else if (e.key === "0" || e.code === "Numpad0") setZoom(1);
  else return false;
  return true;
}

/** Apply preferences in this window and follow changes made in other windows. */
export function initPrefs() {
  applyTheme();
  applyZoom();
  window.addEventListener("storage", (e) => {
    if (e.key === KEY.theme) applyTheme();
    if (e.key === KEY.zoom) applyZoom();
    // Changed in another window (Settings is its own window): resize this window's terminals.
    if (e.key === "ui.termFont") window.dispatchEvent(new Event("ui-term-font"));
    if (e.key === "ui.termFontFamily") loadTermFont(getTermFont()).finally(() => window.dispatchEvent(new Event("ui-term-font")));
  });
  window.addEventListener("keydown", (e) => {
    if (handleZoomKey(e)) e.preventDefault();
  });
}

/** Collapsed sidebar groups as stored by versions before 0.1.28 (now kept in the vault):
 * read once to migrate, then removed. */
export function takeLegacyCollapsed(): string[] {
  try {
    const v = JSON.parse(read("ui.collapsed") ?? "{}");
    return v && typeof v === "object" ? Object.keys(v).filter((k) => v[k] === true) : [];
  } catch {
    return [];
  }
}

export function clearLegacyCollapsed() {
  try {
    localStorage.removeItem("ui.collapsed");
  } catch {
    /* storage unavailable */
  }
}

/** OSC 52: programs on the server may copy text to the clipboard (off by default, D26). */
export function getOsc52(): boolean {
  return read("ui.osc52") === "on";
}

export function setOsc52(on: boolean) {
  write("ui.osc52", on ? "on" : "off");
}

/** The graphics card draws the terminals (WebGL: much faster with heavy output); the plain
 * renderer is used when it is off or not available. On by default. */
export function getGpuTerminal(): boolean {
  return read("ui.gpuTerm") !== "off";
}

export function setGpuTerminal(on: boolean) {
  write("ui.gpuTerm", on ? "on" : "off");
}

/** Terminal font size (px). */
export const TERM_FONT_MIN = 9;
export const TERM_FONT_MAX = 24;
export function getTermFontSize(): number {
  const n = Number(read("ui.termFont"));
  return n >= TERM_FONT_MIN && n <= TERM_FONT_MAX ? n : 13;
}

/** Terminal font (id from TERM_FONTS). */
export function getTermFont(): string {
  const v = read("ui.termFontFamily");
  return v && TERM_FONTS.some((f) => f.id === v) ? v : "cascadia";
}

/** CSS font-family of the chosen terminal font. */
export function termFontFamily(): string {
  return termFontStack(getTermFont());
}

/** Choose the terminal font: loaded first, then open terminals switch to it. */
export function setTermFont(id: string) {
  write("ui.termFontFamily", id);
  loadTermFont(id).finally(() => window.dispatchEvent(new Event("ui-term-font")));
}

export function setTermFontSize(n: number) {
  const v = Math.min(TERM_FONT_MAX, Math.max(TERM_FONT_MIN, Math.round(n)));
  write("ui.termFont", String(v));
  window.dispatchEvent(new Event("ui-term-font"));
}

/** The "First steps" list was hidden by the user. */
export function getFirstRunHidden(): boolean {
  return read("ui.firstRunHidden") === "on";
}

export function setFirstRunHidden(on: boolean) {
  write("ui.firstRunHidden", on ? "on" : "off");
}
