// AI assistants in the interface (D43): the tab buttons (state, Stop, Revoke), the consent and
// approval bars above a terminal, and the host / connection settings (one row per registered
// assistant). The bars never take the keyboard focus (the terminal keeps it) and ignore clicks
// in their first instant (a double click meant for something else).
import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, errorMessage } from "../api";
import type { AiAccess, AiClientView, AiConfig, AiKind, AiTabAccess, AiTabStatus, AiUi } from "../types";

/** Clicks on a new bar are ignored this long (a double click meant for something else). */
export const AI_BAR_DELAY_MS = 300;

export const AI_KINDS: { value: AiKind; label: string }[] = [
  { value: "claude_code", label: "Claude Code" },
  { value: "claude_desktop", label: "Claude Desktop" },
  { value: "cursor", label: "Cursor" },
  { value: "vs_code", label: "VS Code (Copilot)" },
  { value: "gemini_cli", label: "Gemini CLI" },
  { value: "codex", label: "Codex CLI" },
  { value: "other", label: "Other MCP client" },
];

export const aiKindLabel = (k: AiKind) => AI_KINDS.find((x) => x.value === k)?.label ?? k;

/** The assistants' state of the tabs this window may see (refreshed when it changes). */
export function useAiStatus(): Record<string, AiTabStatus> {
  const [m, setM] = useState<Record<string, AiTabStatus>>({});
  useEffect(() => {
    let alive = true;
    const load = () =>
      api
        .aiStatus()
        .then((l) => alive && setM(Object.fromEntries(l.map((x) => [x.session_id, x]))))
        .catch(() => {});
    load();
    const un = listen("ai-state", load);
    return () => {
      alive = false;
      un.then((f) => f());
    };
  }, []);
  return m;
}

const STATE_TEXT: Record<AiTabStatus["state"], string> = {
  approval: "waiting for your approval",
  asking: "asking for access to this session",
  running: "running a command",
  active: "has access to this session",
};

export function aiStatusText(s: AiTabStatus): string {
  const who = s.terminal_of ?? (s.ais.length ? s.ais.map((a) => a.name).join(", ") : "An AI assistant");
  const lines = [`${who}: ${STATE_TEXT[s.state]}.`];
  for (const a of s.ais) {
    const mode = a.access === "free" ? "commands run without approval" : "each command approved by you";
    const tab = a.tab === "read_write" ? "your tab: read, typing approved by you" : a.tab === "read" ? "your tab: read only" : "your tab: no access";
    lines.push(`${a.name}: ${mode}; ${tab}.`);
  }
  if (!s.terminal_of) lines.push("Stop and Revoke here apply to every assistant in this session.");
  return lines.join("\n");
}

/** Badge text: the assistant's name (its own tab, or the only one here), else "AI ×n". */
function badge(s: AiTabStatus): string {
  const name = s.terminal_of ?? (s.ais.length === 1 ? s.ais[0].name : null);
  if (name) return name.length > 16 ? name.slice(0, 15) + "…" : name;
  return s.ais.length > 1 ? `AI ×${s.ais.length}` : "AI";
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

/** The tab's assistant badge, Stop and Revoke (shown while an assistant is involved in this session). */
export function AiTabButtons(props: { status?: AiTabStatus; sessionId: string; onError: (m: string) => void; buttonClass?: string }) {
  const s = props.status;
  if (!s) return null;
  const cls = props.buttonClass ?? "icon";
  const who = s.terminal_of ?? "the AI assistants";
  const run = (e: React.MouseEvent, f: () => Promise<void>) => {
    e.stopPropagation();
    f().catch((x) => props.onError(errorMessage(x)));
  };
  return (
    <>
      <span className={`tab-ai ${s.state}`} title={aiStatusText(s)} aria-label={aiStatusText(s)}>
        {badge(s)}
      </span>
      <button
        className={cls + " ai-stop"}
        title={`Stop ${who}: refuse what is asked now and press Ctrl+C in what runs`}
        aria-label={`Stop ${who}`}
        onMouseDown={(e) => e.preventDefault()}
        onClick={(e) => run(e, () => api.aiStop(props.sessionId))}
      >
        <IconStop />
      </button>
      <button
        className={cls + " ai-revoke"}
        title={`Revoke the access of ${who} to this session (asked again next time)`}
        aria-label={`Revoke the access of ${who}`}
        onMouseDown={(e) => e.preventDefault()}
        onClick={(e) => run(e, () => api.aiRevoke(props.sessionId))}
      >
        <IconRevoke />
      </button>
    </>
  );
}

/** Clicks on a bar leave the keyboard focus in the terminal (the command text can still be selected). */
const keepFocus = (e: React.MouseEvent) => {
  if (!(e.target as HTMLElement).closest(".ai-cmd")) e.preventDefault();
};

/** A button that never takes the focus from the terminal. */
function BarButton(props: {
  onClick: () => void;
  children: React.ReactNode;
  primary?: boolean;
  danger?: boolean;
  on?: boolean;
  title?: string;
  disabled?: boolean;
}) {
  const cls = [props.primary ? "primary" : "", props.danger ? "danger" : "", props.on !== undefined ? (props.on ? "pill-toggle on" : "pill-toggle") : ""]
    .filter(Boolean)
    .join(" ");
  return (
    <button
      className={cls}
      tabIndex={-1}
      title={props.title}
      disabled={props.disabled}
      onMouseDown={(e) => e.preventDefault()}
      onClick={props.onClick}
      aria-pressed={props.on}
    >
      {props.children}
    </button>
  );
}

const isPlain = (c: string) => c === "\n" || (c >= " " && c <= "~");

/** The command exactly as it will run, characters outside plain ASCII highlighted (letters of
 * other alphabets can look identical to ours). `onSeenAll` once its end has been in view. */
function CommandBox(props: { text: string; onSeenAll: () => void }) {
  const ref = useRef<HTMLPreElement>(null);
  const check = () => {
    const el = ref.current;
    if (el && el.scrollTop + el.clientHeight >= el.scrollHeight - 2) props.onSeenAll();
  };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(check, []);
  const parts: React.ReactNode[] = [];
  let plain = "";
  [...props.text].forEach((c, i) => {
    if (isPlain(c)) {
      plain += c;
      return;
    }
    if (plain) parts.push(plain);
    plain = "";
    const cp = "U+" + c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0");
    parts.push(
      <mark key={i} className="ai-nonascii" title={cp}>
        {c}
      </mark>,
    );
  });
  if (plain) parts.push(plain);
  return (
    <pre ref={ref} className="ai-cmd" onScroll={check}>
      {parts}
    </pre>
  );
}

/** An assistant's consent or approval bar above a terminal (keyed by the request id). */
export function AiBar(props: { ui: AiUi; sessionId: string }) {
  const ui = props.ui;
  const [shownAt] = useState(() => Date.now());
  const [ready, setReady] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [access, setAccess] = useState<AiAccess>(ui.type === "consent" ? ui.access : "approve");
  const [tab, setTab] = useState<AiTabAccess>(ui.type === "consent" ? ui.tab : "none");
  // Run waits until the whole command has been in view (nothing hidden below the box's fold).
  const [seenAll, setSeenAll] = useState(false);
  useEffect(() => {
    const t = window.setTimeout(() => setReady(true), AI_BAR_DELAY_MS);
    return () => window.clearTimeout(t);
  }, []);
  const act = (f: () => Promise<void>) => {
    if (Date.now() - shownAt < AI_BAR_DELAY_MS) return;
    setErr(null);
    f().catch((e) => setErr(errorMessage(e)));
  };
  if (ui.type === "consent") {
    const answer = (allow: boolean, never = false) => act(() => api.aiConsent(props.sessionId, ui.id, { allow, access, tab, never }));
    return (
      <div className={"osc-ask ai-bar" + (ready ? "" : " arming")} role="alertdialog" aria-label="An AI assistant asks for access" onMouseDown={keepFocus}>
        <span className="ai-head">
          <b>{ui.ai}</b>
          {ui.client && <span className="muted"> ({ui.client})</span>} asks to use <b>{ui.title}</b> ({ui.account}) until this session ends.
        </span>
        <span className="ai-row">
          <span className="muted">Commands in its own “{ui.ai}” tab:</span>
          <BarButton on={access === "approve"} onClick={() => setAccess("approve")}>
            I approve each one
          </BarButton>
          <BarButton on={access === "free"} onClick={() => setAccess("free")}>
            Run without asking
          </BarButton>
        </span>
        <span className="ai-row">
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
        <span className="ai-row">
          <BarButton primary onClick={() => answer(false)}>
            Deny
          </BarButton>
          <BarButton onClick={() => answer(true)}>Allow</BarButton>
          <BarButton danger onClick={() => answer(false, true)} title={`${ui.ai} will not see this host any more (Edit host to change it)`}>
            Never for this host
          </BarButton>
        </span>
        <span className="muted small">Your choice is saved in this host's settings for {ui.ai} (not asked again; Revoke asks again in this session).</span>
        {err && <span className="error small">{err}</span>}
      </div>
    );
  }
  if (ui.become_root) {
    return (
      <div className={"osc-ask ai-bar approval" + (ready ? "" : " arming")} role="alertdialog" aria-label="An AI assistant asks for root" onMouseDown={keepFocus}>
        <span className="ai-head">
          <b>{ui.ai}</b> wants its own tab on <b>{ui.account}</b> to become <span className="tab-root ai-root">root</span> with <code>{ui.text}</code>
        </span>
        <span className="muted small">Cernux types the password, as in “Connect as root”: {ui.ai} never sees it. Its next commands run as root.</span>
        {ui.reason && (
          <span className="ai-reason">
            <span className="muted">Its reason (not verified):</span> {ui.reason}
          </span>
        )}
        <span className="ai-row">
          <BarButton primary onClick={() => act(() => api.aiApprove(props.sessionId, ui.id, false))}>
            Cancel
          </BarButton>
          <BarButton danger onClick={() => act(() => api.aiApprove(props.sessionId, ui.id, true))}>
            Become root
          </BarButton>
        </span>
        {err && <span className="error small">{err}</span>}
      </div>
    );
  }
  const where = ui.place === "user_tab" ? "type in THIS tab" : ui.keys ? "type keys in its own tab" : "run in its own tab";
  const lines = ui.text.split("\n").length;
  const unusual = [...ui.text].filter((c) => !isPlain(c)).length;
  return (
    <div className={"osc-ask ai-bar approval" + (ready ? "" : " arming")} role="alertdialog" aria-label="An AI assistant asks for approval" onMouseDown={keepFocus}>
      <span className="ai-head">
        <b>{ui.ai}</b> wants to {where} on <b>{ui.account}</b>
        {ui.root && <span className="tab-root ai-root">as root</span>}:{lines > 1 && <span className="muted"> ({lines} lines)</span>}
      </span>
      <CommandBox text={ui.text} onSeenAll={() => setSeenAll(true)} />
      {unusual > 0 && (
        <span className="small warn-text">
          {unusual === 1 ? "1 character" : `${unusual} characters`} outside plain ASCII, highlighted: check them (letters of other alphabets can look
          identical).
        </span>
      )}
      {!seenAll && <span className="small warn-text">Scroll to the end of the command: Run waits until you have seen all of it.</span>}
      {ui.place === "user_tab" && <span className="muted small">Typed with a mark for your shell history (“: name; …”), then Enter.</span>}
      {ui.reason && (
        <span className="ai-reason">
          <span className="muted">Its reason (not verified):</span> {ui.reason}
        </span>
      )}
      {ui.line !== null && (
        <span className="ai-reason">
          <span className="muted">Typed after:</span> <code>{ui.line}</code>
        </span>
      )}
      <span className="ai-row">
        <BarButton primary onClick={() => act(() => api.aiApprove(props.sessionId, ui.id, false))}>
          Cancel
        </BarButton>
        <BarButton
          disabled={!seenAll}
          title={seenAll ? undefined : "Scroll to the end of the command first"}
          onClick={() => seenAll && act(() => api.aiApprove(props.sessionId, ui.id, true))}
        >
          {ui.keys ? "Send" : "Run"}
        </BarButton>
      </span>
      {err && <span className="error small">{err}</span>}
    </div>
  );
}

const DEFAULT: AiConfig = { access: "ask", tab: "none" };

/** Host / manual connection settings: one row per registered assistant. */
export function AiSettingsEditor(props: { clients: AiClientView[]; value: Record<string, AiConfig>; onChange: (v: Record<string, AiConfig>) => void }) {
  if (!props.clients.length) {
    return <p className="small muted">AI assistants: none registered (Settings › AI assistants).</p>;
  }
  const set = (id: string, c: AiConfig) => {
    const next = { ...props.value };
    if (c.access === "forbidden") c = { ...c, root: false };
    if (c.access === DEFAULT.access && c.tab === DEFAULT.tab && !c.root) delete next[id];
    else next[id] = c.root ? c : { access: c.access, tab: c.tab };
    props.onChange(next);
  };
  return (
    <div className="ai-settings">
      <span className="small">
        AI assistants <span className="muted">(“Ask me”: you are asked the first time it uses a session, and your answer is saved here)</span>
      </span>
      <table className="small">
        <tbody>
          {props.clients.map((c) => {
            const v = props.value[c.id] ?? DEFAULT;
            return (
              <tr key={c.id}>
                <td>
                  {c.name}
                  {!c.enabled && <span className="muted"> (off)</span>}
                </td>
                <td>
                  <select aria-label={`What ${c.name} may do`} value={v.access} onChange={(e) => set(c.id, { ...v, access: e.target.value as AiAccess })}>
                    <option value="ask">Ask me (not decided yet)</option>
                    <option value="approve">Allowed: I approve each command</option>
                    <option value="free">Allowed: commands run without asking</option>
                    <option value="forbidden">Forbidden (hidden from it)</option>
                  </select>
                </td>
                <td>
                  {v.access !== "forbidden" && (
                    <select aria-label={`${c.name}'s access to my tab`} value={v.tab} onChange={(e) => set(c.id, { ...v, tab: e.target.value as AiTabAccess })}>
                      <option value="none">My tab: no access</option>
                      <option value="read">My tab: read</option>
                      <option value="read_write">My tab: read and type (approved)</option>
                    </select>
                  )}
                </td>
                <td>
                  {v.access !== "forbidden" && (
                    <label className="check" title="With this host's “Become root” method; the assistant never sees the password. Otherwise it asks, and you approve it each time.">
                      <input type="checkbox" aria-label={`${c.name}'s terminal opens as root`} checked={!!v.root} onChange={(e) => set(c.id, { ...v, root: e.target.checked })} />
                      Its tab opens as root
                    </label>
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
