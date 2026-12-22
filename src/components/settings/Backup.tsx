import { useState } from "react";
import { open, save } from "@tauri-apps/plugin-dialog";
import { api, errorMessage } from "../../api";
import { ask } from "../dialogs";
import { passwordStrength } from "../../logic";
import type { BackupSummary } from "../../types";
import { SecretInput } from "../ui";
import type { ToastFn } from "./types";

/** Encrypted backup / restore of all app data (hosts, lists, connections, managers, known server
 * keys, settings). Both directions ask for the master password again. */
export function Backup(props: { reload: () => void; toast: ToastFn }) {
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
        "Replace ALL current data with this backup? Open sessions keep running.",
        { ok: "Replace", danger: true },
      );
      if (!ok) return;
    }
    setBusy(true);
    try {
      const s = await api.backupRestore(rMaster, rPw, file, restore, restore ? (summary?.digest ?? null) : null);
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
      <h3>Export encrypted backup</h3>
      <p className="muted small" title="Argon2id + XChaCha20-Poly1305">
        All Cernux data, encrypted with a backup password. Password manager vaults are never included.
      </p>
      <SecretInput label="Master password" value={master} onChange={setMaster} />
      <div className="row">
        <SecretInput label="Backup password (min. 12 characters)" value={b1} onChange={setB1} />
        <SecretInput label="Confirm backup password" value={b2} onChange={setB2} />
      </div>
      {b1 && <small className="hint">Strength: {passwordStrength(b1).label}</small>}
      <label className="check">
        <input type="checkbox" checked={withSecrets} onChange={(e) => setWithSecrets(e.target.checked)} /> Include credentials
      </label>
      {withSecrets && (
        <p className="warn-text small">
          Password-manager credentials (Bitwarden API key and saved master password, KeePass pairing keys), SSH passwords saved in Cernux,
          source API tokens (Zabbix, Proxmox) and the AI assistants' keys: anyone with the file and the backup password could use them.
        </p>
      )}
      <button className="primary" disabled={busy || !master || !b1 || !b2} onClick={doExport}>
        {busy ? "Encrypting…" : "Export…"}
      </button>

      <h3>Restore backup</h3>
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
          <SecretInput label="Current master password" value={rMaster} onChange={setRMaster} />
          {summary && (
            <p className="small">
              Backup from {new Date(summary.created_at * 1000).toLocaleString()}: {summary.hosts} hosts, {summary.inventories} lists,{" "}
              {summary.profiles} manual connections, {summary.providers} password managers, {summary.known_hosts} known hosts
              {summary.includes_secrets ? ", with password-manager credentials" : ", without password-manager credentials"}.
            </p>
          )}
          {summary && summary.review.length > 0 && (
            <div className="backup-review small">
              <b>Different from what is here now. Restore it only if you recognise all of this:</b>
              <ul>
                {summary.review.map((x, i) => (
                  <li key={i}>{x}</li>
                ))}
              </ul>
            </div>
          )}
          <div className="row">
            <button disabled={busy || !rPw || !rMaster} onClick={() => check(false)}>
              Check
            </button>
            <button className="danger" disabled={busy || !rPw || !rMaster || !summary} onClick={() => check(true)}>
              Replace current data
            </button>
          </div>
        </>
      )}
    </div>
  );
}
