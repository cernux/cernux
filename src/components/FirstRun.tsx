import { useEffect, useState } from "react";
import { api } from "../api";
import { getFirstRunHidden, setFirstRunHidden } from "../prefs";
import type { ProviderKind, StateView } from "../types";

const FOUND: Record<string, string> = {
  keepassxc: "KeePassXC is running on this computer.",
  bitwarden: "The Bitwarden CLI (bw) is installed.",
  onepassword: "The 1Password CLI (op) is installed.",
  passbolt: "The Passbolt CLI is installed.",
};

/**
 * First steps, where the terminals go while none is open: a password manager, hosts, a first
 * connection. Each step is ticked from the data; gone once all are done (or hidden).
 */
export function FirstRun(props: { state: StateView; openSettings: () => void; openImport: () => void; addConnection: () => void }) {
  const st = props.state;
  const [hidden, setHidden] = useState(getFirstRunHidden());
  const [found, setFound] = useState<ProviderKind[]>([]);
  const hasManager = st.providers.length > 0;
  const hasHosts = st.hosts.length + st.profiles.length > 0;
  const connected = st.recent.length > 0;
  useEffect(() => {
    if (!hasManager) api.providersDetect().then(setFound).catch(() => {});
  }, [hasManager]);
  if (hidden || (hasManager && hasHosts && connected)) return null;
  const step = (done: boolean, title: string, body: React.ReactNode) => (
    <li className={done ? "done" : ""}>
      <span className="first-run-mark" aria-hidden="true">
        {done ? "✓" : "○"}
      </span>
      <div>
        <b>{title}</b>
        {!done && <div className="small">{body}</div>}
      </div>
    </li>
  );
  return (
    <div className="first-run">
      <h3>First steps</h3>
      <ol>
        {step(
          hasManager,
          "Connect a password manager",
          <>
            {found.map((k) => (
              <div key={k} className="ok-text">
                {FOUND[k]}
              </div>
            ))}
            Cernux takes each password from it when you connect, and keeps none. <button className="link" onClick={props.openSettings}>Settings › Password managers</button>{" "}
            · or log in with a key or a typed password.
          </>,
        )}
        {step(
          hasHosts,
          "Add your servers",
          <>
            <button className="link" onClick={props.openImport}>Import</button> any text file with addresses (inventories, CSV, logs…), or{" "}
            <button className="link" onClick={props.addConnection}>add a connection</button>.
          </>,
        )}
        {step(connected, "Connect", <>Click a server on the left, or type user@host in the search and press Enter.</>)}
      </ol>
      <button
        className="link small"
        onClick={() => {
          setFirstRunHidden(true);
          setHidden(true);
        }}
      >
        Hide
      </button>
    </div>
  );
}
