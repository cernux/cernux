import { useState } from "react";
import { api, errorMessage } from "../../api";
import { ask } from "../dialogs";
import type { StateView, LiveSource, LiveSourceSpec } from "../../types";
import { LiveSourceForm, LiveSourceRow, newSpec, specFromSource } from "../LiveSources";
import type { ToastFn } from "./types";

export function SourceFiles(props: { state: StateView; reload: () => void; toast: ToastFn }) {
  const st = props.state;
  const [busy, setBusy] = useState<string | null>(null);
  const [review, setReview] = useState<string | null>(null);
  const [checked, setChecked] = useState<string[]>([]);
  const [editing, setEditing] = useState<{ spec: LiveSourceSpec; source: LiveSource | null } | null>(null);
  const withFiles = st.inventories.filter((i) => i.source_files.length || (i.live_sources ?? []).length);
  const sync = async (invId: string, srcId: string, live = false) => {
    setBusy(srcId);
    try {
      const r = live ? await api.liveSourceSync(invId, srcId) : await api.sourceSync(invId, srcId);
      if (r.error) props.toast("error", `${r.file_name}: ${r.error}`);
      else props.toast("ok", `${r.file_name}: ${r.ip_count} hosts, ${r.added} new${r.missing ? `, ${r.missing} no longer listed` : ""}.`);
      props.reload();
    } catch (e) {
      props.toast("error", errorMessage(e));
    } finally {
      setBusy(null);
    }
  };
  const act = async (fn: () => Promise<unknown>) => {
    try {
      await fn();
      setChecked([]);
      props.reload();
    } catch (e) {
      props.toast("error", errorMessage(e));
    }
  };
  if (editing)
    return (
      <div className="settings-tab">
        <LiveSourceForm
          init={editing.spec}
          source={editing.source}
          state={st}
          toast={props.toast}
          onDone={async (saved) => {
            setEditing(null);
            props.reload();
            if (saved) await sync(saved[0], saved[1], true);
          }}
        />
      </div>
    );
  return (
    <div className="settings-tab">
      <p className="muted small">Synced while unlocked, read-only. Hosts that disappear are marked for review, never deleted.</p>
      <div className="actions">
        <button onClick={() => setEditing({ spec: newSpec("zabbix", st), source: null })}>+ Zabbix</button>
        <button onClick={() => setEditing({ spec: newSpec("proxmox", st), source: null })}>+ Proxmox VE</button>
      </div>
      {withFiles.length === 0 && <p>No sources yet. Add a server above or import files.</p>}
      {withFiles.map((inv) => {
        const missing = st.hosts.filter((h) => h.missing && h.inventory_ids.includes(inv.id));
        // Only hosts still shown: one may be listed again (a sync) after it was ticked.
        const sel = missing.map((h) => h.id).filter((id) => checked.includes(id));
        return (
          <div key={inv.id} className="provider-block">
            <b>{inv.name}</b>
            {(inv.live_sources ?? []).map((l) => (
              <LiveSourceRow
                key={l.id}
                inv={inv}
                src={l}
                busy={busy === l.id}
                onSync={() => sync(inv.id, l.id, true)}
                onEdit={() => setEditing({ spec: specFromSource(l), source: l })}
                reload={props.reload}
                toast={props.toast}
              />
            ))}
            {inv.source_files.map((f) => (
              <div key={f.id} className="source-row">
                <div className="grow">
                  <div>
                    {f.name} <span className="muted small">· {f.ip_count} IP{f.ip_count === 1 ? "" : "s"} · synced {new Date(f.last_sync * 1000).toLocaleString()}</span>
                  </div>
                  <div className="mono small muted" title={f.path}>
                    {f.path}
                  </div>
                  {f.error && <div className="error small">{f.error}</div>}
                </div>
                <button disabled={busy === f.id} onClick={() => sync(inv.id, f.id)}>
                  {busy === f.id ? "Syncing…" : "Sync"}
                </button>
                <button
                  className="danger"
                  onClick={async () => {
                    if (await ask(`Stop syncing ${f.name}? Its hosts stay in "${inv.name}".`, { ok: "Stop syncing" })) act(() => api.sourceRemove(inv.id, f.id));
                  }}
                >
                  Remove
                </button>
              </div>
            ))}
            {missing.length > 0 && (
              <div className="warn-text small">
                {missing.length} host(s) no longer listed.{" "}
                <button className="link" onClick={() => (setReview(review === inv.id ? null : inv.id), setChecked(missing.map((h) => h.id)))}>
                  {review === inv.id ? "Hide" : "Review"}
                </button>
              </div>
            )}
            {review === inv.id && missing.length > 0 && (
              <div>
                {missing.map((h) => (
                  <label key={h.id} className="check small">
                    <input
                      type="checkbox"
                      checked={checked.includes(h.id)}
                      onChange={(e) => setChecked(e.target.checked ? [...checked, h.id] : checked.filter((x) => x !== h.id))}
                    />
                    <span className="mono">{h.address}</span> {h.label ?? h.entry_title ?? ""}
                  </label>
                ))}
                <div className="actions">
                  <button className="danger" disabled={!sel.length} onClick={() => act(() => api.inventoryRemoveHosts(inv.id, sel))}>
                    Remove selected from “{inv.name}”
                  </button>
                  <button disabled={!sel.length} onClick={() => act(() => api.hostsKeep(sel))}>
                    Keep selected
                  </button>
                </div>
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}
