import { useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { api, errorMessage } from "../api";
import type { PasswordCandidate } from "../types";
import { Modal } from "./ui";
import { getTermFontSize, terminalTheme } from "../prefs";

/**
 * Terminal view attached to a backend-owned session.
 * Security: no clipboard (OSC 52) addon (the remote side can never write the clipboard), links
 * (OSC 8) are never opened, no web-links addon. Clipboard access only on user actions:
 * selecting text copies it; right-click or Ctrl+Shift+V pastes (bracketed paste when the shell
 * supports it); Ctrl+Shift+C copies.
 * Ctrl+Shift+F: search the scrollback (local only). Ctrl+PageUp/PageDown switch tabs (main window).
 * Ctrl+Shift+P: choose a password-manager entry and type its password into the password prompt
 * shown in the terminal (sudo, su...). The backend refuses when no password prompt is shown.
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
  const [pwOpen, setPwOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const searchRef = useRef<SearchAddon | null>(null);

  useEffect(() => {
    const term = new Terminal({
      cursorBlink: true,
      scrollback: 5000,
      fontFamily: '"Cascadia Mono", "DejaVu Sans Mono", Menlo, Consolas, monospace',
      fontSize: getTermFontSize(),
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
    const search = new SearchAddon();
    term.loadAddon(search);
    searchRef.current = search;
    const onFont = () => {
      term.options.fontSize = getTermFontSize();
      try {
        fit.fit();
      } catch {
        /* not visible */
      }
    };
    window.addEventListener("ui-term-font", onFont);
    term.open(host.current!);
    termRef.current = term;
    fitRef.current = fit;

    term.attachCustomKeyEventHandler((e) => {
      // Ctrl +/-/0 scale the app (handled by the window listener): never sent to the server.
      if ((e.ctrlKey || e.metaKey) && !e.altKey && ["+", "=", "-", "0"].includes(e.key)) return false;
      // Ctrl+PageUp/PageDown switch tabs (handled by the main window): never sent to the server.
      if (e.ctrlKey && !e.shiftKey && !e.altKey && (e.key === "PageUp" || e.key === "PageDown")) return false;
      if (e.type !== "keydown" || !e.ctrlKey || !e.shiftKey) return true;
      if (e.code === "KeyF") {
        e.preventDefault();
        setSearchOpen(true);
        return false;
      }
      if (e.code === "KeyP") {
        e.preventDefault();
        setPwOpen(true);
        return false;
      }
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
      window.removeEventListener("ui-term-font", onFont);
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

  return (
    <>
      <div className="terminal" ref={host} style={{ display: props.visible ? "block" : "none" }} />
      {searchOpen && props.visible && searchRef.current && (
        <SearchBar
          search={searchRef.current}
          onClose={() => {
            searchRef.current?.clearDecorations();
            setSearchOpen(false);
            requestAnimationFrame(() => termRef.current?.focus());
          }}
        />
      )}
      {pwOpen && props.visible && (
        <PasswordChooser
          sessionId={props.sessionId}
          onClose={() => {
            setPwOpen(false);
            requestAnimationFrame(() => termRef.current?.focus());
          }}
        />
      )}
    </>
  );
}

/** Ctrl+Shift+P: the login entry first (Enter sends it), other entries found for this host after. */
function PasswordChooser(props: { sessionId: string; onClose: () => void }) {
  const [list, setList] = useState<PasswordCandidate[] | null>(null);
  const [promptLine, setPromptLine] = useState<string | null>(null);
  const [sel, setSel] = useState(0);
  const [err, setErr] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  useEffect(() => {
    api
      .sessionPasswordCandidates(props.sessionId)
      .then((r) => {
        setList(r.candidates);
        setPromptLine(r.prompt);
      })
      .catch((e) => setErr(errorMessage(e)));
  }, [props.sessionId]);
  const send = async (c: PasswordCandidate | undefined) => {
    if (!c || sending) return;
    setSending(true);
    setErr(null);
    try {
      await api.sessionSendPassword(props.sessionId, c.provider_id, c.credential_ref);
      props.onClose();
    } catch (e) {
      setErr(errorMessage(e));
      setSending(false);
    }
  };
  const onKey = (e: React.KeyboardEvent) => {
    if (!list?.length) return;
    if (e.key === "ArrowDown") setSel((s) => Math.min(list.length - 1, s + 1));
    else if (e.key === "ArrowUp") setSel((s) => Math.max(0, s - 1));
    else if (e.key === "Enter") send(list[sel]);
    else return;
    e.preventDefault();
  };
  return (
    <Modal title="Send a password to the terminal prompt" onClose={props.onClose}>
      {list &&
        (promptLine ? (
          <p className="small">
            Prompt: <code className="mono">{promptLine}</code>
          </p>
        ) : (
          <p className="warn-text small">No password prompt is shown in the terminal right now: nothing would be sent.</p>
        ))}
      <div className="pw-chooser" tabIndex={0} autoFocus ref={(el) => el?.focus()} onKeyDown={onKey}>
        {!list && !err && <p className="muted">Looking for entries for this host…</p>}
        {list && !list.length && <p className="muted">No entry found for this host in the allowed password managers.</p>}
        {list?.map((c, i) => (
          <div
            key={`${c.provider_id}:${c.credential_ref}`}
            className={`pw-row${i === sel ? " selected" : ""}`}
            onClick={() => setSel(i)}
            onDoubleClick={() => send(c)}
          >
            <b>{c.title}</b>
            {c.username && <span className="muted"> · {c.username}</span>}
            {c.used_for_login && <span className="badge">login</span>}
          </div>
        ))}
      </div>
      {err && <div className="error small">{err}</div>}
      <p className="muted small">
        The password is typed only if the last terminal line is a password prompt (e.g. "[sudo] password for…:", "Password:"). Enter sends,
        Esc cancels.
      </p>
      <div className="actions">
        <button className="primary" disabled={!list?.length || sending} onClick={() => send(list?.[sel])}>
          {sending ? "Sending…" : "Send password"}
        </button>
        <button onClick={props.onClose}>Cancel</button>
      </div>
    </Modal>
  );
}

/** Ctrl+Shift+F: find in the scrollback. Enter = next, Shift+Enter = previous, Esc closes. */
function SearchBar(props: { search: SearchAddon; onClose: () => void }) {
  const [q, setQ] = useState("");
  const [found, setFound] = useState<boolean | null>(null);
  const opts = { caseSensitive: false, decorations: { matchOverviewRuler: "#888", activeMatchColorOverviewRuler: "#f80", activeMatchBackground: "#f8a000" } };
  const find = (back = false, text = q) => {
    if (!text) return setFound(null);
    setFound(back ? props.search.findPrevious(text, opts) : props.search.findNext(text, { ...opts, incremental: true }));
  };
  return (
    <div className="term-search" onKeyDown={(e) => e.stopPropagation()}>
      <input
        autoFocus
        placeholder="Find in terminal"
        value={q}
        spellCheck={false}
        className={found === false ? "not-found" : ""}
        onChange={(e) => {
          setQ(e.target.value);
          find(false, e.target.value);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") find(e.shiftKey);
          else if (e.key === "Escape") props.onClose();
        }}
      />
      <button className="icon" title="Previous (Shift+Enter)" onClick={() => find(true)}>
        ↑
      </button>
      <button className="icon" title="Next (Enter)" onClick={() => find(false)}>
        ↓
      </button>
      <button className="icon" title="Close (Esc)" onClick={props.onClose}>
        ×
      </button>
    </div>
  );
}
