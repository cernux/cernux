import { useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorMessage } from "../api";
import { ClaudeSettingsEditor } from "./Claude";
import type { AgentIdentityView, ClaudeConfig, Host, LoginKey, Profile, ProfileAuth, ProviderResult, StateView, SudoConfig, SudoMethod } from "../types";
import { Field, Modal, StateBadge, SecretInput } from "./ui";

type ToastFn = (k: "info" | "error" | "ok", t: string) => void;

/** Ways of logging in that use a password saved in Cernux (alone, or after the key). */
const usesSavedPassword = (a: ProfileAuth["type"]) => a === "saved_password" || a === "key_file" || a === "agent";

export const SUDO_METHODS: { value: SudoMethod; label: string }[] = [
  { value: "sudo_i", label: "sudo -i" },
  { value: "sudo_s", label: "sudo -s" },
  { value: "sudo_su", label: "sudo su -" },
  { value: "su", label: "su - (you type root's password)" },
];

/**
 * How to become root. There is no password choice (D41): if sudo's own prompt asks for the login
 * user's password, the login password is typed once; otherwise (root's password, rejected, key
 * login) the user types it or chooses an entry, which can then be remembered for the host (D42).
 */
export function SudoMethodSelect(props: { method: SudoMethod; onChange: (method: SudoMethod) => void }) {
  return (
    <select
      aria-label="How to become root"
      title="If sudo asks for your password, the login password is typed once; otherwise you type it or choose an entry"
      value={props.method}
      onChange={(e) => props.onChange(e.target.value as SudoMethod)}
    >
      {SUDO_METHODS.map((m) => (
        <option key={m.value} value={m.value}>
          {m.label}
        </option>
      ))}
    </select>
  );
}

function SudoEditor(props: { value: SudoConfig; onChange: (v: SudoConfig) => void; providerName: (id: string) => string }) {
  const v = props.value;
  const src = v.source;
  return (
    <>
      <div className="row">
        <label className="check">
          <input type="checkbox" checked={v.enabled} onChange={(e) => props.onChange({ ...v, enabled: e.target.checked })} /> Become root
          after login
        </label>
        {v.enabled && <SudoMethodSelect method={v.method} onChange={(method) => props.onChange({ ...v, method })} />}
      </div>
      {src.type === "provider_ref" && (
        <div className="row small">
          <span>
            sudo password: {props.providerName(src.provider_id)} entry <b>{src.title ?? src.credential_ref}</b> (chosen by you for this host)
          </span>
          <button onClick={() => props.onChange({ ...v, source: { type: "same_password" } })}>Forget</button>
        </div>
      )}
      {v.login_rejected && src.type !== "provider_ref" && (
        <div className="row small">
          <span className="muted">sudo rejected the login password here: it is no longer typed automatically.</span>
          <button onClick={() => props.onChange({ ...v, login_rejected: null })}>Try it again</button>
        </div>
      )}
    </>
  );
}

/** SSH key used when the server only accepts keys (the password-manager entry is then used for sudo). */
function LoginKeyField(props: { value: LoginKey | null; onChange: (v: LoginKey | null) => void; state: StateView; toast: ToastFn }) {
  const [ids, setIds] = useState<AgentIdentityView[] | null>(null);
  const v = props.value;
  const providerName = (id: string) => props.state.providers.find((p) => p.id === id)?.name ?? "a password manager";
  return (
    <div className="provider-block">
      <b className="small">SSH key for key-only servers</b>
      <div className="small">
        {!v && "Automatic: your default key (~/.ssh/id_ed25519, id_ecdsa, id_rsa) or SSH agent key; asked once if there are several."}
        {v?.type === "file" && (
          <>
            Key file <span className="mono">{v.path}</span>
            {v.passphrase_ref && ` · passphrase from ${providerName(v.passphrase_ref.provider_id)}`}
          </>
        )}
        {v?.type === "agent" && (
          <>
            SSH agent key <span className="mono">{v.fingerprint}</span>
          </>
        )}
      </div>
      <div className="provider-actions">
        <button
          onClick={async () => {
            const f = await open({ multiple: false, directory: false, title: "Select private key" });
            if (typeof f === "string") props.onChange({ type: "file", path: f, passphrase_ref: null });
          }}
        >
          Key file…
        </button>
        <button
          onClick={async () => {
            try {
              setIds(await api.agentIdentities());
            } catch (e) {
              props.toast("error", errorMessage(e));
            }
          }}
        >
          SSH agent key…
        </button>
        {v && (
          <button className="link" onClick={() => props.onChange(null)}>
            Automatic (forget)
          </button>
        )}
      </div>
      {ids && (
        <select
          value={v?.type === "agent" ? v.fingerprint : ""}
          onChange={(e) => e.target.value && props.onChange({ type: "agent", fingerprint: e.target.value })}
        >
          <option value="">Choose an agent key…</option>
          {ids.map((i) => (
            <option key={i.fingerprint} value={i.fingerprint}>
              {i.comment || i.algorithm} — {i.fingerprint}
            </option>
          ))}
        </select>
      )}
    </div>
  );
}

export function HostEditor(props: { host: Host; state: StateView; onClose: () => void; toast: ToastFn }) {
  const h = props.host;
  const [port, setPort] = useState(String(h.port));
  const [hostname, setHostname] = useState(h.hostname ?? "");
  const [label, setLabel] = useState(h.label ?? "");
  const [username, setUsername] = useState(h.username ?? "");
  const [sudo, setSudo] = useState<SudoConfig>(h.sudo);
  const [loginKey, setLoginKey] = useState<LoginKey | null>(h.login_key ?? null);
  const [claude, setClaude] = useState<ClaudeConfig>(h.claude ?? { access: "ask", tab: "none" });
  const providerName = (id: string) => props.state.providers.find((p) => p.id === id)?.name ?? "(removed)";

  const save = async () => {
    try {
      await api.hostUpdate(h.id, {
        port: Number(port),
        hostname: hostname || null,
        label: label || null,
        username: username || null,
        sudo,
        login_key: JSON.stringify(loginKey) === JSON.stringify(h.login_key ?? null) ? undefined : loginKey,
        claude,
      });
      props.onClose();
    } catch (e) {
      props.toast("error", errorMessage(e));
    }
  };

  return (
    <Modal title={`Edit ${h.address}`} onClose={props.onClose}>
      <div className="row">
        <Field label="SSH port">
          <input value={port} onChange={(e) => setPort(e.target.value.replace(/\D/g, ""))} />
        </Field>
        <Field label="Default username (optional)">
          <input value={username} onChange={(e) => setUsername(e.target.value)} />
        </Field>
      </div>
      <div className="row">
        <Field label="Hostname (display only)">
          <input value={hostname} onChange={(e) => setHostname(e.target.value)} />
        </Field>
        <Field label="Label">
          <input value={label} onChange={(e) => setLabel(e.target.value)} />
        </Field>
      </div>
      <SudoEditor value={sudo} onChange={setSudo} providerName={(id) => props.state.providers.find((p) => p.id === id)?.name ?? "(removed)"} />
      <LoginKeyField value={loginKey} onChange={setLoginKey} state={props.state} toast={props.toast} />
      <ClaudeSettingsEditor value={claude} onChange={setClaude} />
      {h.entry_title && (
        <p className="small muted">
          Shown as “{h.entry_title}” (title of the password-manager entry last used). A label above takes precedence.
        </p>
      )}
      <h3>Where credentials were found</h3>
      {h.associations.length === 0 && <p className="muted small">Never searched. Only references are stored, never passwords.</p>}
      <ul className="small">
        {h.associations.map((a) => (
          <li key={a.provider_instance_id + a.credential_ref}>
            {providerName(a.provider_instance_id)} — <span className="mono">{a.credential_ref.slice(0, 18)}</span> — {a.status.replace("_", " ")}
          </li>
        ))}
      </ul>
      <div className="actions">
        <button className="primary" onClick={save}>
          Save
        </button>
        <button onClick={props.onClose}>Cancel</button>
      </div>
    </Modal>
  );
}

export function ProfileEditor(props: { profile: Profile | null; state: StateView; onClose: () => void; toast: ToastFn }) {
  const p = props.profile;
  const st = props.state;
  const [name, setName] = useState(p?.name ?? "");
  const [contextId, setContextId] = useState<string>(p?.context_id ?? "");
  // Sidebar list: "" = Manual connections, "__new" = new list, otherwise an inventory id.
  const [listId, setListId] = useState<string>(p?.list_id && st.inventories.some((i) => i.id === p.list_id) ? p.list_id : "");
  const [newList, setNewList] = useState("");
  const listInv = st.inventories.find((i) => i.id === listId);
  const [address, setAddress] = useState(p?.address ?? "");
  const [port, setPort] = useState(String(p?.port ?? st.settings.default_port));
  const [username, setUsername] = useState(p?.username ?? "");
  const [auth, setAuth] = useState<ProfileAuth>(p?.auth ?? { type: "search" });
  const [sudo, setSudo] = useState<SudoConfig>(p?.sudo ?? { enabled: false, source: { type: "same_password" }, method: "sudo_i" });
  const [loginKey, setLoginKey] = useState<LoginKey | null>(p?.login_key ?? null);
  const [claude, setClaude] = useState<ClaudeConfig>(p?.claude ?? { access: "ask", tab: "none" });
  const [identities, setIdentities] = useState<AgentIdentityView[] | null>(null);
  const [found, setFound] = useState<ProviderResult[] | null>(null);
  // Password saved in Cernux (D34): typed here, sent once after saving the connection.
  const [newPw, setNewPw] = useState("");
  const [hasPw, setHasPw] = useState(!!p?.has_saved_password);
  // A new connection already created by an earlier Save whose password could not be saved: the
  // next Save updates it (no second connection).
  const createdId = useRef<string | null>(null);
  // The backend forgets the saved password when the address, port or user changes.
  const serverChanged = !!p && (address !== p.address || Number(port) !== p.port || username !== p.username);

  const save = async () => {
    let id: string;
    try {
      id = await api.profileSave({
        id: p?.id ?? createdId.current,
        name: name || address,
        context_id: contextId || null,
        address,
        port: Number(port),
        username,
        auth,
        sudo,
        login_key: JSON.stringify(loginKey) === JSON.stringify(p?.login_key ?? null) ? undefined : loginKey,
        list_id: listId && listId !== "__new" ? listId : null,
        new_list_name: listId === "__new" ? newList.trim() || null : null,
        claude,
      });
    } catch (e) {
      return props.toast("error", errorMessage(e));
    }
    if (!p) createdId.current = id;
    // Only sent when the chosen way of logging in uses it (the backend refuses it otherwise).
    if (newPw && usesSavedPassword(auth.type)) {
      try {
        await api.profileSetPassword(id, newPw);
      } catch (e) {
        return props.toast("error", `The connection was saved, but not its password: ${errorMessage(e)}`);
      }
    }
    setNewPw("");
    props.onClose();
  };

  const loadAgent = async () => {
    try {
      setIdentities(await api.agentIdentities());
    } catch (e) {
      props.toast("error", errorMessage(e));
    }
  };

  const searchProviders = async () => {
    try {
      const r = await api.credentialsSearch({ type: "address", address, context_id: contextId || null }, "all_allowed", []);
      setFound(r.results);
    } catch (e) {
      props.toast("error", errorMessage(e));
    }
  };

  return (
    <Modal title={p ? `Edit ${p.name}` : "New manual connection"} onClose={props.onClose} wide>
      <div className="row">
        <Field label="Name">
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="optional" />
        </Field>
        <Field label="Show in list">
          <select value={listId} onChange={(e) => setListId(e.target.value)}>
            <option value="">Manual connections</option>
            {st.inventories.map((i) => (
              <option key={i.id} value={i.id}>
                {i.name}
                {st.contexts.length > 1 ? ` · ${st.contexts.find((c) => c.id === i.context_id)?.name ?? ""}` : ""}
              </option>
            ))}
            <option value="__new">New list…</option>
          </select>
        </Field>
        {listId === "__new" && (
          <Field label="New list name">
            <input value={newList} onChange={(e) => setNewList(e.target.value)} placeholder="e.g. Client B" />
          </Field>
        )}
        <Field label="Context (password-manager scope)" hint={listInv ? "Taken from the list." : undefined}>
          <select value={listInv ? listInv.context_id : contextId} disabled={!!listInv} onChange={(e) => setContextId(e.target.value)}>
            <option value="">None (all managers)</option>
            {st.contexts.map((c) => (
              <option key={c.id} value={c.id}>
                {c.name}
              </option>
            ))}
          </select>
        </Field>
      </div>
      <div className="row">
        <Field label="Host / IP">
          <input value={address} onChange={(e) => setAddress(e.target.value)} placeholder="ssh.example.test or 192.0.2.10" />
        </Field>
        <Field label="Port">
          <input value={port} onChange={(e) => setPort(e.target.value.replace(/\D/g, ""))} />
        </Field>
        <Field label="Username">
          <input
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            placeholder={auth.type === "search" || auth.type === "provider_ref" ? "from the entry" : ""}
          />
        </Field>
      </div>
      {p && hasPw && (
        <p className={serverChanged ? "warn-text small" : "muted small"}>Changing the address, port or user forgets the saved password.</p>
      )}
      {p && hasPw && !usesSavedPassword(auth.type) && (
        <p className="warn-text small">The saved password is forgotten when you save: this way of logging in does not use it.</p>
      )}
      <Field label="Authentication">
        <select
          value={auth.type}
          onChange={(e) => {
            const v = e.target.value;
            // The password field is hidden for the other ways: what was typed there is dropped.
            if (!usesSavedPassword(v as ProfileAuth["type"])) setNewPw("");
            setAuth(
              v === "key_file"
                ? { type: "key_file", path: "", passphrase_ref: null }
                : v === "agent"
                  ? { type: "agent", fingerprint: null }
                  : v === "provider_ref"
                    ? { type: "provider_ref", provider_id: "", credential_ref: "" }
                    : v === "search"
                      ? { type: "search" }
                      : v === "saved_password"
                        ? { type: "saved_password" }
                        : { type: "ask_password" },
            );
          }}
        >
          <option value="search">Find it in my password managers when connecting (recommended)</option>
          <option value="provider_ref">A specific password-manager entry</option>
          <option value="ask_password">Ask for the password when connecting (never stored)</option>
          <option value="saved_password">Password saved in Cernux</option>
          <option value="key_file">Private key file (only its path is stored)</option>
          <option value="agent">SSH agent</option>
        </select>
      </Field>
      {auth.type === "search" && (
        <p className="muted small">
          The entry you choose when connecting is remembered (only a reference, never the password). Right-click → "Search all allowed
          managers" to change it.
        </p>
      )}
      {auth.type === "key_file" && (
        <div className="row">
          <input className="grow mono" value={auth.path} readOnly placeholder="No file selected" />
          <button
            onClick={async () => {
              const f = await open({ multiple: false, directory: false, title: "Select private key" });
              if (typeof f === "string") setAuth({ type: "key_file", path: f, passphrase_ref: null });
            }}
          >
            Browse…
          </button>
        </div>
      )}
      {auth.type === "key_file" && (
        <p className="muted small">
          If the key is encrypted, its passphrase is first looked up in the password managers allowed for the context (entries for{" "}
          {address || "this host"}) and tried locally; you are only asked if none works.
          {auth.passphrase_ref && (
            <>
              {" "}
              Remembered entry: {st.providers.find((x) => x.id === auth.passphrase_ref!.provider_id)?.name ?? "removed manager"}.{" "}
              <button className="link" onClick={() => setAuth({ ...auth, passphrase_ref: null })}>
                Forget
              </button>
            </>
          )}
        </p>
      )}
      {(auth.type === "saved_password" || auth.type === "key_file" || auth.type === "agent") && (
        <div className="provider-block saved-pw">
          <b className="small">
            {auth.type === "saved_password" ? "Password saved in Cernux" : "Password asked after the key (servers that require key + password)"}
          </b>
          {(auth.type === "key_file" || auth.type === "agent") && auth.entry && (
            <p className="small">
              From {st.providers.find((x) => x.id === auth.entry!.provider_id)?.name ?? "a removed password manager"} (entry saved earlier).{" "}
              <button className="link" onClick={() => setAuth({ ...auth, entry: null })}>
                Forget
              </button>
            </p>
          )}
          {hasPw && !newPw ? (
            <p className="small">
              A password is saved for this connection.{" "}
              <button
                className="link"
                onClick={async () => {
                  try {
                    if (p) await api.profileSetPassword(p.id, null);
                    setHasPw(false);
                  } catch (e) {
                    props.toast("error", errorMessage(e));
                  }
                }}
              >
                Forget it
              </button>
            </p>
          ) : (
            <SecretInput
              label={auth.type === "saved_password" ? "Password (encrypted in Cernux's data)" : "Password (optional; otherwise asked when needed)"}
              value={newPw}
              onChange={setNewPw}
            />
          )}
          <small className="hint">
            Anyone with a copy of Cernux's data and your master password could read it; left out of backups made without credentials.
            After you type a password when connecting, Cernux also offers to save it in your password manager.
          </small>
        </div>
      )}
      {auth.type === "agent" && (
        <div>
          <button onClick={loadAgent}>List agent identities</button>
          {identities && (
            <select
              value={auth.fingerprint ?? ""}
              onChange={(e) => setAuth({ type: "agent", fingerprint: e.target.value || null })}
            >
              <option value="">Ask me when connecting</option>
              {identities.map((i) => (
                <option key={i.fingerprint} value={i.fingerprint}>
                  {i.comment || i.algorithm} — {i.fingerprint}
                </option>
              ))}
            </select>
          )}
          {auth.fingerprint && <p className="mono small">{auth.fingerprint}</p>}
        </div>
      )}
      {auth.type === "provider_ref" && (
        <div>
          <button disabled={!address} onClick={searchProviders}>
            Search password managers for {address || "the host"}
          </button>
          {auth.credential_ref && (
            <p className="small">
              Selected: {st.providers.find((x) => x.id === auth.provider_id)?.name} / <span className="mono">{auth.credential_ref}</span>
            </p>
          )}
          {found?.map((r) => (
            <div key={r.provider_id} className="provider-block">
              <b>{r.provider_name}</b> <StateBadge state={r.state} /> <span className="muted small">{r.message}</span>
              {r.candidates.map((c) => (
                <label key={c.credential_ref} className="candidate">
                  <input
                    type="radio"
                    name="pc"
                    checked={auth.provider_id === r.provider_id && auth.credential_ref === c.credential_ref}
                    onChange={() => setAuth({ type: "provider_ref", provider_id: r.provider_id, credential_ref: c.credential_ref })}
                  />
                  {c.title} — {c.username ?? "no username"}
                </label>
              ))}
            </div>
          ))}
          {found && found.some((r) => r.state !== "READY") && (
            <p className="muted small">Unlock or pair managers from Settings → Password managers, then search again.</p>
          )}
        </div>
      )}
      {(auth.type === "search" || auth.type === "provider_ref" || auth.type === "ask_password") && (
        <LoginKeyField value={loginKey} onChange={setLoginKey} state={st} toast={props.toast} />
      )}
      <SudoEditor value={sudo} onChange={setSudo} providerName={(id) => props.state.providers.find((p) => p.id === id)?.name ?? "(removed)"} />
      <ClaudeSettingsEditor value={claude} onChange={setClaude} />
      <div className="actions">
        <button
          className="primary"
          disabled={
            !address || (!username && auth.type !== "search" && auth.type !== "provider_ref") || (listId === "__new" && !newList.trim())
          }
          onClick={save}
        >
          Save
        </button>
        <button onClick={props.onClose}>Cancel</button>
      </div>
    </Modal>
  );
}
