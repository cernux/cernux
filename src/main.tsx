import "./boot";
import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import "@xterm/xterm/css/xterm.css";
import "./styles.css";
import App from "./components/App";
import { initPrefs } from "./prefs";
import DetachedApp from "./components/DetachedApp";
import SftpApp from "./components/SftpApp";
import { DialogHost } from "./components/dialogs";

// Never navigate the privileged WebView anywhere (links, drops, window.open).
window.addEventListener("dragover", (e) => e.preventDefault());
window.addEventListener("drop", (e) => e.preventDefault());
window.open = () => null;

// No browser-engine context menu (Share, Print, Save as, Reload...): the app's own menus and the
// terminal's right-click paste handle their events themselves. Text fields keep the edit menu.
const isEditable = (t: EventTarget | null) =>
  t instanceof HTMLElement && (t.isContentEditable || (t.matches("input, textarea") && !t.closest(".terminal")));
document.addEventListener("contextmenu", (e) => {
  if (!isEditable(e.target)) e.preventDefault();
});

// Same browser commands via keyboard: reload, print, save page, view source, history navigation.
// Bubble phase, so the terminal still receives Ctrl+R (shell history search) and the other keys.
window.addEventListener("keydown", (e) => {
  if ((e.target as HTMLElement | null)?.closest?.(".terminal")) return;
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
});

// Theme and scale apply to every window, including the lock screen and detached terminals.
initPrefs();

const label = getCurrentWebviewWindow().label;

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    {label === "main" ? <App /> : label.startsWith("sftp-") ? <SftpApp /> : <DetachedApp />}
    <DialogHost />
  </React.StrictMode>,
);
