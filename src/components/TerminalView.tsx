import { useEffect, useRef } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { api } from "../api";
import { terminalTheme } from "../prefs";

/**
 * Terminal view attached to a backend-owned session.
 * Security: no clipboard (OSC 52) addon (the remote side can never write the clipboard), links
 * (OSC 8) are never opened, no web-links addon. Clipboard access only on user actions:
 * selecting text copies it; right-click or Ctrl+Shift+V pastes (bracketed paste when the shell
 * supports it); Ctrl+Shift+C copies.
 */
export default function TerminalView(props: {
  sessionId: string;
  visible: boolean;
  onClosed?: (reason: string) => void;
  onLocked?: () => void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);

  useEffect(() => {
    const term = new Terminal({
      cursorBlink: true,
      scrollback: 5000,
      fontFamily: '"Cascadia Mono", "DejaVu Sans Mono", Menlo, Consolas, monospace',
      fontSize: 13,
      allowProposedApi: false,
      linkHandler: { activate: () => {} },
      rightClickSelectsWord: false,
      theme: terminalTheme(),
    });
    const onTheme = () => {
      term.options.theme = terminalTheme();
    };
    window.addEventListener("ui-theme", onTheme);
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host.current!);
    termRef.current = term;
    fitRef.current = fit;

    term.attachCustomKeyEventHandler((e) => {
      // Ctrl +/-/0 scale the app (handled by the window listener): never sent to the server.
      if ((e.ctrlKey || e.metaKey) && !e.altKey && ["+", "=", "-", "0"].includes(e.key)) return false;
      if (e.type !== "keydown" || !e.ctrlKey || !e.shiftKey) return true;
      if (e.code === "KeyC") {
        const sel = term.getSelection();
        if (sel) writeText(sel).catch(() => {});
        return false;
      }
      if (e.code === "KeyV") {
        readText()
          .then((txt) => txt && term.paste(txt))
          .catch(() => {});
        return false;
      }
      return true;
    });

    // Select to copy (PuTTY-style).
    let copyTimer: number | undefined;
    const onSel = term.onSelectionChange(() => {
      window.clearTimeout(copyTimer);
      copyTimer = window.setTimeout(() => {
        const sel = term.getSelection();
        if (sel) writeText(sel).catch(() => {});
      }, 150);
    });
    // Right-click pastes.
    const onContext = (e: MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      readText()
        .then((txt) => {
          if (txt) term.paste(txt);
          term.focus();
        })
        .catch(() => {});
    };
    host.current!.addEventListener("contextmenu", onContext);

    const onData = term.onData((d) => {
      api.sessionInput(props.sessionId, d).catch(() => {});
    });
    const onResize = term.onResize(({ cols, rows }) => {
      api.sessionResize(props.sessionId, cols, rows).catch(() => {});
    });

    api
      .sessionAttach(props.sessionId, (ev) => {
        if (ev.type === "data") term.write(ev.data);
        else if (ev.type === "closed") {
          term.write(`\r\n\x1b[2m[${ev.reason}]\x1b[0m\r\n`);
          props.onClosed?.(ev.reason);
        } else if (ev.type === "locked") props.onLocked?.();
      })
      .catch((e) => term.write(`\r\n[cannot attach: ${String(e?.message ?? e)}]\r\n`));

    const ro = new ResizeObserver(() => {
      if (host.current && host.current.offsetParent !== null) {
        try {
          fit.fit();
        } catch {
          /* not visible */
        }
      }
    });
    ro.observe(host.current!);
    const hostEl = host.current!;
    return () => {
      ro.disconnect();
      window.removeEventListener("ui-theme", onTheme);
      window.clearTimeout(copyTimer);
      onSel.dispose();
      hostEl.removeEventListener("contextmenu", onContext);
      onData.dispose();
      onResize.dispose();
      term.dispose();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.sessionId]);

  useEffect(() => {
    if (props.visible) {
      requestAnimationFrame(() => {
        try {
          fitRef.current?.fit();
        } catch {
          /* ignore */
        }
        termRef.current?.focus();
      });
    }
  }, [props.visible]);

  return <div className="terminal" ref={host} style={{ display: props.visible ? "block" : "none" }} />;
}
