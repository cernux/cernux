import { useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { api, errorMessage } from "../api";
import { ask } from "./dialogs";
import { autoPick, rememberedCredential } from "../logic";
import type { ConnectEvent, ConnectRequest, CredentialChoice, Host, Profile, ProviderResult, SearchResult, SearchTarget, SudoMethod, SudoSource, Target, SaveOffer, WaitingManager } from "../types";
import { Modal, SecretInput, StateBadge } from "./ui";
import { SudoMethodSelect } from "./Editors";
import { EntryList, ManagerActions } from "./Entries";
import { HostWait, RETRY_MS } from "../hostWait";

export interface FlowSpec {
  key: string;
  /** What it connects to (`h:<id>` / `p:<id>`, `:sftp`): one at a time is being connected. */
  subject: string;
  /** Its terminal is open; it only waits for "Become root" now. */
  connected?: boolean;
  target: Target;
  host?: Host;
  profile?: Profile;
  /** auto: connect directly when exactly one confirmed match; pick: always show picker; all: search every allowed manager */
  mode: "auto" | "pick" | "all";
  asRoot: boolean;
  size: { cols: number; rows: number };
  /** "sftp": open an SFTP window instead of a terminal tab. */
  purpose?: "shell" | "sftp" | "tunnel";
  /** Purpose "tunnel": the tunnel that gets the connection (D52). */
  tunnel?: string;
  /** Asked by an AI assistant (D43): told to the backend when the flow ends. */
  aiRequest?: number;
  /** "Connect again" on a dropped tab: the new terminal takes its place, below its output (D50). */
  replaces?: string;
  /** Started by itself (a lost connection whose server answers again), not by the user: it never
   * takes the keyboard from what the user is typing in. */
  auto?: boolean;
}

type Prompt = Extract<
  ConnectEvent,
  { type: "host_key_unknown" | "input_required" | "keyboard_interactive" | "choose_agent_identity" | "choose_login_key" }
>;

const STAGES: Record<string, string> = {
  connecting: "Connecting, verifying the host key…",
  fetching_credential: "Fetching the entry from the password manager…",
  key_passphrase_lookup: "Looking up the key passphrase…",
  key_login: "Logging in with your SSH key…",
  authenticating: "Authenticating…",
  opening_shell: "Opening terminal…",
  opening_sftp: "Opening SFTP…",
};

export default function ConnectFlow(props: {
  spec: FlowSpec;
  onConnected: (sessionId: string, title: string) => void;
  /** A typed password worked: ask where to save it (shown after this flow ends). */
  onSaveOffer?: (offer: SaveOffer) => void;
  onDone: () => void;
  /** Something about the new session changed (sudo result): refresh what the tabs show. */
  onSessionChanged?: () => void;
  /** "Connect again" (`spec.replaces`) could not reach the server: the tab tries again by itself
   * instead of this dialog (D50); the flow then ends. */
  onUnreachable?: () => void;
  toast: (kind: "info" | "error" | "ok", text: string) => void;
  reload: () => void;
  providerName: (id: string) => string;
}) {
  const { spec } = props;
  const host = spec.host;
  const profile = spec.profile;
  // Manual connections are searched by address (no stored associations).
  const searchTarget: SearchTarget = host
    ? { type: "host", host_id: host.id }
    : { type: "address", address: profile!.address, context_id: profile!.context_id };
  // Remembered entry: connect directly; if it fails, fall back to the normal search/choice.
  const remembered = rememberedCredential(spec.mode, host, profile);
  const searchFirst = !remembered && (!!host || profile?.auth.type === "search" || spec.mode !== "auto");
  const subjectLabel = host ? (host.label ?? host.address) : (profile?.name ?? "");
  const address = host?.address ?? profile?.address ?? "";
  const serverLabel = subjectLabel === address ? address : `${subjectLabel} (${address})`;
  // "waiting": the chosen entry's manager needs something first; then it connects with that entry.
  // "unreachable": the server does not answer; it connects with the same choice once it does (D50).
  const [phase, setPhase] = useState<"searching" | "picking" | "connecting" | "waiting" | "unreachable" | "failed">(searchFirst ? "searching" : "connecting");
  const [search, setSearch] = useState<SearchResult | null>(null);
  const [scope, setScope] = useState<"associated" | "all_allowed">(spec.mode === "all" || !host ? "all_allowed" : "associated");
  const [skipped, setSkipped] = useState<string[]>([]);
  const [selected, setSelected] = useState<{ provider_id: string; credential_ref: string } | null>(null);
  // With entries found, the other ways of logging in are folded under "Other way".
  const [otherWays, setOtherWays] = useState(false);
  const [username, setUsername] = useState(host?.username ?? profile?.username ?? "");
  const isSftp = spec.purpose === "sftp";
  const isTunnel = spec.purpose === "tunnel";
  // No terminal: nothing to become root in.
  const noShell = isSftp || isTunnel;
  const [asRoot, setAsRoot] = useState(
    !noShell && (spec.asRoot || !!host?.sudo.enabled || (!!spec.profile?.sudo.enabled && spec.asRoot)),
  );
  // Kept as saved (no choice in the interface, D41).
  const [sudoSrc] = useState<SudoSource>(host?.sudo.source ?? spec.profile?.sudo.source ?? { type: "same_password" });
  const [sudoMethod, setSudoMethod] = useState<SudoMethod>(host?.sudo.method ?? spec.profile?.sudo.method ?? "sudo_i");
  const [rememberSudo, setRememberSudo] = useState(true);
  const [rememberChoice, setRememberChoice] = useState(true);
  const [waiting, setWaiting] = useState<(WaitingManager & { state: string }) | null>(null);
  const [stage, setStage] = useState<string>("connecting");
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const [changed, setChanged] = useState<Extract<ConnectEvent, { type: "host_key_changed" }> | null>(null);
  const [failure, setFailure] = useState<{ message: string; credential_status: string | null } | null>(null);
  const [connected, setConnected] = useState(false);
  const connectId = useRef<string | null>(null);
  // Latest dialog choices, read from the event callback.
  const rememberSudoRef = useRef(rememberSudo);
  const asRootRef = useRef(asRoot);
  const sudoSrcRef = useRef(sudoSrc);
  const sudoMethodRef = useRef(sudoMethod);
  const pickedRef = useRef(false);
  const fastPathRef = useRef(false);
  const fallbackRef = useRef(false);
  const waitingRef = useRef<(WaitingManager & { state: string }) | null>(null);
  // The attempt could not reach the server (sent before "failed").
  const unreachableRef = useRef(false);
  const waiter = useRef<HostWait | null>(null);
  // Why the server was not reached (shown while it tries again).
  const [unreached, setUnreached] = useState("");
  const rememberChoiceRef = useRef(rememberChoice);
  rememberChoiceRef.current = rememberChoice;
  rememberSudoRef.current = rememberSudo;
  asRootRef.current = asRoot;
  sudoSrcRef.current = sudoSrc;
  sudoMethodRef.current = sudoMethod;
  const chosen = useRef<CredentialChoice | null>(null);
  const chosenTitle = useRef<string | null>(null);
  const titleOf = (results: ProviderResult[] | undefined, pid: string, cref: string) =>
    results?.find((r) => r.provider_id === pid)?.candidates.find((c) => c.credential_ref === cref)?.title ?? null;
  const started = useRef(false);
  // Closed by the user (cancel, ×, Esc, Close) or unmounted: nothing more may happen afterwards
  // (no connection started, no dialog closed or opened). Checked after every await.
  const closedRef = useRef(false);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      waiter.current?.stop();
    };
  }, []);
  const over = () => closedRef.current || !mounted.current;

  /** The server does not answer: try again here, then connect with the same choice (D50). */
  const waitForServer = (message: string) => {
    if (over()) return;
    setUnreached(message);
    setPhase("unreachable");
    if (waiter.current) return waiter.current.resume();
    waiter.current = new HostWait(
      () => api.hostProbe(spec.target),
      () => startConnect(chosen.current),
      (e) => {
        if (over()) return;
        setFailure({ message: errorMessage(e), credential_status: null });
        setPhase("failed");
      },
      (m) => !over() && setUnreached(m),
    );
  };

  const runSearch = async (sc = scope, skip = skipped) => {
    if (over()) return;
    setPhase("searching");
    try {
      const r = await api.credentialsSearch(searchTarget, sc, skip);
      if (over()) return;
      setSearch(r);
      props.reload();
      const pick = spec.mode === "auto" && sc === "associated" && !started.current ? autoPick(r.results) : null;
      if (pick) {
        chosenTitle.current = titleOf(r.results, pick.provider_id, pick.credential_ref);
        startConnect({ type: "provider_ref", ...pick });
      } else {
        // The preferred entry, or the only one found, is selected (never used without your click).
        const cands = r.results.flatMap((x) => x.candidates.map((c) => ({ x, c })));
        const pref = cands.find((y) => y.c.preferred) ?? (cands.length === 1 ? cands[0] : undefined);
        if (pref) setSelected({ provider_id: pref.x.provider_id, credential_ref: pref.c.credential_ref });
        setPhase("picking");
      }
    } catch (e) {
      if (over()) return;
      props.toast("error", errorMessage(e));
      close();
    }
  };

  const initialized = useRef(false);
  useEffect(() => {
    // StrictMode runs effects twice in development: never start two connections.
    if (initialized.current) return;
    initialized.current = true;
    if (remembered) {
      fastPathRef.current = true;
      chosenTitle.current = host?.entry_title ?? null;
      startConnect({ type: "provider_ref", ...remembered });
    } else if (searchFirst) runSearch();
    else startConnect(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const startConnect = (cred: CredentialChoice | null, replaceKey: ConnectRequest["replace_key"] = null) => {
    if (over()) return;
    started.current = true;
    waitingRef.current = null;
    unreachableRef.current = false;
    chosen.current = cred;
    setPhase("connecting");
    setFailure(null);
    setStage("connecting");
    const req: ConnectRequest = {
      target: spec.target,
      credential: cred,
      username: username.trim() || null,
      sudo: asRoot ? sudoSrc : null,
      sudo_method: sudoMethod,
      cols: spec.size.cols,
      rows: spec.size.rows,
      purpose: spec.purpose ?? "shell",
      tunnel: spec.tunnel ?? null,
      replace_key: replaceKey,
      continues: spec.replaces ?? null,
    };
    api
      .connectStart(req, onEvent)
      .then((id) => {
        connectId.current = id;
        // Closed while it was starting: stop it.
        if (closedRef.current) api.connectCancel(id).catch(() => {});
      })
      .catch((e) => {
        if (over()) return;
        setFailure({ message: errorMessage(e), credential_status: null });
        setPhase("failed");
      });
  };

  const onEvent = (ev: ConnectEvent) => {
    if (closedRef.current) {
      // Cancelled by the user: a session that still opened is closed again (no tab for it).
      if (ev.type === "connected") api.sessionClose(ev.session_id).catch(() => {});
      else if (ev.type === "sftp_ready") api.sftpDiscard(ev.sftp_id).catch(() => {});
      else if (ev.type === "tunnel_ready") api.tunnelStop(ev.tunnel_id).catch(() => {});
      return;
    }
    if (!mounted.current) return;
    switch (ev.type) {
      case "stage":
        setStage(ev.stage);
        break;
      case "host_key_unknown":
      case "input_required":
      case "keyboard_interactive":
      case "choose_agent_identity":
      case "choose_login_key":
        setPrompt(ev);
        break;
      case "host_key_changed":
        setChanged(ev);
        break;
      case "save_offer":
        props.onSaveOffer?.({ token: ev.token, title: ev.title, providers: ev.providers });
        break;
      case "sftp_ready":
      case "tunnel_ready":
      case "connected":
        setConnected(true);
        if (ev.type === "connected") props.onConnected(ev.session_id, ev.title);
        else if (ev.type === "sftp_ready") api.sftpOpenWindow(ev.sftp_id).catch((e) => props.toast("error", errorMessage(e)));
        props.reload(); // "Recent" and associations changed in the backend
        // Remember the explicit sudo choice made in this dialog for the host.
        if (ev.type === "connected" && host && rememberSudoRef.current && pickedRef.current && (asRootRef.current !== host.sudo.enabled || asRootRef.current)) {
          api
            .hostSetSudo(host.id, { enabled: asRootRef.current, source: sudoSrcRef.current, method: sudoMethodRef.current })
            .then(props.reload)
            .catch(() => {});
        }
        const keyEntry = chosen.current?.type === "key_file" ? chosen.current.entry : null;
        if (host && keyEntry) {
          api
            .associationConfirm(host.id, keyEntry.provider_id, keyEntry.credential_ref, chosenTitle.current, rememberChoiceRef.current)
            .then(props.reload)
            .catch(() => {});
        }
        if (host && chosen.current?.type === "provider_ref") {
          api
            .associationConfirm(
              host.id,
              chosen.current.provider_id,
              chosen.current.credential_ref,
              chosenTitle.current,
              fastPathRef.current || rememberChoiceRef.current,
            )
            .then(props.reload)
            .catch(() => {});
        }
        // Remember the chosen entry for this manual connection (only a reference, never the secret).
        if (profile && chosen.current?.type === "provider_ref" && !fastPathRef.current && rememberChoiceRef.current) {
          const c = chosen.current;
          // Only the entry is remembered (the connection's list, sudo and assistants stay).
          api
            .profileRememberEntry(profile.id, c.provider_id, c.credential_ref, false)
            .then(props.reload)
            .catch(() => {});
        }
        break;
      case "sudo":
        props.onSessionChanged?.();
        props.toast(
          ev.status === "elevated" || ev.status === "password_sent" || ev.status === "started"
            ? "info"
            : ev.status === "rejected" || ev.status === "failed"
              ? "error"
              : "info",
          `sudo: ${ev.message}`,
        );
        break;
      case "passphrase_from_vault": {
        const name = props.providerName(ev.provider_id);
        props.toast("ok", `Key passphrase taken from ${name}.`);
        // Remember which entry unlocks this key (reference only).
        if (profile && profile.auth.type === "key_file") {
          api
            .profileRememberEntry(profile.id, ev.provider_id, ev.credential_ref, true)
            .then(props.reload)
            .catch(() => {});
        }
        break;
      }
      case "manager_not_ready":
        waitingRef.current = { id: ev.provider_id, name: props.providerName(ev.provider_id), state: ev.state, action: ev.action, message: ev.message };
        break;
      case "unreachable":
        unreachableRef.current = true;
        break;
      case "failed":
        setPrompt(null);
        if (unreachableRef.current) {
          unreachableRef.current = false;
          // A dropped tab tries again by itself (this flow ends); otherwise this dialog does.
          if (spec.replaces && props.onUnreachable) {
            props.onUnreachable();
            break;
          }
          fallbackRef.current = true;
          waitForServer(ev.message);
          break;
        }
        if (waitingRef.current) {
          // An entry is chosen: only its manager is asked, for what it needs. No search.
          fallbackRef.current = true;
          setWaiting(waitingRef.current);
          setPhase("waiting");
          break;
        }
        if (fastPathRef.current && ev.credential_status) {
          // The remembered entry did not work: normal process (search + your choice).
          fastPathRef.current = false;
          fallbackRef.current = true;
          props.toast("info", `Remembered entry failed: ${ev.message} Choose again.`);
          props.reload();
          runSearch();
          break;
        }
        setFailure({ message: ev.message, credential_status: ev.credential_status });
        setPhase("failed");
        props.reload();
        break;
      case "done":
        if (fallbackRef.current) {
          // End of the failed fast attempt; the dialog stays open for the choice.
          fallbackRef.current = false;
          break;
        }
        setPrompt(null);
        setPhase((p) => {
          if (p !== "failed") props.onDone();
          return p;
        });
        break;
    }
  };

  // Started by itself: its dialogs ask for the keyboard as they appear, and what the user is typing
  // in another terminal would go into them (and with Enter, to this server). The keyboard stays
  // where it was, until the user answers one of them.
  const shown = `${phase} ${prompt?.request_id ?? ""} ${!!changed}`;
  const quiet = useRef(!!spec.auto);
  const keyboard = useRef<{ shown: string; at: Element | null }>({ shown: "", at: null });
  if (quiet.current && keyboard.current.shown !== shown) keyboard.current = { shown, at: document.activeElement };
  useEffect(() => {
    const back = () => {
      const at = keyboard.current.at;
      const now = document.activeElement;
      if (!quiet.current || now === at) return;
      if (at instanceof HTMLElement && at !== document.body && at.isConnected) at.focus();
      else if (now instanceof HTMLElement) now.blur();
    };
    back();
    // (Strict mode runs the dialog's own effects, which focus it, once more after this one.)
    queueMicrotask(back);
  }, [shown]);

  const respond = (r: Parameters<typeof api.connectRespond>[1]) => {
    if (!prompt) return;
    quiet.current = false;
    const id = prompt.request_id;
    setPrompt(null);
    api.connectRespond(id, r).catch((e) => props.toast("error", errorMessage(e)));
  };

  /** The user closes the dialog (cancel, ×, Esc, Close): a running attempt is stopped. */
  const close = () => {
    if (closedRef.current) return;
    closedRef.current = true;
    waiter.current?.stop();
    if (connectId.current) api.connectCancel(connectId.current).catch(() => {});
    props.onDone();
  };

  // ------------------------------------------------------------- render
  const prompts = (
    <>
      {prompt?.type === "host_key_unknown" && <HostKeyPrompt ev={prompt} respond={respond} />}
      {prompt?.type === "input_required" && <InputPrompt ev={prompt} respond={respond} />}
      {prompt?.type === "keyboard_interactive" && <KiPrompt ev={prompt} server={serverLabel} respond={respond} />}
      {prompt?.type === "choose_agent_identity" && (
        <Modal title="Choose SSH agent identity" onClose={() => respond({ type: "agent_identity", index: null })}>
          <p>Only the selected key is offered to the server.</p>
          {prompt.identities.map((i, n) => (
            <button key={i.fingerprint} className="list-item" onClick={() => respond({ type: "agent_identity", index: n })}>
              <b>{i.comment || "(no comment)"}</b> <span className="mono">{i.algorithm}</span>
              <br />
              <span className="mono small">{i.fingerprint}</span>
            </button>
          ))}
        </Modal>
      )}
      {prompt?.type === "choose_login_key" && (
        <Modal title="This server only accepts SSH keys" onClose={() => respond({ type: "login_key", index: null })}>
          <p>Remembered for this host. The entry is still used for sudo.</p>
          {prompt.keys.map((k, n) => (
            <button key={k} className="list-item mono small" onClick={() => respond({ type: "login_key", index: n })}>
              {k}
            </button>
          ))}
        </Modal>
      )}
      {changed && (
        <Modal title="WARNING: host key changed" onClose={() => setChanged(null)}>
          <p className="error">
            The host key of {changed.host}:{changed.port} differs from the stored one: a reinstalled server, or an attack. No credential
            was sent.
          </p>
          <p>
            Expected: <span className="mono">{changed.expected_fingerprint}</span>
            <br />
            Presented ({changed.algorithm}): <span className="mono">{changed.presented_fingerprint}</span>
          </p>
          <p>Replace the saved key only after checking the new fingerprint on the server itself (its console, or its administrator).</p>
          <div className="actions">
            <button className="primary" autoFocus onClick={close}>
              Cancel
            </button>
            <button
              className="danger"
              onClick={async () => {
                const c = changed;
                if (!(await ask(`Replace the saved key of ${c.host}:${c.port} with ${c.presented_fingerprint}?`, { ok: "Replace", danger: true }))) return;
                // Connect again: the saved key is replaced only if the server presents exactly
                // this one (checked by the backend, which keeps the old key otherwise).
                setChanged(null);
                startConnect(chosen.current, { old: c.expected_fingerprint, new: c.presented_fingerprint });
              }}
            >
              Replace key…
            </button>
          </div>
        </Modal>
      )}
    </>
  );

  if (phase === "searching")
    return (
      <Modal title={`Searching entries for ${host?.address ?? profile?.address}`} onClose={close}>
        <p className="muted">
          Querying {scope === "associated" ? "password managers that know this host" : "all allowed password managers"}… Approve access
          if asked.
        </p>
      </Modal>
    );

  if (phase === "waiting" && waiting) {
    return (
      <Modal title={`${isSftp ? "SFTP to" : isTunnel ? "Tunnel through" : "Connect to"} ${subjectLabel}`} onClose={close}>
        <p>
          This {host ? "host" : "connection"} logs in with {chosenTitle.current ? <b>{chosenTitle.current}</b> : "an entry"} from {waiting.name}.
        </p>
        <div className="provider-block">
          <div className="provider-head">
            <b>{waiting.name}</b> <StateBadge state={waiting.state} />
            {waiting.message && <span className="muted small"> {waiting.message}</span>}
          </div>
          <div className="provider-actions">
            <ManagerActions
              manager={waiting}
              onTried={(ready) => ready && startConnect(chosen.current)}
              onRetry={() => startConnect(chosen.current)}
              toast={props.toast}
              autoFocus
            />
          </div>
        </div>
        <div className="actions">
          <button
            onClick={() => {
              fastPathRef.current = false;
              runSearch();
            }}
          >
            Choose another entry
          </button>
          <button className="link" onClick={close}>
            Cancel
          </button>
        </div>
      </Modal>
    );
  }

  if (phase === "picking" && search) {
    const total = search.results.reduce((n, r) => n + r.candidates.length, 0);
    const notReady = search.results.filter((r) => !r.complete && !skipped.includes(r.provider_id));
    return (
      <Modal title={`${isSftp ? "SFTP to" : isTunnel ? "Tunnel through" : "Connect to"} ${subjectLabel}`} onClose={close} wide>
        <p className="muted small">
          {search.scope_used === "associated"
            ? "Searched only where this host was found before."
            : "Searched all managers allowed for this context."}
          {search.missing_associations > 0 &&
            ` ${search.missing_associations} known ${search.missing_associations === 1 ? "entry" : "entries"} not returned this time.`}
        </p>
        {(!search.complete || notReady.length > 0) && (
          <p className="warn-text small">Search incomplete: skipped or unavailable managers were not searched.</p>
        )}
        {search.results.length === 0 && <p>No password manager for this context. Use a method below.</p>}
        <EntryList
          results={search.results}
          selected={selected}
          onSelect={(r, c) => {
            setSelected({ provider_id: r.provider_id, credential_ref: c.credential_ref });
            if (!host?.username && !profile?.username && c.username) setUsername("");
          }}
          onSearch={() => runSearch()}
          toast={props.toast}
          skipped={skipped}
          onSkip={(id) => setSkipped((s) => [...s, id])}
        />
        {total > 1 && <p className="small muted">Several entries match: choose one. None is tried automatically.</p>}
        {total === 0 && search.results.some((r) => r.complete && (r.kind === "keepassxc" || r.kind === "keepass2_natmsg")) && (
          <p className="small">
            KeePassXC finds an entry by its URL: set it to <span className="mono">ssh://{host?.address ?? profile?.address}</span>{" "}
            <button
              className="link"
              onClick={() =>
                writeText(`ssh://${host?.address ?? profile?.address}`)
                  .then(() => props.toast("ok", "Copied."))
                  .catch((e) => props.toast("error", errorMessage(e)))
              }
            >
              Copy
            </button>
            , save, then <b>Search again</b>.
          </p>
        )}
        <div className="row">
          <label className="field grow">
            <span>Username</span>
            <input value={username} onChange={(e) => setUsername(e.target.value)} placeholder="from the entry" />
          </label>
        </div>
        {total > 0 && (
        <label className="check small">
          <input type="checkbox" checked={rememberChoice} onChange={(e) => setRememberChoice(e.target.checked)} /> Remember this choice
          {host ? " for this host" : " for this connection"}
        </label>
        )}
        {!noShell && (
        <div className="row">
          <label className="check">
            <input type="checkbox" checked={asRoot} onChange={(e) => setAsRoot(e.target.checked)} /> Become root
          </label>
          {asRoot && (
            <SudoMethodSelect method={sudoMethod} onChange={setSudoMethod} />
          )}
          {host && (asRoot || host.sudo.enabled) && (
            <label className="check small">
              <input type="checkbox" checked={rememberSudo} onChange={(e) => setRememberSudo(e.target.checked)} /> Remember for this host
            </label>
          )}
        </div>
        )}
        <div className="actions">
          <button
            className="primary"
            disabled={!selected}
            onClick={() => {
              pickedRef.current = true;
              if (selected) {
                chosenTitle.current = titleOf(search?.results, selected.provider_id, selected.credential_ref);
                startConnect({ type: "provider_ref", ...selected });
              }
            }}
          >
            Connect
          </button>
          {total === 0 && search.results.length > 0 && (
            // An entry added or corrected in the manager meanwhile. The same managers are asked.
            <button onClick={() => runSearch()}>Search again</button>
          )}
          {search.scope_used === "associated" && (
            <button
              onClick={() => {
                setScope("all_allowed");
                runSearch("all_allowed");
              }}
            >
              Search all allowed managers
            </button>
          )}
          {total > 0 && !otherWays && (
            <button className="link" aria-expanded={false} onClick={() => setOtherWays(true)}>
              Other way ▾
            </button>
          )}
          {(total === 0 || otherWays) && (
          <>
          <button onClick={() => ((pickedRef.current = true), startConnect({ type: "ask_password" }))}>Type password</button>
          <button onClick={() => ((pickedRef.current = true), startConnect({ type: "agent", fingerprint: null }))}>SSH agent</button>
          <button
            title={selected ? "Username, passphrase and sudo password from the selected entry" : undefined}
            onClick={async () => {
              const p = await open({ multiple: false, directory: false, title: "Select private key" });
              if (typeof p === "string") {
                pickedRef.current = true;
                // Use the selected entry (or the only one found) for username, passphrase and sudo.
                const all = search?.results.flatMap((r) => r.candidates.map((c) => ({ provider_id: r.provider_id, credential_ref: c.credential_ref }))) ?? [];
                const entry = selected ?? (all.length === 1 ? all[0] : null);
                chosenTitle.current = entry ? titleOf(search?.results, entry.provider_id, entry.credential_ref) : null;
                startConnect({ type: "key_file", path: p, entry });
              }
            }}
          >
            Key file…
          </button>
          </>
          )}
          <button className="link" onClick={close}>
            Cancel
          </button>
        </div>
        {prompts}
      </Modal>
    );
  }

  if (phase === "unreachable")
    return (
      <Modal title={`${isSftp ? "SFTP to" : isTunnel ? "Tunnel through" : "Connect to"} ${subjectLabel}`} onClose={close}>
        <p className="error">{unreached}</p>
        <p className="muted">Trying to connect every {RETRY_MS / 1000} s.</p>
        <div className="actions">
          <button autoFocus onClick={close}>
            Cancel
          </button>
        </div>
        {prompts}
      </Modal>
    );

  if (phase === "failed" && failure)
    return (
      <Modal title="Connection failed" onClose={close}>
        <p className="error">{failure.message}</p>
        <div className="actions">
          <button
            onClick={() => {
              setScope("all_allowed");
              runSearch("all_allowed");
            }}
          >
            Search all allowed managers
          </button>
          {host && <button onClick={() => runSearch()}>Choose credential</button>}
          <button onClick={close}>Close</button>
        </div>
        {prompts}
      </Modal>
    );

  // connecting
  return (
    <>
      {!connected && !prompt && (
        <Modal title={`${isSftp ? "SFTP: connecting" : isTunnel ? "Tunnel: connecting" : "Connecting"} to ${host?.label ?? host?.address ?? spec.profile?.name ?? ""}`} onClose={close}>
          <p className="muted">{STAGES[stage] ?? stage}</p>
          <button onClick={close}>Cancel</button>
        </Modal>
      )}
      {prompts}
    </>
  );
}

function HostKeyPrompt(props: {
  ev: Extract<ConnectEvent, { type: "host_key_unknown" }>;
  respond: (r: { type: "host_key"; accept: boolean }) => void;
}) {
  const { ev } = props;
  return (
    <Modal title="Unknown host key" onClose={() => props.respond({ type: "host_key", accept: false })}>
      <p>
        First connection to <b>{ev.host}</b> port {ev.port}. Trust it only if this fingerprint matches the server's:
      </p>
      <p className="mono fingerprint">
        {ev.algorithm}
        <br />
        {ev.fingerprint}
      </p>
      <p className="muted small">On the server: ssh-keygen -lf /etc/ssh/ssh_host_*_key.pub</p>
      <div className="actions">
        <button className="primary" onClick={() => props.respond({ type: "host_key", accept: true })}>
          Trust and continue
        </button>
        <button onClick={() => props.respond({ type: "host_key", accept: false })}>Reject</button>
      </div>
    </Modal>
  );
}

function InputPrompt(props: {
  ev: Extract<ConnectEvent, { type: "input_required" }>;
  respond: (r: { type: "input"; value: string | null }) => void;
}) {
  const [v, setV] = useState("");
  const send = () => {
    const val = v;
    setV("");
    props.respond({ type: "input", value: val });
  };
  const isText = props.ev.kind === "username";
  return (
    <Modal title={props.ev.label} onClose={() => props.respond({ type: "input", value: null })}>
      {isText ? (
        <label className="field">
          <input autoFocus value={v} onChange={(e) => setV(e.target.value)} onKeyDown={(e) => e.key === "Enter" && send()} />
        </label>
      ) : (
        <SecretInput value={v} onChange={setV} autoFocus onEnter={send} />
      )}
      <p className="muted small">Used once, never stored.</p>
      <div className="actions">
        <button className="primary" onClick={send}>
          OK
        </button>
        <button onClick={() => props.respond({ type: "input", value: null })}>Cancel</button>
      </div>
    </Modal>
  );
}

function KiPrompt(props: {
  /** The server that asks, as Cernux knows it. */
  server: string;
  ev: Extract<ConnectEvent, { type: "keyboard_interactive" }>;
  respond: (r: { type: "keyboard"; answers: { value: string; use_credential: boolean }[] | null }) => void;
}) {
  const { ev } = props;
  const [vals, setVals] = useState(ev.prompts.map(() => ({ value: "", use_credential: false })));
  const inputs = useRef<(HTMLInputElement | null)[]>([]);
  const send = () => {
    const a = vals;
    setVals(ev.prompts.map(() => ({ value: "", use_credential: false })));
    props.respond({ type: "keyboard", answers: a });
  };
  // Enter goes to the next question still to answer; on the last one it sends the answers.
  const next = (i: number) => {
    for (let j = i + 1; j < ev.prompts.length; j++) {
      if (!vals[j].use_credential && inputs.current[j]) return inputs.current[j]!.focus();
    }
    send();
  };
  return (
    <Modal title={`Login to ${props.server}`} onClose={() => props.respond({ type: "keyboard", answers: null })}>
      <p className="small">
        <b>{props.server}</b> asks this, not Cernux. Your answers go to that server: never type your Cernux master password here.
      </p>
      {(ev.name || ev.instructions) && (
        <blockquote className="server-says">
          {ev.name && <b>{ev.name}</b>}
          {ev.instructions && <p>{ev.instructions}</p>}
        </blockquote>
      )}
      {ev.prompts.map((p, i) => (
        <div key={i}>
          <SecretInput
            label={p.prompt}
            echo={p.echo}
            autoFocus={i === 0}
            disabled={vals[i].use_credential}
            value={vals[i].value}
            onChange={(v) => setVals((cur) => cur.map((x, j) => (j === i ? { ...x, value: v } : x)))}
            onEnter={() => next(i)}
            inputRef={(el) => {
              inputs.current[i] = el;
            }}
          />
          {!p.echo && ev.can_use_credential && (
            <label className="check small">
              <input
                type="checkbox"
                checked={vals[i].use_credential}
                onChange={(e) => setVals((cur) => cur.map((x, j) => (j === i ? { value: "", use_credential: e.target.checked } : x)))}
              />
              Use the selected entry's password
            </label>
          )}
        </div>
      ))}
      <div className="actions">
        <button className="primary" onClick={send}>
          Send
        </button>
        <button onClick={() => props.respond({ type: "keyboard", answers: null })}>Cancel</button>
      </div>
    </Modal>
  );
}
