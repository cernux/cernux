import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { api, errorMessage } from "../api";
import { useActivityPing } from "../activity";
import type { DialogInit, StateView } from "../types";
import { HostEditor, ProfileEditor } from "./Editors";
import ImportDialog from "./ImportDialog";
import SettingsDialog from "./SettingsDialog";
import TunnelsWindow from "./TunnelsWindow";
import { InWindow, Toasts, useToasts } from "./ui";

/**
 * A dialog window (label `dlg-*`): Settings, Import hosts, Tunnels, or the editor of a host / manual
 * connection, as a normal window instead of an overlay in the main window. It reads the app
 * state itself and refreshes when it changes ("state-changed", also from other windows); the
 * main window refreshes the same way. Closed on lock by the backend.
 */
export default function DialogApp() {
  const [init, setInit] = useState<DialogInit | null>(null);
  const [st, setSt] = useState<StateView | null>(null);
  const [version, setVersion] = useState("");
  const [paths, setPaths] = useState<string[]>([]);
  // New manual connection: the `user@host:port` typed in the main window's search, also when this
  // window was already open (`n`: typed again).
  const [prefill, setPrefill] = useState<{ text: string; n: number } | undefined>(undefined);
  const [err, setErr] = useState<string | null>(null);
  const { toasts, toast, dismiss } = useToasts();
  const kindRef = useRef<string | null>(null);
  useActivityPing();

  const reload = useCallback(() => {
    api
      .stateGet()
      .then(setSt)
      .catch((e) => setErr(errorMessage(e)));
  }, []);
  const close = useCallback(() => {
    api.windowCloseSelf().catch(() => {});
  }, []);
  const addPaths = (list: string[]) => setPaths((cur) => [...cur, ...list.filter((p) => !cur.includes(p))]);

  useEffect(() => {
    api
      .dialogInit()
      .then((i) => {
        kindRef.current = i.kind;
        setInit(i);
        if (i.kind === "import") setPaths(i.paths);
        else if (i.kind === "profile" && i.paths[0]) setPrefill({ text: i.paths[0], n: 0 });
      })
      .catch((e) => setErr(errorMessage(e)));
    api
      .vaultStatus()
      .then((v) => setVersion(v.version))
      .catch(() => {});
    reload();
    const unState = listen("state-changed", () => reload());
    // Files dropped on the main window while this Import window is open, or an address typed in
    // its search while this "New manual connection" window is.
    const unPaths = listen("import-paths", () => {
      api
        .dialogTakePaths()
        .then((p) => {
          if (!p.length) return;
          if (kindRef.current === "profile") setPrefill((cur) => ({ text: p[p.length - 1], n: (cur?.n ?? 0) + 1 }));
          else addPaths(p);
        })
        .catch(() => {});
    });
    // Files dropped on this window (Import only).
    const unDrop = getCurrentWebview().onDragDropEvent((ev) => {
      if (ev.payload.type === "drop" && kindRef.current === "import" && ev.payload.paths.length) addPaths(ev.payload.paths);
    });
    return () => {
      unState.then((f) => f());
      unPaths.then((f) => f());
      unDrop.then((f) => f());
    };
  }, [reload]);

  const host = init?.kind === "host" ? st?.hosts.find((h) => h.id === init.id) : undefined;
  const profile = init?.kind === "profile" && init.id !== "new" ? st?.profiles.find((p) => p.id === init.id) : undefined;
  const title = !init
    ? null
    : init.kind === "settings"
      ? "Settings"
      : init.kind === "import"
        ? "Import hosts"
        : init.kind === "tunnels"
        ? "Tunnels"
        : init.kind === "host"
          ? host && `Edit ${host.address}`
          : init.id === "new"
            ? "New manual connection"
            : profile && `Edit ${profile.name}`;
  useEffect(() => {
    if (title) document.title = `${title} - Cernux`;
  }, [title]);

  if (err) return <div className="center muted">{err}</div>;
  if (!init || !st) return <div className="center muted">Loading…</div>;
  let body;
  if (init.kind === "settings") body = <SettingsDialog state={st} version={version} reload={reload} toast={toast} onClose={close} />;
  else if (init.kind === "import")
    body = <ImportDialog state={st} paths={paths} setPaths={setPaths} onClose={close} toast={toast} />;
  else if (init.kind === "tunnels") body = <TunnelsWindow state={st} onClose={close} toast={toast} />;
  else if (init.kind === "host")
    body = host ? <HostEditor host={host} state={st} onClose={close} toast={toast} /> : <div className="center muted">This host no longer exists.</div>;
  else if (init.kind === "profile")
    body =
      init.id === "new" || profile ? (
        <ProfileEditor profile={profile ?? null} state={st} onClose={close} toast={toast} prefill={init.id === "new" ? prefill : undefined} />
      ) : (
        <div className="center muted">This connection no longer exists.</div>
      );
  else body = <div className="center muted">Unknown window.</div>;
  return (
    <InWindow.Provider value={true}>
      {body}
      <Toasts toasts={toasts} dismiss={dismiss} />
    </InWindow.Provider>
  );
}
