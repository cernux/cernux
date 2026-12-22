import "@xterm/xterm/css/xterm.css";
import { memo, useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon, type ISearchOptions } from "@xterm/addon-search";
import { WebglAddon } from "@xterm/addon-webgl";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { api, errorMessage } from "../api";
import type { AiUi, PasswordCandidate, SudoUi } from "../types";
import { AiBar } from "./Ai";
import { Modal } from "./ui";
import { RETRY_MS } from "../hostWait";
import { getGpuTerminal, getOsc52, getTermFontSize, setOsc52, terminalTheme, termFontFamily } from "../prefs";
import { serverWidths } from "../termWidth";
import { clipboardPreview, countChars, decodeOsc52, isTerminalReport, PASTE_END, PASTE_START, pasteLines, sanitizePaste, splitInput } from "../logic";

const IS_MAC = navigator.platform.toUpperCase().includes("MAC");
/** An OSC 52 copy is only considered this long after you clicked or typed in the terminal. */
const OSC52_WINDOW_MS = 3000;
/** Flow control: processed output is acknowledged in batches (this many bytes, or after a pause). */
const ACK_BATCH = 64 * 1024;
const ACK_DELAY_MS = 50;
const ACK_MAX = 0xffff_ffff;
/** The server's terminal size is sent once the size has stopped changing for this long. */
const RESIZE_DELAY_MS = 100;
/** Between the two sizes that make a full-screen program draw again: both must be seen. */
const REDRAW_PAUSE_MS = 80;
/** Selection changes this soon after a mouse button was released were made with the mouse. */
const MOUSE_SELECT_MS = 500;
/** Reason given by the backend to the view a session was taken from (it lives on elsewhere). */
const MOVED = "Moved to another window.";

type OscAsk = { text: string; preview: ReturnType<typeof clipboardPreview>; ignored: number };

/**
 * Terminal view attached to a backend-owned session.
 * Security: links (OSC 8) are never opened, no web-links addon. Clipboard access only on user
 * actions: selecting text with the mouse copies it (Shift+drag, or Option+drag on macOS, selects
 * even when a program such as vim, mc or tmux uses the mouse; matches selected by the
 * search are not copied); right-click or Ctrl+Shift+V pastes (bracketed paste when the shell
 * supports it; large pastes are sent in pieces); Ctrl+Shift+C copies. Every paste (also the
 * browser engine's own, e.g. middle click) has its control characters removed first
 * (sanitizePaste), so clipboard text can never run hidden commands.
 * OSC 52 (a program on the server asks to copy text, e.g. tmux, mc,
 * vim): never reads the clipboard; a copy is only considered right after you clicked or typed in
 * this terminal, and needs your permission (once, or always on this computer: D26). The preview
 * shows invisible and direction-changing characters; while one request waits, later ones are
 * ignored (the text behind "Copy" never changes).
 * The scrollback replayed on attach is shown without sending anything to the server (xterm.js
 * answers queries found in it, e.g. cursor position or colours: those answers are dropped).
 * Live output is acknowledged once shown (flow control: the backend pauses reading a session
 * whose output piles up unprocessed).
 * Ctrl+Shift+F: search the scrollback (local only). Ctrl+PageUp/PageDown switch tabs where the
 * window has tabs (`tabKeys`); elsewhere they go to the program.
 * Ctrl+Shift+P: choose a password-manager entry and type its password into the password prompt
 * shown in the terminal (sudo, su...). The backend refuses when no password prompt is shown.
 */
type Props = {
  sessionId: string;
  visible: boolean;
  /** Opened by itself (connected again): the keyboard stays in the field or dialog in use. */
  keepKeyboard?: boolean;
  /** The session ended (`lost`: see TermEvent "closed"; the window may then connect again by
   * itself, D50). */
  onClosed?: (reason: string, lost: boolean) => void;
  onLocked?: () => void;
  /** The tab can connect again: Enter in the ended terminal (stable callback). */
  onReconnect?: (sessionId: string) => void;
  /** The ended terminal tries to connect again by itself (D50): a line says so. */
  waiting?: boolean;
  /** This window switches tabs with Ctrl+PageUp/PageDown right now (keys not sent to the server). */
  tabKeys?: () => boolean;
  /** Input could not be sent (shown as an error; a note in the terminal otherwise). */
  onError?: (message: string) => void;
  /** An AI assistant waits for an approval in its own tab (D43): a notice with a button to show
   * it (`sessionId`: that tab). */
  aiWaiting?: { name: string; sessionId: string; show: () => void };
};

/** Re-rendered only when what it shows changes (not on every render of the window: a splitter
 * drag or a notice). The callbacks are read through a ref, so a new closure doing the same
 * thing does not count. */
const same = (a: Props, b: Props) =>
  a.sessionId === b.sessionId &&
  a.visible === b.visible &&
  a.tabKeys === b.tabKeys &&
  a.onError === b.onError &&
  a.onReconnect === b.onReconnect &&
  a.waiting === b.waiting &&
  a.aiWaiting?.name === b.aiWaiting?.name &&
  a.aiWaiting?.sessionId === b.aiWaiting?.sessionId;

export default memo(TerminalView, same);

function TerminalView(props: Props) {
  const host = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<(() => void) | null>(null);
  const [pwOpen, setPwOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  // Read by the select-to-copy handler: selections made while the search bar is open are the
  // search's, never copied.
  const searchOpenRef = useRef(false);
  searchOpenRef.current = searchOpen;
  const searchRef = useRef<SearchAddon | null>(null);
  const [oscAsk, setOscAsk] = useState<OscAsk | null>(null);
  const [pasteAsk, setPasteAsk] = useState<{ text: string; lines: number; preview: ReturnType<typeof clipboardPreview> } | null>(null);
  const [sudoUi, setSudoUi] = useState<SudoUi | null>(null);
  const [sudoErr, setSudoErr] = useState<string | null>(null);
  const [aiUi, setAiUi] = useState<AiUi | null>(null);
  const oscPending = useRef(false);
  const [note, setNote] = useState<string | null>(null);
  const noteTimer = useRef<number | undefined>(undefined);
  const showNote = (text: string) => {
    setNote(text);
    window.clearTimeout(noteTimer.current);
    noteTimer.current = window.setTimeout(() => setNote(null), 2500);
  };
  /** Every copy from here says so: selecting is enough to copy, which is easy to miss. */
  const copy = (text: string, who = "Copied") => {
    const n = countChars(text);
    writeText(text)
      .then(() => showNote(`${who} ${n} character${n === 1 ? "" : "s"} to the clipboard`))
      .catch((e) => showNote(`Not copied: ${errorMessage(e)}`));
  };
  const visibleRef = useRef(props.visible);
  visibleRef.current = props.visible;
  // Latest callbacks, for the handlers installed once per session.
  const cbs = useRef(props);
  cbs.current = props;
  // The session ended (input is no longer sent; Enter connects again).
  const endedRef = useRef(false);

  useEffect(() => {
    const sid = props.sessionId;
    // Set when this view is gone (unmounted, or StrictMode's second mount replaced it): its
    // channel's late events are ignored (its "moved to another window" is not a close).
    let disposed = false;
    // The session ended, or now shows in another window: input is no longer sent from here.
    let ended = false;
    const term = new Terminal({
      cursorBlink: true,
      scrollback: 5000,
      // The terminal code loads after the font (LazyTerminal); a font change loads it first too.
      fontFamily: termFontFamily(),
      fontSize: getTermFontSize(),
      // Only gates APIs used by this code (search highlights are decorations); nothing a server
      // can reach.
      allowProposedApi: true,
      linkHandler: { activate: () => {} },
      rightClickSelectsWord: false,
      macOptionClickForcesSelection: true,
      // Thin scrollbar (xterm.js sizes it from the overview ruler; it also shows search matches).
      overviewRuler: { width: 8 },
      minimumContrastRatio: 4.5,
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
    serverWidths(term);
    const onFont = () => {
      term.options.fontFamily = termFontFamily();
      term.options.fontSize = getTermFontSize();
      fitNow();
    };
    window.addEventListener("ui-term-font", onFont);
    term.open(hostEl);
    // Drawn by the graphics card when possible; the plain renderer stays when WebGL is off, not
    // available, or its context is lost (the GPU reset).
    hostEl.dataset.renderer = "dom";
    if (getGpuTerminal()) {
      try {
        const gl = new WebglAddon();
        gl.onContextLoss(() => {
          gl.dispose();
          hostEl.dataset.renderer = "dom";
        });
        term.loadAddon(gl);
        hostEl.dataset.renderer = "webgl";
      } catch {
        /* the plain renderer */
      }
    }
    // The lines on screen as text and the font in use, whatever the renderer (read by the
    // end-to-end tests).
    const probe = hostEl as HTMLElement & { cernuxLines?: () => string[]; cernuxFont?: () => [string, string] };
    probe.cernuxLines = () => {
      const b = term.buffer.active;
      const out: string[] = [];
      for (let i = b.viewportY; i < b.viewportY + term.rows; i++) out.push(b.getLine(i)?.translateToString(true) ?? "");
      return out;
    };
    probe.cernuxFont = () => [`${term.options.fontSize}px`, term.options.fontFamily ?? ""];
    termRef.current = term;

    let lastError = { text: "", at: 0 };
    const reportError = (text: string) => {
      const now = Date.now();
      if (disposed || (text === lastError.text && now - lastError.at < 5000)) return;
      lastError = { text, at: now };
      if (cbs.current.onError) cbs.current.onError(text);
      else showNote(text);
    };

    // Last click / key in this terminal (OSC 52 copies are only considered right after one).
    let lastInput = 0;
    const markInput = () => {
      lastInput = Date.now();
    };
    hostEl.addEventListener("mouseup", markInput, true);
    hostEl.addEventListener("keydown", markInput, true);

    // Replayed scrollback being processed (> 0): xterm.js's own answers are not sent.
    let replaying = 0;

    const osc52 = term.parser.registerOscHandler(52, (data) => {
      // Ignored (never shown): replayed history, copies not right after you used this (visible,
      // focused) terminal — checked before decoding anything —, clipboard reads, invalid data.
      if (replaying || Date.now() - lastInput > OSC52_WINDOW_MS || !visibleRef.current || !document.hasFocus()) return true;
      if (oscPending.current) {
        // One request waits for an answer: it stays as shown, later ones are dropped (counted).
        if (data.slice(data.indexOf(";") + 1).trim() !== "?") setOscAsk((cur) => cur && { ...cur, ignored: cur.ignored + 1 });
        return true;
      }
      const text = decodeOsc52(data);
      if (text === null) return true;
      if (getOsc52()) {
        copy(text, "Server copied");
      } else {
        oscPending.current = true;
        setOscAsk({ text, preview: clipboardPreview(text), ignored: 0 });
      }
      return true;
    });

    // Every paste. Several lines for a shell that would run each one at once (no bracketed paste)
    // are asked about first (true: the question is shown); editors take them as they come.
    const paste = (txt: string | null | undefined): boolean => {
      const clean = sanitizePaste(txt ?? "");
      if (!clean || ended || disposed) return false;
      const lines = term.buffer.active.type === "alternate" ? 0 : pasteLines(clean, term.modes.bracketedPasteMode);
      if (lines) setPasteAsk({ text: clean, lines, preview: clipboardPreview(clean) });
      else term.paste(clean);
      return lines > 0;
    };

    term.attachCustomKeyEventHandler((e) => {
      // Ctrl +/-/0 scale the app (handled by the window listener): never sent to the server.
      if ((e.ctrlKey || e.metaKey) && !e.altKey && ["+", "=", "-", "0"].includes(e.key)) return false;
      // Ctrl+PageUp/PageDown switch tabs where the window does (the main window, several tabs);
      // otherwise they reach the program (vim, tmux...).
      if (e.ctrlKey && !e.shiftKey && !e.altKey && (e.key === "PageUp" || e.key === "PageDown") && cbs.current.tabKeys?.()) return false;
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
      // The engine's own copy and paste must not act too (a paste would come twice).
      if (e.code === "KeyC") {
        e.preventDefault();
        const sel = term.getSelection();
        if (sel) copy(sel);
        return false;
      }
      if (e.code === "KeyV") {
        e.preventDefault();
        readText().then(paste).catch(() => {});
        return false;
      }
      return true;
    });

    // Select to copy (PuTTY-style), only for selections made with the mouse here: the search
    // selects each match it finds (also later, when new output arrives).
    let mouseDown = false;
    let mouseUpAt = 0;
    // A key after the click means the user moved on: a selection that follows is not the mouse's.
    const onKeyDown = () => {
      mouseUpAt = 0;
    };
    hostEl.addEventListener("keydown", onKeyDown, true);
    const onMouseDown = (e: MouseEvent) => {
      if (e.button === 0) mouseDown = true;
    };
    const onMouseUp = (e: MouseEvent) => {
      if (e.button !== 0 || !mouseDown) return;
      mouseDown = false;
      mouseUpAt = Date.now();
    };
    hostEl.addEventListener("mousedown", onMouseDown, true);
    window.addEventListener("mouseup", onMouseUp, true);
    let copyTimer: number | undefined;
    const onSel = term.onSelectionChange(() => {
      window.clearTimeout(copyTimer);
      if (searchOpenRef.current || (!mouseDown && Date.now() - mouseUpAt > MOUSE_SELECT_MS)) return;
      copyTimer = window.setTimeout(() => {
        if (searchOpenRef.current) return;
        const sel = term.getSelection();
        if (sel) copy(sel);
      }, 150);
    });
    // Right-click pastes.
    const onContext = (e: MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      readText()
        .then((txt) => {
          if (!paste(txt)) term.focus();
        })
        .catch(() => {});
    };
    hostEl.addEventListener("contextmenu", onContext);
    // The browser engine's own paste (Shift+Insert, middle click, edit menu): same cleaning,
    // handled here before xterm.js sees it.
    const onPaste = (e: ClipboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      paste(e.clipboardData?.getData("text/plain"));
    };
    hostEl.addEventListener("paste", onPaste, true);

    // ---- input to the server. Large input (a paste) goes in pieces, one after the other; input
    // typed meanwhile waits for it.
    let sending: Promise<void> | null = null;
    const sendFailed = (e: unknown) => reportError(`Not sent to the server: ${errorMessage(e)}`);
    const send = (d: string) => {
      if (ended && !disposed && d === "\r" && cbs.current.onReconnect) {
        cbs.current.onReconnect(sid);
        return;
      }
      if (disposed || ended) return;
      // While old output is replayed, only the terminal's answers to queries in it are dropped
      // (the user's keys still go).
      if (replaying && isTerminalReport(d)) return;
      const parts = splitInput(d);
      if (parts.length === 1 && !sending) {
        // Kept in order: keys typed before this send ends wait for it.
        const job = api.sessionInput(sid, d).catch(sendFailed);
        sending = job;
        void job.then(() => {
          if (sending === job) sending = null;
        });
        return;
      }
      const bracketed = parts[0].startsWith(PASTE_START) && parts[parts.length - 1].endsWith(PASTE_END);
      const job = (sending ?? Promise.resolve()).then(async () => {
        let sent = 0;
        try {
          for (const p of parts) {
            if (disposed) return;
            await api.sessionInput(sid, p);
            sent++;
          }
        } catch (e) {
          // A paste stopped half way: end it for the shell (best effort).
          if (bracketed && sent > 0) api.sessionInput(sid, PASTE_END).catch(() => {});
          sendFailed(e);
        }
      });
      sending = job;
      void job.then(() => {
        if (sending === job) sending = null;
      });
    };
    const onData = term.onData(send);

    // ---- size: fitted once per frame; the server is told when the size stops changing (also when
    // the first size is the one a new terminal has, which is no change here).
    let resizeTimer: number | undefined;
    let sentSize = "";
    // A full-screen program must draw everything again: it does when its size changes.
    let redraw = false;
    const sendSize = async () => {
      if (disposed || ended || (!redraw && `${term.cols}x${term.rows}` === sentSize)) return;
      try {
        if (redraw) {
          redraw = false;
          sentSize = "";
          await api.sessionResize(sid, term.cols, term.rows > 2 ? term.rows - 1 : term.rows + 1);
          await new Promise((r) => window.setTimeout(r, REDRAW_PAUSE_MS));
          if (disposed) return;
        }
        const { cols, rows } = term;
        sentSize = `${cols}x${rows}`;
        await api.sessionResize(sid, cols, rows);
      } catch {
        // Not applied (the server's channel was busy): sent again with the next size change.
        sentSize = "";
      }
    };
    const sizeSoon = () => {
      window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(() => void sendSize(), RESIZE_DELAY_MS);
    };
    let fitted = false;
    function fitNow() {
      if (disposed || hostEl.offsetParent === null) return;
      try {
        fit.fit();
      } catch {
        return; // not visible
      }
      fitted = true;
      if (redraw || `${term.cols}x${term.rows}` !== sentSize) sizeSoon();
    }
    fitRef.current = fitNow;
    const onResize = term.onResize(sizeSoon);
    let fitFrame = 0;
    const ro = new ResizeObserver(() => {
      if (fitFrame) return;
      fitFrame = requestAnimationFrame(() => {
        fitFrame = 0;
        fitNow();
      });
    });
    ro.observe(hostEl);
    // Old output is drawn at the size it will be shown.
    fitNow();

    // ---- flow control: acknowledge processed output in batches. Each attach (a new view) starts
    // from zero on both sides.
    let ackPending = 0;
    let ackTimer: number | undefined;
    const flushAck = () => {
      window.clearTimeout(ackTimer);
      ackTimer = undefined;
      if (disposed || ackPending <= 0) return;
      const bytes = Math.min(ackPending, ACK_MAX);
      ackPending -= bytes;
      api.sessionAck(sid, bytes).catch(() => {});
      if (ackPending > 0) ackTimer = window.setTimeout(flushAck, 0);
    };
    const ack = (n: number) => {
      if (disposed || !(n > 0)) return;
      ackPending += Math.floor(n);
      if (ackPending >= ACK_BATCH) flushAck();
      else if (ackTimer === undefined) ackTimer = window.setTimeout(flushAck, ACK_DELAY_MS);
    };

    api
      .sessionAttach(sid, (ev) => {
        if (disposed || (ended && ev.type !== "locked")) return;
        switch (ev.type) {
          case "resync":
          case "replay": {
            // Terminal queries in it are not answered (they were when they happened). A resync
            // resets in the output stream (after what is already queued, never before it).
            replaying++;
            const drawnToFit = fitted;
            term.write((ev.type === "resync" ? "\x1bc" : "") + ev.data, () => {
              replaying--;
              // Incomplete, or drawn at another size while this tab was hidden.
              if (disposed || !(ev.redraw || (!drawnToFit && term.buffer.active.type === "alternate"))) return;
              redraw = true;
              if (fitted) sizeSoon();
            });
            break;
          }
          case "data": {
            const n = ev.n;
            term.write(ev.data, typeof n === "number" ? () => ack(n) : undefined);
            break;
          }
          case "closed":
            ended = true;
            setAiUi(null);
            // Taken by another window (detached / re-attached): not a disconnect.
            if (ev.reason === MOVED) break;
            endedRef.current = true;
            setSudoUi(null);
            term.write(`\r\n\x1b[2m[${ev.reason}]${cbs.current.onReconnect ? " Press Enter to connect again." : ""}\x1b[0m\r\n`);
            cbs.current.onClosed?.(ev.reason, !!ev.lost);
            break;
          case "locked":
            cbs.current.onLocked?.();
            break;
          case "sudo":
            setSudoUi(ev.ui);
            setSudoErr(null);
            // The password is typed here: take the focus if nothing has it (e.g. the tab menu
            // that started it is gone); never from a field the user is typing in.
            if (ev.ui && host.current?.style.display !== "none" && (!document.activeElement || document.activeElement === document.body))
              term.focus();
            break;
          case "ai":
            setAiUi(ev.ui);
            break;
        }
      })
      .catch((e) => {
        if (!disposed) term.write(`\r\n[cannot attach: ${errorMessage(e)}]\r\n`);
      });

    return () => {
      disposed = true;
      ro.disconnect();
      cancelAnimationFrame(fitFrame);
      window.clearTimeout(resizeTimer);
      window.clearTimeout(ackTimer);
      osc52.dispose();
      hostEl.removeEventListener("mouseup", markInput, true);
      hostEl.removeEventListener("keydown", markInput, true);
      hostEl.removeEventListener("mousedown", onMouseDown, true);
      hostEl.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("mouseup", onMouseUp, true);
      window.clearTimeout(noteTimer.current);
      window.removeEventListener("ui-theme", onTheme);
      window.removeEventListener("ui-term-font", onFont);
      window.clearTimeout(copyTimer);
      onSel.dispose();
      hostEl.removeEventListener("contextmenu", onContext);
      hostEl.removeEventListener("paste", onPaste, true);
      onData.dispose();
      onResize.dispose();
      if (searchRef.current === search) searchRef.current = null;
      if (termRef.current === term) termRef.current = null;
      if (fitRef.current === fitNow) fitRef.current = null;
      term.dispose();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.sessionId]);

  const opened = useRef(false);
  useEffect(() => {
    if (props.visible) {
      const first = !opened.current;
      requestAnimationFrame(() => {
        opened.current = true;
        fitRef.current?.();
        const at = document.activeElement;
        if (first && props.keepKeyboard && at && at !== document.body && !at.closest(".xterm")) return;
        termRef.current?.focus();
      });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.visible]);

  // Below the line saying how it ended: it tries to connect again by itself (D50), or no longer
  // does (the login did not go through).
  const wasWaiting = useRef(false);
  useEffect(() => {
    const now = !!props.waiting;
    if (now !== wasWaiting.current && endedRef.current)
      termRef.current?.write(`\x1b[2m[${now ? `Trying to connect every ${RETRY_MS / 1000} s.` : "Stopped trying to connect."}]\x1b[0m\r\n`);
    wasWaiting.current = now;
  }, [props.waiting]);

  const answerSudo = (remember: boolean) => {
    api
      .sessionSudoAnswer(props.sessionId, remember)
      .then(() => setSudoUi(null))
      .catch((e) => setSudoErr(errorMessage(e)));
    termRef.current?.focus();
  };

  const closeOsc = (go: boolean, always = false) => {
    if (oscAsk && go) {
      if (always) setOsc52(true);
      copy(oscAsk.text);
    }
    oscPending.current = false;
    setOscAsk(null);
    termRef.current?.focus();
  };

  const closePaste = (go: boolean) => {
    if (go && pasteAsk) termRef.current?.paste(pasteAsk.text);
    setPasteAsk(null);
    termRef.current?.focus();
  };

  return (
    <>
      <div className="term-host" ref={host} style={{ display: props.visible ? "block" : "none" }} />
      {pasteAsk !== null && props.visible && (
        <Modal title={`Paste ${pasteAsk.lines} lines?`} onClose={() => closePaste(false)}>
          <p>This shell runs each line as soon as it is pasted.</p>
          <pre className="osc-preview">
            {pasteAsk.preview.text}
            {pasteAsk.preview.truncated && <span className="osc-more">… {pasteAsk.preview.chars - 400} more not shown</span>}
          </pre>
          <div className="actions">
            <button autoFocus onClick={() => closePaste(false)}>
              Cancel
            </button>
            <button className="primary" onClick={() => closePaste(true)}>
              Paste
            </button>
          </div>
        </Modal>
      )}
      {oscAsk !== null && props.visible && (
        <div className="osc-ask" role="alertdialog" aria-label="Copy requested by the server">
          <span>
            The server wants to copy <b>{oscAsk.preview.chars}</b> characters to your clipboard:
          </span>
          <pre className="osc-preview">
            {oscAsk.preview.text}
            {oscAsk.preview.truncated && <span className="osc-more">… {oscAsk.preview.chars - 400} more not shown</span>}
          </pre>
          {oscAsk.preview.hidden > 0 && (
            <span className="warn-text small">
              Contains {oscAsk.preview.hidden} invisible or direction-changing character{oscAsk.preview.hidden > 1 ? "s" : ""}, shown as ⟨U+…⟩.
            </span>
          )}
          {oscAsk.ignored > 0 && (
            <span className="muted small">
              {oscAsk.ignored} later copy request{oscAsk.ignored > 1 ? "s" : ""} ignored.
            </span>
          )}
          <button className="primary" onClick={() => closeOsc(true)}>
            Copy
          </button>
          <button
            title="For all servers, still only right after you use their terminal. Change in Settings › General."
            onClick={() => closeOsc(true, true)}
          >
            Always allow
          </button>
          <button className="icon" title="Ignore" aria-label="Ignore" onClick={() => closeOsc(false)}>
            ×
          </button>
          <span className="muted small">
            From a server program (OSC 52). Hold {IS_MAC ? "Option" : "Shift"} while selecting to copy locally.
          </span>
        </div>
      )}
      {sudoUi && props.visible && !oscAsk && (
        <div className="osc-ask sudo-bar" role="status" aria-label="Become root">
          {sudoUi.type === "needs_password" ? (
            <>
              <span>
                <b>{sudoUi.command}</b> asks for {sudoUi.for_user ? <b>{sudoUi.for_user}</b> : "a"}
                {sudoUi.for_user ? "'s" : ""} password: type it, or
              </span>
              <button className="primary" onClick={() => setPwOpen(true)}>
                Choose an entry…
              </button>
              <button className="icon" title="Close" aria-label="Close" onClick={() => answerSudo(false)}>
                ×
              </button>
            </>
          ) : (
            <>
              <span>
                Root shell opened with <b>{sudoUi.title}</b>. Always use it for {sudoUi.command} on this host?
              </span>
              <button className="primary" onClick={() => answerSudo(true)}>
                Use it
              </button>
              <button onClick={() => answerSudo(false)}>No</button>
            </>
          )}
          {sudoErr && <span className="error small">{sudoErr}</span>}
        </div>
      )}
      {aiUi && props.visible && <AiBar key={aiUi.id} ui={aiUi} sessionId={props.sessionId} />}
      {!aiUi && props.aiWaiting && props.visible && (
        <div className="osc-ask ai-bar ai-notice" role="status">
          <span>{props.aiWaiting.name} is waiting for approval in its own tab.</span>
          <button tabIndex={-1} onMouseDown={(e) => e.preventDefault()} onClick={props.aiWaiting.show}>
            Show it
          </button>
        </div>
      )}
      {note && props.visible && <div className="term-note" role="status">{note}</div>}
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
    <Modal title="Send password to the prompt" onClose={props.onClose}>
      {list &&
        (promptLine ? (
          <p className="small">
            Prompt: <code className="mono">{promptLine}</code>
          </p>
        ) : (
          <p className="warn-text small">No password prompt in the terminal: nothing would be sent.</p>
        ))}
      <div className="pw-chooser" tabIndex={0} autoFocus ref={(el) => el?.focus()} onKeyDown={onKey}>
        {!list && !err && <p className="muted">Looking for entries…</p>}
        {list && !list.length && <p className="muted">No entry found for this host.</p>}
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
      <p className="muted small">Typed only if the last terminal line is a password prompt.</p>
      <div className="actions">
        <button className="primary" disabled={!list?.length || sending} onClick={() => send(list?.[sel])}>
          {sending ? "Sending…" : "Send password"}
        </button>
        <button onClick={props.onClose}>Cancel</button>
      </div>
    </Modal>
  );
}

/** Search options: every match highlighted, the current one in orange (also in the scrollbar). */
const SEARCH_OPTS: ISearchOptions = {
  caseSensitive: false,
  decorations: { matchOverviewRuler: "#888888", activeMatchColorOverviewRuler: "#ff8800", activeMatchBackground: "#f8a000" },
};

/** Ctrl+Shift+F: find in the scrollback. Enter = next, Shift+Enter = previous, Esc closes. */
function SearchBar(props: { search: SearchAddon; onClose: () => void }) {
  const [q, setQ] = useState("");
  const [found, setFound] = useState<boolean | null>(null);
  const [results, setResults] = useState<{ index: number; count: number } | null>(null);
  useEffect(() => {
    const sub = props.search.onDidChangeResults((r) => setResults({ index: r.resultIndex, count: r.resultCount }));
    return () => sub.dispose();
  }, [props.search]);
  const find = (back = false, text = q) => {
    if (!text) {
      props.search.clearDecorations();
      setResults(null);
      return setFound(null);
    }
    setFound(back ? props.search.findPrevious(text, SEARCH_OPTS) : props.search.findNext(text, { ...SEARCH_OPTS, incremental: true }));
  };
  const count =
    !q || found === null
      ? ""
      : !found
        ? "No match"
        : !results || results.count <= 0
          ? ""
          : results.index >= 0
            ? `${results.index + 1} of ${results.count}`
            : `${results.count} match${results.count > 1 ? "es" : ""}`;
  return (
    <div className="term-search" onKeyDown={(e) => e.stopPropagation()} data-found={found === null ? undefined : String(found)}>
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
      <span className="term-search-count" aria-live="polite">
        {count}
      </span>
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
