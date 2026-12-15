import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, errorMessage } from "../api";
import { t } from "../i18n";
import { passwordStrength } from "../logic";
import type { VaultStatus } from "../types";
import MainView from "./MainView";
import { SecretInput } from "./ui";
import { CernuxLogo } from "./Brand";

export default function App() {
  const [status, setStatus] = useState<VaultStatus | null>(null);
  const [lockReason, setLockReason] = useState<string | null>(null);

  const refresh = useCallback(() => {
    api.vaultStatus().then(setStatus).catch(() => setStatus(null));
  }, []);

  useEffect(() => {
    refresh();
    const un = listen<{ reason: string }>("app-locked", (e) => {
      // The lock screen always uses the normal window size (also in "separate windows" mode).
      api.mainWindowLayout(false, 0).catch(() => {});
      setLockReason(e.payload.reason);
      setStatus((s) => (s ? { ...s, unlocked: false } : s));
    });
    return () => {
      un.then((f) => f());
    };
  }, [refresh]);

  if (!status) return <div className="center muted">Loading…</div>;
  if (!status.exists) return <Setup minChars={status.min_password_chars} onDone={refresh} />;
  if (!status.unlocked)
    return (
      <Unlock
        reason={lockReason}
        legacyImported={status.legacy_imported}
        onDone={() => {
          setLockReason(null);
          refresh();
        }}
        onReset={refresh}
      />
    );
  return <MainView />;
}

function Setup(props: { minChars: number; onDone: () => void }) {
  const [pw, setPw] = useState("");
  const [pw2, setPw2] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const strength = passwordStrength(pw);
  const tooShort = [...pw].length < props.minChars;

  const create = async () => {
    if (busy || tooShort || !pw2) return;
    setErr(null);
    if (pw !== pw2) return setErr(t("setup.mismatch"));
    setBusy(true);
    try {
      await api.vaultCreate(pw);
      setPw("");
      setPw2("");
      props.onDone();
    } catch (e) {
      setErr(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="lockscreen">
      <CernuxLogo width={260} className="lock-logo" />
      <div className="card">
        <h1>{t("setup.title")}</h1>
        <p>{t("setup.explain")}</p>
        <p className="warn-text">{t("setup.warning")}</p>
        <SecretInput label={t("setup.password")} value={pw} onChange={setPw} autoFocus />
        <div className={`strength s${strength.score}`}>
          <div style={{ width: pw ? `${(strength.score + 1) * 20}%` : "0%" }} />
        </div>
        <small className="hint">
          {t("setup.hint")} {pw && `Strength: ${strength.label}.`} Minimum {props.minChars} characters.
        </small>
        <SecretInput label={t("setup.confirm")} value={pw2} onChange={setPw2} onEnter={create} />
        {err && <div className="error">{err}</div>}
        <button className="primary" disabled={busy || tooShort || !pw2} onClick={create}>
          {busy ? "Deriving keys…" : t("setup.create")}
        </button>
      </div>
    </div>
  );
}

function Unlock(props: { reason: string | null; legacyImported: boolean; onDone: () => void; onReset: () => void }) {
  const [pw, setPw] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [showReset, setShowReset] = useState(false);
  const [confirm, setConfirm] = useState("");

  const unlock = async () => {
    if (busy || !pw) return;
    setBusy(true);
    setErr(null);
    try {
      await api.vaultUnlock(pw);
      setPw("");
      props.onDone();
    } catch (e) {
      setPw("");
      setErr(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const reset = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await api.vaultReset(confirm);
      props.onReset();
    } catch (e) {
      setErr(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="lockscreen">
      <CernuxLogo width={260} className="lock-logo" />
      <div className="card">
        <h1>{t("unlock.title")}</h1>
        {props.legacyImported && !props.reason && <p className="small legacy-note">{t("unlock.legacyImported")}</p>}
        {props.reason === "inactivity" && <p className="muted">{t("unlock.locked.inactivity")}</p>}
        {props.reason === "suspend" && <p className="muted">{t("unlock.locked.suspend")}</p>}
        <SecretInput label={t("unlock.password")} value={pw} onChange={setPw} autoFocus onEnter={unlock} />
        {err && <div className="error">{err}</div>}
        <button className="primary" disabled={busy || !pw} onClick={unlock}>
          {busy ? "Unlocking…" : t("unlock.button")}
        </button>
        <button className="link" onClick={() => setShowReset(!showReset)}>
          {t("unlock.forgot")}
        </button>
        {showReset && (
          <div className="danger-zone">
            <p>{t("unlock.resetExplain")}</p>
            <input value={confirm} onChange={(e) => setConfirm(e.target.value)} placeholder="RESET" />
            <button className="danger" disabled={busy || confirm !== "RESET"} onClick={reset}>
              {t("unlock.reset")}
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
