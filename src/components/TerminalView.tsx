import { useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { api, errorMessage } from "../api";
import type { PasswordCandidate } from "../types";
import { Modal } from "./ui";
import { getOsc52, getTermFontSize, setOsc52, terminalTheme, termFontFamily } from "../prefs";
import { decodeOsc52, sanitizePaste } from "../logic";

const IS_MAC = navigator.platform.toUpperCase().includes("MAC");
/** An OSC 52 copy is only considered this long after you clicked or typed in the terminal. */
const OSC52_WINDOW_MS = 3000;

/**
 * Terminal view attached to a backend-owned session.
 * Security: links (OSC 8) are never opened, no web-links addon. Clipboard access only on user
 * actions: selecting text copies it (Shift+drag, or Option+drag on macOS, selects even when a
 * program such as Claude Code, vim or tmux uses the mouse); right-click or Ctrl+Shift+V pastes
 * (bracketed paste when the shell supports it); Ctrl+Shift+C copies. Every paste (also the
 * browser engine's own, e.g. middle click) has its control characters removed first
 * (sanitizePaste), so clipboard text can never run hidden commands.
 * OSC 52 (a program on the server asks to copy text, e.g. Claude Code's own selection, tmux,
 * vim): never reads the clipboard; a copy is only considered right after you clicked or typed in
 * this terminal, and needs your permission (once, or always on this computer: D26).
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
  const [oscAsk, setOscAsk] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const visibleRef = useRef(props.visible);
  visibleRef.current = props.visible;

  useEffect(() => {
    const term = new Terminal({
      cursorBlink: true,
      scrollback: 5000,
      // Loaded before the first window renders (main.tsx) and before a change is applied.
      fontFamily: termFontFamily(),
      fontSize: getTermFontSize(),
      allowProposedApi: false,
      linkHandler: { activate: () => {} },
      rightClickSelectsWord: false,
      macOptionClickForcesSelection: true,
      // Thin scrollbar (xterm.js sizes it from the overview ruler; it also shows search matches).
      overviewRuler: { width: 8 },
      theme: terminalTheme(),
    });
    const hostEl = host.current!;
    hostEl.style.background = terminalTheme().background ?? "";
    const onTheme = () => {
      term.options.theme = terminalTheme();
      hostEl.style.background = terminalTheme().background ?? "";
    };
    window.addEventListener("ui-theme", onTheme);
    const fit = new FitAddon();
    term.loadAddon(fit);
    const search = new SearchAddon();
    term.loadAddon(search);
    searchRef.current = search;
    const onFont = () => {
      term.options.fontFamily = termFontFamily();
      term.options.fontSize = getTermFontSize();
      try {
        fit.fit();
      } catch {
        /* not visible */
      }
    };
    window.addEventListener("ui-term-font", onFont);
    term.open(hostEl);
    termRef.current = term;
    fitRef.current = fit;

    // Last click / key in this terminal (OSC 52 copies are only considered right after one).
    let lastInput = 0;
    const markInput = () => {
      lastInput = Date.now();
    };
    hostEl.addEventListener("mouseup", markInput, true);
    hostEl.addEventListener("keydown", markInput, true);
    let noteTimer: number | undefined;
    const showNote = (text: string) => {
      setNote(text);
      window.clearTimeout(noteTimer);
      noteTimer = window.setTimeout(() => setNote(null), 2500);
    };
    const osc52 = term.parser.registerOscHandler(52, (data) => {
      const text = decodeOsc52(data);
      // Ignored (never shown): clipboard reads, invalid data, and copies not right after you
      // used this (visible, focused) terminal.
      if (text === null || Date.now() - lastInput > OSC52_WINDOW_MS || !visibleRef.current || !document.hasFocus()) return true;
      if (getOsc52()) {
        writeText(text)
          .then(() => showNote(`Copied ${[...text].length} characters (requested by the server)`))
          .catch(() => {});
      } else {
        setOscAsk(text);
      }
      return true;
    });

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
          .then((txt) => txt && term.paste(sanitizePaste(txt)))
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
          if (txt) term.paste(sanitizePaste(txt));
          term.focus();
        })
        .catch(() => {});
    };
    hostEl.addEventListener("contextmenu", onContext);
    // The browser engine's own paste (Shift+Insert, middle click, edit menu): same cleaning,
    // handled here before xterm.js sees it.
    const onPaste = (e: ClipboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const txt = e.clipboardData?.getData("text/plain");
      if (txt) term.paste(sanitizePaste(txt));
    };
    hostEl.addEventListener("paste", onPaste, true);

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
    ro.observe(hostEl);
    return () => {
      ro.disconnect();
      osc52.dispose();
      hostEl.removeEventListener("mouseup", markInput, true);
      hostEl.removeEventListener("keydown", markInput, true);
      window.clearTimeout(noteTimer);
      window.removeEventListener("ui-theme", onTheme);
      window.removeEventListener("ui-term-font", onFont);
      window.clearTimeout(copyTimer);
      onSel.dispose();
      hostEl.removeEventListener("contextmenu", onContext);
      hostEl.removeEventListener("paste", onPaste, true);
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
      <div className="term-host" ref={host} style={{ display: props.visible ? "block" : "none" }} />
      {oscAsk !== null && props.visible && (
        <div className="osc-ask" role="alertdialog" aria-label="Copy requested by the server">
          <span>
            The server wants to copy <b>{[...oscAsk].length}</b> characters to your clipboard:
          </span>
          <pre className="osc-preview">{[...oscAsk].length > 400 ? [...oscAsk].slice(0, 400).join("") + "…" : oscAsk}</pre>
          <button
            className="primary"
            onClick={() => {
              writeText(oscAsk).catch(() => {});
              setOscAsk(null);
              termRef.current?.focus();
            }}
          >
            Copy
          </button>
          <button
            title="Programs on any server may copy right after you click or type in their terminal (Settings > General)"
            onClick={() => {
              setOsc52(true);
              writeText(oscAsk).catch(() => {});
              setOscAsk(null);
              termRef.current?.focus();
            }}
          >
            Always allow
          </button>
          <button className="icon" title="Ignore" aria-label="Ignore" onClick={() => (setOscAsk(null), termRef.current?.focus())}>
            ×
          </button>
          <span className="muted small">
            Sent by a program on the server (OSC 52, e.g. Claude Code, tmux, vim). Or hold {IS_MAC ? "Option" : "Shift"} while selecting
            to use this terminal's own selection.
          </span>
        </div>
      )}
      {note && props.visible && <div className="term-note">{note}</div>}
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
