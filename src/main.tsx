import "./boot";
import React, { lazy, Suspense } from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import "./styles.css";
import { initPrefs } from "./prefs";
import { registerTermFonts } from "./fonts";
import { DialogHost } from "./components/dialogs";

// Never navigate the privileged WebView anywhere (links, drops, window.open).
window.addEventListener("dragover", (e) => e.preventDefault());
window.addEventListener("drop", (e) => e.preventDefault());
window.open = () => null;

// No browser-engine context menu (Share, Print, Save as, Reload...): the app's own menus and the
// terminal's right-click paste handle their events themselves. Text fields keep the edit menu.
const isEditable = (t: EventTarget | null) =>
  t instanceof HTMLElement && (t.isContentEditable || (t.matches("input, textarea") && !t.closest(".term-host")));
document.addEventListener("contextmenu", (e) => {
  if (!isEditable(e.target)) e.preventDefault();
});

// Same browser commands via keyboard: reload, print, save page, view source, history navigation.
// Capture phase: fields that keep their keys to themselves (a name being edited, the find bar) must
// not let the engine reload the window. The terminal's own keys are left alone, so it still receives
// Ctrl+R (shell history search) and the others.
const isMac = navigator.platform.toUpperCase().includes("MAC");
window.addEventListener("keydown", (e) => {
  if ((e.target as HTMLElement | null)?.closest?.(".term-host")) return;
  // macOS: Option+←/→ moves by word in a text field.
  if (isMac && e.altKey && isEditable(e.target)) return;
  const k = e.key.toLowerCase();
  const ctrl = e.ctrlKey || e.metaKey;
  if (
    e.key === "F5" ||
    (ctrl && ["r", "p", "s", "u"].includes(k)) ||
    (e.altKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) ||
    e.key === "BrowserBack" ||
    e.key === "BrowserForward"
  ) {
    e.preventDefault();
  }
}, true);

// Theme and scale apply to every window, including the lock screen and detached terminals.
initPrefs();
// Bundled fonts: registered everywhere (loaded on use); terminals wait for theirs (LazyTerminal).
registerTermFonts();

const label = getCurrentWebviewWindow().label;

// Each kind of window loads only its own code: dialog and SFTP windows never load the terminal
// (xterm.js), which itself waits for the terminal font (LazyTerminal).
const Root = lazy(() =>
  label === "main"
    ? import("./components/App")
    : label.startsWith("sftp-")
      ? import("./components/SftpApp")
      : label.startsWith("dlg-")
        ? import("./components/DialogApp")
        : import("./components/DetachedApp"),
);

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <Suspense fallback={null}>
      <Root />
    </Suspense>
    <DialogHost />
  </React.StrictMode>,
);
