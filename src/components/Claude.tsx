// Claude in the interface (D43): the tab buttons (state, Stop, Revoke), the consent and approval
// bars above a terminal, and the host / connection settings. The bars never take the keyboard
// focus (the terminal keeps it) and ignore clicks during their first moments.
import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, errorMessage } from "../api";
import type { ClaudeAccess, ClaudeConfig, ClaudeTabAccess, ClaudeTabStatus, ClaudeUi } from "../types";

/** Clicks on a new bar are ignored this long (a click meant for something else). */
export const CLAUDE_BAR_DELAY_MS = 1500;

/** Claude's state of the tabs this window may see (refreshed when it changes). */
export function useClaudeStatus(): Record<string, ClaudeTabStatus> {
  const [m, setM] = useState<Record<string, ClaudeTabStatus>>({});
  useEffect(() => {
    let alive = true;
    const load = () =>
      api
        .claudeStatus()
        .then((l) => alive && setM(Object.fromEntries(l.map((x) => [x.session_id, x]))))
        .catch(() => {});
    load();
    const un = listen("claude-state", load);
    return () => {
      alive = false;
      un.then((f) => f());
    };
  }, []);
  return m;
}

const STATE_TEXT: Record<ClaudeTabStatus["state"], string> = {
  approval: "Claude is waiting for your approval",
  asking: "Claude asks for access to this session",
  running: "Claude is running a command",
  active: "Claude has access to this session",
};

export function claudeStatusText(s: ClaudeTabStatus): string {
  const who = s.clients.length ? ` (${s.clients.join(", ")})` : "";
  if (!s.access) return STATE_TEXT[s.state] + who;
  const mode = s.access === "free" ? "commands run without approval" : "each command is approved by you";
  const tab = s.tab === "read_write" ? "your tab: read, and typing approved by you" : s.tab === "read" ? "your tab: read only" : "your tab: no access";
  return `${STATE_TEXT[s.state]}${who}: ${mode}; ${tab}.`;
}

const IconStop = () => (
  <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true">
    <rect x="6" y="6" width="12" height="12" rx="1.5" fill="currentColor" />
  </svg>
);

const IconRevoke = () => (
  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
    <circle cx="12" cy="12" r="8.5" />
    <path d="M6 18 18 6" />
  </svg>
);

/** The tab's Claude badge, Stop and Revoke (shown while Claude is involved in this session). */
export function ClaudeTabButtons(props: { status?: ClaudeTabStatus; sessionId: string; onError: (m: string) => void; buttonClass?: string }) {
  const s = props.status;
  if (!s) return null;
  const cls = props.buttonClass ?? "icon";
  const run = (e: React.MouseEvent, f: () => Promise<void>) => {
    e.stopPropagation();
    f().catch((x) => props.onError(errorMessage(x)));
  };
  return (
    <>
      <span className={`tab-claude ${s.state}`} title={claudeStatusText(s)} aria-label={claudeStatusText(s)}>
        Claude
      </span>
      <button
        className={cls + " claude-stop"}
        title="Stop Claude: refuse what it asks now and press Ctrl+C in what it runs"
        aria-label="Stop Claude"
        onMouseDown={(e) => e.preventDefault()}
        onClick={(e) => run(e, () => api.claudeStop(props.sessionId))}
      >
        <IconStop />
      </button>
      <button
        className={cls + " claude-revoke"}
        title="Revoke Claude's access to this session (it must ask you again)"
        aria-label="Revoke Claude's access"
        onMouseDown={(e) => e.preventDefault()}
        onClick={(e) => run(e, () => api.claudeRevoke(props.sessionId))}
      >
        <IconRevoke />
      </button>
    </>
  );
}

/** Clicks on a bar leave the keyboard focus in the terminal (the command text can still be selected). */
const keepFocus = (e: React.MouseEvent) => {
  if (!(e.target as HTMLElement).closest(".claude-cmd")) e.preventDefault();
};

/** A button that never takes the focus from the terminal. */
function BarButton(props: { onClick: () => void; children: React.ReactNode; primary?: boolean; danger?: boolean; on?: boolean; title?: string }) {
  const cls = [props.primary ? "primary" : "", props.danger ? "danger" : "", props.on !== undefined ? (props.on ? "pill-toggle on" : "pill-toggle") : ""]
    .filter(Boolean)
    .join(" ");
  return (
    <button className={cls} tabIndex={-1} title={props.title} onMouseDown={(e) => e.preventDefault()} onClick={props.onClick} aria-pressed={props.on}>
      {props.children}
    </button>
  );
}

/** Claude's consent or approval bar above a terminal (keyed by the request id). */
export function ClaudeBar(props: { ui: ClaudeUi; sessionId: string }) {
  const ui = props.ui;
  const [shownAt] = useState(() => Date.now());
  const [ready, setReady] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [access, setAccess] = useState<ClaudeAccess>(ui.type === "consent" ? ui.access : "approve");
  const [tab, setTab] = useState<ClaudeTabAccess>(ui.type === "consent" ? ui.tab : "none");
  useEffect(() => {
    const t = window.setTimeout(() => setReady(true), CLAUDE_BAR_DELAY_MS);
    return () => window.clearTimeout(t);
  }, []);
  const act = (f: () => Promise<void>) => {
    if (Date.now() - shownAt < CLAUDE_BAR_DELAY_MS) return;
    setErr(null);
    f().catch((e) => setErr(errorMessage(e)));
  };
  if (ui.type === "consent") {
    const answer = (allow: boolean, never = false) => act(() => api.claudeConsent(props.sessionId, ui.id, { allow, access, tab, never }));
    return (
      <div className={"osc-ask claude-bar" + (ready ? "" : " arming")} role="alertdialog" aria-label="Claude asks for access" onMouseDown={keepFocus}>
        <span className="claude-head">
          <b>{ui.client}</b> asks to use <b>{ui.title}</b> ({ui.account}) until this session ends.
        </span>
        <span className="claude-row">
          <span className="muted">Commands in its own “Claude” tab:</span>
          <BarButton on={access === "approve"} onClick={() => setAccess("approve")}>
            I approve each one
          </BarButton>
          <BarButton on={access === "free"} onClick={() => setAccess("free")}>
            Run without asking
          </BarButton>
        </span>
        <span className="claude-row">
          <span className="muted">This tab:</span>
          <BarButton on={tab === "none"} onClick={() => setTab("none")}>
            No access
          </BarButton>
          <BarButton on={tab === "read"} onClick={() => setTab("read")}>
            Read
          </BarButton>
          <BarButton on={tab === "read_write"} onClick={() => setTab("read_write")} title="Each command typed here is approved by you">
            Read and type (approved)
          </BarButton>
        </span>
        <span className="claude-row">
          <BarButton primary onClick={() => answer(false)}>
            Deny
          </BarButton>
          <BarButton onClick={() => answer(true)}>Allow</BarButton>
          <BarButton danger onClick={() => answer(false, true)} title="Claude will not see this host any more (Edit host to change it)">
            Never for this host
          </BarButton>
        </span>
        <span className="muted small">Your choice is saved as this host's Claude settings. Ask again: reconnect or revoke.</span>
        {err && <span className="error small">{err}</span>}
      </div>
    );
  }
  const where = ui.place === "user_tab" ? "type in THIS tab" : ui.keys ? "type keys in its Claude tab" : "run in its Claude tab";
  return (
    <div className={"osc-ask claude-bar approval" + (ready ? "" : " arming")} role="alertdialog" aria-label="Claude asks for approval" onMouseDown={keepFocus}>
      <span className="claude-head">
        <b>{ui.client}</b> wants to {where} on <b>{ui.account}</b>
        {ui.root && <span className="tab-root claude-root">as root</span>}:
      </span>
      <pre className="claude-cmd">{ui.text}</pre>
      {ui.place === "user_tab" && <span className="muted small">Typed as “: claude; …” (a mark in your shell history), then Enter.</span>}
      {ui.reason && (
        <span className="claude-reason">
          <span className="muted">Claude's reason (not verified):</span> {ui.reason}
        </span>
      )}
      {ui.line !== null && (
        <span className="claude-reason">
          <span className="muted">Typed after:</span> <code>{ui.line}</code>
        </span>
      )}
      <span className="claude-row">
        <BarButton primary onClick={() => act(() => api.claudeApprove(props.sessionId, ui.id, false))}>
          Cancel
        </BarButton>
        <BarButton onClick={() => act(() => api.claudeApprove(props.sessionId, ui.id, true))}>{ui.keys ? "Send" : "Run"}</BarButton>
      </span>
      {err && <span className="error small">{err}</span>}
    </div>
  );
}

/** Host / manual connection settings for Claude. */
export function ClaudeSettingsEditor(props: { value: ClaudeConfig; onChange: (v: ClaudeConfig) => void }) {
  const v = props.value;
  return (
    <div className="row claude-settings">
      <label>
        Claude
        <select
          value={v.access}
          onChange={(e) => props.onChange({ ...v, access: e.target.value as ClaudeAccess })}
          title="What Claude may do here (Settings > Claude). Each session is still authorized by you the first time Claude uses it."
        >
          <option value="ask">Ask me (not decided yet)</option>
          <option value="approve">Allowed: I approve each command</option>
          <option value="free">Allowed: commands run without asking</option>
          <option value="forbidden">Forbidden (hidden from Claude)</option>
        </select>
      </label>
      {v.access !== "forbidden" && (
        <label>
          Its access to my tab
          <select value={v.tab} onChange={(e) => props.onChange({ ...v, tab: e.target.value as ClaudeTabAccess })}>
            <option value="none">None</option>
            <option value="read">Read</option>
            <option value="read_write">Read and type (each command approved)</option>
          </select>
        </label>
      )}
    </div>
  );
}
