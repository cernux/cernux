import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Modal } from "./ui";

/**
 * In-app confirmation / text dialogs. The browser engine's native confirm()/prompt() are not
 * used: depending on the platform they may not be shown at all and return a default answer
 * (observed on Linux/WebKitGTK: confirm() returned true without any dialog), which must never
 * happen for destructive actions.
 */
type Req = { id: number } & (
  | { kind: "confirm"; title: string; message: string; ok: string; danger: boolean; resolve: (v: boolean) => void }
  | { kind: "text"; title: string; value: string; resolve: (v: string | null) => void }
);

let push: ((r: Req) => void) | null = null;
/** Each request's own key: a dialog keeps its state while others are queued behind it. */
let nextId = 1;

export function ask(message: string, opts: { title?: string; ok?: string; danger?: boolean } = {}): Promise<boolean> {
  return new Promise((resolve) => {
    if (!push) return resolve(false); // no host mounted: never confirm by default
    push({ id: nextId++, kind: "confirm", title: opts.title ?? "Please confirm", message, ok: opts.ok ?? "OK", danger: !!opts.danger, resolve });
  });
}

export function askText(title: string, value = ""): Promise<string | null> {
  return new Promise((resolve) => {
    if (!push) return resolve(null);
    push({ id: nextId++, kind: "text", title, value, resolve });
  });
}

export function DialogHost() {
  const [queue, setQueue] = useState<Req[]>([]);
  const all = useRef<Req[]>([]);
  const change = (q: Req[]) => {
    all.current = q;
    setQueue(q);
  };
  useEffect(() => {
    push = (r) => change([...all.current, r]);
    // Locked: what was being asked is over (nothing is confirmed, nothing stays over the lock screen).
    const un = listen("app-locked", () => {
      const q = all.current;
      change([]);
      for (const r of q) (r.resolve as (x: boolean | null) => void)(r.kind === "confirm" ? false : null);
    });
    return () => {
      push = null;
      un.then((f) => f());
    };
  }, []);
  const cur = queue[0];
  if (!cur) return null;
  const done = (v: boolean | string | null) => {
    change(all.current.filter((r) => r.id !== cur.id));
    (cur.resolve as (x: typeof v) => void)(v);
  };
  if (cur.kind === "confirm")
    return <ConfirmDialog key={cur.id} title={cur.title} message={cur.message} ok={cur.ok} danger={cur.danger} done={(v) => done(v)} />;
  return <TextDialog key={cur.id} title={cur.title} value={cur.value} done={(v) => done(v)} />;
}

/**
 * Confirmation: ← → ↑ ↓ or Tab move between the buttons, Enter chooses the selected one, Esc
 * cancels. Irreversible (danger) actions start on Cancel, the others on the action. The keys are
 * taken before anything else in the window (terminal, SFTP lists) while the dialog is open.
 */
function ConfirmDialog(props: { title: string; message: string; ok: string; danger: boolean; done: (v: boolean) => void }) {
  const [sel, setSel] = useState(props.danger ? 1 : 0);
  const okRef = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const selRef = useRef(sel);
  selRef.current = sel;
  useEffect(() => {
    (sel === 0 ? okRef : cancelRef).current?.focus();
  }, [sel]);
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Tab"].includes(e.key)) {
        e.preventDefault();
        e.stopPropagation();
        setSel((s) => 1 - s);
      } else if (e.key === "Enter") {
        e.preventDefault();
        e.stopPropagation();
        props.done(selRef.current === 0);
      }
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return (
    <Modal title={props.title} onClose={() => props.done(false)}>
      <p className="pre-wrap">{props.message}</p>
      <div className="actions">
        <button
          ref={okRef}
          className={(props.danger ? "danger" : "primary") + (sel === 0 ? " selected" : "")}
          onFocus={() => setSel(0)}
          onClick={() => props.done(true)}
        >
          {props.ok}
        </button>
        <button ref={cancelRef} className={sel === 1 ? "selected" : ""} onFocus={() => setSel(1)} onClick={() => props.done(false)}>
          Cancel
        </button>
      </div>
    </Modal>
  );
}

function TextDialog(props: { title: string; value: string; done: (v: string | null) => void }) {
  const [v, setV] = useState(props.value);
  return (
    <Modal title={props.title} onClose={() => props.done(null)}>
      <input autoFocus value={v} onChange={(e) => setV(e.target.value)} onKeyDown={(e) => e.key === "Enter" && v.trim() && props.done(v.trim())} />
      <div className="actions">
        <button className="primary" disabled={!v.trim()} onClick={() => props.done(v.trim())}>
          OK
        </button>
        <button onClick={() => props.done(null)}>Cancel</button>
      </div>
    </Modal>
  );
}
