import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorMessage } from "../api";
import { SUDO_METHODS } from "./Editors";
import { Modal } from "./ui";
import type { AiAccess, Inventory, ListApply, LoginKey, StateView, SudoMethod } from "../types";
import type { ToastFn } from "./settings/types";

const KEEP = "";

/**
 * The same settings, once, for every host and manual connection of a list (D44). Each field
 * starts at "Keep each one's"; hosts added to the list later are not changed.
 */
export function ListApplyDialog(props: { inv: Inventory; state: StateView; toast: ToastFn; onClose: () => void }) {
  const { inv, state } = props;
  const hosts = state.hosts.filter((h) => h.inventory_ids.includes(inv.id)).length;
  const conns = state.profiles.filter((p) => p.list_id === inv.id).length;
  const total = hosts + conns;
  const [root, setRoot] = useState<"" | "on" | "off">(KEEP);
  const [method, setMethod] = useState<"" | SudoMethod>(KEEP);
  const [key, setKey] = useState<"" | "auto" | LoginKey>(KEEP);
  const [ai, setAi] = useState<Record<string, AiAccess>>({});
  const [busy, setBusy] = useState(false);
  const chosen = root !== KEEP || method !== KEEP || key !== KEEP || Object.keys(ai).length > 0;
  const apply = async () => {
    const a: ListApply = { ai };
    if (root !== KEEP) a.root = root === "on";
    if (method !== KEEP) a.method = method;
    if (key !== KEEP) a.login_key = key === "auto" ? null : key;
    setBusy(true);
    try {
      const n = await api.inventoryApply(inv.id, a);
      props.toast("ok", `Applied to ${n} in ${inv.name}.`);
      props.onClose();
    } catch (e) {
      props.toast("error", errorMessage(e));
      setBusy(false);
    }
  };
  const count = [hosts && `${hosts} host${hosts === 1 ? "" : "s"}`, conns && `${conns} manual connection${conns === 1 ? "" : "s"}`].filter(Boolean).join(" and ");
  return (
    <Modal title={`All in ${inv.name}`} onClose={props.onClose}>
      <p className="small muted">
        {total ? `For the ${count} in this list, now (not for ones added later).` : "This list is empty."} Fields left at “Keep each one's”
        are not changed.
      </p>
      <label className="field">
        <span>Become root after login</span>
        <select value={root} onChange={(e) => setRoot(e.target.value as typeof root)}>
          <option value={KEEP}>Keep each one's</option>
          <option value="on">On</option>
          <option value="off">Off</option>
        </select>
      </label>
      <label className="field">
        <span>How to become root</span>
        <select value={method} onChange={(e) => setMethod(e.target.value as typeof method)}>
          <option value={KEEP}>Keep each one's</option>
          {SUDO_METHODS.map((m) => (
            <option key={m.value} value={m.value}>
              {m.label}
            </option>
          ))}
        </select>
      </label>
      <label className="field">
        <span>SSH key for key-only servers</span>
        <select
          value={typeof key === "object" ? "file" : key}
          onChange={async (e) => {
            const v = e.target.value;
            if (v !== "file") return setKey(v as "" | "auto");
            const f = await open({ multiple: false, directory: false, title: "Select private key" });
            if (typeof f === "string") setKey({ type: "file", path: f, passphrase_ref: null });
          }}
        >
          <option value={KEEP}>Keep each one's</option>
          <option value="auto">Automatic (default key or SSH agent)</option>
          <option value="file">{typeof key === "object" && key.type === "file" ? `Key file ${key.path}` : "Key file…"}</option>
        </select>
      </label>
      {state.ai_clients.length > 0 && (
        <>
          {state.ai_clients.map((c) => (
            <label key={c.id} className="field">
              <span>What {c.name} may do</span>
              <select
                value={ai[c.id] ?? KEEP}
                onChange={(e) =>
                  setAi((m) => {
                    const next = { ...m };
                    if (e.target.value === KEEP) delete next[c.id];
                    else next[c.id] = e.target.value as AiAccess;
                    return next;
                  })
                }
              >
                <option value={KEEP}>Keep each one's</option>
                <option value="ask">Ask me</option>
                <option value="approve">Allowed: I approve each command</option>
                <option value="forbidden">Forbidden: hidden from it</option>
              </select>
            </label>
          ))}
          <p className="small muted">“Run without asking”, access to your tab and “Its tab opens as root” are set host by host.</p>
        </>
      )}
      <div className="actions">
        <button className="primary" disabled={!chosen || !total || busy} onClick={apply}>
          {busy ? "Applying…" : `Apply to ${total}`}
        </button>
        <button onClick={props.onClose}>Cancel</button>
      </div>
    </Modal>
  );
}
