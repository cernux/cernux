import { useEffect } from "react";
import { api } from "./api";

let last = 0;

/** Report real user activity (keys, clicks) for the backend inactivity lock, throttled. */
export function useActivityPing() {
  useEffect(() => {
    const ping = () => {
      const now = Date.now();
      if (now - last > 30_000) {
        last = now;
        api.activity().catch(() => {});
      }
    };
    window.addEventListener("keydown", ping);
    window.addEventListener("mousedown", ping);
    return () => {
      window.removeEventListener("keydown", ping);
      window.removeEventListener("mousedown", ping);
    };
  }, []);
}
