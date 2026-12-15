import { useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorMessage } from "../api";
import { ask } from "./dialogs";
import { Field, SecretInput } from "./ui";
import type { Inventory, LiveSource, LiveSourceKind, LiveSourceSpec, LiveTestResult, StateView } from "../types";

type ToastFn = (k: "info" | "error" | "ok", t: string) => void;

export const LIVE_LABEL: Record<LiveSourceKind, string> = { zabbix: "Zabbix", proxmox: "Proxmox VE" };

const SYNC_CHOICES: [number, string][] = [
  [0, "Manually"],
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

/** One server in Settings › Lists. */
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
        {!l.has_token && <div className="warn-text small">No API token: edit the source.</div>}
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
  // A test's result belongs to what was tested: one that arrives after a change is dropped.
  const gen = useRef(0);
  const untested = () => {
    gen.current++;
    setTest(null);
  };
  const set = (patch: Partial<LiveSourceSpec>) => {
    setSpec((s) => ({ ...s, ...patch }));
    untested();
  };
  // A trusted certificate is one server's: another address starts without it (back to the saved
  // address, back to its certificate, unless the user forgot it here).
  const forgot = useRef(false);
  const setUrl = (url: string) => {
    const saved = props.source;
    const back = !!saved && !forgot.current && url.trim() === saved.url.trim();
    set({ url, cert_sha256: back ? saved.cert_sha256 : null });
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
    untested();
    const mine = gen.current;
    const show = (r: LiveTestResult) => mine === gen.current && setTest(r);
    try {
      show(await api.liveSourceTest(s, token || null));
    } catch (e) {
      show({ ok: false, count: 0, skipped: 0, sample: [], error: errorMessage(e), fingerprint: null, cert_changed: false });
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
          ? "Syncs the hosts Zabbix monitors (name, main interface address). Read-only."
          : "Syncs Proxmox VE virtual machines and containers (name, IP address). Read-only."}
      </p>
      <div className="row top">
        <Field label="Name">
          <input value={spec.name} onChange={(e) => set({ name: e.target.value })} />
        </Field>
        <Field label="Server address" hint={zbx ? "Zabbix web interface URL." : "Usually port 8006."}>
          <input
            value={spec.url}
            onChange={(e) => setUrl(e.target.value)}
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
          onChange={(v) => (setToken(v), untested())}
          placeholder={savedToken && !retype ? "saved; leave empty to keep it" : ""}
        />
      </div>
      {retype && !token && (
        <p className="warn-text small">
          Address, token ID or certificate changed: enter the token again. The saved one is not used and is deleted on save.
        </p>
      )}
      <small className="hint">
        {zbx
          ? "Zabbix 5.4+: User settings › API tokens. Read access to the host groups is enough."
          : "Datacenter › Permissions › API Tokens › Add, role PVEAuditor on /. VM addresses need the QEMU guest agent and VM.GuestAgent.Audit (PVE 9) or VM.Monitor (8)."}
      </small>
      <div className="row top">
        <Field label={zbx ? "Only these host groups" : "Only these tags or pools"} hint={zbx ? "Comma-separated, e.g. Linux servers" : "Comma-separated, e.g. prod, pool:infra"}>
          <input value={filterText} onChange={(e) => (setFilterText(e.target.value), untested())} />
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
      <small className="hint">Only for a private CA this computer does not trust.</small>
      {spec.cert_sha256 && (
        <p className="small">
          Trusted certificate: <span className="mono">{prettyFingerprint(spec.cert_sha256)}</span>{" "}
          <button className="link" onClick={() => ((forgot.current = true), set({ cert_sha256: null }))}>
            Forget
          </button>
        </p>
      )}
      {isNew && (
        <div className="row top">
          <Field label="Show hosts in">
            <select value={spec.inventory_id ?? "__new"} onChange={(e) => set({ inventory_id: e.target.value === "__new" ? null : e.target.value })}>
              <option value="__new">New list “{spec.list_name || spec.name}”</option>
              {st.inventories.map((i) => (
                <option key={i.id} value={i.id}>
                  {i.name}
                </option>
              ))}
            </select>
          </Field>
          {spec.inventory_id === null && (
            <Field label="Context" hint="The same IP in two contexts counts as two hosts.">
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
              ? "Certificate changed since you trusted it: a renewal or an interception. Verify it on the server."
              : "Untrusted certificate (self-signed or private CA)."}
          </p>
          <p className="small">
            SHA-256 fingerprint:
            <br />
            <span className="mono">{test.fingerprint}</span>
          </p>
          <p className="small muted">
            {zbx
              ? "Compare it with the Zabbix server's certificate, e.g. in your browser."
              : "Compare it in Proxmox: node › System › Certificates › pve-ssl.pem."}{" "}
            Trust it only if identical.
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
