import type { SftpEntry, TransferEvent } from "../../types";

export type Side = "local" | "remote";

/** Widths of the Size and Modified columns (the Name column takes the rest). */
export interface Cols {
  size: number;
  date: number;
}

export const DEFAULT_COLS: Cols = { size: 80, date: 175 };
const COLS_KEY = "ui.sftpCols";
export const COL_MIN = { name: 80, size: 40, date: 60 };

export function loadCols(): Record<Side, Cols> {
  const ok = (c: unknown): c is Cols =>
    !!c && typeof c === "object" && Number.isFinite((c as Cols).size) && Number.isFinite((c as Cols).date) && (c as Cols).size >= COL_MIN.size && (c as Cols).date >= COL_MIN.date;
  try {
    const v = JSON.parse(localStorage.getItem(COLS_KEY) ?? "{}");
    return { local: ok(v.local) ? v.local : DEFAULT_COLS, remote: ok(v.remote) ? v.remote : DEFAULT_COLS };
  } catch {
    return { local: DEFAULT_COLS, remote: DEFAULT_COLS };
  }
}

export function saveCols(c: Record<Side, Cols>) {
  try {
    localStorage.setItem(COLS_KEY, JSON.stringify(c));
  } catch {
    /* storage unavailable */
  }
}

export interface Pane {
  path: string;
  entries: SftpEntry[];
  sel: string[];
  loading: boolean;
  error: string | null;
  /** Keyboard position (a name) and the start of a Shift range. */
  cursor: string | null;
  anchor: string | null;
}

export const emptyPane: Pane = { path: "", entries: [], sel: [], loading: true, error: null, cursor: null, anchor: null };
type TransferState = "queued" | "running" | "done" | "failed" | "cancelled";

/** How a folder was reached (for the back / forward history): `n` steps back or forward when the
 * button was pressed again before the folder was listed. */
export type Nav = "push" | { dir: "back" | "fwd"; n: number };

export interface Hist {
  back: string[];
  fwd: string[];
}

/** The history after leaving the folder `from`. Max 50 per list. */
export function hopped(h: Hist, from: string, how: Nav): Hist {
  if (how === "push") return { back: [...h.back, from].slice(-50), fwd: [] };
  const src = h[how.dir];
  const left = src.slice(0, -how.n);
  // The folders skipped are found again in the other direction, in order.
  const other = [...(how.dir === "back" ? h.fwd : h.back), from, ...src.slice(-how.n).slice(1).reverse()].slice(-50);
  return how.dir === "back" ? { back: left, fwd: other } : { back: other, fwd: left };
}

export interface Transfer {
  id: string;
  /** "open": a server file copied to be opened (D45); it never waits in the queue. */
  kind: "upload" | "download" | "open";
  label: string;
  /** Side and folder that receive the files (refreshed when the transfer ends). */
  destSide: Side;
  destDir: string;
  state: TransferState;
  file: string;
  done: number;
  total: number;
  files: number;
  skipped: string[];
  error: string | null;
  run: (id: string, onEvent: (e: TransferEvent) => void) => Promise<void>;
}

/** Same format as Date.toLocaleString(), created once (not per row and render). */
export const DATE_FMT = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric", second: "numeric" });

export function formatSize(n: number): string {
  if (n < 1024) return `${n} B`;
  const u = ["KiB", "MiB", "GiB", "TiB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v < 10 ? 1 : 0)} ${u[i]}`;
}

/** Do this computer's folders ignore upper / lower case in names (Windows, macOS)? */
export const LOCAL_IGNORES_CASE = typeof navigator !== "undefined" && /WIN|MAC/.test((navigator.platform ?? "").toUpperCase());

const localSep = (p: string) => (p.includes("\\") && !p.includes("/") ? "\\" : "/");

export const localJoin = (dir: string, name: string) => {
  const s = localSep(dir);
  return dir.endsWith(s) ? dir + name : dir + s + name;
};

export const remoteJoin = (dir: string, name: string) => (dir.endsWith("/") ? dir + name : `${dir}/${name}`);
export const baseName = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;
