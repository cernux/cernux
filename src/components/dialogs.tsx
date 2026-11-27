import { useEffect, useState } from "react";
import { Modal } from "./ui";

/**
 * In-app confirmation / text dialogs. The browser engine's native confirm()/prompt() are not
 * used: depending on the platform they may not be shown at all and return a default answer
 * (observed on Linux/WebKitGTK: confirm() returned true without any dialog), which must never
 * happen for destructive actions.
 */
type Req =
  | { kind: "confirm"; title: string; message: string; ok: string; danger: boolean; resolve: (v: boolean) => void }
  | { kind: "text"; title: string; value: string; resolve: (v: string | null) => void };

let push: ((r: Req) => void) | null = null;

export function ask(message: string, opts: { title?: string; ok?: string; danger?: boolean } = {}): Promise<boolean> {
  return new Promise((resolve) => {
    if (!push) return resolve(false); // no host mounted: never confirm by default
    push({ kind: "confirm", title: opts.title ?? "Please confirm", message, ok: opts.ok ?? "OK", danger: !!opts.danger, resolve });
  });
}

export function askText(title: string, value = ""): Promise<string | null> {
  return new Promise((resolve) => {
    if (!push) return resolve(null);
    push({ kind: "text", title, value, resolve });
  });
}

export function DialogHost() {
  const [queue, setQueue] = useState<Req[]>([]);
  useEffect(() => {
    push = (r) => setQueue((q) => [...q, r]);
    return () => {
      push = null;
    };
  }, []);
  const cur = queue[0];
  if (!cur) return null;
  const done = (v: boolean | string | null) => {
    setQueue((q) => q.slice(1));
    (cur.resolve as (x: typeof v) => void)(v);
  };
  if (cur.kind === "confirm")
    return (
      <Modal title={cur.title} onClose={() => done(false)}>
        <p className="pre-wrap">{cur.message}</p>
        <div className="actions">
          <button className={cur.danger ? "danger" : "primary"} autoFocus onClick={() => done(true)}>
            {cur.ok}
          </button>
          <button onClick={() => done(false)}>Cancel</button>
        </div>
      </Modal>
    );
  return <TextDialog key={queue.length} title={cur.title} value={cur.value} done={(v) => done(v)} />;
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
