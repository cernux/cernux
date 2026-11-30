import { useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorMessage } from "../api";
import type { ImportReport, StateView } from "../types";
import { Field, Modal } from "./ui";

/**
 * Import text files (any extension) or pasted text. Files are imported by path and become
 * synced sources of the inventory (Settings > Sources). Content is parsed by the backend
 * as untrusted data: nothing is executed or sent, only IP addresses are kept, and the original
 * files are never modified. Files dropped on the window while this dialog is open are added.
 */
export default function ImportDialog(props: {
  state: StateView;
  paths: string[];
  setPaths: (p: string[]) => void;
  onClose: () => void;
  toast: (k: "info" | "error" | "ok", t: string) => void;
}) {
  const st = props.state;
  const { paths, setPaths } = props;
  const [pasted, setPasted] = useState("");
  const [ctxMode, setCtxMode] = useState<string>(st.contexts[0]?.id ?? "__new");
  const [newCtx, setNewCtx] = useState("");
  const [invMode, setInvMode] = useState<string>("__new");
  const [invName, setInvName] = useState("");
  const [replace, setReplace] = useState(false);
  const [busy, setBusy] = useState(false);
  const [reports, setReports] = useState<ImportReport[]>([]);
  const [errors, setErrors] = useState<string[]>([]);
  const cancelled = useRef(false);
  const baseName = (p: string) => p.split(/[\\/]/).pop() ?? p;

  const choose = async () => {
    const r = await open({ multiple: true, directory: false, title: "Choose files to import" });
    const list = Array.isArray(r) ? r : typeof r === "string" ? [r] : [];
    if (list.length) setPaths([...paths, ...list.filter((p) => !paths.includes(p))]);
  };

  const run = async () => {
    setBusy(true);
    cancelled.current = false;
    setReports([]);
    setErrors([]);
    let inventoryId: string | null = invMode === "__new" ? null : invMode;
    const total = paths.length + (pasted.trim() ? 1 : 0);
    const metaFor = (name: string) => ({
      inventory_id: inventoryId,
      context_id: inventoryId ? null : ctxMode === "__new" ? null : ctxMode,
      new_context_name: ctxMode === "__new" ? newCtx || null : null,
      inventory_name: inventoryId ? null : invName || (total > 1 ? null : name),
      replace: replace && total === 1,
    });
    const errs: string[] = [];
    const reps: ImportReport[] = [];
    for (const p of paths) {
      if (cancelled.current) break;
      try {
        const r = await api.importPath(p, metaFor(baseName(p)));
        if (!inventoryId && invName) inventoryId = r.inventory_id; // several files, one named list
        reps.push(r);
        setReports([...reps]);
      } catch (e) {
        errs.push(errorMessage(e));
      }
    }
    if (pasted.trim() && !cancelled.current) {
      try {
        const r = await api.importFile(new TextEncoder().encode(pasted), { file_name: "Pasted text", ...metaFor("Pasted text") });
        reps.push(r);
        setReports([...reps]);
      } catch (e) {
        errs.push(errorMessage(e));
      }
    }
    setPasted("");
    setErrors(errs);
    setBusy(false);
  };

  const removeMissing = async (r: ImportReport) => {
    try {
      await api.inventoryRemoveHosts(
        r.inventory_id,
        r.missing.map((m) => m.host_id),
      );
      props.toast("ok", `${r.missing.length} host(s) removed from the list.`);
      setReports((rs) => rs.map((x) => (x === r ? { ...x, missing: [] } : x)));
    } catch (e) {
      props.toast("error", errorMessage(e));
    }
  };

  const done = reports.length > 0 || errors.length > 0;

  return (
    <Modal title="Import hosts from text" onClose={busy ? undefined : props.onClose} wide>
      {!done && (
        <>
          <div className="dropzone" onClick={choose}>
            {paths.length ? (
              paths.map((p) => (
                <div key={p} className="mono small" title={p}>
                  {baseName(p)}
                </div>
              ))
            ) : (
              <>
                Drop files on the window or click to choose (TXT, YAML, INI, JSON, CSV, HCL, logs, Bitvise .tlp…)
                <div className="small">Imported files are kept in sync (Settings → Sources). Zabbix or Proxmox VE? Add them in Settings → Sources.</div>
              </>
            )}
          </div>
          <Field label="…or paste text (not synced)">
            <textarea rows={4} value={pasted} onChange={(e) => setPasted(e.target.value)} spellCheck={false} />
          </Field>
          <div className="row">
            <Field label="Context / environment" hint="The same IP in two contexts is treated as two different machines.">
              <select value={ctxMode} onChange={(e) => (setCtxMode(e.target.value), setInvMode("__new"))}>
                {st.contexts.map((c) => (
                  <option key={c.id} value={c.id}>
                    {c.name}
                  </option>
                ))}
                <option value="__new">New context…</option>
              </select>
            </Field>
            {ctxMode === "__new" && (
              <Field label="New context name">
                <input value={newCtx} onChange={(e) => setNewCtx(e.target.value)} placeholder="e.g. Client A - production" />
              </Field>
            )}
          </div>
          <div className="row">
            <Field label="List">
              <select value={invMode} onChange={(e) => setInvMode(e.target.value)}>
                <option value="__new">New list</option>
                {st.inventories
                  .filter((i) => i.context_id === ctxMode)
                  .map((i) => (
                    <option key={i.id} value={i.id}>
                      Add to: {i.name}
                    </option>
                  ))}
              </select>
            </Field>
            {invMode === "__new" ? (
              <Field label="List name (default: file name)">
                <input value={invName} onChange={(e) => setInvName(e.target.value)} />
              </Field>
            ) : (
              <label className="check">
                <input type="checkbox" checked={replace} onChange={(e) => setReplace(e.target.checked)} /> This file is the new full version
                (show hosts no longer present)
              </label>
            )}
          </div>
          <p className="muted small">
            Nothing is executed and no network request is made. Passwords or keys written in the files are ignored. CIDR ranges are listed
            but never expanded.
          </p>
          <div className="actions">
            <button className="primary" disabled={busy || (!paths.length && !pasted.trim())} onClick={run}>
              {busy ? "Importing…" : "Import"}
            </button>
            {busy ? (
              <button onClick={() => (cancelled.current = true)}>Stop after current file</button>
            ) : (
              <button onClick={props.onClose}>Cancel</button>
            )}
          </div>
        </>
      )}
      {done && (
        <>
          {reports.map((r, i) => (
            <div key={i} className="report">
              <b>{r.file_name}</b>: {r.added} new host(s), {r.already_present} already known.
              {r.truncated && <div className="warn-text">Host limit reached: the rest of the file was ignored.</div>}
              {r.special.length > 0 && (
                <details>
                  <summary>{r.special.length} special candidate(s) not added</summary>
                  <ul className="mono small">
                    {r.special.slice(0, 200).map((s) => (
                      <li key={s.text}>
                        {s.text} — {s.reason.replace(/_/g, " ")}
                      </li>
                    ))}
                  </ul>
                </details>
              )}
              {r.missing.length > 0 && (
                <div className="warn-text">
                  {r.missing.length} host(s) are no longer in this file: {r.missing.map((m) => m.address).join(", ")}{" "}
                  <button onClick={() => removeMissing(r)}>Remove them</button>
                </div>
              )}
            </div>
          ))}
          {errors.map((e, i) => (
            <div key={i} className="error">
              {e}
            </div>
          ))}
          <div className="actions">
            <button className="primary" onClick={props.onClose}>
              Done
            </button>
          </div>
        </>
      )}
    </Modal>
  );
}
