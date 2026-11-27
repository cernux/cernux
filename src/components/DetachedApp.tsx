import { useEffect, useState } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { api } from "../api";
import TerminalView from "./TerminalView";

/** A detached terminal window. It only displays one backend session. */
export default function DetachedApp() {
  const [sid, setSid] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [closed, setClosed] = useState(false);

  useEffect(() => {
    api
      .windowSession()
      .then((s) => (s ? setSid(s) : setErr("No session.")))
      .catch(() => setErr("Locked."));
  }, []);

  if (err) return <div className="center muted">{err}</div>;
  if (!sid) return <div className="center muted">Loading…</div>;
  return (
    <div className="detached">
      <div className="detached-bar">
        <button onClick={() => api.windowReattach()}>Re-attach to main window</button>
        {!closed && (
          <button
            className="danger"
            onClick={async () => {
              if (confirm("Disconnect this SSH session?")) {
                await api.sessionClose(sid).catch(() => {});
                getCurrentWebviewWindow().close();
              }
            }}
          >
            Disconnect
          </button>
        )}
      </div>
      <TerminalView
        sessionId={sid}
        visible
        onClosed={() => setClosed(true)}
        onLocked={() => getCurrentWebviewWindow().close()}
      />
    </div>
  );
}
