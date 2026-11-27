import "./boot";
import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import "@xterm/xterm/css/xterm.css";
import "./styles.css";
import App from "./components/App";
import DetachedApp from "./components/DetachedApp";

// Never navigate the privileged WebView anywhere (links, drops, window.open).
window.addEventListener("dragover", (e) => e.preventDefault());
window.addEventListener("drop", (e) => e.preventDefault());
window.open = () => null;

const label = getCurrentWebviewWindow().label;

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>{label === "main" ? <App /> : <DetachedApp />}</React.StrictMode>,
);
