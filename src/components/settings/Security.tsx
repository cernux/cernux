import { useState } from "react";
import { api, errorMessage } from "../../api";
import { passwordStrength } from "../../logic";
import { SecretInput } from "../ui";
import type { ToastFn } from "./types";

export function Security(props: { toast: ToastFn }) {
  const [cur, setCur] = useState("");
  const [n1, setN1] = useState("");
  const [n2, setN2] = useState("");
  const [busy, setBusy] = useState(false);
  const change = async () => {
    if (busy || !cur || !n1) return;
    if (n1 !== n2) return props.toast("error", "The new passwords do not match.");
    setBusy(true);
    try {
      await api.vaultChangePassword(cur, n1);
      props.toast("ok", "Master password changed. Old backups still use the old one.");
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
      <SecretInput label="Current password" value={cur} onChange={setCur} />
      <SecretInput label="New password" value={n1} onChange={setN1} />
      {n1 && <small className="hint">Strength: {passwordStrength(n1).label}</small>}
      <SecretInput label="Confirm new password" value={n2} onChange={setN2} onEnter={change} />
      <button className="primary" disabled={busy || !cur || !n1} onClick={change}>
        {busy ? "Re-encrypting…" : "Change password"}
      </button>
      <p className="small muted">Encryption protects data while locked, not against malware while unlocked.</p>
    </div>
  );
}
