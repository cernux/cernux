import { useEffect } from "react";
import { api } from "./api";

let last = 0;

/**
 * Report real user activity (keys, clicks, pastes) for the backend inactivity lock, throttled.
 * The backend does not count terminal input as activity (a server could make the terminal answer
 * queries on its own), so terminal keystrokes are seen here: capture phase, because xterm.js
 * stops the propagation of the keys it handles.
 */
export function useActivityPing() {
  useEffect(() => {
    const ping = () => {
      const now = Date.now();
      if (now - last > 30_000) {
        last = now;
        api.activity().catch(() => {});
      }
    };
    const events = ["keydown", "mousedown", "paste"] as const;
    for (const ev of events) window.addEventListener(ev, ping, true);
    return () => {
      for (const ev of events) window.removeEventListener(ev, ping, true);
    };
  }, []);
}
