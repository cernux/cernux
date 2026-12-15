import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorMessage } from "../../api";
import { ask } from "../dialogs";
import type { ProviderKind, ProviderView, StateView } from "../../types";
import { Field, SecretInput, StateBadge } from "../ui";
import type { ToastFn } from "./types";

const KIND_LABEL: Record<ProviderKind, string> = {
  keepassxc: "KeePassXC",
  keepass2_natmsg: "KeePass 2 + KeePassNatMsg (experimental)",
  bitwarden: "Bitwarden / Vaultwarden (bw CLI)",
  onepassword: "1Password (op CLI)",
  passbolt: "Passbolt (passbolt CLI)",
};

export function Providers(props: { state: StateView; reload: () => void; toast: ToastFn }) {
  const [editing, setEditing] = useState<ProviderView | { kind: ProviderKind } | null>(null);
  const [status, setStatus] = useState<Record<string, { state: string; message: string | null; action: string | null }>>({});
  const [pw, setPw] = useState<Record<string, string>>({});
  // Managers with something running (one does not free the buttons of another).
  const [busy, setBusyList] = useState<string[]>([]);
  const setBusy = (id: string, on: boolean) => setBusyList((b) => (on ? [...b, id] : b.filter((_, i) => i !== b.indexOf(id))));
  const fail = (e: unknown) => props.toast("error", errorMessage(e));
  const lock = (id: string) =>
    api
      .providerLock(id)
      .then(() => check(id))
      .catch(fail);

  const check = async (id: string) => {
    setBusy(id, true);
    try {
      const s = await api.providerStatus(id);
      setStatus((m) => ({ ...m, [id]: s }));
    } catch (e) {
      props.toast("error", errorMessage(e));
    } finally {
      setBusy(id, false);
    }
  };
  const auth = async (p: ProviderView, password: string | null) => {
    if (busy.includes(p.id) || password === "") return;
    setBusy(p.id, true);
    if (password === null) props.toast("info", `Approve the request in ${p.name}.`);
    try {
      const out = await api.providerAuthenticate(p.id, password);
      props.toast(out.state === "READY" ? "ok" : "error", out.message ?? out.state);
      props.reload();
    } catch (e) {
      props.toast("error", errorMessage(e));
    } finally {
      setPw((m) => ({ ...m, [p.id]: "" }));
      setBusy(p.id, false);
      check(p.id);
    }
  };

  if (editing) return <ProviderForm init={editing} onDone={() => (setEditing(null), props.reload())} toast={props.toast} />;

  return (
    <div className="settings-tab">
      <p className="muted small">Only entry references are stored; master passwords only if you opt in.</p>
      {props.state.providers.length === 0 && <p>No password manager configured yet.</p>}
      {props.state.providers.map((p) => {
        const s = status[p.id];
        return (
          <div key={p.id} className="provider-block">
            <div className="provider-head">
              <b>{p.name}</b> <span className="muted small">{KIND_LABEL[p.kind]}</span> {!p.enabled && <span className="badge warn">disabled</span>}
              {s && <StateBadge state={s.state} />}
            </div>
            {s?.message && <div className="muted small">{s.message}</div>}
            <div className="provider-actions">
              <button disabled={busy.includes(p.id)} onClick={() => check(p.id)}>
                Check status
              </button>
              {p.kind === "onepassword" && (
                <>
                  <button disabled={busy.includes(p.id)} onClick={() => auth(p, null)}>
                    {busy.includes(p.id) ? "Waiting for 1Password…" : "Sign in"}
                  </button>
                  <button onClick={() => lock(p.id)}>Sign out</button>
                </>
              )}
              {(p.kind === "keepassxc" || p.kind === "keepass2_natmsg") && (
                <>
                  <button disabled={busy.includes(p.id)} onClick={() => auth(p, null)}>
                    {p.paired_databases ? "Pair another database" : "Pair"}
                  </button>
                  {p.paired_databases > 0 && (
                    <button
                      onClick={async () => {
                        if (!(await ask("Forget all pairings with this KeePass? Also remove them in KeePass.", { ok: "Forget", danger: true }))) return;
                        await api.providerForgetPairing(p.id).catch((e) => props.toast("error", errorMessage(e)));
                        props.reload();
                      }}
                    >
                      Forget pairing ({p.paired_databases})
                    </button>
                  )}
                </>
              )}
              {(p.kind === "bitwarden" || p.kind === "passbolt") && (
                <>
                  <SecretInput
                    value={pw[p.id] ?? ""}
                    onChange={(v) => setPw((m) => ({ ...m, [p.id]: v }))}
                    placeholder={p.kind === "passbolt" ? "Passbolt passphrase" : "Bitwarden master password"}
                    onEnter={() => auth(p, pw[p.id] ?? "")}
                  />
                  <button disabled={busy.includes(p.id) || !pw[p.id]} onClick={() => auth(p, pw[p.id] ?? "")}>
                    Unlock
                  </button>
                  <button onClick={() => lock(p.id)}>Lock</button>
                </>
              )}
              <button onClick={() => setEditing(p)}>Edit</button>
              <button
                className="danger"
                onClick={async () => {
                  if (!(await ask(`Remove ${p.name}? Hosts using its entries will need a new entry.`, { ok: "Remove", danger: true }))) return;
                  await api.providerDelete(p.id).catch((e) => props.toast("error", errorMessage(e)));
                  props.reload();
                }}
              >
                Remove
              </button>
            </div>
          </div>
        );
      })}
      <div className="actions">
        <button onClick={() => setEditing({ kind: "keepassxc" })}>+ KeePassXC</button>
        <button onClick={() => setEditing({ kind: "bitwarden" })}>+ Bitwarden / Vaultwarden</button>
        <button onClick={() => setEditing({ kind: "keepass2_natmsg" })}>+ KeePass 2 (KeePassNatMsg)</button>
        <button onClick={() => setEditing({ kind: "onepassword" })}>+ 1Password</button>
        <button onClick={() => setEditing({ kind: "passbolt" })}>+ Passbolt</button>
      </div>
    </div>
  );
}

function ProviderForm(props: { init: ProviderView | { kind: ProviderKind }; onDone: () => void; toast: ToastFn }) {
  const existing = "id" in props.init ? props.init : null;
  const kind = props.init.kind;
  const [name, setName] = useState(existing?.name ?? KIND_LABEL[kind].split(" (")[0]);
  const [enabled, setEnabled] = useState(existing?.enabled ?? true);
  const [endpoint, setEndpoint] = useState(existing?.endpoint ?? "");
  const [serverUrl, setServerUrl] = useState(existing?.server_url ?? "");
  const [cliPath, setCliPath] = useState(existing?.cli_path ?? "");
  const [caPath, setCaPath] = useState(existing?.ca_cert_path ?? "");
  const [systemCa, setSystemCa] = useState(existing?.use_system_ca ?? true);
  const [rememberMaster, setRememberMaster] = useState(existing?.remember_master_password ?? false);
  const [clientId, setClientId] = useState("");
  const [clientSecret, setClientSecret] = useState("");
  const [account, setAccount] = useState(existing?.account ?? "");
  const [vault, setVault] = useState(existing?.vault ?? "");
  const [keyPath, setKeyPath] = useState(existing?.key_path ?? "");
  // The backend forgets stored credentials when the server, CA, bw executable or socket changes
  // (they must never reach a different server or program).
  const scopeChanged =
    !!existing &&
    ((endpoint || null) !== (existing.endpoint ?? null) ||
      (serverUrl || null) !== (existing.server_url ?? null) ||
      (cliPath || null) !== (existing.cli_path ?? null) ||
      (caPath || null) !== (existing.ca_cert_path ?? null) ||
      systemCa !== (existing.use_system_ca ?? true));

  const [saving, setSaving] = useState(false);
  const save = async () => {
    setSaving(true);
    try {
      await api.providerSave({
        id: existing?.id ?? null,
        kind,
        name,
        enabled,
        endpoint: endpoint || null,
        server_url: serverUrl || null,
        cli_path: cliPath || null,
        ca_cert_path: caPath || null,
        use_system_ca: systemCa,
        remember_master_password: kind === "bitwarden" && rememberMaster,
        client_id: clientId || null,
        client_secret: clientSecret || null,
        account: account || null,
        vault: vault || null,
        key_path: keyPath || null,
      });
      setClientSecret("");
      props.onDone();
    } catch (e) {
      props.toast("error", errorMessage(e));
      setSaving(false);
    }
  };

  return (
    <div>
      <h3>{existing ? `Edit ${existing.name}` : `Add ${KIND_LABEL[kind]}`}</h3>
      <div className="row">
        <Field label="Display name">
          <input value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <label className="check">
          <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} /> Enabled
        </label>
      </div>
      {(kind === "keepassxc" || kind === "keepass2_natmsg") && (
        <>
          <p className="small">
            {kind === "keepassxc"
              ? "Needs KeePassXC unlocked, with Browser Integration on. Tip: set the entry URL to ssh://<ip>."
              : "Needs KeePass 2 unlocked, with the KeePassNatMsg plugin. Experimental: not yet tested on a real installation."}
          </p>
          <Field label="Socket / named pipe (optional)">
            <input value={endpoint} onChange={(e) => setEndpoint(e.target.value)} className="mono" />
          </Field>
        </>
      )}
      {kind === "bitwarden" && (
        <>
          <p className="small">Uses the bw CLI in a separate data folder: your own bw login is untouched.</p>
          <Field label="Server URL (empty = Bitwarden cloud)">
            <input value={serverUrl} onChange={(e) => setServerUrl(e.target.value)} placeholder="https://vault.example.test" />
          </Field>
          <div className="row">
            <Field label={`Personal API key client_id${existing?.has_api_key ? " (stored; leave empty to keep)" : ""}`}>
              <input value={clientId} onChange={(e) => setClientId(e.target.value)} placeholder="user.xxxxxxxx-…" autoComplete="off" />
            </Field>
            <SecretInput label="client_secret" value={clientSecret} onChange={setClientSecret} />
          </div>
          <h3>Server certificate (self-hosted)</h3>
          <label className="check">
            <input type="checkbox" checked={systemCa} onChange={(e) => setSystemCa(e.target.checked)} />
            Trust system certificates
          </label>
          <small className="hint">Windows/macOS: needs bw on Node.js ≥ 22.19, else select a CA file.</small>
          <div className="row">
            <Field label="CA certificate file (optional)" hint="Your server's CA or self-signed certificate (PEM or DER).">
              <input value={caPath} onChange={(e) => setCaPath(e.target.value)} className="mono" />
            </Field>
            <button
              onClick={async () => {
                const f = await open({
                  multiple: false,
                  directory: false,
                  title: "Select CA certificate",
                  filters: [{ name: "Certificates", extensions: ["pem", "crt", "cer"] }],
                });
                if (typeof f === "string") setCaPath(f);
              }}
            >
              Browse…
            </button>
          </div>
          <h3>Bitwarden CLI</h3>
          <div className="row">
            <Field
              label="Path to the bw executable (optional)"
              hint="Windows: bw.exe, or bw.cmd if installed with npm."
            >
              <input value={cliPath} onChange={(e) => setCliPath(e.target.value)} className="mono" placeholder="auto" />
            </Field>
            <button
              onClick={async () => {
                const f = await open({ multiple: false, directory: false, title: "Select the bw executable" });
                if (typeof f === "string") setCliPath(f);
              }}
            >
              Browse…
            </button>
          </div>
          <p className="muted small">An API key login is not equivalent to two-factor authentication.</p>
          <h3>Master password</h3>
          <label className="check">
            <input type="checkbox" checked={rememberMaster} onChange={(e) => setRememberMaster(e.target.checked)} />
            Remember master password (not recommended)
          </label>
          {rememberMaster && (
            <p className="warn-text small">
              Stored in the vault to unlock Bitwarden automatically. Anyone with a copy of the vault <b>and</b> your master password
              could sign in to your Bitwarden account. Saved at the next unlock
              {existing?.has_master_password ? " (currently saved)" : ""}; unticking deletes it.
            </p>
          )}
        </>
      )}
      {kind === "onepassword" && (
        <>
          <p className="small">
            Needs 1Password › Settings › Developer › “Integrate with 1Password CLI”. The app asks for your approval; Cernux never sees your
            1Password password. Tip: put <span className="mono">ssh://&lt;ip&gt;</span> in the entry's website field.
          </p>
          <div className="row">
            <Field label="Account (optional)" hint="Only with several accounts.">
              <input value={account} onChange={(e) => setAccount(e.target.value)} placeholder="my.1password.com" />
            </Field>
            <Field label="Vault (optional)" hint="Empty: all vaults.">
              <input value={vault} onChange={(e) => setVault(e.target.value)} placeholder="Servers" />
            </Field>
          </div>
        </>
      )}
      {kind === "passbolt" && (
        <>
          <p className="small">
            Uses go-passbolt-cli. The passphrase is kept in memory until Cernux locks, never stored. MFA is not supported yet.
          </p>
          <Field label="Server address">
            <input value={serverUrl} onChange={(e) => setServerUrl(e.target.value)} placeholder="https://passbolt.example.com" />
          </Field>
          <div className="row">
            <Field label="Private key file" hint="From your recovery kit, e.g. passbolt_private.asc.">
              <input value={keyPath} onChange={(e) => setKeyPath(e.target.value)} className="mono" />
            </Field>
            <button
              onClick={async () => {
                const f = await open({ multiple: false, directory: false, title: "Select your Passbolt private key", filters: [{ name: "OpenPGP key", extensions: ["asc", "txt", "key"] }] });
                if (typeof f === "string") setKeyPath(f);
              }}
            >
              Browse…
            </button>
          </div>
          <div className="row">
            <Field label="CA certificate file (optional, Linux)" hint="Windows/macOS: install the CA in the system instead.">
              <input value={caPath} onChange={(e) => setCaPath(e.target.value)} className="mono" />
            </Field>
          </div>
        </>
      )}
      {(kind === "onepassword" || kind === "passbolt") && (
        <div className="row">
          <Field label={`Path to the ${kind === "onepassword" ? "op" : "passbolt"} program (optional)`}>
            <input value={cliPath} onChange={(e) => setCliPath(e.target.value)} className="mono" placeholder="auto" />
          </Field>
          <button
            onClick={async () => {
              const f = await open({ multiple: false, directory: false, title: "Select the program" });
              if (typeof f === "string") setCliPath(f);
            }}
          >
            Browse…
          </button>
        </div>
      )}
      {scopeChanged && (kind === "bitwarden" || kind === "keepassxc" || kind === "keepass2_natmsg") && (
        <p className="warn-text small">
          {kind === "bitwarden"
            ? "Changing the server, certificates or bw path forgets the saved API key and master password: enter the API key again."
            : "Changing the socket / named pipe forgets the pairing: pair again after saving."}
        </p>
      )}
      <div className="actions">
        <button className="primary" disabled={saving} onClick={save}>
          Save
        </button>
        <button onClick={props.onDone}>Cancel</button>
      </div>
    </div>
  );
}
