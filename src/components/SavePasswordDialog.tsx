import { useState } from "react";
import { api, errorKind, errorMessage } from "../api";
import type { SaveOffer } from "../types";
import { Modal } from "./ui";

type Where = { kind: "manager"; id: string } | { kind: "app" } | { kind: "both"; id: string };

/**
 * The password typed for a manual connection worked: save it? (D34) In a password manager (a new
 * entry the connection then uses), in Cernux (encrypted with the master password), or both
 * (the copy in Cernux is used when the manager is not available). Without a configured
 * password manager the choice is Cernux. "Never" stops asking for this connection.
 */
export default function SavePasswordDialog(props: { offer: SaveOffer; onDone: () => void; toast: (k: "info" | "error" | "ok", t: string) => void }) {
  const { offer } = props;
  const first = offer.providers[0];
  const [where, setWhere] = useState<Where>(first ? { kind: "manager", id: first.id } : { kind: "app" });
  const [both, setBoth] = useState<string>(first?.id ?? "");
  const [busy, setBusy] = useState(false);
  const name = (id: string) => offer.providers.find((p) => p.id === id)?.name ?? "the password manager";

  const answer = async (providerId: string | null, app: boolean, never: boolean) => {
    setBusy(true);
    try {
      await api.passwordSave(offer.token, providerId, app, never);
      if (providerId || app)
        props.toast("ok", `Password saved${providerId ? ` in ${name(providerId)}` : ""}${providerId && app ? " and" : ""}${app ? " in Cernux" : ""}.`);
      props.onDone();
    } catch (e) {
      props.toast("error", errorMessage(e));
      // The offer expired (or is unknown): nothing left to answer, the dialog closes.
      if (errorKind(e) === "not_found") return props.onDone();
      // e.g. the password manager is locked: the choice stays open to try again.
      setBusy(false);
    }
  };
  const save = () =>
    where.kind === "manager" ? answer(where.id, false, false) : where.kind === "app" ? answer(null, true, false) : answer(both, true, false);
  const inApp = where.kind !== "manager";

  return (
    <Modal title={`Save the password for ${offer.title}?`} onClose={() => answer(null, false, false)}>
      <div className="save-pw-options">
        {offer.providers.map((p) => (
          <label key={p.id} className="check">
            <input type="radio" name="save-where" checked={where.kind === "manager" && where.id === p.id} onChange={() => setWhere({ kind: "manager", id: p.id })} />
            In {p.name} <span className="muted small">(a new entry in your password manager)</span>
          </label>
        ))}
        <label className="check">
          <input type="radio" name="save-where" checked={where.kind === "app"} onChange={() => setWhere({ kind: "app" })} />
          In Cernux <span className="muted small">(encrypted with your master password)</span>
        </label>
        {offer.providers.length > 0 && (
          <label className="check">
            <input type="radio" name="save-where" checked={where.kind === "both"} onChange={() => setWhere({ kind: "both", id: both })} />
            In both:
            {offer.providers.length > 1 ? (
              <select
                value={both}
                onChange={(e) => {
                  setBoth(e.target.value);
                  setWhere({ kind: "both", id: e.target.value });
                }}
              >
                {offer.providers.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            ) : (
              <span>{first?.name}</span>
            )}
            and Cernux <span className="muted small">(Cernux's copy is used when the manager is not available)</span>
          </label>
        )}
      </div>
      {inApp && (
        <p className="warn-text small">
          Kept inside Cernux's encrypted data. Anyone who gets a copy of that data and knows your Cernux master password could
          read it. It is never shown again and is left out of backups made without credentials.
        </p>
      )}
      <div className="actions">
        <button className="primary" disabled={busy} onClick={save}>
          {busy ? "Saving…" : "Save"}
        </button>
        <button disabled={busy} onClick={() => answer(null, false, false)}>
          Not now
        </button>
        <button className="link" disabled={busy} onClick={() => answer(null, false, true)}>
          Never for this connection
        </button>
      </div>
    </Modal>
  );
}
