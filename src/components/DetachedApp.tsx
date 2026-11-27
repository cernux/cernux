import { useEffect, useRef, useState } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { api } from "../api";
import { ask } from "./dialogs";
import TerminalView from "./TerminalView";
import { IconReattach } from "./icons";

/**
 * A detached terminal window showing one backend session. No toolbar: a small floating button
 * re-attaches it to the main window; the window's own X disconnects (after confirmation).
 */
export default function DetachedApp() {
  const [sid, setSid] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const closed = useRef(false);

  useEffect(() => {
    api
      .windowSession()
      .then((s) => (s ? setSid(s) : setErr("No session.")))
      .catch(() => setErr("Locked."));
  }, []);

  useEffect(() => {
    if (!sid) return;
    const win = getCurrentWebviewWindow();
    const un = win.onCloseRequested(async (event) => {
      if (closed.current) {
        // Session already ended: remove it so it does not come back as a dead tab.
        await api.sessionClose(sid).catch(() => {});
        return;
      }
      if (!(await ask("Disconnect this SSH session?", { ok: "Disconnect" }))) {
        event.preventDefault();
        return;
      }
      await api.sessionClose(sid).catch(() => {});
    });
    return () => {
      un.then((f) => f());
    };
  }, [sid]);

  if (err) return <div className="center muted">{err}</div>;
  if (!sid) return <div className="center muted">Loading…</div>;
  return (
    <div className="detached">
      <button className="reattach" title="Re-attach to the main window" aria-label="Re-attach" onClick={() => api.windowReattach()}>
        <IconReattach />
      </button>
      <TerminalView
        sessionId={sid}
        visible
        onClosed={() => (closed.current = true)}
        onLocked={() => getCurrentWebviewWindow().destroy()}
      />
    </div>
  );
}
