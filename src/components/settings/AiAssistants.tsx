import { useEffect, useState } from "react";
import { save } from "@tauri-apps/plugin-dialog";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { api, errorMessage } from "../../api";
import { ask, askText } from "../dialogs";
import { AI_KINDS, aiKindLabel } from "../Ai";
import type { AiClientView, AiKind, AiListening, AiSetupView, Settings, StateView } from "../../types";
import type { ToastFn } from "./types";

/** AI assistants (Claude Code, Cursor...) through Cernux's MCP server (D43). */
export function AiAssistants(props: { state: StateView; reload: () => void; toast: ToastFn }) {
  const settings = props.state.settings;
  const clients = props.state.ai_clients;
  const [status, setStatus] = useState<AiListening | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [kind, setKind] = useState<AiKind>("claude_code");
  const [name, setName] = useState("");
  const loadStatus = () =>
    api
      .aiListening()
      .then(setStatus)
      .catch(() => {});
  // Listening follows the assistants that are On: read again when they change.
  const onKey = clients.map((c) => `${c.id}:${c.enabled}`).join();
  useEffect(() => {
    const t = window.setTimeout(loadStatus, 300);
    return () => window.clearTimeout(t);
  }, [onKey]);
  const fail = (e: unknown) => props.toast("error", errorMessage(e));
  const saveSettings = (change: Partial<Settings>) =>
    api
      .settingsPatch(change)
      .then(() => props.reload())
      .catch(fail);
  const [adding, setAdding] = useState(false);
  const add = () => {
    setAdding(true);
    api
      .aiClientAdd(kind, name.trim() || aiKindLabel(kind))
      .then((id) => {
        setName("");
        props.reload();
        setOpen(id);
      })
      .catch(fail)
      .finally(() => setAdding(false));
  };
  return (
    <div className="settings-tab ai-tab">
      <p className="small">
        MCP clients on this computer, e.g. Claude Code, work in terminal tabs of their own and never see your passwords. What each may
        do: Edit host.
      </p>
      {status && (
        <small className={status.error ? "hint error" : "hint"}>
          {status.error
            ? `Not listening: ${status.error}`
            : status.listening
              ? "Listening while an assistant below is On: only your user and these assistants."
              : "Off: nothing listens (no assistant is On)."}
        </small>
      )}
      <label className="check">
        <input type="checkbox" checked={settings.ai_revoke_on_lock} onChange={(e) => saveSettings({ ai_revoke_on_lock: e.target.checked })} />
        Revoke AI access when Cernux locks
      </label>
      <h3>Registered assistants</h3>
      {clients.length === 0 && <p className="small muted">None yet: add one below.</p>}
      {clients.length > 0 && (
        <table className="small ai-clients">
          <tbody>
            {clients.map((c) => (
              <AiClientRow key={c.id} c={c} open={open === c.id} onToggle={() => setOpen(open === c.id ? null : c.id)} reload={props.reload} toast={props.toast} />
            ))}
          </tbody>
        </table>
      )}
      <div className="row">
        <select aria-label="Which assistant" value={kind} onChange={(e) => setKind(e.target.value as AiKind)}>
          {AI_KINDS.map((k) => (
            <option key={k.value} value={k.value}>
              {k.label}
            </option>
          ))}
        </select>
        <input aria-label="Its name in Cernux" placeholder={aiKindLabel(kind)} maxLength={40} value={name} onChange={(e) => setName(e.target.value)} />
        <button disabled={adding} onClick={add}>
          Add
        </button>
      </div>
      <small className="hint">Shown on its terminal tabs and approval bars.</small>
      <h3>Your responsibility</h3>
      <ul className="small ai-resp">
        <li>Read each command before approving: it runs as your user, or as root, and can send data anywhere the server reaches.</li>
        <li>“Run without asking” allows any command on that host for the whole session.</li>
        <li>Never let an assistant click Cernux for you: approvals only protect you if you give them.</li>
        <li>
          What an assistant reads goes to its model provider, and server output can mislead it. Keep its key private: a local program with it can
          connect as that assistant.
        </li>
      </ul>
    </div>
  );
}

function AiClientRow(props: { c: AiClientView; open: boolean; onToggle: () => void; reload: () => void; toast: ToastFn }) {
  const c = props.c;
  const fail = (e: unknown) => props.toast("error", errorMessage(e));
  const done = () => props.reload();
  // A new key: the setup shown is read again.
  const [gen, setGen] = useState(0);
  return (
    <>
      <tr>
        <td>
          <b>{c.name}</b>
          <div className="muted">{aiKindLabel(c.kind)}</div>
        </td>
        <td>
          <label className="check">
            <input type="checkbox" checked={c.enabled} onChange={(e) => api.aiClientUpdate(c.id, { enabled: e.target.checked }).then(done).catch(fail)} />
            On
          </label>
        </td>
        <td className="ai-actions">
          <button onClick={props.onToggle} aria-expanded={props.open}>
            {props.open ? "Hide setup" : "Set up…"}
          </button>
          <button
            onClick={async () => {
              const n = await askText("Name in Cernux", c.name);
              if (n !== null && n.trim() && n.trim() !== c.name) api.aiClientUpdate(c.id, { name: n.trim() }).then(done).catch(fail);
            }}
          >
            Rename
          </button>
          <button
            title="Replaces the key: set the assistant up again"
            onClick={async () => {
              if (!(await ask(`Make a new key for ${c.name}? The current one stops working at once.`, { ok: "New key" }))) return;
              api
                .aiClientNewKey(c.id)
                .then(() => {
                  setGen((g) => g + 1);
                  done();
                })
                .catch(fail);
            }}
          >
            New key
          </button>
          <button
            className="danger"
            onClick={async () => {
              if (!(await ask(`Remove ${c.name}? Revokes its key and deletes its settings on every host.`, { ok: "Remove", danger: true }))) return;
              api.aiClientRemove(c.id).then(done).catch(fail);
            }}
          >
            Remove
          </button>
        </td>
      </tr>
      {props.open && (
        <tr>
          <td colSpan={3}>
            <AiSetupPanel key={gen} c={c} toast={props.toast} />
          </td>
        </tr>
      )}
    </>
  );
}

function AiSetupPanel(props: { c: AiClientView; toast: ToastFn }) {
  const c = props.c;
  const [view, setView] = useState<AiSetupView | null>(null);
  useEffect(() => {
    api
      .aiClientSetup(c.id)
      .then(setView)
      .catch((e) => props.toast("error", errorMessage(e)));
    // A new key or a rename changes the instructions.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [c.id, c.has_key, c.name]);
  const copy = (text: string) =>
    writeText(text)
      .then(() => props.toast("ok", "Copied."))
      .catch((e) => props.toast("error", errorMessage(e)));
  const saveBundle = async () => {
    const path = await save({ defaultPath: "cernux.mcpb", filters: [{ name: "Claude Desktop extension", extensions: ["mcpb"] }] });
    if (!path) return;
    api
      .aiBundleSave(c.id, path.endsWith(".mcpb") ? path : path + ".mcpb")
      .then(() => props.toast("ok", "Saved. Open it in Claude Desktop, then delete it: it contains the key."))
      .catch((e) => props.toast("error", errorMessage(e)));
  };
  if (!view) return <p className="small muted">Loading…</p>;
  if (view.no_program) return <p className="small muted">Cannot set up from here: Cernux's own path was not found.</p>;
  if (!view.setup) return <p className="small warn-text">No key, e.g. after a backup without credentials: make a new key.</p>;
  return (
    <div className="ai-setup">
      {view.setup.steps.map((st, i) => (
        <div key={i} className="ai-step">
          <span className="small">{st.text}</span>
          {st.code && (
            <div className="row">
              <pre className="ai-snippet">{st.code}</pre>
              <button onClick={() => copy(st.code!)}>Copy</button>
            </div>
          )}
        </div>
      ))}
      {view.setup.bundle && (
        <div className="row">
          <button onClick={saveBundle}>Save extension (.mcpb)…</button>
        </div>
      )}
      <small className="hint">
        Contains {c.name}'s key: keep it private. Uses {view.setup.exe}: set up again if you move it. Works only while Cernux is unlocked.
      </small>
    </div>
  );
}
