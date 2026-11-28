// Interface preferences (theme, scale, sidebar width). Not secret: kept in localStorage so the
// lock screen and detached windows use them before unlock; changes propagate between windows
// through the "storage" event. Every access is guarded (storage may be unavailable).
import type { ITheme } from "@xterm/xterm";
import { getCurrentWebview } from "@tauri-apps/api/webview";

export type ThemeName = "light" | "dark" | "midnight" | "taupe";

export const THEMES: { id: ThemeName; label: string; terminal: ITheme }[] = [
  {
    id: "light",
    label: "Light",
    terminal: {
      background: "#fbfcfd",
      foreground: "#1f2328",
      cursor: "#0969da",
      selectionBackground: "#b6d7ff",
      black: "#24292f",
      red: "#cf222e",
      green: "#116329",
      yellow: "#7d4e00",
      blue: "#0969da",
      magenta: "#8250df",
      cyan: "#1b7c83",
      white: "#6e7781",
      brightBlack: "#57606a",
      brightRed: "#a40e26",
      brightGreen: "#1a7f37",
      brightYellow: "#633c01",
      brightBlue: "#218bff",
      brightMagenta: "#a475f9",
      brightCyan: "#3192aa",
      brightWhite: "#8c959f",
    },
  },
  {
    id: "dark",
    label: "Dark",
    terminal: { background: "#0d1117", foreground: "#d1d7e0", cursor: "#6cb6ff", selectionBackground: "#2d4f7c" },
  },
  {
    id: "midnight",
    label: "Midnight (dark blue)",
    terminal: {
      background: "#0f1424",
      foreground: "#c8d3f5",
      cursor: "#82aaff",
      selectionBackground: "#2f3b5c",
      black: "#1b1d2b",
      red: "#ff757f",
      green: "#c3e88d",
      yellow: "#ffc777",
      blue: "#82aaff",
      magenta: "#c099ff",
      cyan: "#86e1fc",
      white: "#828bb8",
      brightBlack: "#444a73",
      brightRed: "#ff8d94",
      brightGreen: "#c7fb6d",
      brightYellow: "#ffd8ab",
      brightBlue: "#9ab8ff",
      brightMagenta: "#caabff",
      brightCyan: "#b2ebff",
      brightWhite: "#c8d3f5",
    },
  },
  {
    id: "taupe",
    label: "Taupe (dark grey-brown)",
    terminal: {
      background: "#1e1a17",
      foreground: "#ddd3c7",
      cursor: "#d4a373",
      selectionBackground: "#4a4038",
      black: "#2a2420",
      red: "#d9776b",
      green: "#a3be8c",
      yellow: "#e5c07b",
      blue: "#8fa9c4",
      magenta: "#c49ad6",
      cyan: "#8fbcbb",
      white: "#cfc4b8",
      brightBlack: "#6b5f55",
      brightRed: "#e8907f",
      brightGreen: "#b8d19e",
      brightYellow: "#f0d49a",
      brightBlue: "#a9c0d8",
      brightMagenta: "#d4b0e3",
      brightCyan: "#a6d0cf",
      brightWhite: "#ede4da",
    },
  },
];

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

export function getTheme(): ThemeName {
  const t = read(KEY.theme);
  if (t === "light" || t === "dark" || t === "midnight" || t === "taupe") return t;
  return window.matchMedia?.("(prefers-color-scheme: light)").matches ? "light" : "dark";
}

export function terminalTheme(): ITheme {
  return (THEMES.find((x) => x.id === getTheme()) ?? THEMES[1]).terminal;
}

function applyTheme() {
  document.documentElement.dataset.theme = getTheme();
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
export function handleZoomKey(e: KeyboardEvent): boolean {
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
  });
  window.addEventListener("keydown", (e) => {
    if (handleZoomKey(e)) e.preventDefault();
  });
}

/** Collapsed sidebar groups (list ids, "__manual", "__recent"): opaque ids only. */
export function getCollapsed(): Record<string, boolean> {
  try {
    const v = JSON.parse(read("ui.collapsed") ?? "{}");
    return v && typeof v === "object" ? v : {};
  } catch {
    return {};
  }
}

export function setCollapsedPref(v: Record<string, boolean>) {
  write("ui.collapsed", JSON.stringify(Object.fromEntries(Object.entries(v).filter(([, c]) => c))));
}

/** Terminal font size (px). */
export const TERM_FONT_MIN = 9;
export const TERM_FONT_MAX = 24;
export function getTermFontSize(): number {
  const n = Number(read("ui.termFont"));
  return n >= TERM_FONT_MIN && n <= TERM_FONT_MAX ? n : 13;
}

export function setTermFontSize(n: number) {
  const v = Math.min(TERM_FONT_MAX, Math.max(TERM_FONT_MIN, Math.round(n)));
  write("ui.termFont", String(v));
  window.dispatchEvent(new Event("ui-term-font"));
}
