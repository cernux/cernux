import { memo, useEffect, useMemo, useRef, useState } from "react";
import { errorMessage } from "../../api";
import { nameFilter } from "../../logic";
import type { SftpEntry } from "../../types";
import { IconFile, IconFolder } from "../icons";
import { Modal } from "../ui";
import { Side, Transfer, DATE_FMT, formatSize, baseName } from "./model";

/** Entries whose name matches the filter (all of them without a filter). */
export function filterEntries(entries: SftpEntry[], filter: string): SftpEntry[] {
  if (!filter.trim()) return entries;
  const f = nameFilter(filter);
  return entries.filter((e) => f.match(e.name));
}

export interface RowHandlers {
  mouseDown: (side: Side, name: string, e: React.MouseEvent) => void;
  click: (side: Side, name: string, e: React.MouseEvent) => void;
  /** Double-click: a folder is shown, a file opened with its default application. */
  open: (side: Side, name: string) => void;
  rename: (side: Side, from: string, to: string | null) => void;
}

/** The rows of one side. Memoized: transfer progress, drags and the other side do not re-render
 * it; a selection change re-renders only the rows whose state changed. */
export const FileList = memo(function FileList(props: {
  side: Side;
  list: SftpEntry[];
  sel: string[];
  /** Keyboard position (only on the focused side). */
  cursor: string | null;
  renaming: string | null;
  h: RowHandlers;
}) {
  const selected = useMemo(() => new Set(props.sel), [props.sel]);
  return (
    <>
      {props.list.map((en) => (
        <FileRow
          key={en.name}
          side={props.side}
          en={en}
          selected={selected.has(en.name)}
          cursor={props.cursor === en.name}
          renaming={props.renaming === en.name}
          h={props.h}
        />
      ))}
    </>
  );
});

const FileRow = memo(function FileRow(props: { side: Side; en: SftpEntry; selected: boolean; cursor: boolean; renaming: boolean; h: RowHandlers }) {
  const { side, en, h } = props;
  return (
    <div
      className={`sftp-row${props.selected ? " selected" : ""}${props.cursor ? " cursor" : ""}`}
      data-name={en.name}
      data-dir={en.is_dir ? en.name : undefined}
      onMouseDown={(e) => h.mouseDown(side, en.name, e)}
      onClick={(e) => h.click(side, en.name, e)}
      onDoubleClick={() => h.open(side, en.name)}
      title={en.is_link ? "Symbolic link" : undefined}
    >
      <span className="sftp-ico">{en.is_dir ? <IconFolder /> : <IconFile />}</span>
      {props.renaming ? (
        <InlineName initial={en.name} isDir={en.is_dir} onDone={(v) => h.rename(side, en.name, v)} />
      ) : (
        <span className={`sftp-name${en.is_link ? " link" : ""}`}>{en.name}</span>
      )}
      <span className="sftp-size">{en.is_dir ? "" : formatSize(en.size)}</span>
      <span className="sftp-date">{en.mtime ? DATE_FMT.format(en.mtime * 1000) : ""}</span>
    </div>
  );
});

/** One transfer in the list: what, where, progress or result, and ×. */
export function TransferRow(props: { t: Transfer; onX: () => void }) {
  const t = props.t;
  const pct = t.total > 0 ? Math.min(100, Math.round((t.done / t.total) * 100)) : 0;
  const skipped = t.skipped.length ? `, ${t.skipped.length} skipped` : "";
  const status =
    t.state === "queued"
      ? "Waiting…"
      : t.state === "running"
        ? `${t.file === "Cancelling…" ? t.file : baseName(t.file) || "Starting…"} · ${t.files} file(s) · ${formatSize(t.done)}${t.total ? ` / ${formatSize(t.total)}` : ""}`
        : t.state === "done"
          ? t.kind === "open"
            ? `Opened: a read-only copy, ${formatSize(t.done)}`
            : `Done: ${t.files} file(s), ${formatSize(t.done)}${skipped}`
          : t.state === "cancelled"
            ? `Cancelled after ${t.files} file(s); partial file removed`
            : `Failed: ${t.error}`;
  return (
    <div className={`sftp-transfer ${t.state}`} data-state={t.state}>
      <span className="sftp-transfer-ico" aria-hidden="true">
        {t.kind === "upload" ? "↑" : t.kind === "download" ? "↓" : "↗"}
      </span>
      <span className="sftp-transfer-label" title={t.label}>
        {t.label}
      </span>
      <span className="sftp-transfer-status" title={t.skipped.slice(0, 30).join("\n") || undefined}>
        {status}
      </span>
      {t.state === "running" ? <progress max={100} value={pct} /> : <span />}
      <button
        className="icon"
        title={t.state === "running" ? "Cancel" : t.state === "queued" ? "Remove from the queue" : "Clear"}
        aria-label={t.state === "running" ? "Cancel transfer" : t.state === "queued" ? "Remove from the queue" : "Clear"}
        onClick={props.onX}
      >
        ×
      </button>
    </div>
  );
}

/** Name edited in place: the whole name (extension included) is selected; Enter or leaving the
 * field saves, Esc cancels. */
function InlineName(props: { initial: string; isDir: boolean; onDone: (v: string | null) => void }) {
  const [v, setV] = useState(props.initial);
  const ref = useRef<HTMLInputElement>(null);
  const done = useRef(false);
  const finish = (value: string | null) => {
    if (done.current) return;
    done.current = true;
    props.onDone(value);
  };
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.focus();
    el.select(); // the whole name, extension included
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return (
    <input
      ref={ref}
      className="sftp-name-input"
      aria-label="New name"
      value={v}
      spellCheck={false}
      onChange={(e) => setV(e.target.value)}
      onMouseDown={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === "Enter") finish(v);
        else if (e.key === "Escape") finish(null);
      }}
      onBlur={() => finish(v)}
    />
  );
}

export function PathInput(props: { value: string; onGo: (v: string) => void }) {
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

export function NameDialog(props: { title: string; value: string; apply: (v: string) => Promise<void>; onClose: () => void }) {
  const [v, setV] = useState(props.value);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const ok = async () => {
    if (busy) return;
    const name = v.trim();
    // What else a name may have depends on the side: the backend says so.
    if (!name || name === "." || name === ".." || name.includes("/")) {
      setErr("Invalid name.");
      return;
    }
    setBusy(true);
    try {
      await props.apply(name);
      props.onClose();
    } catch (e) {
      setErr(errorMessage(e));
      setBusy(false);
    }
  };
  return (
    <Modal title={props.title} onClose={props.onClose}>
      <input autoFocus value={v} onChange={(e) => setV(e.target.value)} onKeyDown={(e) => e.key === "Enter" && ok()} spellCheck={false} />
      {err && <div className="error small">{err}</div>}
      <div className="actions">
        <button className="primary" disabled={busy} onClick={ok}>
          OK
        </button>
        <button onClick={props.onClose}>Cancel</button>
      </div>
    </Modal>
  );
}
