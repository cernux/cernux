import { useEffect, useRef, useState } from "react";
import { TERM_FONTS, termFontStack } from "../fonts";
import {
  getOsc52,
  getTermFont,
  setTermFont,
  getTermFontSize,
  getTheme,
  getZoom,
  setOsc52,
  setTermFontSize,
  setTheme,
  setZoom,
  TERM_FONT_MAX,
  TERM_FONT_MIN,
  THEMES,
  ThemeName,
  ZOOM_MAX,
  ZOOM_MIN,
} from "../prefs";
import { open, save } from "@tauri-apps/plugin-dialog";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { api, errorMessage } from "../api";
import { ask, askText } from "./dialogs";
import { passwordStrength } from "../logic";
import { AI_KINDS, aiKindLabel } from "./Ai";
import type { AiClientView, AiKind, AiListening, AiSetupView, BackupSummary, Inventory, ProviderKind, ProviderView, Settings, StateView } from "../types";
import { Field, Modal, SecretInput, StateBadge } from "./ui";
import { IconTrash } from "./icons";
import { CernuxLogo, CernuxMark } from "./Brand";
import { BRAND } from "../brand";
import { LiveSourceForm, LiveSourceRow, newSpec, specFromSource } from "./LiveSources";
import type { LiveSource, LiveSourceSpec } from "../types";

type ToastFn = (k: "info" | "error" | "ok", t: string) => void;
const KIND_LABEL: Record<ProviderKind, string> = {
  keepassxc: "KeePassXC",
  keepass2_natmsg: "KeePass 2 + KeePassNatMsg (experimental)",
  bitwarden: "Bitwarden / Vaultwarden (bw CLI)",
  onepassword: "1Password (op CLI)",
  passbolt: "Passbolt (passbolt CLI)",
};

export default function SettingsDialog(props: { state: StateView; version: string; reload: () => void; toast: ToastFn; onClose: () => void }) {
  const [tab, setTab] = useState<"providers" | "contexts" | "sources" | "general" | "ai" | "hosts" | "backup" | "security" | "about">(
    "providers",
  );
  return (
    <Modal title="Settings" onClose={props.onClose} wide>
      <div className="settings-tabs">
        {(
          [
            ["providers", "Password managers"],
            ["contexts", "Contexts"],
            ["sources", "Sources"],
            ["general", "General"],
            ["ai", "AI assistants"],
            ["hosts", "Known hosts"],
            ["backup", "Backup"],
            ["security", "Security"],
            ["about", "About"],
          ] as const
        ).map(([k, l]) => (
          <button key={k} className={tab === k ? "active" : ""} onClick={() => setTab(k)}>
            {l}
          </button>
        ))}
      </div>
      {tab === "providers" && <Providers {...props} />}
      {tab === "contexts" && <Contexts {...props} />}
      {tab === "sources" && <SourceFiles {...props} />}
      {tab === "general" && <General {...props} />}
      {tab === "ai" && <AiAssistants {...props} />}
      {tab === "hosts" && <KnownHosts {...props} />}
      {tab === "backup" && <Backup {...props} />}
      {tab === "security" && <Security {...props} />}
      {tab === "about" && <About version={props.version} />}
    </Modal>
  );
}

function Providers(props: { state: StateView; reload: () => void; toast: ToastFn }) {
  const [editing, setEditing] = useState<ProviderView | { kind: ProviderKind } | null>(null);
  const [status, setStatus] = useState<Record<string, { state: string; message: string | null; action: string | null }>>({});
  const [pw, setPw] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState<string | null>(null);

  const check = async (id: string) => {
    setBusy(id);
    try {
      const s = await api.providerStatus(id);
      setStatus((m) => ({ ...m, [id]: s }));
    } catch (e) {
      props.toast("error", errorMessage(e));
    } finally {
      setBusy(null);
    }
  };
  const auth = async (p: ProviderView, password: string | null) => {
    setBusy(p.id);
    if (password === null) props.toast("info", `Approve the request in ${p.name}.`);
    try {
      const out = await api.providerAuthenticate(p.id, password);
      props.toast(out.state === "READY" ? "ok" : "error", out.message ?? out.state);
      props.reload();
    } catch (e) {
      props.toast("error", errorMessage(e));
    } finally {
      setPw((m) => ({ ...m, [p.id]: "" }));
      setBusy(null);
      check(p.id);
    }
  };

  if (editing) return <ProviderForm init={editing} onDone={() => (setEditing(null), props.reload())} toast={props.toast} />;

  return (
    <div className="settings-tab">
      <p className="muted small">
        Cernux never copies your vaults: only references to entries are remembered. Master passwords are not stored (except the
        Bitwarden/Vaultwarden one, only if you enable “Remember the master password”).
      </p>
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
              <button disabled={busy === p.id} onClick={() => check(p.id)}>
                Check status
              </button>
              {p.kind === "onepassword" && (
                <>
                  <button disabled={busy === p.id} onClick={() => auth(p, null)}>
                    {busy === p.id ? "Waiting for 1Password…" : "Sign in"}
                  </button>
                  <button onClick={() => api.providerLock(p.id).then(() => check(p.id))}>Sign out</button>
                </>
              )}
              {(p.kind === "keepassxc" || p.kind === "keepass2_natmsg") && (
                <>
                  <button disabled={busy === p.id} onClick={() => auth(p, null)}>
                    {p.paired_databases ? "Pair another database" : "Pair"}
                  </button>
                  {p.paired_databases > 0 && (
                    <button
                      onClick={async () => {
                        if (!(await ask("Forget all pairings with this KeePass instance? (Also remove them inside KeePass.)", { ok: "Forget", danger: true }))) return;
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
                  <button disabled={busy === p.id || !pw[p.id]} onClick={() => auth(p, pw[p.id] ?? "")}>
                    Unlock
                  </button>
                  <button onClick={() => api.providerLock(p.id).then(() => check(p.id))}>Lock</button>
                </>
              )}
              <button onClick={() => setEditing(p)}>Edit</button>
              <button
                className="danger"
                onClick={async () => {
                  if (!(await ask(`Remove ${p.name}? Hosts associated with it will need a new association.`, { ok: "Remove", danger: true }))) return;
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

  const save = async () => {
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
              ? "Requirements: KeePassXC running, database unlocked, and Settings → Browser Integration enabled. Pairing shows a KeePassXC dialog where you approve and name Cernux. Recommended: put ssh://<ip> in the entry's URL field."
              : "Requirements: KeePass 2 running with the KeePassNatMsg plugin and the database unlocked. This integration is experimental and has not yet been validated against a real installation."}
          </p>
          <Field label="Socket / named pipe override (optional)" hint="Leave empty to use the standard locations.">
            <input value={endpoint} onChange={(e) => setEndpoint(e.target.value)} className="mono" />
          </Field>
        </>
      )}
      {kind === "bitwarden" && (
        <>
          <p className="small">
            Uses the official Bitwarden CLI (bw) in an isolated, temporary data folder: your own CLI login is never touched. The personal API key
            only authenticates; your master password is asked when the vault must be unlocked and is never stored.
          </p>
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
            Trust the certificates installed in the operating system
          </label>
          <small className="hint">
            Linux: uses the system bundle (e.g. /etc/ssl/certs/ca-certificates.crt, after update-ca-certificates). Windows/macOS: needs a
            bw CLI built on Node.js ≥ 22.19 — if it still fails, select the CA file below.
          </small>
          <div className="row">
            <Field label="CA certificate file (optional)" hint="The CA that signed your Vaultwarden certificate, or the self-signed certificate itself (.crt/.cer/.pem, PEM or DER).">
              <input value={caPath} onChange={(e) => setCaPath(e.target.value)} className="mono" />
            </Field>
            <button
              onClick={async () => {
                const f = await open({
                  multiple: false,
                  directory: false,
                  title: "Select CA certificate (PEM)",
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
              hint="Leave empty to find it automatically. Windows: bw.exe (or bw.cmd if installed with npm). Not the certificate."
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
            Remember the Bitwarden/Vaultwarden master password in Cernux (not recommended)
          </label>
          {rememberMaster && (
            <p className="warn-text small">
              Your Bitwarden/Vaultwarden master password will be kept inside Cernux's encrypted data and used to unlock Bitwarden
              automatically when a credential is needed. Cernux never displays it. Risk: someone who gets a copy of Cernux's
              data file <b>and</b> knows or guesses Cernux's master password could recover your Bitwarden master password and,
              with the API key also stored here, sign in to your Bitwarden account from anywhere. Use a strong Cernux master
              password. It is saved after the next successful unlock{existing?.has_master_password ? " (currently saved)" : ""};
              unticking deletes it.
            </p>
          )}
        </>
      )}
      {kind === "onepassword" && (
        <>
          <p className="small">
            Uses the official 1Password CLI (op) with the 1Password app: when Cernux needs a password, the 1Password app asks you to approve it
            (Touch ID, Windows Hello or your 1Password password). Cernux never sees your 1Password password. Turn on 1Password › Settings ›
            Developer › “Integrate with 1Password CLI”. Tip: put <span className="mono">ssh://&lt;ip&gt;</span> in the item's website field, or the IP in
            its title.
          </p>
          <div className="row">
            <Field label="Account (optional)" hint="Sign-in address, email or account ID, if you have several accounts.">
              <input value={account} onChange={(e) => setAccount(e.target.value)} placeholder="my.1password.com" />
            </Field>
            <Field label="Only this vault (optional)" hint="Empty: search every vault you can see.">
              <input value={vault} onChange={(e) => setVault(e.target.value)} placeholder="Servers" />
            </Field>
          </div>
        </>
      )}
      {kind === "passbolt" && (
        <>
          <p className="small">
            Uses the official Passbolt CLI (passbolt, from go-passbolt-cli). Cernux asks for your passphrase when it needs Passbolt, keeps it only in
            memory until it locks, and gives it to the CLI privately; it is never stored. Your private key stays in its file. Accounts with a second
            factor (MFA) are not supported yet.
          </p>
          <Field label="Server address">
            <input value={serverUrl} onChange={(e) => setServerUrl(e.target.value)} placeholder="https://passbolt.example.com" />
          </Field>
          <div className="row">
            <Field label="Private key file" hint="The .asc file from your account recovery kit (passbolt_private.asc).">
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
            <Field label="CA certificate file (optional, Linux)" hint="For a server certificate from your company's own authority. On Windows and macOS, install it in the system instead.">
              <input value={caPath} onChange={(e) => setCaPath(e.target.value)} className="mono" />
            </Field>
          </div>
        </>
      )}
      {(kind === "onepassword" || kind === "passbolt") && (
        <div className="row">
          <Field label={`Path to the ${kind === "onepassword" ? "op" : "passbolt"} program (optional)`} hint="Leave empty to find it automatically.">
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
            ? "Changing the server, the certificate settings or the bw executable forgets the stored API key and master password: enter the API key again above."
            : "Changing the socket / named pipe forgets the pairing: pair again after saving."}
        </p>
      )}
      <div className="actions">
        <button className="primary" onClick={save}>
          Save
        </button>
        <button onClick={props.onDone}>Cancel</button>
      </div>
    </div>
  );
}

/**
 * Contexts: one row per context (client / environment) with its name (click to rename), the
 * password managers its hosts may use (pills) and its lists (pills: click to rename, × deletes).
 * What contexts are for is said at the top: the same address in two contexts is two machines
 * (trusted server keys and entry associations are kept apart), and a context limits which
 * password managers are searched for its hosts.
 */
function Contexts(props: { state: StateView; reload: () => void; toast: ToastFn }) {
  const st = props.state;
  const upd = async (id: string, name: string, allowed: string[] | null) => {
    try {
      await api.contextUpdate(id, name, allowed);
      props.reload();
    } catch (e) {
      props.toast("error", errorMessage(e));
    }
  };
  return (
    <div className="settings-tab">
      <p className="muted small">
        A context is a client or environment. The same address in two contexts is two different machines (trusted server keys and entries
        are kept apart), and each context chooses which password managers may be searched for its hosts. With one environment, the
        automatic “Default” context is all you need.
      </p>
      {st.contexts.map((c) => {
        const lists = st.inventories.filter((i) => i.context_id === c.id);
        const all = c.allowed_providers === null;
        const allowed = c.allowed_providers ?? [];
        // Toggle one manager: from "all" it becomes "all except this one".
        const toggle = (pid: string) => {
          const base = all ? st.providers.map((p) => p.id) : allowed;
          upd(c.id, c.name, base.includes(pid) ? base.filter((x) => x !== pid) : [...base, pid]);
        };
        return (
          <div key={c.id} className="ctx-row">
            <InlineName
              value={c.name}
              className="ctx-name"
              label="Context name"
              onSave={(n) => api.contextUpdate(c.id, n, c.allowed_providers).then(props.reload)}
              toast={props.toast}
            />
            <div className="ctx-group">
              <span className="ctx-label">Password managers</span>
              {st.providers.length === 0 ? (
                <span className="muted small">none configured</span>
              ) : (
                <>
                  <button
                    className={all ? "pill-toggle on" : "pill-toggle"}
                    title="Every password manager, also those added later"
                    aria-pressed={all}
                    onClick={() => upd(c.id, c.name, all ? st.providers.map((p) => p.id) : null)}
                  >
                    All
                  </button>
                  {st.providers.map((p) => (
                    <button
                      key={p.id}
                      className={all ? "pill-toggle on dim" : allowed.includes(p.id) ? "pill-toggle on" : "pill-toggle"}
                      aria-pressed={all || allowed.includes(p.id)}
                      title={all ? "Included in All" : undefined}
                      onClick={() => toggle(p.id)}
                    >
                      {p.name}
                    </button>
                  ))}
                  {!all && allowed.length === 0 && <span className="warn-text small">none: credentials only by password or key</span>}
                </>
              )}
            </div>
            <div className="ctx-group">
              <span className="ctx-label">Lists</span>
              {lists.length === 0 && <span className="muted small">none</span>}
              {lists.map((i) => (
                <InventoryChip key={i.id} inv={i} reload={props.reload} toast={props.toast} />
              ))}
            </div>
            <button
              className="icon ctx-delete"
              title={lists.length ? "Delete its lists first" : `Delete context ${c.name}`}
              aria-label={`Delete context ${c.name}`}
              disabled={lists.length > 0}
              onClick={async () => {
                if (!(await ask(`Delete context ${c.name}?`, { ok: "Delete", danger: true }))) return;
                api
                  .contextDelete(c.id)
                  .then(props.reload)
                  .catch((e) => props.toast("error", errorMessage(e)));
              }}
            >
              <IconTrash />
            </button>
          </div>
        );
      })}
      <button
        onClick={async () => {
          const n = await askText("New context name");
          if (n) await api.contextCreate(n).then(props.reload).catch((e) => props.toast("error", errorMessage(e)));
        }}
      >
        + New context
      </button>
    </div>
  );
}

/** A name shown as text: click it to edit in place (Enter or leaving the field saves, Esc
 * cancels; an empty name is not saved). */
function InlineName(props: {
  value: string;
  className: string;
  label: string;
  onSave: (name: string) => Promise<unknown>;
  toast: ToastFn;
}) {
  const [editing, setEditing] = useState(false);
  const [name, setName] = useState(props.value);
  const done = useRef(false);
  const finish = async (save: boolean) => {
    if (done.current) return;
    done.current = true;
    setEditing(false);
    const n = name.trim();
    if (!save || !n || n === props.value) {
      setName(props.value);
      return;
    }
    try {
      await props.onSave(n);
    } catch (e) {
      setName(props.value);
      props.toast("error", errorMessage(e));
    }
  };
  if (editing)
    return (
      <input
        className={`inline-name-input ${props.className}-input`}
        aria-label={props.label}
        autoFocus
        value={name}
        maxLength={120}
        size={Math.max(4, [...name].length + 1)}
        onChange={(e) => setName(e.target.value)}
        onFocus={(e) => e.currentTarget.select()}
        onKeyDown={(e) => {
          if (e.key === "Enter") finish(true);
          else if (e.key === "Escape") {
            e.stopPropagation(); // do not close Settings
            finish(false);
          }
        }}
        onBlur={() => finish(true)}
      />
    );
  return (
    <button
      className={`inline-name ${props.className}`}
      onClick={() => {
        done.current = false;
        setName(props.value);
        setEditing(true);
      }}
    >
      {props.value}
    </button>
  );
}

/** Inventory pill: click the name to rename it in place; × deletes the inventory. */
function InventoryChip(props: { inv: Inventory; reload: () => void; toast: ToastFn }) {
  const { inv } = props;
  return (
    <span className="chip">
      <InlineName
        value={inv.name}
        className="chip-name"
        label="Inventory name"
        onSave={(n) => api.inventoryRename(inv.id, n).then(props.reload)}
        toast={props.toast}
      />
      <button
        className="icon"
        title="Delete inventory"
        aria-label={`Delete inventory ${inv.name}`}
        onClick={async () => {
          if (await ask(`Delete inventory ${inv.name}? Hosts only in this inventory are removed.`, { ok: "Delete", danger: true }))
            api
              .inventoryDelete(inv.id)
              .then(props.reload)
              .catch((e) => props.toast("error", errorMessage(e)));
        }}
      >
        ×
      </button>
    </span>
  );
}

function SourceFiles(props: { state: StateView; reload: () => void; toast: ToastFn }) {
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
      <p className="muted small">
        Lists stay up to date while Cernux is unlocked: imported files are checked every 15 seconds, Zabbix and Proxmox VE on the schedule
        you choose. New hosts are added; hosts that disappear are marked (purple dot) for you to review, never deleted on their own.
        Files and servers are only read, never changed.
      </p>
      <div className="actions">
        <button onClick={() => setEditing({ spec: newSpec("zabbix", st), source: null })}>+ Zabbix</button>
        <button onClick={() => setEditing({ spec: newSpec("proxmox", st), source: null })}>+ Proxmox VE</button>
      </div>
      {withFiles.length === 0 && <p>Nothing synced yet. Add Zabbix or Proxmox VE above, or import files with the Import button or by dropping them on the window.</p>}
      {withFiles.map((inv) => {
        const missing = st.hosts.filter((h) => h.missing && h.inventory_ids.includes(inv.id));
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
                {missing.length} host(s) no longer listed by these sources.{" "}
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
                  <button className="danger" disabled={!checked.length} onClick={() => act(() => api.inventoryRemoveHosts(inv.id, checked))}>
                    Remove selected from “{inv.name}”
                  </button>
                  <button disabled={!checked.length} onClick={() => act(() => api.hostsKeep(checked))}>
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

function Appearance() {
  const [theme, setThemeState] = useState<ThemeName>(getTheme());
  const [zoom, setZoomState] = useState(getZoom());
  useEffect(() => {
    // Ctrl +/- may change the scale while Settings is open (here or in another window).
    const update = () => setZoomState(getZoom());
    window.addEventListener("ui-zoom", update);
    return () => window.removeEventListener("ui-zoom", update);
  }, []);
  const z = (v: number) => {
    setZoom(v);
    setZoomState(getZoom());
  };
  return (
    <div className="provider-block">
      <b className="small">Appearance (this computer)</b>
      <div className="row">
        <Field label="Theme">
          <select
            value={theme}
            onChange={(e) => {
              setTheme(e.target.value as ThemeName);
              setThemeState(e.target.value as ThemeName);
            }}
          >
            {THEMES.map((t) => (
              <option key={t.id} value={t.id}>
                {t.label}
              </option>
            ))}
          </select>
        </Field>
        <Field label="App icon">
          <div
            className="row brand-preview"
            title="Follows the theme (where the system allows it); installers and shortcuts keep the official icon."
          >
            <CernuxMark size={32} background />
            <CernuxMark size={16} background />
          </div>
        </Field>
        <Field label="Interface scale (Ctrl + / Ctrl - / Ctrl 0)">
          <div className="row">
            <button onClick={() => z(zoom - 0.1)} disabled={zoom <= ZOOM_MIN}>
              −
            </button>
            <span className="mono">{Math.round(zoom * 100)}%</span>
            <button onClick={() => z(zoom + 0.1)} disabled={zoom >= ZOOM_MAX}>
              +
            </button>
            <button className="link" onClick={() => z(1)}>
              Reset
            </button>
          </div>
        </Field>
        <TermFont />
      </div>
      <TermFontFamily />
      <Osc52Pref />
    </div>
  );
}

/** Terminal font, with a preview in that font. */
function TermFontFamily() {
  const [id, setId] = useState(getTermFont());
  return (
    <div className="row">
      <Field label="Terminal font">
        <select
          value={id}
          onChange={(e) => {
            setTermFont(e.target.value);
            setId(e.target.value);
          }}
        >
          {TERM_FONTS.map((f) => (
            <option key={f.id} value={f.id}>
              {f.label}
            </option>
          ))}
        </select>
      </Field>
      <div className="font-preview" style={{ fontFamily: termFontStack(id) }} aria-label="Font preview">
        <div>
          user@server:~$ ls -la <b>/var/log</b>
        </div>
        <div>0O 1lI |{"{}"}[]() =&gt; café ─│╭╮█▓░</div>
      </div>
    </div>
  );
}

function Osc52Pref() {
  const [on, setOn] = useState(getOsc52());
  return (
    <>
      <label className="check">
        <input
          type="checkbox"
          checked={on}
          onChange={(e) => {
            setOsc52(e.target.checked);
            setOn(e.target.checked);
          }}
        />
        Let programs on the server copy to the clipboard (OSC 52, e.g. tmux, vim, mc)
      </label>
      <small className="hint">
        Only right after you click, select or type in that terminal, and a notice shows each copy. Reading your clipboard is never allowed.
        When off, the terminal asks each time. Holding Shift (Option on macOS) while selecting always uses the terminal's own selection.
      </small>
    </>
  );
}

function TermFont() {
  const [size, setSize] = useState(getTermFontSize());
  const f = (n: number) => {
    setTermFontSize(n);
    setSize(getTermFontSize());
  };
  return (
    <Field label="Terminal font size">
      <div className="row">
        <button onClick={() => f(size - 1)} disabled={size <= TERM_FONT_MIN}>
          −
        </button>
        <span className="mono">{size}px</span>
        <button onClick={() => f(size + 1)} disabled={size >= TERM_FONT_MAX}>
          +
        </button>
        <button className="link" onClick={() => f(13)}>
          Reset
        </button>
      </div>
    </Field>
  );
}

function General(props: { state: StateView; version: string; reload: () => void; toast: ToastFn }) {
  const [s, setS] = useState<Settings>(props.state.settings);
  const num = (k: keyof Settings) => (e: React.ChangeEvent<HTMLInputElement>) => setS({ ...s, [k]: Number(e.target.value.replace(/\D/g, "")) });
  return (
    <div className="settings-tab">
      <Appearance />
      <div className="row">
        <Field label="Auto-lock after inactivity (minutes)">
          <input value={s.auto_lock_minutes} onChange={num("auto_lock_minutes")} />
        </Field>
        <Field label="Default SSH port">
          <input value={s.default_port} onChange={num("default_port")} />
        </Field>
      </div>
      <div className="row">
        <Field label="SSH keepalive (seconds, 0 = off)">
          <input value={s.keepalive_secs} onChange={num("keepalive_secs")} />
        </Field>
        <Field label="Max import size (MiB)">
          <input value={s.max_import_mib} onChange={num("max_import_mib")} />
        </Field>
      </div>
      <label className="check">
        <input type="checkbox" checked={s.disconnect_on_lock} onChange={(e) => setS({ ...s, disconnect_on_lock: e.target.checked })} />
        Disconnect all SSH sessions when the app locks (otherwise they stay open in the background, without any interaction, until unlock)
      </label>
      <label className="check">
        <input type="checkbox" checked={s.check_updates} onChange={(e) => setS({ ...s, check_updates: e.target.checked })} />
        Check for updates once a day
      </label>
      <small className="hint">
        Cernux asks GitHub whether there is a newer version; nothing about you or your servers is sent. Updates are signed, and installing always
        waits for you.
      </small>
      <CheckNow version={props.version} />
      <div className="actions">
        <button
          className="primary"
          onClick={() =>
            api
              .settingsUpdate(s)
              .then(() => (props.toast("ok", "Saved."), props.reload()))
              .catch((e) => props.toast("error", errorMessage(e)))
          }
        >
          Save
        </button>
      </div>
    </div>
  );
}

/** AI assistants (Claude Code, Cursor...) through Cernux's MCP server (D43). */
function AiAssistants(props: { state: StateView; reload: () => void; toast: ToastFn }) {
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
  useEffect(() => {
    loadStatus();
  }, []);
  const fail = (e: unknown) => props.toast("error", errorMessage(e));
  const saveSettings = (change: Partial<Settings>) =>
    api
      .settingsUpdate({ ...settings, ...change })
      .then(() => {
        props.reload();
        window.setTimeout(loadStatus, 300);
      })
      .catch(fail);
  const add = () =>
    api
      .aiClientAdd(kind, name.trim() || aiKindLabel(kind))
      .then((id) => {
        setName("");
        props.reload();
        setOpen(id);
      })
      .catch(fail);
  return (
    <div className="settings-tab ai-tab">
      <p className="small">
        AI assistants on this computer (Claude Code, Claude Desktop, Cursor, VS Code, Gemini CLI, Codex or any MCP client) can use your SSH
        sessions through Cernux: each one runs commands in a tab of its own on the same connection and, only if you allow it, reads or types in
        your tab. Each assistant is registered here with its own key; each host has settings per assistant (Edit host); each session is
        authorized by you the first time an assistant uses it. No assistant ever sees your passwords.
      </p>
      <label className="check">
        <input type="checkbox" checked={settings.ai_enabled} onChange={(e) => saveSettings({ ai_enabled: e.target.checked })} />
        Allow AI assistants to connect
      </label>
      {status && (
        <small className={status.error ? "hint error" : "hint"}>
          {status.error
            ? `Not listening: ${status.error}`
            : status.listening
              ? "Listening (only for your user on this computer, and only for the assistants registered below)."
              : "Off: nothing listens."}
        </small>
      )}
      <label className="check">
        <input type="checkbox" checked={settings.ai_revoke_on_lock} onChange={(e) => saveSettings({ ai_revoke_on_lock: e.target.checked })} />
        Withdraw every authorization given to AI assistants when Cernux locks <span className="muted">(while it is locked they can do nothing anyway)</span>
      </label>
      <h3>Registered assistants</h3>
      {clients.length === 0 && <p className="small muted">None yet: add the assistant you use below, then set it up.</p>}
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
        <button onClick={add}>Add</button>
      </div>
      <small className="hint">The name is shown in Cernux's bars and on the assistant's terminal tab ("web01 · Claude Code").</small>
      <h3>Your responsibility</h3>
      <ul className="small ai-resp">
        <li>
          Read every command before you approve it: an approved command runs with your account on that server (as root in a root session) and can
          send data anywhere the server can reach.
        </li>
        <li>“Run without asking” lets that assistant run any command on that host for the whole session: keep it for hosts where that is acceptable.</li>
        <li>
          Do not let an assistant click Cernux for you (computer use, or commands on this computer): the approvals only protect you if you give them.
        </li>
        <li>
          What an assistant reads goes to its model's provider (or stays on this computer with a local model); the output of servers can try to
          mislead it. Keep each assistant's key private: a program that has it, running as your user on this computer, can connect as that
          assistant (it still needs your consent for each session).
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
            title="The current key stops working: set the assistant up again with the new one"
            onClick={async () => {
              if (!(await ask(`Make a new key for ${c.name}? The current one stops working at once: set ${c.name} up again.`, { ok: "New key" }))) return;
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
              if (!(await ask(`Remove ${c.name}? Its key stops working and its settings on every host are deleted.`, { ok: "Remove", danger: true }))) return;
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
      .then(() => props.toast("ok", "Saved: open it with Claude Desktop to install it, then delete the file (it contains the key)."))
      .catch((e) => props.toast("error", errorMessage(e)));
  };
  if (!view) return <p className="small muted">Loading…</p>;
  if (view.no_program) return <p className="small muted">The path of this program could not be found: this assistant cannot be set up from here.</p>;
  if (!view.setup) return <p className="small warn-text">This assistant has no key (a backup restored without credentials): make a new key, then set it up.</p>;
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
          <button onClick={saveBundle}>Save the extension (.mcpb)…</button>
        </div>
      )}
      <small className="hint">
        This contains {c.name}'s key: keep it private. It points to this copy of Cernux ({view.setup.exe}): set the assistant up again if you
        move it. Cernux must be open and unlocked for the assistant to use it.
      </small>
    </div>
  );
}

function CheckNow(props: { version: string }) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const check = () => {
    setBusy(true);
    setResult(null);
    api
      .updateCheck()
      .then((u) =>
        setResult({
          ok: true,
          text: u ? `Cernux ${u.version} is available: see the notice in the main window.` : `You have the latest version (${props.version}).`,
        }),
      )
      .catch((e) => setResult({ ok: false, text: errorMessage(e) }))
      .finally(() => setBusy(false));
  };
  return (
    <div className="row">
      <button onClick={check} disabled={busy}>
        {busy ? "Checking…" : "Check now"}
      </button>
      {result && <span className={result.ok ? "small" : "small error"}>{result.text}</span>}
    </div>
  );
}

function KnownHosts(props: { state: StateView; reload: () => void; toast: ToastFn }) {
  const ctxName = (id: string) => (id === "manual" ? "manual" : (props.state.contexts.find((c) => c.id === id)?.name ?? id));
  return (
    <div className="settings-tab">
      <p className="muted small">Server identities you confirmed. Remove an entry only after verifying a new key independently.</p>
      <table className="small">
        <thead>
          <tr>
            <th>Context</th>
            <th>Host</th>
            <th>Key</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {props.state.known_hosts.map((k) => (
            <tr key={k.scope + k.host + k.port}>
              <td>{ctxName(k.scope)}</td>
              <td className="mono">
                {k.host}:{k.port}
              </td>
              <td className="mono">
                {k.algorithm} {k.fingerprint}
              </td>
              <td>
                <button
                  className="danger"
                  onClick={async () => {
                    if (await ask(`Forget the key of ${k.host}:${k.port}?`, { ok: "Forget", danger: true }))
                      api
                        .knownHostRemove(k.scope, k.host, k.port)
                        .then(props.reload)
                        .catch((e) => props.toast("error", errorMessage(e)));
                  }}
                >
                  Forget
                </button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Security(props: { toast: ToastFn }) {
  const [cur, setCur] = useState("");
  const [n1, setN1] = useState("");
  const [n2, setN2] = useState("");
  const [busy, setBusy] = useState(false);
  const change = async () => {
    if (n1 !== n2) return props.toast("error", "The new passwords do not match.");
    setBusy(true);
    try {
      await api.vaultChangePassword(cur, n1);
      props.toast("ok", "Master password changed. Old backups of the vault still open with the old password.");
    } catch (e) {
      props.toast("error", errorMessage(e));
    } finally {
      setCur("");
      setN1("");
      setN2("");
      setBusy(false);
    }
  };
  return (
    <div className="settings-tab">
      <h3>Change master password</h3>
      <SecretInput label="Current password" value={cur} onChange={setCur} />
      <SecretInput label="New password" value={n1} onChange={setN1} />
      {n1 && <small className="hint">Strength: {passwordStrength(n1).label}</small>}
      <SecretInput label="Confirm new password" value={n2} onChange={setN2} onEnter={change} />
      <button className="primary" disabled={busy || !cur || !n1} onClick={change}>
        {busy ? "Re-encrypting…" : "Change password"}
      </button>
      <p className="small muted">
        Encryption protects Cernux's data at rest while it is locked; it does not protect against malware or a compromised system while
        unlocked. See SECURITY.md.
      </p>
    </div>
  );
}

function About(props: { version: string }) {
  return (
    <div className="settings-tab about">
      <CernuxLogo width={240} className="about-logo" />
      <h3>
        {BRAND.name} {props.version}
      </h3>
      <p className="small">
        <b>{BRAND.tagline}</b> {BRAND.name} is an open-source SSH client that matches your hosts with the credentials of the password
        managers you already use. Its name joins Cernunnos, the antlered figure of Celtic mythology, and Unix.
      </p>
      <p className="small muted">
        In the logo, the left antler stands for your host sources and inventories, the right one for your password managers; they meet in
        the head, the app.
      </p>
      <p className="small">Free and open source, local-first: no telemetry, no online account, no cloud.</p>
      <p className="small muted">
        Your passwords stay in your password managers; {BRAND.name} keeps references to their entries, and only the passwords you choose
        to save in it (encrypted with your master password).
      </p>
      <p className="small">
        Copyright (C) 2026 The Cernux authors. {BRAND.name} is free software: you can redistribute it and/or modify it under the terms of the GNU
        General Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any
        later version. It comes with <b>absolutely no warranty</b>. Source code: github.com/cernux/cernux
      </p>
      <Licences />
    </div>
  );
}

/** Licences and notices of the third-party code and fonts shipped with the app (bundled files). */
function Licences() {
  const [text, setText] = useState<string | null>(null);
  const [err, setErr] = useState("");
  const show = async (file: string) => {
    try {
      const r = await fetch(`licenses/${file}`);
      if (!r.ok) throw new Error(`HTTP ${r.status}`);
      setText(await r.text());
      setErr("");
    } catch (e) {
      setErr(`Could not open the licence file (${errorMessage(e)}).`);
    }
  };
  return (
    <>
      <div className="actions">
        <button onClick={() => show("GPL-3.0.txt")}>Licence (GPL-3.0)</button>
        <button onClick={() => show("THIRD-PARTY.txt")}>Third-party licences</button>
        <button onClick={() => show("fonts.txt")}>Font licences</button>
        {text !== null && <button onClick={() => setText(null)}>Hide</button>}
      </div>
      {err && <p className="warn-text small">{err}</p>}
      {text !== null && <pre className="licences mono small">{text}</pre>}
    </>
  );
}

/** Encrypted backup / restore of all app data (hosts, lists, connections, managers, known server
 * keys, settings). Both directions ask for the master password again. */
function Backup(props: { reload: () => void; toast: ToastFn }) {
  const [master, setMaster] = useState("");
  const [b1, setB1] = useState("");
  const [b2, setB2] = useState("");
  const [withSecrets, setWithSecrets] = useState(false);
  const [busy, setBusy] = useState(false);
  const [file, setFile] = useState<string | null>(null);
  const [rMaster, setRMaster] = useState("");
  const [rPw, setRPw] = useState("");
  const [summary, setSummary] = useState<BackupSummary | null>(null);

  const doExport = async () => {
    if (b1 !== b2) return props.toast("error", "The backup passwords do not match.");
    const day = new Date().toISOString().slice(0, 10);
    const path = await save({ title: "Save encrypted backup", defaultPath: `cernux-backup-${day}.cernuxbak`, filters: [{ name: "Cernux backup", extensions: ["cernuxbak"] }] });
    if (!path) return;
    setBusy(true);
    try {
      await api.backupExport(master, b1, withSecrets, path);
      props.toast("ok", "Encrypted backup saved.");
    } catch (e) {
      props.toast("error", errorMessage(e));
    } finally {
      // Never kept after an attempt (typed again to retry).
      setMaster("");
      setB1("");
      setB2("");
      setBusy(false);
    }
  };

  const choose = async () => {
    const r = await open({ multiple: false, directory: false, title: "Choose a backup file", filters: [{ name: "Cernux backup (also .sshcbak from SSH Client)", extensions: ["cernuxbak", "sshcbak", "json"] }] });
    if (typeof r === "string") {
      setFile(r);
      setSummary(null);
      setRMaster("");
      setRPw("");
    }
  };

  const check = async (restore: boolean) => {
    if (!file) return;
    if (restore) {
      const ok = await ask(
        "Replace ALL current data (hosts, lists, connections, password managers, known server keys, settings) with this backup? Open sessions keep running.",
        { ok: "Replace", danger: true },
      );
      if (!ok) return;
    }
    setBusy(true);
    try {
      const s = await api.backupRestore(rMaster, rPw, file, restore);
      setSummary(s);
      if (restore) {
        props.toast("ok", "Backup restored.");
        props.reload();
        setRMaster("");
        setRPw("");
        setFile(null);
        setSummary(null);
      }
      // After a successful check both passwords stay only for "Replace" (it needs them again).
    } catch (e) {
      props.toast("error", errorMessage(e));
      // Wrong password or file: nothing is kept.
      setRMaster("");
      setRPw("");
      setSummary(null);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="settings-tab">
      <h3>Export an encrypted backup</h3>
      <p className="muted small">
        Everything Cernux knows (hosts, lists, manual connections, password-manager settings, entry references, known server keys,
        settings), encrypted with a backup password (Argon2id + XChaCha20-Poly1305). Your password managers' vaults are never included.
      </p>
      <SecretInput label="Master password (confirm it is you)" value={master} onChange={setMaster} />
      <div className="row">
        <SecretInput label="Backup password (min. 12 characters)" value={b1} onChange={setB1} />
        <SecretInput label="Confirm backup password" value={b2} onChange={setB2} />
      </div>
      {b1 && <small className="hint">Strength: {passwordStrength(b1).label}</small>}
      <label className="check">
        <input type="checkbox" checked={withSecrets} onChange={(e) => setWithSecrets(e.target.checked)} /> Include password-manager credentials
        (Bitwarden API key and remembered master password, KeePassXC pairing keys)
      </label>
      {withSecrets && (
        <p className="warn-text small">
          Anyone with the file and the backup password could use these credentials. Without them, you only re-enter the API key / pair KeePass
          again after restoring.
        </p>
      )}
      <button className="primary" disabled={busy || !master || !b1 || !b2} onClick={doExport}>
        {busy ? "Encrypting…" : "Export…"}
      </button>

      <h3>Restore a backup</h3>
      <div className="row">
        <button onClick={choose}>Choose backup file…</button>
        {file && (
          <span className="mono small" title={file}>
            {file.split(/[\\/]/).pop()}
          </span>
        )}
      </div>
      {file && (
        <>
          <SecretInput label="Backup password" value={rPw} onChange={setRPw} />
          <SecretInput label="Master password of this app (confirm it is you)" value={rMaster} onChange={setRMaster} />
          {summary && (
            <p className="small">
              Backup from {new Date(summary.created_at * 1000).toLocaleString()}: {summary.hosts} hosts, {summary.inventories} lists,{" "}
              {summary.profiles} manual connections, {summary.providers} password managers, {summary.known_hosts} known server keys
              {summary.includes_secrets ? ", with password-manager credentials" : ", without password-manager credentials"}.
            </p>
          )}
          <div className="row">
            <button disabled={busy || !rPw || !rMaster} onClick={() => check(false)}>
              Check
            </button>
            <button className="danger" disabled={busy || !rPw || !rMaster || !summary} onClick={() => check(true)}>
              Replace current data with this backup
            </button>
          </div>
        </>
      )}
    </div>
  );
}
