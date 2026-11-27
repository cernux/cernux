// Imported first by main.tsx: if the UI fails to start, show the error instead of a blank
// window (no secrets can be involved at this stage: nothing is unlocked yet).
function show(msg: string) {
  const root = document.getElementById("root");
  if (root && !root.hasChildNodes()) {
    const pre = document.createElement("pre");
    pre.style.cssText = "padding:16px;white-space:pre-wrap;color:#e5534b;font:13px monospace";
    pre.textContent = `SSH Client failed to start:\n${msg}`;
    root.appendChild(pre);
  }
}
window.addEventListener("error", (e) => show(`${e.message}\n${e.error?.stack ?? ""}`));
window.addEventListener("unhandledrejection", (e) => show(String(e.reason?.stack ?? e.reason)));
export {};
