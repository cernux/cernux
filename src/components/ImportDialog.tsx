import { useRef, useState } from "react";
import { api, errorMessage } from "../api";
import type { ImportReport, StateView } from "../types";
import { Field, Modal } from "./ui";

/**
 * Import text files (any extension) or pasted text. Content is parsed by the backend as
 * untrusted data: nothing is executed, nothing is sent over the network, only IP
 * addresses are kept. The original files are never modified.
 */
export default function ImportDialog(props: {
  state: StateView;
  initialFiles: File[];
  onClose: () => void;
  toast: (k: "info" | "error" | "ok", t: string) => void;
}) {
  const st = props.state;
  const [files, setFiles] = useState<File[]>(props.initialFiles);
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
  const fileInput = useRef<HTMLInputElement>(null);
  const limit = st.settings.max_import_mib * 1024 * 1024;

  const run = async () => {
    setBusy(true);
    cancelled.current = false;
    setReports([]);
    setErrors([]);
    let inventoryId: string | null = invMode === "__new" ? null : invMode;
    const items: { name: string; bytes: () => Promise<Uint8Array>; size: number }[] = files.map((f) => ({
      name: f.name,
      size: f.size,
      bytes: async () => new Uint8Array(await f.arrayBuffer()),
    }));
    if (pasted.trim()) {
      const b = new TextEncoder().encode(pasted);
      items.push({ name: "Pasted text", size: b.length, bytes: async () => b });
    }
    const errs: string[] = [];
    const reps: ImportReport[] = [];
    for (const it of items) {
      if (cancelled.current) break;
      if (it.size > limit) {
        errs.push(`${it.name}: larger than ${st.settings.max_import_mib} MiB (limit configurable in Settings).`);
        continue;
      }
      try {
        const r = await api.importFile(await it.bytes(), {
          file_name: it.name,
          inventory_id: inventoryId,
          context_id: inventoryId ? null : ctxMode === "__new" ? null : ctxMode,
          new_context_name: ctxMode === "__new" ? newCtx || null : null,
          inventory_name: inventoryId ? null : invName || (items.length > 1 ? null : it.name),
          replace: replace && items.length === 1,
        });
        // Multiple files with a single inventory name go into the same inventory.
        if (!inventoryId && invName) inventoryId = r.inventory_id;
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
      props.toast("ok", `${r.missing.length} host(s) removed from the inventory.`);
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
          <div
            className="dropzone"
            onClick={() => fileInput.current?.click()}
            onDragOver={(e) => e.preventDefault()}
            onDrop={(e) => {
              e.preventDefault();
              e.stopPropagation();
              setFiles((f) => [...f, ...e.dataTransfer.files]);
            }}
          >
            {files.length ? files.map((f) => <div key={f.name + f.size}>{f.name}</div>) : "Drop files here or click to choose (TXT, YAML, INI, JSON, CSV, HCL, logs…; Bitvise .tlp experimental)"}
            <input
              ref={fileInput}
              type="file"
              multiple
              hidden
              onChange={(e) => setFiles((f) => [...f, ...(e.target.files ? [...e.target.files] : [])])}
            />
          </div>
          <Field label="…or paste text">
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
            <Field label="Inventory">
              <select value={invMode} onChange={(e) => setInvMode(e.target.value)}>
                <option value="__new">New inventory</option>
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
              <Field label="Inventory name (default: file name)">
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
            <button className="primary" disabled={busy || (!files.length && !pasted.trim())} onClick={run}>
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
