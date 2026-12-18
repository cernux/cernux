import { Suspense, useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { listen } from "@tauri-apps/api/event";
import { api, errorMessage } from "../api";
import { useActivityPing } from "../activity";
import TerminalView from "./LazyTerminal";
import { IconFolder, IconReattach } from "./icons";
import { AiTabButtons, useAiStatus } from "./Ai";
import { openSftp } from "./sftp/open";

/**
 * A detached terminal window showing one backend session. No toolbar, small floating buttons:
 * SFTP (files over this connection) and, where dragging the window by its title bar onto the
 * main window's tabs cannot be detected (Wayland, macOS), a re-attach handle (click, or drag it
 * onto the main window). On Windows and Linux/X11 the window itself is dragged onto the tabs
 * (backend windrag.rs). The window's own X disconnects.
 *
 * An ended session connects again in this window (D50): Enter, or by itself when the connection
 * was lost. The main window does the connecting (and the trying every 30 s); the new session then
 * comes here and goes on below the old output.
 */
export default function DetachedApp() {
  const [sid, setSid] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  // Handle being dragged: is the mouse over the main window?
  const [drag, setDrag] = useState<null | "out" | "over">(null);
  const dragRef = useRef<{ x0: number; y0: number; on: boolean; busy: boolean; last: number } | null>(null);
  const suppressClick = useRef(false);
  // "Separate windows" mode: terminals stay in windows (no re-attach handle).
  const [windowMode, setWindowMode] = useState(false);
  // The window itself can be dragged onto the main window's tabs (no handle needed).
  const [titleDrag, setTitleDrag] = useState(true);
  const [err2, setErr2] = useState<string | null>(null);
  useActivityPing();
  // The AI assistants' state of this window's session (D43).
  const aiStatus = useAiStatus();
  // D50: whether this session can connect again, and whether it is trying to (per session).
  const [canReconnect, setCanReconnect] = useState<{ sid: string; ok: boolean } | null>(null);
  const [waiting, setWaiting] = useState<{ sid: string; on: boolean } | null>(null);
  const sidRef = useRef(sid);
  sidRef.current = sid;

  useEffect(() => {
    api
      .windowModeGet()
      .then(setWindowMode)
      .catch(() => {});
    api
      .windowDragSupport()
      .then(setTitleDrag)
      .catch(() => setTitleDrag(false));
    const un = listen<{ enabled: boolean }>("window-mode", (e) => setWindowMode(e.payload.enabled));
    return () => {
      un.then((f) => f());
    };
  }, []);

  useEffect(() => {
    api
      .windowSession()
      .then((s) => (s ? setSid(s) : setErr("No session.")))
      .catch(() => setErr("Locked."));
    // Connected again: the new session comes to this window (D50).
    const unSwap = listen<{ session_id: string }>("window-session", (e) => {
      setErr2(null);
      setSid(e.payload.session_id);
    });
    const unWait = listen<{ session_id: string; waiting: boolean }>("session-waiting", (e) => {
      if (e.payload.session_id === sidRef.current) setWaiting({ sid: e.payload.session_id, on: e.payload.waiting });
    });
    return () => {
      unSwap.then((f) => f());
      unWait.then((f) => f());
    };
  }, []);

  useEffect(() => {
    if (!sid) return;
    let gone = false;
    api
      .windowCanReconnect()
      .then((ok) => !gone && setCanReconnect({ sid, ok }))
      .catch(() => !gone && setCanReconnect({ sid, ok: false }));
    return () => {
      gone = true;
    };
  }, [sid]);
  const onReconnect = useCallback(() => {
    api.windowReconnect(true).catch((e) => setErr2(errorMessage(e)));
  }, []);
  const onClosed = useCallback((_: string, lost: boolean) => {
    if (lost) api.windowReconnect(false).catch(() => {});
  }, []);

  useEffect(() => {
    if (!sid) return;
    const win = getCurrentWebviewWindow();
    // The window closes itself through the backend (it has no window permissions).
    const un = win.onCloseRequested(async (event) => {
      event.preventDefault();
      // Closing the window disconnects (no confirmation); an ended session is removed too, so it
      // does not come back as a dead tab.
      await api.sessionClose(sid).catch(() => {});
      await api.windowCloseSelf().catch(() => {});
    });
    return () => {
      un.then((f) => f());
    };
  }, [sid]);

  // The handle keeps the pointer captured, so the drag goes on outside this window; the backend
  // knows where the mouse is relative to the main window.
  const onPointerDown = (e: React.PointerEvent<HTMLButtonElement>) => {
    if (e.button !== 0) return;
    suppressClick.current = false;
    dragRef.current = { x0: e.clientX, y0: e.clientY, on: false, busy: false, last: 0 };
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* synthetic pointer */
    }
  };
  const onPointerMove = (e: React.PointerEvent) => {
    const d = dragRef.current;
    if (!d) return;
    if (!d.on) {
      if (Math.hypot(e.clientX - d.x0, e.clientY - d.y0) < 6) return;
      d.on = true;
      setDrag("out");
    }
    const now = Date.now();
    if (d.busy || now - d.last < 50) return;
    d.busy = true;
    d.last = now;
    api
      .windowTabDrag("move")
      .then((over) => dragRef.current?.on && setDrag(over ? "over" : "out"))
      .catch(() => {})
      .finally(() => d && (d.busy = false));
  };
  const onPointerUp = (e: React.PointerEvent) => {
    const d = dragRef.current;
    dragRef.current = null;
    if (!d?.on) return; // a plain click: onClick re-attaches
    suppressClick.current = true;
    setDrag(null);
    // Re-attached: this window is closed by the backend; otherwise nothing happens.
    api.windowTabDrag(e.type === "pointerup" ? "drop" : "cancel").catch(() => {});
  };

  if (err) return <div className="center muted">{err}</div>;
  if (!sid) return <div className="center muted">Loading…</div>;
  return (
    <div className="detached">
      <div className="reattach-box">
        {drag && (
          <span className={drag === "over" ? "reattach-hint over" : "reattach-hint"}>
            {drag === "over" ? "Release to re-attach" : "Drag onto the main window"}
          </span>
        )}
        <button
          className="reattach sftp-btn"
          title="SFTP on this connection"
          aria-label="SFTP"
          onClick={() => {
            setErr2(null);
            openSftp(sid).catch((e) => setErr2(errorMessage(e)));
          }}
        >
          <IconFolder />
        </button>
        <AiTabButtons status={aiStatus[sid]} sessionId={sid} onError={setErr2} buttonClass="reattach ai-btn" />
        {!windowMode && !titleDrag && (
        <button
          className={drag ? "reattach dragging" : "reattach"}
          title="Re-attach to the main window"
          aria-label="Re-attach"
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={onPointerUp}
          onClick={() => {
            if (suppressClick.current) {
              suppressClick.current = false;
              return;
            }
            // Only this kind of window re-attaches (the backend refuses it from the main window).
            api.windowReattach().catch((e) => setErr2(errorMessage(e)));
          }}
        >
          <IconReattach />
        </button>
        )}
      </div>
      {err2 && (
        <div className="term-note detached-error" role="alert" onClick={() => setErr2(null)}>
          {err2}
        </div>
      )}
      {canReconnect?.sid === sid && (
        <Suspense fallback={null}>
          <TerminalView
            key={sid}
            sessionId={sid}
            visible
            onError={setErr2}
            onLocked={() => api.windowCloseSelf().catch(() => {})}
            onClosed={canReconnect.ok ? onClosed : undefined}
            onReconnect={canReconnect.ok ? onReconnect : undefined}
            waiting={waiting?.sid === sid && waiting.on}
          />
        </Suspense>
      )}
    </div>
  );
}
