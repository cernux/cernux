import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { api, errorMessage } from "../api";
import { hasControlChars, nameFilter, opensAsProgram } from "../logic";
import { ask } from "./dialogs";
import { useActivityPing } from "../activity";
import type { SftpEntry, SftpWindowInfo, TransferEvent } from "../types";
import { IconBack, IconForward, IconHistory, IconHome, IconRefresh, IconUp } from "./icons";
import { Side, Cols, DEFAULT_COLS, COL_MIN, loadCols, saveCols, Pane, emptyPane, Nav, Hist, hopped, LOCAL_IGNORES_CASE, Transfer, localJoin, remoteJoin, baseName, formatSize } from "./sftp/model";
import { filterEntries, RowHandlers, FileList, TransferRow, PathInput, NameDialog } from "./sftp/parts";

/** Transfers running at the same time; the others wait in the list. */
const MAX_PARALLEL = 2;
const BIN = navigator.platform.toUpperCase().includes("WIN") ? "Recycle Bin" : "Trash";
const MAX_RECENT = 10;
const newTransferId = () => `t-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;

/**
 * SFTP window: local files on the left, server files on the right. Drag between the two panes
 * (or drop files from the system onto the window) to copy. Remote: new folder, rename, delete.
 * Local side: new folder, rename, delete (to the Recycle Bin / Trash; permanent only with
 * Shift+Delete and a confirmation), and downloads into the shown folder.
 * The folders shown are remembered per host (encrypted vault). Each side has a name filter:
 * typing letters while a side is selected starts filtering it (Esc clears). Column widths
 * (drag the separators in the header, double-click resets) are remembered on this computer.
 * Keyboard: ↑/↓ (Shift extends the selection), Home/End/PgUp/PgDn, ←/→ or Tab change side,
 * Enter opens (as a double-click), Backspace goes up, Shift+→ / Shift+← copy the selection to the
 * other side, Ctrl+A selects all, Ctrl+Shift+C copies the full paths of the selection (or of the
 * folder shown), Ctrl+↓/↑ (hold Ctrl, release to open) shows the recent folders.
 * Opening a file (double-click, Enter or "Open", D45) hands it to this computer's default
 * application for its type; a server file is first copied (shown with the transfers, cancellable)
 * as a read-only file into a private folder, so changes never go back to the server. Types that
 * run programs (.exe, .bat, .ps1, .sh, .desktop…) ask first.
 * Back / forward: the mouse's side buttons (on the side under the pointer) or ◀ ▶ at the top of
 * each side go through the folders visited on that side in this window.
 * Right click (on an item or the empty area): open, copy to the other side, copy the path, rename,
 * delete, new folder, refresh.
 * F2 or Ctrl+R renames the selected item in place (the whole name is selected, extension
 * included; Enter or leaving the field saves, Esc cancels).
 * Delete removes the selection after asking: on the server (no recycle bin there), or on this
 * computer to the Recycle Bin / Trash; Shift+Delete on this computer deletes permanently.
 * Recent folders (max 10 per side and host, encrypted vault) are folders worked in: a file
 * selected, files copied from/to it, its path typed, or something created/renamed/deleted in it;
 * folders only passed through are not kept.
 * Transfers are listed at the bottom: at most 2 run at once, the others wait; × cancels a
 * running one (its half-copied file is deleted), removes a waiting one, or clears a finished one.
 */
export default function SftpApp() {
  const [info, setInfo] = useState<SftpWindowInfo | null>(null);
  useActivityPing();
  const [fatal, setFatal] = useState<string | null>(null);
  const [local, setLocal] = useState<Pane>(emptyPane);
  const [remote, setRemote] = useState<Pane>(emptyPane);
  const [focus, setFocus] = useState<Side>("remote");
  const [transfers, setTransfers] = useState<Transfer[]>([]);
  const [recents, setRecents] = useState<Record<Side, string[]>>({ local: [], remote: [] });
  // Recent folders list: opened with Ctrl+↓/↑ (release Ctrl to open) or its button.
  const [rp, setRp] = useState<{ side: Side; index: number; via: "ctrl" | "click" } | null>(null);
  const [hint, setHintText] = useState<string | null>(null);
  // Folders visited on each side in this window (back / forward).
  const [hist, setHist] = useState<Record<Side, Hist>>({ local: { back: [], fwd: [] }, remote: { back: [], fwd: [] } });
  // Right-click menu.
  const [menu, setMenu] = useState<{ side: Side; x: number; y: number; name: string | null } | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  // The menu always fits in the window.
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!menu || !el) return;
    const r = el.getBoundingClientRect();
    el.style.left = `${Math.max(4, Math.min(menu.x, window.innerWidth - r.width - 4))}px`;
    el.style.top = `${Math.max(4, Math.min(menu.y, window.innerHeight - r.height - 4))}px`;
  }, [menu]);
  useEffect(() => {
    if (!menu) return;
    const close = (e: Event) => {
      if (!(e.target as HTMLElement).closest?.(".context-menu")) setMenu(null);
    };
    // Only the menu: the same key does not also clear the filter.
    const esc = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      setMenu(null);
    };
    const blur = () => setMenu(null);
    window.addEventListener("mousedown", close);
    window.addEventListener("keydown", esc, true);
    window.addEventListener("blur", blur);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("keydown", esc, true);
      window.removeEventListener("blur", blur);
    };
  }, [menu]);
  // Item being renamed in place, and its folder.
  const [renaming, setRenaming] = useState<{ side: Side; name: string; dir: string } | null>(null);
  const hintTimer = useRef<number | undefined>(undefined);
  const setHint = (h: string) => {
    setHintText(h);
    window.clearTimeout(hintTimer.current);
    hintTimer.current = window.setTimeout(() => setHintText(null), 5000);
  };
  useEffect(() => () => window.clearTimeout(hintTimer.current), []);
  const [nameDlg, setNameDlg] = useState<{ title: string; value: string; apply: (v: string) => Promise<void> } | null>(null);
  // Items dragged to the other side; the ghost under the pointer is moved directly in the DOM (no
  // re-render of the window on every mouse move).
  const [drag, setDrag] = useState<{ from: Side; names: string[] } | null>(null);
  const ghostRef = useRef<HTMLDivElement>(null);
  const dragPos = useRef({ x: 0, y: 0 });
  const [osDrop, setOsDrop] = useState(false);
  const [filters, setFilters] = useState<Record<Side, string>>({ local: "", remote: "" });
  const filterRefs = { local: useRef<HTMLInputElement>(null), remote: useRef<HTMLInputElement>(null) };
  const [cols, setCols] = useState<Record<Side, Cols>>(loadCols);
  const busy = transfers.some((t) => t.state === "running" || t.state === "queued");
  const busyRef = useRef(false);
  busyRef.current = busy;
  const sftpId = info?.sftp_id ?? "";
  // The window's SFTP session (set once, from sftp_window_info): read by the stable loaders.
  const sftpIdRef = useRef("");

  // History: a new folder pushes the previous one on "back" and clears "forward"; going back /
  // forward moves it to the other list (once the folder is shown: one that could not be opened
  // stays where it was).
  const shownPath = useRef<Record<Side, string>>({ local: "", remote: "" });
  const recordNav = (side: Side, to: string, how: Nav) => {
    const from = shownPath.current[side];
    shownPath.current[side] = to;
    if (!from || (from === to && how === "push")) return;
    setHist((h) => ({ ...h, [side]: hopped(h[side], from, how) }));
  };
  /** The same folder read again keeps what was selected there (and is still there). */
  const listed = (p: Pane, l: { path: string; entries: SftpEntry[] }): Pane => {
    const names = new Set(p.path === l.path ? l.entries.map((e) => e.name) : []);
    const kept = (n: string | null) => (n !== null && names.has(n) ? n : null);
    return { path: l.path, entries: l.entries, sel: p.sel.filter((n) => names.has(n)), loading: false, error: null, cursor: kept(p.cursor), anchor: kept(p.anchor) };
  };

  /** Each side's latest listing request: an older answer arriving later (a slow refresh, the
   * end of a transfer) is dropped, so it never replaces the folder chosen since. */
  const listGen = useRef<Record<Side, number>>({ local: 0, remote: 0 });

  /** Show a folder (returns the folder shown, null if it could not be listed, undefined if
   * another folder was asked for meanwhile). A new folder clears that side's filter. */
  const loadLocal = useCallback(async (path: string, how: Nav = "push"): Promise<string | null | undefined> => {
    const gen = ++listGen.current.local;
    setLocal((p) => ({ ...p, loading: true }));
    try {
      const l = await api.sftpListLocal(path);
      if (gen !== listGen.current.local) return undefined;
      recordNav("local", l.path, how);
      setLocal((p) => {
        if (p.path !== l.path) setFilters((f) => ({ ...f, local: "" }));
        return listed(p, l);
      });
      return l.path;
    } catch (e) {
      if (gen !== listGen.current.local) return undefined;
      setLocal((p) => ({ ...p, loading: false, error: errorMessage(e) }));
      return null;
    }
  }, []);

  const loadRemote = useCallback(
    async (path: string, id = sftpIdRef.current, how: Nav = "push"): Promise<string | null | undefined> => {
      const gen = ++listGen.current.remote;
      setRemote((p) => ({ ...p, loading: true }));
      try {
        const l = await api.sftpListRemote(id, path);
        if (gen !== listGen.current.remote) return undefined;
        recordNav("remote", l.path, how);
        setRemote((p) => {
          if (p.path !== l.path) setFilters((f) => ({ ...f, remote: "" }));
          return listed(p, l);
        });
        return l.path;
      } catch (e) {
        if (gen !== listGen.current.remote) return undefined;
        setRemote((p) => ({ ...p, loading: false, error: errorMessage(e) }));
        return null;
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [],
  );

  // Start where this host's SFTP window was last time (home if that folder is gone). Once: the
  // window shows one SFTP session (StrictMode runs effects twice in development).
  const initialized = useRef(false);
  useEffect(() => {
    if (initialized.current) return;
    initialized.current = true;
    api
      .sftpWindowInfo()
      .then((i) => {
        sftpIdRef.current = i.sftp_id;
        setInfo(i);
        setRecents({ local: i.recent_local, remote: i.recent_remote });
        document.title = `SFTP - ${i.title}`;
        loadLocal(i.local_start ?? i.local_home).then((ok) => {
          if (ok === null && i.local_start) loadLocal(i.local_home);
        });
        loadRemote(i.remote_start ?? i.remote_home, i.sftp_id).then((ok) => {
          if (ok === null && i.remote_start) loadRemote(i.remote_home, i.sftp_id);
        });
      })
      .catch((e) => setFatal(errorMessage(e)));
  }, [loadLocal, loadRemote]);

  // Remember the folders shown (per host, encrypted vault), shortly after they change.
  useEffect(() => {
    if (!sftpId || !local.path || !remote.path) return;
    const t = window.setTimeout(() => {
      api.sftpSavePaths(sftpId, local.path, remote.path).catch(() => {});
    }, 600);
    return () => window.clearTimeout(t);
  }, [sftpId, local.path, remote.path]);

  // Closing the window during a transfer asks first (closing ends the SFTP session).
  useEffect(() => {
    // The window closes itself through the backend (it has no window permissions).
    const un = getCurrentWebviewWindow().onCloseRequested(async (event) => {
      event.preventDefault();
      if (busyRef.current && !(await ask("Transfers in progress. Stop them and close?", { ok: "Close", danger: true }))) return;
      await api.windowCloseSelf().catch(() => {});
    });
    return () => {
      un.then((f) => f());
    };
  }, []);

  // ---- recent folders (worked in), per side, this host
  const markWorked = (side: Side, path: string) => {
    if (!sftpId || !path || recents[side][0] === path) return;
    setRecents((r) => ({ ...r, [side]: [path, ...r[side].filter((x) => x !== path)].slice(0, MAX_RECENT) }));
    api.sftpRecent(sftpId, side, path, false).catch(() => {});
  };
  const forgetRecent = (side: Side, path: string) => {
    setRecents((r) => ({ ...r, [side]: r[side].filter((x) => x !== path) }));
    api.sftpRecent(sftpId, side, path, true).catch(() => {});
  };

  // ---- transfers: a list, at most MAX_PARALLEL running, the rest waiting
  const pathsRef = useRef<Record<Side, string>>({ local: "", remote: "" });
  pathsRef.current = { local: local.path, remote: remote.path };
  const update = (id: string, patch: Partial<Transfer> | ((t: Transfer) => Partial<Transfer>)) =>
    setTransfers((ts) => ts.map((t) => (t.id === id ? { ...t, ...(typeof patch === "function" ? patch(t) : patch) } : t)));
  const onEvent = (id: string) => (ev: TransferEvent) => {
    switch (ev.type) {
      case "progress":
        return update(id, { file: ev.file, done: ev.done, total: ev.total, files: ev.files_done });
      case "skipped":
        return update(id, (t) => ({ skipped: [...t.skipped, `${ev.name} (${ev.reason})`] }));
      case "finished":
        return update(id, { state: "done", files: ev.files, done: ev.bytes });
      case "failed":
        return update(id, { state: "failed", error: ev.message });
      case "cancelled":
        return update(id, { state: "cancelled", files: ev.files, done: ev.bytes });
    }
  };
  const enqueue = (t: Pick<Transfer, "kind" | "label" | "destSide" | "destDir" | "run">) =>
    setTransfers((ts) => [
      ...ts,
      { ...t, id: newTransferId(), state: "queued", file: "", done: 0, total: 0, files: 0, skipped: [], error: null },
    ]);
  useEffect(() => {
    // Files being opened do not hold the queue up (they never wait in it either).
    const running = transfers.filter((t) => t.state === "running" && t.kind !== "open").length;
    const next = transfers.filter((t) => t.state === "queued").slice(0, Math.max(0, MAX_PARALLEL - running));
    if (!next.length) return;
    setTransfers((ts) => ts.map((t) => (next.some((n) => n.id === t.id) ? { ...t, state: "running" } : t)));
    for (const t of next) {
      t.run(t.id, onEvent(t.id))
        .catch((e) => update(t.id, (x) => (x.state === "running" ? { state: "failed", error: errorMessage(e) } : {})))
        .finally(() => {
          // Show the new files if that side still shows the destination folder.
          if (pathsRef.current[t.destSide] === t.destDir) (t.destSide === "local" ? loadLocal : loadRemote)(t.destDir);
        });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [transfers]);
  /** ×: cancel a running transfer, drop a waiting one, clear a finished one. */
  const xTransfer = (t: Transfer) => {
    if (t.state === "running") {
      update(t.id, { file: "Cancelling…" });
      api.sftpCancel(sftpId, t.id).catch(() => {});
    } else setTransfers((ts) => ts.filter((x) => x.id !== t.id));
  };

  /** Ask before replacing existing items; returns null when the user cancels. An existing folder
   * is not replaced: what is copied goes into it, files with the same name inside are overwritten
   * (other files in it are kept). */
  const askOverwrite = async (names: string[], existing: SftpEntry[], dest: Side): Promise<boolean | null> => {
    // "Notes.txt" replaces "notes.txt" in a folder of Windows or macOS.
    const key = (n: string) => (dest === "local" && LOCAL_IGNORES_CASE ? n.normalize("NFC").toLowerCase() : n);
    const byName = new Map(existing.map((e) => [key(e.name), e]));
    const clash = [...new Set(names.map((n) => byName.get(key(n))))].filter((e): e is SftpEntry => !!e);
    if (!clash.length) return false;
    const list = (xs: SftpEntry[]) => xs.slice(0, 8).map((e) => e.name).join("\n") + (xs.length > 8 ? `\n… and ${xs.length - 8} more` : "");
    const files = clash.filter((e) => !e.is_dir);
    const dirs = clash.filter((e) => e.is_dir);
    const parts: string[] = [];
    if (files.length) parts.push(`${files.length === 1 ? "This file already exists" : "These files already exist"} and will be replaced:\n\n${list(files)}`);
    if (dirs.length)
      parts.push(
        `${dirs.length === 1 ? "This folder already exists" : "These folders already exist"}: same-name files inside are overwritten, other files are kept:\n\n${list(dirs)}`,
      );
    return (await ask(parts.join("\n\n"), { ok: "Replace", danger: true })) ? true : null;
  };
  const describe = (names: string[]) => (names.length === 1 ? baseName(names[0]) : `${names.length} items`);

  /** Upload (queued). `fromPane`: from the local side (its folder becomes recent). */
  const upload = async (locals: string[], remoteDir: string, fromPane = true) => {
    if (!locals.length) return;
    let existing: SftpEntry[] = [];
    try {
      existing = remoteDir === remote.path ? remote.entries : (await api.sftpListRemote(sftpId, remoteDir)).entries;
    } catch (e) {
      setRemote((p) => ({ ...p, error: errorMessage(e) }));
      return;
    }
    const overwrite = await askOverwrite(locals.map(baseName), existing, "remote");
    if (overwrite === null) return;
    if (fromPane) markWorked("local", local.path);
    markWorked("remote", remoteDir);
    const id = sftpId;
    enqueue({
      kind: "upload",
      label: `${describe(locals)} → ${remoteDir}`,
      destSide: "remote",
      destDir: remoteDir,
      run: (tid, on) => api.sftpUpload(id, locals, remoteDir, overwrite, tid, on),
    });
  };

  /** Download (queued). */
  const download = async (names: string[], remoteDir: string, localDir: string) => {
    if (!names.length) return;
    let existing: SftpEntry[] = [];
    try {
      existing = localDir === local.path ? local.entries : (await api.sftpListLocal(localDir)).entries;
    } catch (e) {
      setLocal((p) => ({ ...p, error: errorMessage(e) }));
      return;
    }
    const overwrite = await askOverwrite(names, existing, "local");
    if (overwrite === null) return;
    markWorked("remote", remoteDir);
    markWorked("local", localDir);
    const id = sftpId;
    enqueue({
      kind: "download",
      label: `${describe(names)} → ${localDir}`,
      destSide: "local",
      destDir: localDir,
      run: (tid, on) => api.sftpDownload(id, remoteDir, names, localDir, overwrite, tid, on),
    });
  };

  /** Shift+→ / Shift+←: copy the selection of `from` to the other side. */
  const copyToOther = (from: Side) => {
    const names = pane(from).sel;
    if (!names.length) return setHint("Select files first.");
    if (from === "local")
      upload(
        names.map((n) => localJoin(local.path, n)),
        remote.path,
      );
    else download(names, remote.path, local.path);
  };

  // Files dropped from the system (file manager) onto the window: upload to the server folder.
  const uploadRef = useRef(upload);
  uploadRef.current = upload;
  const remotePathRef = useRef(remote.path);
  remotePathRef.current = remote.path;
  useEffect(() => {
    const un = getCurrentWebview().onDragDropEvent((ev) => {
      const p = ev.payload;
      if (p.type === "enter" || p.type === "over") setOsDrop(true);
      else if (p.type === "leave") setOsDrop(false);
      else if (p.type === "drop") {
        setOsDrop(false);
        if (p.paths.length) uploadRef.current(p.paths, remotePathRef.current, false);
      }
    });
    return () => {
      un.then((f) => f());
    };
  }, []);

  // Drag between panes (pointer based; works the same on every platform).
  const dragStart = useRef<{ side: Side; names: string[]; x: number; y: number } | null>(null);
  const dragged = useRef(false);
  useEffect(() => {
    const move = (e: MouseEvent) => {
      const s = dragStart.current;
      if (!s) return;
      if (!dragged.current && Math.hypot(e.clientX - s.x, e.clientY - s.y) < 6) return;
      dragPos.current = { x: e.clientX, y: e.clientY };
      if (!dragged.current) {
        dragged.current = true;
        setDrag({ from: s.side, names: s.names });
      }
      const g = ghostRef.current;
      if (g) {
        g.style.left = `${e.clientX + 12}px`;
        g.style.top = `${e.clientY + 8}px`;
      }
    };
    const up = (e: MouseEvent) => {
      const s = dragStart.current;
      dragStart.current = null;
      if (!s || !dragged.current) return;
      setDrag(null);
      const el = document.elementFromPoint(e.clientX, e.clientY);
      const paneEl = el?.closest("[data-side]") as HTMLElement | null;
      const to = paneEl?.dataset.side as Side | undefined;
      if (!to || to === s.side) return;
      const dirName = (el?.closest("[data-dir]") as HTMLElement | null)?.dataset.dir;
      if (to === "remote") {
        const dest = dirName ? remoteJoin(remote.path, dirName) : remote.path;
        upload(
          s.names.map((n) => localJoin(local.path, n)),
          dest,
        );
      } else {
        const dest = dirName ? localJoin(local.path, dirName) : local.path;
        download(s.names, remote.path, dest);
      }
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
    return () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
  });

  const pane = (side: Side) => (side === "local" ? local : remote);
  /** Entries matching the side's filter (computed when the folder or the filter changes). */
  const shownLocal = useMemo(() => filterEntries(local.entries, filters.local), [local.entries, filters.local]);
  const shownRemote = useMemo(() => filterEntries(remote.entries, filters.remote), [remote.entries, filters.remote]);
  const shown = (side: Side) => (side === "local" ? shownLocal : shownRemote);
  /** Change a side's filter; hidden items are unselected (actions never touch what is not shown). */
  const setFilter = (side: Side, v: string) => {
    setFilters((f) => ({ ...f, [side]: v }));
    if (v.trim()) {
      const f = nameFilter(v);
      setPane(side)((p) => ({ ...p, sel: p.sel.filter((n) => f.match(n)) }));
    }
  };
  const setPane = (side: Side) => (side === "local" ? setLocal : setRemote);
  const open = (side: Side, name: string) =>
    side === "local" ? loadLocal(localJoin(local.path, name)) : loadRemote(remoteJoin(remote.path, name));
  /** Back / forward through the folders visited on a side; pressed again while that folder is
   * still being listed, one more step. Not while a name is being edited there. */
  const hop = useRef<Record<Side, { dir: "back" | "fwd"; n: number } | null>>({ local: null, remote: null });
  const goHist = async (side: Side, dir: "back" | "fwd") => {
    if (renaming?.side === side) return;
    const list = hist[side][dir];
    const before = hop.current[side];
    const how = { dir, n: before?.dir === dir ? before.n + 1 : 1 };
    const target = list[list.length - how.n];
    if (!target) return;
    hop.current[side] = how;
    setFocus(side);
    await (side === "local" ? loadLocal(target, how) : loadRemote(target, sftpId, how));
    if (hop.current[side] === how) hop.current[side] = null;
  };
  const up = (side: Side) => (side === "local" ? loadLocal(localJoin(local.path, "..")) : loadRemote(remoteJoin(remote.path, "..")));

  /** Open a file with this computer's default application (D45): a server file is copied first, as
   * a read-only file in a private folder (a transfer row shows it; × cancels). */
  const openFile = async (side: Side, en: SftpEntry) => {
    const name = en.name;
    if (
      opensAsProgram(name) &&
      !(await ask(
        `“${name}” is a type of file that runs a program, installs software or changes settings when it is opened${side === "remote" ? " (a copy from the server, on this computer)" : ""}.\n\nOpen it only if you trust it.`,
        { title: "Open a program?", ok: "Open", danger: true },
      ))
    )
      return;
    const dir = pane(side).path;
    if (side === "local") {
      try {
        await api.sftpOpenLocal(dir, name);
      } catch (e) {
        setHint(errorMessage(e));
      }
      return;
    }
    openRemote(dir, name, 0);
  };
  /** Copy a server file and open it. The server checks its size (a link's target included): a big
   * file is copied only once the user agreed to that size (`allowUpTo`). */
  const openRemote = async (dir: string, name: string, allowUpTo: number) => {
    const id = newTransferId();
    // Started at once (never queued): `run` is not used.
    setTransfers((ts) => [
      ...ts,
      { id, kind: "open", label: `Open ${name}`, destSide: "local", destDir: "", run: async () => {}, state: "running", file: "", done: 0, total: 0, files: 0, skipped: [], error: null },
    ]);
    try {
      const r = await api.sftpOpenRemote(sftpId, dir, name, allowUpTo, id, onEvent(id));
      if (r.type === "folder" || r.type === "too_big") setTransfers((ts) => ts.filter((t) => t.id !== id));
      if (r.type === "folder") loadRemote(remoteJoin(dir, name));
      else if (r.type === "too_big") {
        if (await ask(`“${name}” is ${formatSize(r.size)}: to open it, the whole file is first copied to this computer.`, { ok: "Copy and open" }))
          openRemote(dir, name, r.size);
      } else if (r.type === "opened") setHint(`Opened a read-only copy of ${name}: changes are not sent to the server.`);
    } catch (e) {
      update(id, { state: "failed", error: errorMessage(e) });
    }
  };
  /** Double-click, Enter, "Open": a folder is shown, a file opened. */
  const openItem = (side: Side, name: string) => {
    const en = pane(side).entries.find((x) => x.name === name);
    if (!en) return;
    if (en.is_dir) open(side, name);
    else openFile(side, en);
  };
  /** Copy the full paths of the selected items (as listed), or the folder shown, to the clipboard. */
  const copyPaths = async (side: Side) => {
    const p = pane(side);
    const join = side === "local" ? localJoin : remoteJoin;
    const names = shown(side).filter((x) => p.sel.includes(x.name)).map((x) => x.name);
    const paths = names.length ? names.map((n) => join(p.path, n)) : [p.path];
    // A name with control characters (a line break, ESC…) could hide a command in what is pasted.
    const odd = paths.find(hasControlChars);
    if (odd !== undefined) return setHint(`“${odd.replace(/\p{C}+/gu, " ")}” has control characters in its name: not copied.`);
    const text = paths.join("\n");
    if (!text) return;
    try {
      await writeText(text);
      setHint(names.length > 1 ? `${names.length} paths copied.` : `Copied: ${text}`);
    } catch (e) {
      setHint(`Could not copy: ${errorMessage(e)}`);
    }
  };
  const refresh = (side: Side) => (side === "local" ? loadLocal(local.path) : loadRemote(remote.path));

  /** A file selected in a folder makes it a recent folder (worked in). */
  const noteFile = (side: Side, name: string) => {
    const p = pane(side);
    if (p.entries.some((x) => x.name === name && !x.is_dir)) markWorked(side, p.path);
  };

  const select = (side: Side, name: string, e: React.MouseEvent) => {
    const p = pane(side);
    let sel: string[];
    let anchor: string | null = name;
    if (e.ctrlKey || e.metaKey) sel = p.sel.includes(name) ? p.sel.filter((n) => n !== name) : [...p.sel, name];
    else if (e.shiftKey && (p.anchor ?? p.sel[p.sel.length - 1])) {
      anchor = p.anchor ?? p.sel[p.sel.length - 1];
      const names = shown(side).map((x) => x.name);
      const a = names.indexOf(anchor);
      const b = names.indexOf(name);
      sel = a < 0 ? [name] : names.slice(Math.min(a, b), Math.max(a, b) + 1);
    } else sel = p.sel.includes(name) ? p.sel : [name];
    setPane(side)({ ...p, sel, cursor: name, anchor });
    noteFile(side, name);
    return sel;
  };

  const filtersRef = useRef(filters);
  filtersRef.current = filters;
  /** After a change made in `dir`: that folder is read again, if it is still the one shown, then
   * its new item is selected (a filter that would hide it is cleared) or the error is shown. */
  const showChange = async (side: Side, dir: string, r: { name?: string; error?: string }) => {
    if (pathsRef.current[side] === dir) await (side === "remote" ? loadRemote(dir) : loadLocal(dir));
    const { name, error } = r;
    if (pathsRef.current[side] !== dir) {
      if (error) setHint(error);
      return;
    }
    if (error) setPane(side)((p) => ({ ...p, error }));
    if (name === undefined) return;
    const f = filtersRef.current[side];
    if (f.trim() && !nameFilter(f).match(name)) setFilters((x) => ({ ...x, [side]: "" }));
    setPane(side)((p) => (p.path === dir && p.entries.some((e) => e.name === name) ? { ...p, sel: [name], cursor: name, anchor: name } : p));
  };

  const mkdir = (side: Side) =>
    setNameDlg({
      title: side === "remote" ? "New folder on the server" : "New folder on this computer",
      value: "",
      apply: async (v) => {
        const dir = pane(side).path;
        if (side === "remote") await api.sftpMkdir(sftpId, dir, v);
        else await api.sftpMkdirLocal(dir, v);
        markWorked(side, dir);
        await showChange(side, dir, { name: v });
      },
    });
  /** F2 / Ctrl+R: rename the selected item in place. */
  const startRename = (side: Side) => {
    const p = pane(side);
    if (p.sel.length !== 1) return setHint("Select one item to rename.");
    setRenaming({ side, name: p.sel[0], dir: p.path });
  };
  const finishRename = async (side: Side, from: string, to: string | null) => {
    const dir = renaming?.side === side ? renaming.dir : pane(side).path;
    setRenaming(null);
    if (to === null || to === from) return;
    // Spaces around a name are typing slips, unless it already had them.
    const name = from === from.trim() ? to.trim() : to;
    if (!name.trim() || name === from) return;
    if (name === "." || name === ".." || name.includes("/")) return setHint(`"${name}" is not a valid name.`);
    try {
      if (side === "remote") await api.sftpRename(sftpId, dir, from, name);
      else await api.sftpRenameLocal(dir, from, name);
      markWorked(side, dir);
    } catch (e) {
      return showChange(side, dir, { error: errorMessage(e) });
    }
    await showChange(side, dir, { name });
  };
  const remove = async () => {
    const names = remote.sel;
    if (!names.length) return setHint("Select what to delete first.");
    if (busy) return setHint("Wait for the transfers to finish.");
    const list = names.slice(0, 8).join("\n") + (names.length > 8 ? `\n… and ${names.length - 8} more` : "");
    if (!(await ask(`Delete from the server? This cannot be undone; folders are deleted with their contents.\n\n${list}`, { ok: "Delete", danger: true }))) return;
    const dir = remote.path;
    let error: string | undefined;
    try {
      await api.sftpRemove(sftpId, dir, names);
      markWorked("remote", dir);
    } catch (e) {
      error = errorMessage(e);
    }
    await showChange("remote", dir, { error });
  };

  /** Delete on this computer: to the Recycle Bin / Trash, or permanently (Shift+Delete). */
  const removeLocal = async (permanent: boolean) => {
    const names = local.sel;
    if (!names.length) return setHint("Select what to delete first.");
    if (busy) return setHint("Wait for the transfers to finish.");
    const list = names.slice(0, 8).join("\n") + (names.length > 8 ? `\n… and ${names.length - 8} more` : "");
    const ok = await ask(
      permanent
        ? `Delete permanently from this computer? This cannot be undone; folders are deleted with their contents.\n\n${list}`
        : `Move to the ${BIN}?\n\n${list}`,
      permanent ? { ok: "Delete permanently", danger: true } : { ok: `Move to the ${BIN}` },
    );
    if (!ok) return;
    const dir = local.path;
    let error: string | undefined;
    try {
      await api.sftpDeleteLocal(dir, names, permanent);
      markWorked("local", dir);
    } catch (e) {
      error = errorMessage(e);
    }
    await showChange("local", dir, { error });
  };

  /** Move the keyboard position (and the selection; Shift extends it from the anchor). */
  const moveCursor = (side: Side, i: number, extend: boolean) => {
    const list = shown(side);
    if (!list.length) return;
    const j = Math.max(0, Math.min(list.length - 1, i));
    const name = list[j].name;
    setPane(side)((p) => {
      if (!extend) return { ...p, cursor: name, anchor: name, sel: [name] };
      const anchor = p.anchor ?? p.cursor ?? name;
      const names = list.map((x) => x.name);
      const a = names.indexOf(anchor);
      return { ...p, cursor: name, anchor, sel: a < 0 ? [name] : names.slice(Math.min(a, j), Math.max(a, j) + 1) };
    });
    noteFile(side, name);
  };
  // Mouse on a row (stable handlers for the memoized rows; they call the latest functions).
  const rowImpl = {
    mouseDown: (side: Side, name: string, e: React.MouseEvent) => {
      if (e.button !== 0) return;
      const sel = select(side, name, e);
      dragged.current = false;
      if (!e.ctrlKey && !e.metaKey && !e.shiftKey) dragStart.current = { side, names: sel, x: e.clientX, y: e.clientY };
    },
    click: (side: Side, name: string, e: React.MouseEvent) => {
      if (!dragged.current && !e.ctrlKey && !e.metaKey && !e.shiftKey) setPane(side)((p) => ({ ...p, sel: [name], cursor: name, anchor: name }));
    },
    open: (side: Side, name: string) => openItem(side, name),
    rename: (side: Side, from: string, to: string | null) => finishRename(side, from, to),
  };
  const rowImplRef = useRef(rowImpl);
  rowImplRef.current = rowImpl;
  const rowHandlers = useMemo<RowHandlers>(
    () => ({
      mouseDown: (side, name, e) => rowImplRef.current.mouseDown(side, name, e),
      click: (side, name, e) => rowImplRef.current.click(side, name, e),
      open: (side, name) => rowImplRef.current.open(side, name),
      rename: (side, from, to) => rowImplRef.current.rename(side, from, to),
    }),
    [],
  );

  // Keep the keyboard position visible.
  useEffect(() => {
    for (const [side, p] of [["local", local], ["remote", remote]] as const) {
      if (!p.cursor) continue;
      const el = document.querySelector(`.sftp-pane[data-side="${side}"] .sftp-row[data-name="${CSS.escape(p.cursor)}"]`);
      el?.scrollIntoView({ block: "nearest" });
    }
  }, [local.cursor, remote.cursor]);

  /** Recent folders list: first press opens it on the most recent folder not shown; then moves. */
  const openRecents = (side: Side, via: "ctrl" | "click", step: number) => {
    const items = recents[side];
    if (!items.length)
      return setHint("No recent folders yet: work in a folder to add it.");
    setRp((cur) => {
      if (cur && cur.side === side) return { ...cur, via, index: (cur.index + step + items.length) % items.length };
      const first = items.findIndex((x) => x !== pane(side).path);
      return { side, via, index: first < 0 ? 0 : step > 0 ? first : items.length - 1 };
    });
  };
  /** × (or Delete) in the recent list: forget that folder; the list stays open. */
  const removeRecentAt = (side: Side, i: number) => {
    const path = recents[side][i];
    if (!path) return;
    forgetRecent(side, path);
    const left = recents[side].length - 1;
    if (left <= 0) setRp(null);
    else setRp((cur) => (cur ? { ...cur, index: Math.min(cur.index, left - 1) } : cur));
  };
  const goRecent = async (side: Side, path: string | undefined) => {
    setRp(null);
    if (!path) return;
    setFocus(side);
    if ((await (side === "local" ? loadLocal(path) : loadRemote(path))) === null) {
      forgetRecent(side, path);
      setHint(`${path} could not be opened; removed from recent folders.`);
    }
  };

  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      // The recent folders list takes ↑/↓, Enter and Esc while it is open.
      if (rp) {
        const items = recents[rp.side];
        if (e.key === "Escape") return e.preventDefault(), setRp(null);
        if ((e.key === "ArrowDown" || e.key === "ArrowUp") && !e.ctrlKey && items.length) {
          e.preventDefault();
          return setRp({ ...rp, index: (rp.index + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length });
        }
        if (e.key === "Enter") return e.preventDefault(), goRecent(rp.side, items[rp.index]);
        if (e.key === "Delete") return e.preventDefault(), removeRecentAt(rp.side, rp.index);
      }
      // Not while typing or while any dialog is open.
      if ((e.target as HTMLElement).matches?.("input, textarea") || document.querySelector(".modal-backdrop")) return;
      if (e.ctrlKey && !e.shiftKey && !e.altKey && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        e.preventDefault();
        return openRecents(focus, "ctrl", e.key === "ArrowDown" ? 1 : -1);
      }
      if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "r") {
        e.preventDefault();
        return startRename(focus);
      }
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && e.key.toLowerCase() === "c") {
        e.preventDefault();
        return copyPaths(focus);
      }
      if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "a") {
        e.preventDefault();
        const names = shown(focus).map((x) => x.name);
        return setPane(focus)((p) => ({ ...p, sel: names, cursor: p.cursor ?? names[0] ?? null }));
      }
      // Typing a letter filters the selected side (the filter field takes the next keys).
      if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey && e.key !== " ") {
        e.preventDefault();
        setFilter(focus, filters[focus] + e.key);
        filterRefs[focus].current?.focus();
        return;
      }
      if (e.key === "Escape" && filters[focus]) {
        setFilter(focus, "");
        return;
      }
      const list = shown(focus);
      const cur = pane(focus).cursor;
      const idx = cur ? list.findIndex((x) => x.name === cur) : -1;
      const listEl = document.querySelector<HTMLElement>(`.sftp-pane[data-side="${focus}"] .sftp-list`);
      const rowH = listEl?.querySelector<HTMLElement>(".sftp-row")?.offsetHeight || 24;
      const page = Math.max(1, Math.floor((listEl?.clientHeight ?? 240) / rowH) - 1);
      switch (e.key) {
        case "ArrowDown":
          if (e.ctrlKey || e.altKey) return;
          moveCursor(focus, idx < 0 ? 0 : idx + 1, e.shiftKey);
          break;
        case "ArrowUp":
          if (e.ctrlKey || e.altKey) return;
          moveCursor(focus, idx < 0 ? list.length - 1 : idx - 1, e.shiftKey);
          break;
        case "PageDown":
          moveCursor(focus, Math.max(idx, 0) + page, e.shiftKey);
          break;
        case "PageUp":
          moveCursor(focus, Math.max(idx, 0) - page, e.shiftKey);
          break;
        case "Home":
          moveCursor(focus, 0, e.shiftKey);
          break;
        case "End":
          moveCursor(focus, list.length - 1, e.shiftKey);
          break;
        case "ArrowLeft":
        case "ArrowRight": {
          if (e.ctrlKey || e.altKey || e.metaKey) return;
          const to: Side = e.key === "ArrowLeft" ? "local" : "remote";
          // Shift: copy towards the other side (only when the arrow points to it).
          if (e.shiftKey) {
            if (to !== focus) copyToOther(focus);
            else setHint(focus === "local" ? "Shift+→ copies to the server." : "Shift+← copies to this computer.");
          } else setFocus(to);
          break;
        }
        case "Tab":
          if (e.ctrlKey || e.altKey) return;
          setFocus(focus === "local" ? "remote" : "local");
          break;
        case "Enter": {
          const en = list[idx];
          if (!en) return;
          // Held down: opened once.
          if (!e.repeat) openItem(focus, en.name);
          break;
        }
        case "F5":
          refresh(focus);
          break;
        case "Delete":
          // Server: always asks (no recycle bin). This computer: Recycle Bin / Trash, Shift = permanently.
          if (focus === "remote") remove();
          else removeLocal(e.shiftKey);
          break;
        case "F2":
          startRename(focus);
          break;
        case "Backspace":
          up(focus);
          break;
        default:
          return;
      }
      e.preventDefault();
    };
    // Ctrl released: open the folder chosen in the recent list (Alt+Tab style).
    const keyup = (e: KeyboardEvent) => {
      if (e.key === "Control" && rp?.via === "ctrl") goRecent(rp.side, recents[rp.side][rp.index]);
    };
    const blur = () => rp?.via === "ctrl" && setRp(null);
    const outside = (e: MouseEvent) => {
      if (rp && !(e.target as HTMLElement).closest?.(".sftp-recent, .sftp-recent-btn")) setRp(null);
    };
    window.addEventListener("keydown", key);
    window.addEventListener("keyup", keyup);
    window.addEventListener("blur", blur);
    window.addEventListener("mousedown", outside);
    return () => {
      window.removeEventListener("keydown", key);
      window.removeEventListener("keyup", keyup);
      window.removeEventListener("blur", blur);
      window.removeEventListener("mousedown", outside);
    };
  });

  // Drag a column separator: the Name|Size one changes the Size width (Name takes the rest), the
  // Size|Modified one moves width between them. Applied directly while dragging, saved at the end.
  const startResize = (side: Side, edge: "name" | "size", e: React.PointerEvent<HTMLElement>) => {
    e.preventDefault();
    e.stopPropagation();
    const handle = e.currentTarget;
    const paneEl = handle.closest<HTMLElement>(".sftp-pane");
    const header = handle.closest<HTMLElement>(".sftp-cols");
    if (!paneEl || !header) return;
    try {
      handle.setPointerCapture(e.pointerId);
    } catch {
      /* synthetic pointer */
    }
    const x0 = e.clientX;
    const c0 = cols[side];
    const nameW = header.querySelector<HTMLElement>(".sftp-col.name")?.getBoundingClientRect().width ?? 200;
    let next = c0;
    const move = (ev: PointerEvent) => {
      const dx = ev.clientX - x0;
      if (edge === "name") {
        const size = Math.round(Math.min(c0.size + nameW - COL_MIN.name, Math.max(COL_MIN.size, c0.size - dx)));
        next = { ...c0, size };
      } else {
        const size = Math.round(Math.min(c0.size + c0.date - COL_MIN.date, Math.max(COL_MIN.size, c0.size + dx)));
        next = { size, date: c0.size + c0.date - size };
      }
      paneEl.style.setProperty("--c-size", `${next.size}px`);
      paneEl.style.setProperty("--c-date", `${next.date}px`);
    };
    const end = () => {
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", end);
      handle.removeEventListener("pointercancel", end);
      document.body.classList.remove("col-resizing");
      setCols((c) => {
        const n = { ...c, [side]: next };
        saveCols(n);
        return n;
      });
    };
    document.body.classList.add("col-resizing");
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", end);
    handle.addEventListener("pointercancel", end);
  };
  const resetCols = (side: Side) =>
    setCols((c) => {
      const n = { ...c, [side]: DEFAULT_COLS };
      saveCols(n);
      return n;
    });

  if (fatal) return <div className="center muted">{fatal}</div>;
  if (!info) return <div className="center muted">Loading…</div>;

  const renderPane = (side: Side) => {
    const p = pane(side);
    const list = shown(side);
    const filter = filters[side];
    const filterError = filter.trim() ? nameFilter(filter).error : null;
    return (
      <section
        className={`sftp-pane${focus === side ? " focused" : ""}${drag && drag.from !== side ? " drop-target" : ""}${osDrop && side === "remote" ? " drop-target" : ""}`}
        data-side={side}
        onMouseDown={(e) => {
          setFocus(side);
          if (e.button === 3 || e.button === 4) e.preventDefault();
        }}
        // The mouse's back / forward side buttons (buttons 3 and 4).
        onMouseUp={(e) => {
          if (e.button === 3 || e.button === 4) {
            e.preventDefault();
            goHist(side, e.button === 3 ? "back" : "fwd");
          }
        }}
        style={{ "--c-size": `${cols[side].size}px`, "--c-date": `${cols[side].date}px` } as React.CSSProperties}
      >
        <div className="sftp-head">
          <b>{side === "local" ? "This computer" : `Server: ${info.title}`}</b>
          <div className="sftp-tools">
            <button className="icon" title="Back" aria-label="Back" disabled={!hist[side].back.length} onClick={() => goHist(side, "back")}>
              <IconBack />
            </button>
            <button className="icon" title="Forward" aria-label="Forward" disabled={!hist[side].fwd.length} onClick={() => goHist(side, "fwd")}>
              <IconForward />
            </button>
            <button className="icon" title="Home folder" onClick={() => (side === "local" ? loadLocal(info.local_home) : loadRemote(info.remote_home))}>
              <IconHome />
            </button>
            <button className="icon" title="Parent folder (Backspace)" onClick={() => up(side)}>
              <IconUp />
            </button>
            <button className="icon" title="Refresh (F5)" onClick={() => refresh(side)}>
              <IconRefresh />
            </button>
          </div>
        </div>
        <div className="sftp-bar">
          <PathInput
            value={p.path}
            onGo={(v) => (side === "local" ? loadLocal(v) : loadRemote(v)).then((shownPath) => shownPath && markWorked(side, shownPath))}
          />
          <button
            className={rp?.side === side ? "icon sftp-recent-btn active" : "icon sftp-recent-btn"}
            title="Recent folders (Ctrl+↓)"
            aria-label="Recent folders"
            onClick={() => (rp?.side === side ? setRp(null) : (setFocus(side), openRecents(side, "click", 1)))}
          >
            <IconHistory />
          </button>
          <input
            ref={filterRefs[side]}
            className={filterError ? "sftp-filter invalid" : filter ? "sftp-filter active" : "sftp-filter"}
            placeholder="Filter (*, ?, /regex/)"
            aria-label={side === "local" ? "Filter this computer's files" : "Filter the server's files"}
            title={
              filterError ??
              "* any characters, ? one character, /…/ regex. Typing on a selected side filters it."
            }
            value={filter}
            spellCheck={false}
            onFocus={() => setFocus(side)}
            onChange={(e) => setFilter(side, e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                setFilter(side, "");
                e.currentTarget.blur();
              } else if (e.key === "ArrowDown" && list.length) {
                // ↓ goes from the filter to the list.
                e.preventDefault();
                e.currentTarget.blur();
                moveCursor(side, 0, false);
              } else if (e.key === "Enter" && !e.repeat && list.length) {
                // Enter opens the first folder shown, or selects the first file.
                const first = list[0];
                if (first.is_dir) open(side, first.name);
                else setPane(side)({ ...p, sel: [first.name] });
              }
            }}
          />
        {rp?.side === side && (
            <div className="sftp-recent" role="listbox" aria-label="Recent folders">
              <div className="sftp-recent-head muted">
                Recent folders{rp.via === "ctrl" ? " · release Ctrl to open" : ""}
              </div>
              {recents[side].map((path, i) => (
                <div
                  key={path}
                  role="option"
                  aria-selected={i === rp.index}
                  className={i === rp.index ? "sftp-recent-item active" : "sftp-recent-item"}
                  onMouseEnter={() => setRp({ ...rp, index: i })}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    goRecent(side, path);
                  }}
                >
                  <span className="mono sftp-recent-path">{path}</span>
                  {path === p.path && <span className="muted small"> · shown</span>}
                  <button
                    className="icon sftp-recent-x"
                    title="Remove from recent folders (Delete)"
                    aria-label={`Remove ${path} from the recent folders`}
                    onMouseDown={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      removeRecentAt(side, i);
                    }}
                  >
                    ×
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>
        {p.error && <div className="error small">{p.error}</div>}
        {filterError && <div className="error small sftp-filter-error">{filterError}: showing everything.</div>}
        <div className="sftp-row sftp-cols" aria-hidden="true">
          <span />
          <span className="sftp-col name">
            Name
            <i className="sftp-resize" onPointerDown={(e) => startResize(side, "name", e)} onDoubleClick={() => resetCols(side)} />
          </span>
          <span className="sftp-col size">
            Size
            <i className="sftp-resize" onPointerDown={(e) => startResize(side, "size", e)} onDoubleClick={() => resetCols(side)} />
          </span>
          <span className="sftp-col date">Modified</span>
        </div>
        <div
          className="sftp-list"
          onMouseDown={(e) => e.button === 0 && e.target === e.currentTarget && setPane(side)({ ...p, sel: [] })}
          onContextMenu={(e) => {
            e.preventDefault();
            setFocus(side);
            // On an item: it is selected first (unless it already is part of the selection).
            const name = (e.target as HTMLElement).closest<HTMLElement>(".sftp-row[data-name]")?.dataset.name ?? null;
            if (name && !p.sel.includes(name)) setPane(side)({ ...p, sel: [name], cursor: name, anchor: name });
            if (!name) setPane(side)({ ...p, sel: [] });
            setMenu({ side, x: e.clientX, y: e.clientY, name });
          }}
        >
          <FileList
            side={side}
            list={list}
            sel={p.sel}
            cursor={focus === side ? p.cursor : null}
            renaming={renaming?.side === side && renaming.dir === p.path ? renaming.name : null}
            h={rowHandlers}
          />
          {!p.loading && !p.entries.length && !p.error && <div className="muted small sftp-empty">Empty folder</div>}
          {!p.loading && p.entries.length > 0 && !list.length && (
            <div className="muted small sftp-empty">No names match “{filter.trim()}”.</div>
          )}
        </div>
      </section>
    );
  };

  const finished = transfers.filter((t) => t.state !== "running" && t.state !== "queued").length;

  return (
    <div className="sftp">
      <div className="sftp-panes">
        {renderPane("local")}
        {renderPane("remote")}
      </div>
      <footer className="sftp-status small">
        {transfers.length > 0 && (
          <div className="sftp-transfers" aria-label="Transfers">
            {transfers.map((t) => (
              <TransferRow key={t.id} t={t} onX={() => xTransfer(t)} />
            ))}
          </div>
        )}
        <div className="sftp-hint">
          <span className={hint ? "" : "muted"}>
            {hint ??
              "Shift+→/← copy · Ctrl+↓ recent folders · type to filter"}
          </span>
          {finished >= 2 && (
            <button className="link" onClick={() => setTransfers((ts) => ts.filter((t) => t.state === "running" || t.state === "queued"))}>
              Clear finished
            </button>
          )}
        </div>
      </footer>
      {drag && (
        <div className="sftp-ghost" ref={ghostRef} style={{ left: dragPos.current.x + 12, top: dragPos.current.y + 8 }}>
          {drag.names.length === 1 ? drag.names[0] : `${drag.names.length} items`} → {drag.from === "local" ? "server" : "this computer"}
        </div>
      )}
      {menu &&
        (() => {
          const side = menu.side;
          const p = pane(side);
          const sel = menu.name ? (p.sel.includes(menu.name) ? p.sel : [menu.name]) : [];
          const entry = menu.name ? p.entries.find((x) => x.name === menu.name) : undefined;
          const run = (f: () => void) => () => {
            setMenu(null);
            f();
          };
          return (
            <div className="context-menu" ref={menuRef} style={{ left: menu.x, top: menu.y }} role="menu">
              {entry && sel.length === 1 && <button onClick={run(() => openItem(side, entry.name))}>Open  (Enter)</button>}
              {sel.length > 0 && (
                <button onClick={run(() => copyToOther(side))}>{side === "local" ? "Copy to the server  (Shift+→)" : "Copy to this computer  (Shift+←)"}</button>
              )}
              {sel.length > 0 && <button onClick={run(() => copyPaths(side))}>{sel.length === 1 ? "Copy path" : "Copy paths"}  (Ctrl+Shift+C)</button>}
              {sel.length > 0 && <hr />}
              {sel.length === 1 && <button onClick={run(() => startRename(side))}>Rename  (F2)</button>}
              {sel.length > 0 &&
                (side === "remote" ? (
                  <button className="danger" disabled={busy} onClick={run(remove)}>
                    Delete  (Del)
                  </button>
                ) : (
                  <>
                    <button disabled={busy} onClick={run(() => removeLocal(false))}>
                      Move to the {BIN}  (Del)
                    </button>
                    <button className="danger" disabled={busy} onClick={run(() => removeLocal(true))}>
                      Delete permanently  (Shift+Del)
                    </button>
                  </>
                ))}
              {sel.length > 0 && <hr />}
              {sel.length === 0 && <button onClick={run(() => copyPaths(side))}>Copy folder path  (Ctrl+Shift+C)</button>}
              <button onClick={run(() => mkdir(side))}>New folder</button>
              <button onClick={run(() => refresh(side))}>Refresh  (F5)</button>
            </div>
          );
        })()}
      {nameDlg && <NameDialog {...nameDlg} onClose={() => setNameDlg(null)} />}
    </div>
  );
}
