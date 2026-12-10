import { api, errorMessage } from "../../api";
import { ask } from "../dialogs";
import type { StateView } from "../../types";
import type { ToastFn } from "./types";

export function KnownHosts(props: { state: StateView; reload: () => void; toast: ToastFn }) {
  const ctxName = (id: string) => (id === "manual" ? "manual" : (props.state.contexts.find((c) => c.id === id)?.name ?? id));
  return (
    <div className="settings-tab">
      <p className="muted small">Forget a key only after verifying the new one independently.</p>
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
