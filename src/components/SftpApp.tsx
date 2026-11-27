import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { api, errorMessage } from "../api";
import { ask } from "./dialogs";
import { useActivityPing } from "../activity";
import type { SftpEntry, SftpWindowInfo, TransferEvent } from "../types";
import { IconFile, IconFolder, IconHome, IconNewFolder, IconRefresh, IconRename, IconTrash, IconUp } from "./icons";
import { Modal } from "./ui";

/**
 * SFTP window: local files on the left, server files on the right. Drag between the two panes
 * (or drop files from the system onto the window) to copy. Remote: new folder, rename, delete.
 * The local side is only browsed, never modified (except by downloads into the shown folder).
 */
type Side = "local" | "remote";

interface Pane {
  path: string;
  entries: SftpEntry[];
  sel: string[];
  loading: boolean;
  error: string | null;
}

const emptyPane: Pane = { path: "", entries: [], sel: [], loading: true, error: null };

interface Transfer {
  label: string;
  file: string;
  done: number;
  total: number;
  files: number;
  skipped: string[];
  finished: boolean;
  error: string | null;
}

const localSep = (p: string) => (p.includes("\\") && !p.includes("/") ? "\\" : "/");
const localJoin = (dir: string, name: string) => {
  const s = localSep(dir);
  return dir.endsWith(s) ? dir + name : dir + s + name;
};
const remoteJoin = (dir: string, name: string) => (dir.endsWith("/") ? dir + name : `${dir}/${name}`);
const baseName = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;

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

export default function SftpApp() {
  const [info, setInfo] = useState<SftpWindowInfo | null>(null);
  useActivityPing();
  const [fatal, setFatal] = useState<string | null>(null);
  const [local, setLocal] = useState<Pane>(emptyPane);
  const [remote, setRemote] = useState<Pane>(emptyPane);
  const [focus, setFocus] = useState<Side>("remote");
  const [transfer, setTransfer] = useState<Transfer | null>(null);
  const [nameDlg, setNameDlg] = useState<{ title: string; value: string; apply: (v: string) => Promise<void> } | null>(null);
  const [drag, setDrag] = useState<{ from: Side; names: string[]; x: number; y: number } | null>(null);
  const [osDrop, setOsDrop] = useState(false);
  const busy = !!transfer && !transfer.finished;
  const busyRef = useRef(false);
  busyRef.current = busy;
  const sftpId = info?.sftp_id ?? "";

  const loadLocal = useCallback(async (path: string) => {
    setLocal((p) => ({ ...p, loading: true }));
    try {
      const l = await api.sftpListLocal(path);
      setLocal({ path: l.path, entries: l.entries, sel: [], loading: false, error: null });
    } catch (e) {
      setLocal((p) => ({ ...p, loading: false, error: errorMessage(e) }));
    }
  }, []);

  const loadRemote = useCallback(
    async (path: string, id = sftpId) => {
      setRemote((p) => ({ ...p, loading: true }));
      try {
        const l = await api.sftpListRemote(id, path);
        setRemote({ path: l.path, entries: l.entries, sel: [], loading: false, error: null });
      } catch (e) {
        setRemote((p) => ({ ...p, loading: false, error: errorMessage(e) }));
      }
    },
    [sftpId],
  );

  useEffect(() => {
    api
      .sftpWindowInfo()
      .then((i) => {
        setInfo(i);
        loadLocal(i.local_home);
        loadRemote(i.remote_home, i.sftp_id);
      })
      .catch((e) => setFatal(errorMessage(e)));
  }, [loadLocal, loadRemote]);

  // Closing the window during a transfer asks first (closing ends the SFTP session).
  useEffect(() => {
    // The window closes itself through the backend (it has no window permissions).
    const un = getCurrentWebviewWindow().onCloseRequested(async (event) => {
      event.preventDefault();
      if (busyRef.current && !(await ask("A transfer is running. Close and stop it?", { ok: "Close", danger: true }))) return;
      await api.windowCloseSelf().catch(() => {});
    });
    return () => {
      un.then((f) => f());
    };
  }, []);

  const onEvent = (ev: TransferEvent) =>
    setTransfer((t) => {
      if (!t) return t;
      switch (ev.type) {
        case "progress":
          return { ...t, file: ev.file, done: ev.done, total: ev.total, files: ev.files_done };
        case "skipped":
          return { ...t, skipped: [...t.skipped, `${ev.name} (${ev.reason})`] };
        case "finished":
          return { ...t, files: ev.files, done: ev.bytes, finished: true };
        case "failed":
          return { ...t, error: ev.message, finished: true };
      }
    });

  /** Ask before replacing existing items; returns null when the user cancels. */
  const askOverwrite = async (names: string[], existing: SftpEntry[]): Promise<boolean | null> => {
    const clash = names.filter((n) => existing.some((e) => e.name === n));
    if (!clash.length) return false;
    const list = clash.slice(0, 8).join("\n") + (clash.length > 8 ? `\n… and ${clash.length - 8} more` : "");
    return (await ask(`These already exist in the destination and will be replaced:\n\n${list}`, { ok: "Replace", danger: true })) ? true : null;
  };

  const upload = async (locals: string[], remoteDir: string) => {
    if (busyRef.current || !locals.length) return;
    let existing: SftpEntry[] = [];
    try {
      existing = remoteDir === remote.path ? remote.entries : (await api.sftpListRemote(sftpId, remoteDir)).entries;
    } catch (e) {
      setTransfer({ label: "Upload", file: "", done: 0, total: 0, files: 0, skipped: [], finished: true, error: errorMessage(e) });
      return;
    }
    const overwrite = await askOverwrite(locals.map(baseName), existing);
    if (overwrite === null) return;
    setTransfer({ label: `Upload to ${remoteDir}`, file: "", done: 0, total: 0, files: 0, skipped: [], finished: false, error: null });
    await api.sftpUpload(sftpId, locals, remoteDir, overwrite, onEvent).catch((e) =>
      setTransfer((t) => (t ? { ...t, finished: true, error: t.error ?? errorMessage(e) } : t)),
    );
    loadRemote(remote.path);
  };

  const download = async (names: string[], remoteDir: string, localDir: string) => {
    if (busyRef.current || !names.length) return;
    let existing: SftpEntry[] = [];
    try {
      existing = localDir === local.path ? local.entries : (await api.sftpListLocal(localDir)).entries;
    } catch (e) {
      setTransfer({ label: "Download", file: "", done: 0, total: 0, files: 0, skipped: [], finished: true, error: errorMessage(e) });
      return;
    }
    const overwrite = await askOverwrite(names, existing);
    if (overwrite === null) return;
    setTransfer({ label: `Download to ${localDir}`, file: "", done: 0, total: 0, files: 0, skipped: [], finished: false, error: null });
    await api.sftpDownload(sftpId, remoteDir, names, localDir, overwrite, onEvent).catch((e) =>
      setTransfer((t) => (t ? { ...t, finished: true, error: t.error ?? errorMessage(e) } : t)),
    );
    loadLocal(local.path);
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
        if (p.paths.length) uploadRef.current(p.paths, remotePathRef.current);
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
      dragged.current = true;
      setDrag({ from: s.side, names: s.names, x: e.clientX, y: e.clientY });
    };
    const up = (e: MouseEvent) => {
      const s = dragStart.current;
      dragStart.current = null;
      setDrag(null);
      if (!s || !dragged.current) return;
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
  const setPane = (side: Side) => (side === "local" ? setLocal : setRemote);
  const open = (side: Side, name: string) =>
    side === "local" ? loadLocal(localJoin(local.path, name)) : loadRemote(remoteJoin(remote.path, name));
  const up = (side: Side) => (side === "local" ? loadLocal(localJoin(local.path, "..")) : loadRemote(remoteJoin(remote.path, "..")));
  const refresh = (side: Side) => (side === "local" ? loadLocal(local.path) : loadRemote(remote.path));

  const select = (side: Side, name: string, e: React.MouseEvent) => {
    const p = pane(side);
    let sel: string[];
    if (e.ctrlKey || e.metaKey) sel = p.sel.includes(name) ? p.sel.filter((n) => n !== name) : [...p.sel, name];
    else if (e.shiftKey && p.sel.length) {
      const names = p.entries.map((x) => x.name);
      const a = names.indexOf(p.sel[p.sel.length - 1]);
      const b = names.indexOf(name);
      sel = names.slice(Math.min(a, b), Math.max(a, b) + 1);
    } else sel = p.sel.includes(name) ? p.sel : [name];
    setPane(side)({ ...p, sel });
    return sel;
  };

  const mkdir = () =>
    setNameDlg({
      title: "New folder on the server",
      value: "",
      apply: async (v) => {
        await api.sftpMkdir(sftpId, remote.path, v);
        loadRemote(remote.path);
      },
    });
  const rename = () => {
    const from = remote.sel[0];
    if (remote.sel.length !== 1) return;
    setNameDlg({
      title: `Rename "${from}"`,
      value: from,
      apply: async (v) => {
        if (v !== from) await api.sftpRename(sftpId, remote.path, from, v);
        loadRemote(remote.path);
      },
    });
  };
  const remove = async () => {
    const names = remote.sel;
    if (!names.length || busy) return;
    const list = names.slice(0, 8).join("\n") + (names.length > 8 ? `\n… and ${names.length - 8} more` : "");
    if (!(await ask(`Delete from the server (folders with everything inside)?\n\n${list}`, { ok: "Delete", danger: true }))) return;
    try {
      await api.sftpRemove(sftpId, remote.path, names);
    } catch (e) {
      setRemote((p) => ({ ...p, error: errorMessage(e) }));
    }
    loadRemote(remote.path);
  };

  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      // Not while typing or while any dialog is open.
      if ((e.target as HTMLElement).matches?.("input, textarea") || document.querySelector(".modal-backdrop")) return;
      if (e.key === "F5") refresh(focus);
      else if (focus === "remote" && e.key === "Delete") remove();
      else if (focus === "remote" && e.key === "F2") rename();
      else if (e.key === "Backspace") up(focus);
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  });

  if (fatal) return <div className="center muted">{fatal}</div>;
  if (!info) return <div className="center muted">Loading…</div>;

  const renderPane = (side: Side) => {
    const p = pane(side);
    return (
      <section
        className={`sftp-pane${focus === side ? " focused" : ""}${drag && drag.from !== side ? " drop-target" : ""}${osDrop && side === "remote" ? " drop-target" : ""}`}
        data-side={side}
        onMouseDown={() => setFocus(side)}
      >
        <div className="sftp-head">
          <b>{side === "local" ? "This computer" : `Server: ${info.title}`}</b>
          <div className="sftp-tools">
            <button className="icon" title="Home folder" onClick={() => (side === "local" ? loadLocal(info.local_home) : loadRemote(info.remote_home))}>
              <IconHome />
            </button>
            <button className="icon" title="Parent folder (Backspace)" onClick={() => up(side)}>
              <IconUp />
            </button>
            <button className="icon" title="Refresh (F5)" onClick={() => refresh(side)}>
              <IconRefresh />
            </button>
            {side === "remote" && (
              <>
                <button className="icon" title="New folder" onClick={mkdir}>
                  <IconNewFolder />
                </button>
                <button className="icon" title="Rename (F2)" disabled={p.sel.length !== 1} onClick={rename}>
                  <IconRename />
                </button>
                <button className="icon" title="Delete (Del)" disabled={!p.sel.length || busy} onClick={remove}>
                  <IconTrash />
                </button>
              </>
            )}
          </div>
        </div>
        <PathInput value={p.path} onGo={(v) => (side === "local" ? loadLocal(v) : loadRemote(v))} />
        {p.error && <div className="error small">{p.error}</div>}
        <div className="sftp-list" onMouseDown={(e) => e.target === e.currentTarget && setPane(side)({ ...p, sel: [] })}>
          {p.entries.map((en) => (
            <div
              key={en.name}
              className={`sftp-row${p.sel.includes(en.name) ? " selected" : ""}`}
              data-dir={en.is_dir ? en.name : undefined}
              onMouseDown={(e) => {
                if (e.button !== 0) return;
                const sel = select(side, en.name, e);
                dragged.current = false;
                if (!e.ctrlKey && !e.metaKey && !e.shiftKey) dragStart.current = { side, names: sel, x: e.clientX, y: e.clientY };
              }}
              onClick={(e) => {
                if (!dragged.current && !e.ctrlKey && !e.metaKey && !e.shiftKey) setPane(side)({ ...p, sel: [en.name] });
              }}
              onDoubleClick={() => en.is_dir && open(side, en.name)}
              title={en.is_link ? "Symbolic link" : undefined}
            >
              <span className="sftp-ico">{en.is_dir ? <IconFolder /> : <IconFile />}</span>
              <span className={`sftp-name${en.is_link ? " link" : ""}`}>{en.name}</span>
              <span className="sftp-size">{en.is_dir ? "" : formatSize(en.size)}</span>
              <span className="sftp-date">{en.mtime ? new Date(en.mtime * 1000).toLocaleString() : ""}</span>
            </div>
          ))}
          {!p.loading && !p.entries.length && !p.error && <div className="muted small sftp-empty">Empty folder</div>}
        </div>
      </section>
    );
  };

  const pct = transfer && transfer.total > 0 ? Math.min(100, Math.round((transfer.done / transfer.total) * 100)) : 0;

  return (
    <div className="sftp">
      <div className="sftp-panes">
        {renderPane("local")}
        {renderPane("remote")}
      </div>
      <footer className="sftp-status small">
        {transfer ? (
          <>
            <span className="sftp-status-text">
              {transfer.error
                ? `Failed: ${transfer.error}`
                : transfer.finished
                  ? `Done: ${transfer.files} file(s), ${formatSize(transfer.done)}${transfer.skipped.length ? `, ${transfer.skipped.length} skipped` : ""}`
                  : `${transfer.label}: ${baseName(transfer.file)} (${transfer.files} done, ${formatSize(transfer.done)} / ${formatSize(transfer.total)})`}
            </span>
            {!transfer.finished && (
              <progress max={100} value={pct}>
                {pct}%
              </progress>
            )}
            {transfer.skipped.length > 0 && (
              <details>
                <summary>Skipped</summary>
                <ul className="mono">
                  {transfer.skipped.slice(0, 100).map((s) => (
                    <li key={s}>{s}</li>
                  ))}
                </ul>
              </details>
            )}
            {transfer.finished && (
              <button className="link" onClick={() => setTransfer(null)}>
                Clear
              </button>
            )}
          </>
        ) : (
          <span className="muted">Drag files between the two sides, or drop files from your computer onto the window to upload.</span>
        )}
      </footer>
      {drag && (
        <div className="sftp-ghost" style={{ left: drag.x + 12, top: drag.y + 8 }}>
          {drag.names.length === 1 ? drag.names[0] : `${drag.names.length} items`} → {drag.from === "local" ? "server" : "this computer"}
        </div>
      )}
      {nameDlg && <NameDialog {...nameDlg} onClose={() => setNameDlg(null)} />}
    </div>
  );
}

function PathInput(props: { value: string; onGo: (v: string) => void }) {
  const [v, setV] = useState(props.value);
  useEffect(() => setV(props.value), [props.value]);
  return (
    <input
      className="sftp-path mono"
      value={v}
      spellCheck={false}
      onChange={(e) => setV(e.target.value)}
      onKeyDown={(e) => e.key === "Enter" && props.onGo(v)}
      onBlur={() => setV(props.value)}
    />
  );
}

function NameDialog(props: { title: string; value: string; apply: (v: string) => Promise<void>; onClose: () => void }) {
  const [v, setV] = useState(props.value);
  const [err, setErr] = useState<string | null>(null);
  const ok = async () => {
    const name = v.trim();
    if (!name || name === "." || name === ".." || /[\\/]/.test(name)) {
      setErr("Invalid name.");
      return;
    }
    try {
      await props.apply(name);
      props.onClose();
    } catch (e) {
      setErr(errorMessage(e));
    }
  };
  return (
    <Modal title={props.title} onClose={props.onClose}>
      <input autoFocus value={v} onChange={(e) => setV(e.target.value)} onKeyDown={(e) => e.key === "Enter" && ok()} spellCheck={false} />
      {err && <div className="error small">{err}</div>}
      <div className="actions">
        <button className="primary" onClick={ok}>
          OK
        </button>
        <button onClick={props.onClose}>Cancel</button>
      </div>
    </Modal>
  );
}
