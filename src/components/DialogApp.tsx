import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { api, errorMessage } from "../api";
import { useActivityPing } from "../activity";
import type { DialogInit, StateView } from "../types";
import { HostEditor, ProfileEditor } from "./Editors";
import ImportDialog from "./ImportDialog";
import SettingsDialog from "./SettingsDialog";
import { InWindow, Toast, Toasts } from "./ui";

/**
 * A dialog window (label `dlg-*`): Settings, Import hosts, or the editor of a host / manual
 * connection, as a normal window instead of an overlay in the main window. It reads the app
 * state itself and refreshes when it changes ("state-changed", also from other windows); the
 * main window refreshes the same way. Closed on lock by the backend.
 */
export default function DialogApp() {
  const [init, setInit] = useState<DialogInit | null>(null);
  const [st, setSt] = useState<StateView | null>(null);
  const [version, setVersion] = useState("");
  const [paths, setPaths] = useState<string[]>([]);
  const [err, setErr] = useState<string | null>(null);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const kindRef = useRef<string | null>(null);
  useActivityPing();

  const toast = useCallback((kind: Toast["kind"], text: string) => {
    const id = Date.now() + Math.random();
    setToasts((x) => [...x.slice(-4), { id, kind, text }]);
    setTimeout(() => setToasts((x) => x.filter((y) => y.id !== id)), kind === "error" ? 9000 : 5000);
  }, []);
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
        setPaths(i.paths);
      })
      .catch((e) => setErr(errorMessage(e)));
    api
      .vaultStatus()
      .then((v) => setVersion(v.version))
      .catch(() => {});
    reload();
    const unState = listen("state-changed", () => reload());
    // Files dropped on the main window while this Import window is open.
    const unPaths = listen<string[]>("import-paths", (e) => addPaths(e.payload));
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
  else if (init.kind === "host")
    body = host ? <HostEditor host={host} state={st} onClose={close} toast={toast} /> : <div className="center muted">This host no longer exists.</div>;
  else if (init.kind === "profile")
    body =
      init.id === "new" || profile ? (
        <ProfileEditor profile={profile ?? null} state={st} onClose={close} toast={toast} />
      ) : (
        <div className="center muted">This connection no longer exists.</div>
      );
  else body = <div className="center muted">Unknown window.</div>;
  return (
    <InWindow.Provider value={true}>
      {body}
      <Toasts toasts={toasts} dismiss={(id) => setToasts((x) => x.filter((y) => y.id !== id))} />
    </InWindow.Provider>
  );
}
