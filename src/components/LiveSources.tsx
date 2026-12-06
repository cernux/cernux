import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorMessage } from "../api";
import { ask } from "./dialogs";
import { Field, SecretInput } from "./ui";
import type { Inventory, LiveSource, LiveSourceKind, LiveSourceSpec, LiveTestResult, StateView } from "../types";

type ToastFn = (k: "info" | "error" | "ok", t: string) => void;

export const LIVE_LABEL: Record<LiveSourceKind, string> = { zabbix: "Zabbix", proxmox: "Proxmox VE" };

const SYNC_CHOICES: [number, string][] = [
  [0, "Only when I click Sync"],
  [15, "Every 15 minutes"],
  [30, "Every 30 minutes"],
  [60, "Every hour"],
  [240, "Every 4 hours"],
  [1440, "Once a day"],
];

function ago(secs: number): string {
  if (!secs) return "never synced";
  const d = Math.max(0, Date.now() / 1000 - secs);
  if (d < 90) return "synced just now";
  if (d < 5400) return `synced ${Math.round(d / 60)} min ago`;
  if (d < 129600) return `synced ${Math.round(d / 3600)} h ago`;
  return `synced ${new Date(secs * 1000).toLocaleDateString()}`;
}

/** Fingerprint stored as hex -> "AB:CD:..." for display. */
function prettyFingerprint(hex: string | null): string {
  if (!hex) return "";
  if (hex.includes(":")) return hex.toUpperCase();
  return (hex.match(/.{2}/g) ?? []).join(":").toUpperCase();
}

export function specFromSource(l: LiveSource): LiveSourceSpec {
  return {
    id: l.id,
    inventory_id: null,
    context_id: null,
    new_context_name: null,
    list_name: null,
    kind: l.kind,
    name: l.name,
    url: l.url,
    token_id: l.token_id,
    filter: l.filter,
    ca_cert_path: l.ca_cert_path,
    cert_sha256: l.cert_sha256,
    sync_minutes: l.sync_minutes,
  };
}

export function newSpec(kind: LiveSourceKind, st: StateView): LiveSourceSpec {
  return {
    id: null,
    inventory_id: null,
    context_id: st.contexts[0]?.id ?? null,
    new_context_name: null,
    list_name: null,
    kind,
    name: LIVE_LABEL[kind],
    url: "",
    token_id: null,
    filter: [],
    ca_cert_path: null,
    cert_sha256: null,
    sync_minutes: 30,
  };
}

/** One server in Settings > Sources. */
export function LiveSourceRow(props: { inv: Inventory; src: LiveSource; busy: boolean; onSync: () => void; onEdit: () => void; reload: () => void; toast: ToastFn }) {
  const l = props.src;
  const every = SYNC_CHOICES.find(([m]) => m === l.sync_minutes)?.[1].toLowerCase() ?? `every ${l.sync_minutes} min`;
  return (
    <div className="source-row">
      <div className="grow">
        <div>
          {l.name}{" "}
          <span className="muted small">
            · {LIVE_LABEL[l.kind]} · {l.ip_count} host{l.ip_count === 1 ? "" : "s"}
            {l.skipped > 0 && ` (+${l.skipped} without an address)`} · {ago(l.last_sync)} · {l.sync_minutes ? every : "manual sync"}
          </span>
        </div>
        <div className="mono small muted" title={l.url}>
          {l.url}
        </div>
        {!l.has_token && <div className="warn-text small">No API token: edit the source and enter it.</div>}
        {l.error && <div className="error small">{l.error}</div>}
      </div>
      <button disabled={props.busy} onClick={props.onSync}>
        {props.busy ? "Syncing…" : "Sync"}
      </button>
      <button onClick={props.onEdit}>Edit</button>
      <button
        className="danger"
        onClick={async () => {
          if (!(await ask(`Stop syncing ${l.name}? Its hosts stay in "${props.inv.name}" and the token is deleted.`, { ok: "Stop syncing" }))) return;
          try {
            await api.liveSourceRemove(props.inv.id, l.id);
            props.reload();
          } catch (e) {
            props.toast("error", errorMessage(e));
          }
        }}
      >
        Remove
      </button>
    </div>
  );
}

/** Fingerprint in any accepted form -> plain lowercase hex, to compare. */
function fpKey(s: string | null): string {
  return (s ?? "").replace(/^sha256:/i, "").replace(/[\s:-]/g, "").toLowerCase();
}

/**
 * The saved token is only sent to the server, token ID and trust settings it was entered for
 * (the backend drops it when one of them changes).
 */
export function tokenScopeChanged(spec: LiveSourceSpec, saved: LiveSource): boolean {
  const t = (s: string | null | undefined) => (s ?? "").trim();
  return (
    t(spec.url) !== t(saved.url) ||
    (spec.kind === "proxmox" && t(spec.token_id) !== t(saved.token_id)) ||
    t(spec.ca_cert_path) !== t(saved.ca_cert_path) ||
    fpKey(spec.cert_sha256) !== fpKey(saved.cert_sha256)
  );
}

/** Add or edit a Zabbix / Proxmox VE source: test it, confirm a self-signed certificate, save. */
export function LiveSourceForm(props: { init: LiveSourceSpec; source: LiveSource | null; state: StateView; onDone: (saved: [string, string] | null) => void; toast: ToastFn }) {
  const st = props.state;
  const [spec, setSpec] = useState<LiveSourceSpec>(props.init);
  const [filterText, setFilterText] = useState(props.init.filter.join(", "));
  const [token, setToken] = useState("");
  const [test, setTest] = useState<LiveTestResult | null>(null);
  const [busy, setBusy] = useState<"test" | "save" | null>(null);
  const isNew = spec.id === null;
  const zbx = spec.kind === "zabbix";
  // Editing: the saved token stays only while the server and trust settings stay the same.
  const savedToken = !!props.source?.has_token;
  const retype = savedToken && props.source !== null && tokenScopeChanged(spec, props.source);
  const set = (patch: Partial<LiveSourceSpec>) => {
    setSpec((s) => ({ ...s, ...patch }));
    setTest(null);
  };
  const current = (): LiveSourceSpec => ({
    ...spec,
    filter: filterText
      .split(",")
      .map((f) => f.trim())
      .filter(Boolean),
  });

  const runTest = async (s: LiveSourceSpec = current()) => {
    setBusy("test");
    setTest(null);
    try {
      setTest(await api.liveSourceTest(s, token || null));
    } catch (e) {
      setTest({ ok: false, count: 0, skipped: 0, sample: [], error: errorMessage(e), fingerprint: null, cert_changed: false });
    } finally {
      setBusy(null);
    }
  };

  const trust = async (fp: string) => {
    const s = { ...current(), cert_sha256: fp };
    setSpec(s);
    await runTest(s);
  };

  const saveIt = async () => {
    setBusy("save");
    try {
      const saved = await api.liveSourceSave(current(), token || null);
      setToken("");
      props.onDone(saved);
    } catch (e) {
      props.toast("error", errorMessage(e));
    } finally {
      setBusy(null);
    }
  };

  const contexts = st.contexts;
  return (
    <div className="live-form">
      <h3>{isNew ? `Add ${LIVE_LABEL[spec.kind]}` : `Edit ${props.source?.name ?? LIVE_LABEL[spec.kind]}`}</h3>
      <p className="small muted">
        {zbx
          ? "Cernux lists the hosts Zabbix monitors, with their name and the address of their main interface, and keeps the list in sync. It only reads; nothing is changed in Zabbix."
          : "Cernux lists the virtual machines and containers of Proxmox VE, with their name and IP address, and keeps the list in sync. It only reads; nothing is changed in Proxmox."}
      </p>
      <div className="row top">
        <Field label="Name">
          <input value={spec.name} onChange={(e) => set({ name: e.target.value })} />
        </Field>
        <Field label="Server address" hint={zbx ? "The address of the Zabbix web interface." : "Usually port 8006."}>
          <input
            value={spec.url}
            onChange={(e) => set({ url: e.target.value })}
            className="mono"
            placeholder={zbx ? "https://zabbix.example.com/zabbix" : "https://pve.example.com:8006"}
          />
        </Field>
      </div>
      <div className="row top">
        {!zbx && (
          <Field label="Token ID" hint="user@realm!tokenname">
            <input value={spec.token_id ?? ""} onChange={(e) => set({ token_id: e.target.value })} className="mono" placeholder="cernux@pve!sync" />
          </Field>
        )}
        <SecretInput
          label={zbx ? "API token" : "Token secret"}
          value={token}
          onChange={(v) => (setToken(v), setTest(null))}
          placeholder={savedToken && !retype ? "saved; leave empty to keep it" : ""}
        />
      </div>
      {retype && !token && (
        <p className="warn-text small">
          The address, token ID or trusted certificate changed: enter the token again. The saved one is only sent to the server it was entered for, and is
          deleted when you save.
        </p>
      )}
      <small className="hint">
        {zbx
          ? "In Zabbix: User settings › API tokens › Create API token (Zabbix 5.4 or later). A user who can read the host groups you want is enough."
          : "In Proxmox: Datacenter › Permissions › API Tokens › Add. Give it the PVEAuditor role on / (read only). For the addresses of virtual machines, the QEMU guest agent must run in them, and the token needs VM.GuestAgent.Audit (Proxmox VE 9) or VM.Monitor (8)."}
      </small>
      <div className="row top">
        <Field label={zbx ? "Only these host groups (optional)" : "Only these tags or pools (optional)"} hint={zbx ? "Comma-separated, e.g. Linux servers, Web" : "Comma-separated, e.g. web, prod, pool:infra"}>
          <input value={filterText} onChange={(e) => (setFilterText(e.target.value), setTest(null))} />
        </Field>
        <Field label="Keep in sync">
          <select value={spec.sync_minutes} onChange={(e) => set({ sync_minutes: Number(e.target.value) })}>
            {SYNC_CHOICES.map(([m, l]) => (
              <option key={m} value={m}>
                {l}
              </option>
            ))}
          </select>
        </Field>
      </div>
      <div className="row">
        <Field label="CA certificate file (optional)">
          <input value={spec.ca_cert_path ?? ""} onChange={(e) => set({ ca_cert_path: e.target.value || null })} className="mono" />
        </Field>
        <button
          onClick={async () => {
            const f = await open({ multiple: false, directory: false, title: "Select the CA certificate", filters: [{ name: "Certificates", extensions: ["pem", "crt", "cer", "der"] }] });
            if (typeof f === "string") set({ ca_cert_path: f });
          }}
        >
          Browse…
        </button>
      </div>
      <small className="hint">Only for a certificate from your company's own authority that this computer does not trust yet.</small>
      {spec.cert_sha256 && (
        <p className="small">
          Trusted certificate (confirmed by you): <span className="mono">{prettyFingerprint(spec.cert_sha256)}</span>{" "}
          <button className="link" onClick={() => set({ cert_sha256: null })}>
            Forget
          </button>
        </p>
      )}
      {isNew && (
        <div className="row top">
          <Field label="Show the hosts in">
            <select value={spec.inventory_id ?? "__new"} onChange={(e) => set({ inventory_id: e.target.value === "__new" ? null : e.target.value })}>
              <option value="__new">A new list named “{spec.list_name || spec.name}”</option>
              {st.inventories.map((i) => (
                <option key={i.id} value={i.id}>
                  The list “{i.name}”
                </option>
              ))}
            </select>
          </Field>
          {spec.inventory_id === null && (
            <Field label="Context" hint="The same IP in two contexts is treated as two different machines.">
              <select
                value={spec.context_id ?? "__new"}
                onChange={(e) => set({ context_id: e.target.value === "__new" ? null : e.target.value, new_context_name: null })}
              >
                {contexts.map((c) => (
                  <option key={c.id} value={c.id}>
                    {c.name}
                  </option>
                ))}
                <option value="__new">New context…</option>
              </select>
            </Field>
          )}
          {spec.inventory_id === null && spec.context_id === null && (
            <Field label="New context name">
              <input value={spec.new_context_name ?? ""} onChange={(e) => set({ new_context_name: e.target.value || null })} placeholder="e.g. Production" />
            </Field>
          )}
        </div>
      )}
      {test && test.ok && (
        <p className="ok-text small">
          Connected. {test.count} host{test.count === 1 ? "" : "s"} found{test.skipped > 0 && `, ${test.skipped} without an address`}
          {test.sample.length > 0 && `: ${test.sample.join(", ")}${test.count > test.sample.length ? ", …" : ""}`}
        </p>
      )}
      {test && !test.ok && !test.fingerprint && <p className="error small">{test.error}</p>}
      {test && test.fingerprint && (
        <div className="provider-block">
          <p className={test.cert_changed ? "error small" : "warn-text small"}>
            {test.cert_changed
              ? "The server's certificate changed since you confirmed it. This can be a renewal, or someone in between. Check it on the server before trusting it."
              : "This computer does not trust the server's certificate (self-signed, or from your company's own authority)."}
          </p>
          <p className="small">
            Its SHA-256 fingerprint is
            <br />
            <span className="mono">{test.fingerprint}</span>
          </p>
          <p className="small muted">
            {zbx
              ? "Compare it with the certificate of the Zabbix server (ask its administrator, or look at the certificate in your browser)."
              : "Compare it with Proxmox: select the node › System › Certificates, and look at the fingerprint of pve-ssl.pem (or your own certificate)."}{" "}
            Only trust it if both are identical.
          </p>
          <div className="actions">
            <button onClick={() => trust(test.fingerprint!)}>They are identical: trust this certificate</button>
          </div>
        </div>
      )}
      <div className="actions">
        <button disabled={busy !== null || !spec.url.trim()} onClick={() => runTest()}>
          {busy === "test" ? "Testing…" : "Test connection"}
        </button>
        <button className="primary" disabled={busy !== null || !spec.url.trim() || ((isNew || retype) && !token)} onClick={saveIt}>
          {busy === "save" ? "Saving…" : "Save"}
        </button>
        <button onClick={() => props.onDone(null)}>Cancel</button>
      </div>
    </div>
  );
}
