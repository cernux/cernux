// The password managers' entries for a server: the list to choose from (when connecting and in the
// editors) and what a manager that is not ready needs.
import { useEffect, useRef, useState } from "react";
import { api, errorMessage } from "../api";
import { asksOnScreen } from "../logic";
import type { CandidateView, EntryChoice, ProviderResult, SearchResult, SearchTarget, StateView, WaitingManager } from "../types";
import { SecretInput, StateBadge } from "./ui";

type ToastFn = (k: "info" | "error" | "ok", t: string) => void;

/** Unlock, sign in to or pair a manager, or try again. What is typed is sent once and dropped. */
export function ManagerActions(props: {
  manager: WaitingManager;
  /** After an answer: it is ready now, or not (said in a message). */
  onTried: (ready: boolean) => void;
  onRetry: () => void;
  toast: ToastFn;
  autoFocus?: boolean;
}) {
  const { manager: m, toast } = props;
  const [pw, setPw] = useState("");
  const [busy, setBusy] = useState(false);
  // Closed, or another list in its place, while the manager was answering: nothing more happens.
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const go = async () => {
    if (busy) return;
    setBusy(true);
    const unlock = m.action === "enter_master_password";
    let ready = false;
    try {
      if (m.action === "sign_in") toast("info", `Approve Cernux in the ${m.name} app.`);
      else if (m.action === "pair") toast("info", `Approve the pairing request in ${m.name}.`);
      const typed = pw;
      setPw("");
      const out = await api.providerAuthenticate(m.id, unlock ? typed : null);
      if (!mounted.current) return;
      ready = out.state === "READY";
      if (!ready) toast("error", out.message ?? (unlock ? "Unlock failed." : out.state));
      else if (!unlock) toast("ok", out.message ?? out.state);
    } catch (e) {
      if (!mounted.current) return;
      toast("error", errorMessage(e));
    }
    setBusy(false);
    props.onTried(ready);
  };

  if (m.action === "enter_master_password")
    return (
      <>
        <SecretInput
          value={pw}
          onChange={setPw}
          autoFocus={props.autoFocus}
          placeholder={m.message?.includes("passphrase") ? `${m.name} passphrase` : `${m.name} master password`}
          onEnter={go}
        />
        <button disabled={busy} onClick={go}>
          Unlock
        </button>
      </>
    );
  if (m.action === "sign_in" || m.action === "pair")
    return (
      <button disabled={busy} onClick={go}>
        {busy ? "Waiting for approval…" : m.action === "pair" ? "Pair" : "Sign in"}
      </button>
    );
  if (m.action === "open_external_app" || m.action === "retry")
    return (
      // A manager that did not answer is skipped until it does: Retry tries it now.
      <button onClick={() => api.providerRetry(m.id).catch(() => {}).finally(props.onRetry)}>Retry</button>
    );
  return null;
}

/** Each manager with its entries, one of them selected. */
export function EntryList(props: {
  results: ProviderResult[];
  selected: { provider_id: string; credential_ref: string } | null;
  onSelect: (r: ProviderResult, c: CandidateView) => void;
  /** Search again: after unlocking a manager, or to retry. */
  onSearch: () => void;
  toast: ToastFn;
  /** Managers the user left out. */
  skipped?: string[];
  onSkip?: (providerId: string) => void;
  /** Managers left out because they would ask on screen: searched when the user says so. */
  onAskManager?: (providerId: string) => void;
}) {
  return props.results.map((r) => {
    const skipped = r.skipped || !!props.skipped?.includes(r.provider_id);
    const ask = skipped && props.onAskManager;
    return (
      <div key={r.provider_id} className="provider-block">
        <div className="provider-head">
          <b>{r.provider_name}</b> {!ask && <StateBadge state={skipped ? "CANCELLED" : r.state} />}
          {r.message && !ask && <span className="muted small"> {skipped ? "Skipped." : r.message}</span>}
          {ask && (
            <button onClick={() => ask(r.provider_id)} title={`${r.provider_name} may ask you to allow it`}>
              Show its entries
            </button>
          )}
        </div>
        {!skipped && !r.complete && (props.onSkip || (r.action && r.action !== "configure")) && (
          <div className="provider-actions">
            <ManagerActions
              manager={{ id: r.provider_id, name: r.provider_name, action: r.action, message: r.message }}
              onTried={props.onSearch}
              onRetry={props.onSearch}
              toast={props.toast}
            />
            {props.onSkip && (
              <button className="link" onClick={() => props.onSkip!(r.provider_id)}>
                Skip this manager
              </button>
            )}
          </div>
        )}
        {r.candidates.map((c) => {
          const sel = props.selected?.provider_id === r.provider_id && props.selected.credential_ref === c.credential_ref;
          return (
            <label key={c.credential_ref} className={sel ? "candidate selected" : "candidate"}>
              <input type="radio" name="cand" checked={sel} onChange={() => props.onSelect(r, c)} />
              <span>
                <b>{c.title}</b> — {c.username ?? <i>no username</i>}
                {c.location && <span className="muted small"> · {c.location}</span>}
                {c.confirmed && <span className="badge ok">used before</span>}
              </span>
            </label>
          );
        })}
      </div>
    );
  });
}

/**
 * The entry a host or manual connection logs in with, in its editor: the ones found for it, looked
 * up as the editor opens. Managers that answer with a question of their own (KeePassXC, 1Password)
 * wait for a click: opening an editor must not bring up another program's window.
 */
export function EntryChooser(props: {
  target: SearchTarget;
  value: EntryChoice | null;
  onChange: (v: EntryChoice | null) => void;
  state: StateView;
  toast: ToastFn;
  /** Text of the "no entry" choice; left out, there is none. */
  none?: string;
}) {
  const { target, value } = props;
  const [found, setFound] = useState<SearchResult | null>(null);
  const [busy, setBusy] = useState(false);
  const asked = useRef<string[]>([]);
  const scope = useRef<"associated" | "all_allowed">(target.type === "host" ? "associated" : "all_allowed");
  const run = useRef(0); // the last search: the answer of an older one is dropped
  // The address typed in a manual connection, or its context, changed: the list was another server's.
  const key = JSON.stringify(target);
  const searched = useRef<string | null>(null);
  const ready = target.type === "host" || !!target.address;

  const search = async () => {
    const n = ++run.current;
    if (searched.current !== key) asked.current = [];
    searched.current = key;
    setBusy(true);
    try {
      const skip = props.state.providers.filter((p) => asksOnScreen(p.kind) && !asked.current.includes(p.id)).map((p) => p.id);
      const r = await api.credentialsSearch(target, scope.current, skip);
      if (n === run.current) setFound(r);
    } catch (e) {
      if (n === run.current) props.toast("error", errorMessage(e));
    }
    if (n === run.current) setBusy(false);
  };
  useEffect(() => {
    if (ready) search();
    return () => {
      run.current++;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const current = found && searched.current === key ? found : null;
  const listed = !!value && !!current?.results.some((r) => r.provider_id === value.provider_id && r.candidates.some((c) => c.credential_ref === value.credential_ref));
  const its = value && current?.results.find((r) => r.provider_id === value.provider_id);
  return (
    <div className="entry-chooser">
      {props.none && (
        <label className={value ? "candidate" : "candidate selected"}>
          <input type="radio" name="cand" checked={!value} onChange={() => props.onChange(null)} /> <span>{props.none}</span>
        </label>
      )}
      {value && !listed && (
        <label className="candidate selected">
          <input type="radio" name="cand" checked readOnly />{" "}
          <span>
            <b>{value.title ?? value.credential_ref}</b>
            <span className="muted small"> · {props.state.providers.find((p) => p.id === value.provider_id)?.name ?? "removed manager"}</span>
            {its?.complete && <span className="warn-text small"> · not found for this server now</span>}
          </span>
        </label>
      )}
      {current && (
        <EntryList
          results={current.results}
          selected={value}
          onSelect={(r, c) => props.onChange({ provider_id: r.provider_id, credential_ref: c.credential_ref, title: c.title })}
          onSearch={search}
          onAskManager={(id) => {
            asked.current = [...asked.current, id];
            search();
          }}
          toast={props.toast}
        />
      )}
      {current?.results.length === 0 && <p className="muted small">No password manager for this context.</p>}
      {current?.results.map(
        (r) =>
          r.complete &&
          !r.candidates.length &&
          !r.message && (
            <p key={r.provider_id} className="muted small">
              No entries for this server in {r.provider_name}.
            </p>
          ),
      )}
      <div className="row small">
        {busy ? (
          <span className="muted">Looking for entries…</span>
        ) : (
          <>
            {(!current || current.scope_used === "all_allowed") && (
              <button disabled={!ready} onClick={search}>
                {current ? "Search again" : "Search password managers"}
              </button>
            )}
            {current?.scope_used === "associated" && (
              <button
                onClick={() => {
                  scope.current = "all_allowed";
                  search();
                }}
              >
                Search all allowed managers
              </button>
            )}
          </>
        )}
      </div>
    </div>
  );
}
