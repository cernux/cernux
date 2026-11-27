import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { api, errorMessage } from "../api";
import { ask } from "./dialogs";
import { useActivityPing } from "../activity";
import { t } from "../i18n";
import { compareAddress, filterHosts, hostBadge } from "../logic";
import type { Host, Profile, SessionInfo, StateView, SyncReport } from "../types";
import ConnectFlow, { FlowSpec } from "./ConnectFlow";
import ImportDialog from "./ImportDialog";
import { HostEditor, ProfileEditor } from "./Editors";
import SettingsDialog from "./SettingsDialog";
import TerminalView from "./TerminalView";
import { Modal, Toast, Toasts } from "./ui";
import { IconClose, IconDetach, IconFolder, IconImport, IconInfo, IconLock, IconPlus, IconSettings } from "./icons";
import { getCollapsed, getSidebarWidth, setCollapsedPref, setSidebarWidth, SIDEBAR_MAX, SIDEBAR_MIN } from "../prefs";

interface Tab {
  sessionId: string;
  title: string;
  closed: boolean;
  hostKey?: string;
}

type Menu = { x: number; y: number; host?: Host; profile?: Profile };

export default function MainView(props: { version: string }) {
  const [st, setSt] = useState<StateView | null>(null);
  const [query, setQuery] = useState("");
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [active, setActive] = useState<string | null>(null);
  const [flows, setFlows] = useState<FlowSpec[]>([]);
  const [menu, setMenu] = useState<Menu | null>(null);
  const [importPaths, setImportPaths] = useState<string[] | null>(null);
  const [showSettings, setShowSettings] = useState(false);
  const [editHost, setEditHost] = useState<Host | null>(null);
  const [editProfile, setEditProfile] = useState<Profile | "new" | null>(null);
  const [collapsed, setCollapsedState] = useState<Record<string, boolean>>(getCollapsed);
  const toggleGroup = (id: string) =>
    setCollapsedState((x) => {
      const n = { ...x, [id]: !x[id] };
      setCollapsedPref(n);
      return n;
    });
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [dragging, setDragging] = useState(false);
  const [info, setInfo] = useState<SessionInfo | null>(null);
  const [sideWidth, setSideWidth] = useState(getSidebarWidth());
  const termArea = useRef<HTMLDivElement>(null);

  const toast = useCallback((kind: Toast["kind"], text: string) => {
    const id = Date.now() + Math.random();
    setToasts((x) => [...x.slice(-4), { id, kind, text }]);
    setTimeout(() => setToasts((x) => x.filter((y) => y.id !== id)), kind === "error" ? 9000 : 5000);
  }, []);

  const reload = useCallback(() => {
    api
      .stateGet()
      .then(setSt)
      .catch((e) => toast("error", errorMessage(e)));
  }, [toast]);

  // Initial load + sessions kept by the backend (e.g. after unlock).
  useEffect(() => {
    reload();
    api
      .sessionList()
      .then((list) => {
        setTabs(
          list
            .filter((s) => !s.window || s.window === "main")
            .map((s) => ({ sessionId: s.id, title: s.title, closed: s.closed, hostKey: s.subject || undefined })),
        );
        if (list.length) setActive(list[0].id);
      })
      .catch(() => {});
    const un = listen<{ session_id: string }>("session-reattach", (e) => {
      api.sessionList().then((list) => {
        const s = list.find((x) => x.id === e.payload.session_id);
        if (!s) return;
        setTabs((tabs) =>
          tabs.some((t) => t.sessionId === s.id) ? tabs : [...tabs, { sessionId: s.id, title: s.title, closed: s.closed, hostKey: s.subject || undefined }],
        );
        setActive(s.id);
      });
    });
    // Source files changed on disk and were synced in the background.
    const unSync = listen<SyncReport[]>("sources-synced", (e) => {
      reload();
      for (const r of e.payload) {
        if (r.error) toast("error", `${r.file_name}: ${r.error}`);
        else if (r.added || r.missing)
          toast("info", `${r.inventory_name}: ${r.added} new host(s)${r.missing ? `, ${r.missing} no longer in ${r.file_name} (review in Settings)` : ""}.`);
      }
    });
    // Native file drag & drop (gives real paths, needed to keep files in sync).
    const unDrop = getCurrentWebview().onDragDropEvent((ev) => {
      const p = ev.payload;
      if (p.type === "enter" || p.type === "over") setDragging(true);
      else if (p.type === "leave") setDragging(false);
      else if (p.type === "drop") {
        setDragging(false);
        if (p.paths.length) setImportPaths((cur) => [...(cur ?? []), ...p.paths.filter((x) => !(cur ?? []).includes(x))]);
      }
    });
    return () => {
      un.then((f) => f());
      unSync.then((f) => f());
      unDrop.then((f) => f());
    };
  }, [reload, toast]);

  // Activity heartbeat for the backend inactivity lock (throttled).
  useActivityPing();

  const tabsRef = useRef(tabs);
  tabsRef.current = tabs;
  const activeRef = useRef(active);
  activeRef.current = active;
  // Ctrl+PageUp / Ctrl+PageDown: previous / next tab (also while a terminal has the focus).
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (!e.ctrlKey || e.shiftKey || e.altKey || (e.key !== "PageUp" && e.key !== "PageDown")) return;
      if (document.querySelector(".modal-backdrop")) return;
      e.preventDefault();
      const ts = tabsRef.current;
      if (ts.length < 2) return;
      const i = Math.max(0, ts.findIndex((t) => t.sessionId === activeRef.current));
      setActive(ts[(i + (e.key === "PageDown" ? 1 : ts.length - 1)) % ts.length].sessionId);
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);

  useEffect(() => {
    const close = () => setMenu(null);
    window.addEventListener("click", close);
    return () => window.removeEventListener("click", close);
  }, []);

  const termSize = () => {
    const el = termArea.current;
    const w = el?.clientWidth ?? 900;
    const h = el?.clientHeight ?? 500;
    return { cols: Math.max(20, Math.floor(w / 7.8)), rows: Math.max(5, Math.floor(h / 17)) };
  };

  const startFlow = (spec: Omit<FlowSpec, "key" | "size">) => {
    const key =
      (spec.target.type === "host" ? `h:${spec.target.host_id}` : `p:${spec.target.profile_id}`) + (spec.purpose === "sftp" ? ":sftp" : "");
    if (flows.some((f) => f.key === key)) return; // avoid double triggers
    setFlows((f) => [...f, { ...spec, key, size: termSize() }]);
  };

  const connectHost = (h: Host, mode: FlowSpec["mode"] = "auto", asRoot = false) =>
    startFlow({ target: { type: "host", host_id: h.id }, host: h, mode, asRoot });
  const connectProfile = (p: Profile, asRoot = false, mode: FlowSpec["mode"] = "auto") =>
    startFlow({
      target: { type: "profile", profile_id: p.id },
      profile: asRoot ? { ...p, sudo: { ...p.sudo, enabled: true } } : p,
      mode,
      asRoot: asRoot || p.sudo.enabled,
    });

  // Drag the sidebar edge to resize (saved locally; double-click resets).
  const startResize = (e: React.MouseEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const startW = sideWidth;
    let w = startW;
    const move = (ev: MouseEvent) => {
      w = Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, startW + ev.clientX - startX));
      setSideWidth(w);
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      document.body.classList.remove("resizing");
      setSidebarWidth(w);
    };
    document.body.classList.add("resizing");
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  const closeTab = async (tab: Tab, confirmFirst = true) => {
    if (confirmFirst && !tab.closed && !(await ask(`Disconnect ${tab.title}?`, { ok: "Disconnect" }))) return;
    await api.sessionClose(tab.sessionId).catch(() => {});
    setTabs((ts) => {
      const rest = ts.filter((t) => t.sessionId !== tab.sessionId);
      if (active === tab.sessionId) setActive(rest[rest.length - 1]?.sessionId ?? null);
      return rest;
    });
  };

  const detach = async (tab: Tab) => {
    try {
      await api.windowDetach(tab.sessionId, tab.title);
      setTabs((ts) => {
        const rest = ts.filter((t) => t.sessionId !== tab.sessionId);
        if (active === tab.sessionId) setActive(rest[rest.length - 1]?.sessionId ?? null);
        return rest;
      });
    } catch (e) {
      toast("error", errorMessage(e));
    }
  };

  const filtered = useMemo(() => (st ? filterHosts(st.hosts, st.inventories, query) : []), [st, query]);
  const connectedTitles = new Set(tabs.filter((t) => !t.closed).map((t) => t.hostKey));
  const profilesShown = (st?.profiles ?? []).filter(
    (p) => !query || `${p.name} ${p.address} ${p.username}`.toLowerCase().includes(query.toLowerCase()),
  );
  const renderProfile = (p: Profile, key = p.id) => (
    <div
      key={key}
      className="host"
      onClick={() => connectProfile(p)}
      onContextMenu={(e) => {
        e.preventDefault();
        setMenu({ x: e.clientX, y: e.clientY, profile: p });
      }}
      title={`${p.username ? `${p.username}@` : ""}${p.address}:${p.port}`}
    >
      <span className={`dot ${connectedTitles.has(`p:${p.id}`) ? "connected" : "never"}`} />
      <span className="host-text">
        <span className="host-name">{p.name}</span>
        <span className="host-sub mono">
          {p.address}
          {p.port !== 22 ? `:${p.port}` : ""}
        </span>
      </span>
    </div>
  );

  const renderHost = (h: Host, key = h.id) => {
    const badge = hostBadge(h, connectedTitles.has(h.id));
    const name = h.label ?? h.entry_title ?? h.hostname;
    const addr = `${h.address}${h.port !== 22 ? `:${h.port}` : ""}`;
    return (
      <div
        key={key}
        className="host"
        onClick={() => connectHost(h)}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY, host: h });
        }}
        title={`${h.address}:${h.port}${h.hostname ? ` (${h.hostname})` : ""}${h.missing ? " — no longer in the source file (review in Settings > Source files)" : ""}`}
      >
        <span className={`dot ${badge}`} />
        {name ? (
          <span className="host-text">
            <span className="host-name">{name}</span>
            <span className="host-sub mono">{addr}</span>
          </span>
        ) : (
          <span className="mono">{addr}</span>
        )}
      </div>
    );
  };

  // Recently connected (no search active), most recent first.
  const recentItems = (st?.recent ?? [])
    .slice(0, 5)
    .map((r) => (r.startsWith("p:") ? st?.profiles.find((p) => `p:${p.id}` === r) : st?.hosts.find((h) => h.id === r)))
    .filter((x): x is Host | Profile => !!x);

  // Same host open twice: "web01", "web01 (2)", ...
  const tabLabel = (tab: Tab) => {
    const same = tabs.filter((t) => t.title === tab.title);
    return same.length > 1 ? `${tab.title} (${same.indexOf(tab) + 1})` : tab.title;
  };

  const hostAction = async (fn: () => Promise<unknown>) => {
    try {
      await fn();
      reload();
    } catch (e) {
      toast("error", errorMessage(e));
    }
  };

  if (!st) return <div className="center muted">Loading…</div>;

  return (
    <div className={dragging ? "layout dragging" : "layout"}>
      <aside className="sidebar" style={{ width: sideWidth }}>
        <input className="search" placeholder={t("main.search")} value={query} onChange={(e) => setQuery(e.target.value)} />
        <div className="tree">
          {!query && recentItems.length > 0 && (
            <div className="group">
              <div className="group-head" onClick={() => toggleGroup("__recent")}>
                <span className="caret">{collapsed.__recent ? "▸" : "▾"}</span> <b>{t("main.recent")}</b>
              </div>
              {!collapsed.__recent &&
                recentItems.map((x) => ("inventory_ids" in x ? renderHost(x as Host, `r:${x.id}`) : renderProfile(x as Profile, `r:${x.id}`)))}
            </div>
          )}
          {st.contexts.map((ctx) => {
            const invs = st.inventories.filter((i) => i.context_id === ctx.id);
            if (!invs.length) return null;
            return invs.map((inv) => {
              const hosts = filtered.filter((h) => h.inventory_ids.includes(inv.id)).sort((a, b) => compareAddress(a.address, b.address));
              const listProfiles = profilesShown.filter((p) => p.list_id === inv.id);
              if (query && !hosts.length && !listProfiles.length) return null;
              const c = collapsed[inv.id];
              return (
                <div key={inv.id} className="group">
                  <div className="group-head" onClick={() => toggleGroup(inv.id)} title={inv.sources.join(", ")}>
                    <span className="caret">{c ? "▸" : "▾"}</span> <b>{inv.name}</b>
                    {st.contexts.length > 1 && <span className="muted small"> · {ctx.name}</span>}
                  </div>
                  {!c && hosts.map((h) => renderHost(h))}
                  {!c && listProfiles.map((p) => renderProfile(p))}
                </div>
              );
            });
          })}
          <div className="group">
            <div className="group-head" onClick={() => toggleGroup("__manual")}>
              <span className="caret">{collapsed.__manual ? "▸" : "▾"}</span> <b>{t("main.manual")}</b>
            </div>
            {!collapsed.__manual &&
              profilesShown.filter((p) => !p.list_id || !st.inventories.some((i) => i.id === p.list_id)).map((p) => renderProfile(p))}
          </div>
          {!st.hosts.length && !st.profiles.length && <p className="muted small pad">{t("main.empty")}</p>}
        </div>
        <div className="side-actions">
          <button className="icon-btn" title="Add a manual connection" aria-label={t("main.add")} onClick={() => setEditProfile("new")}>
            <IconPlus />
          </button>
          <button className="icon-btn" title="Import hosts from files" aria-label={t("main.import")} onClick={() => setImportPaths([])}>
            <IconImport />
          </button>
          <button className="icon-btn" title="Settings" aria-label={t("main.settings")} onClick={() => setShowSettings(true)}>
            <IconSettings />
          </button>
          <button className="icon-btn" title="Lock now" aria-label={t("main.lock")} onClick={() => api.vaultLock()}>
            <IconLock />
          </button>
        </div>
      </aside>
      <div className="splitter" onMouseDown={startResize} onDoubleClick={() => (setSideWidth(280), setSidebarWidth(280))} title="Drag to resize" />

      <main className="content">
        <div className="tabs">
          {tabs.map((tab) => (
            <div
              key={tab.sessionId}
              className={tab.sessionId === active ? "tab active" : "tab"}
              onClick={() => setActive(tab.sessionId)}
              // Middle click closes the tab immediately.
              onMouseDown={(e) => e.button === 1 && e.preventDefault()}
              onAuxClick={(e) => {
                if (e.button === 1) {
                  e.preventDefault();
                  closeTab(tab, false);
                }
              }}
            >
              <span className={tab.closed ? "muted" : ""}>{tabLabel(tab)}</span>
              <button
                className="icon"
                title="Connection details"
                onClick={(e) => {
                  e.stopPropagation();
                  api
                    .sessionList()
                    .then((l) => setInfo(l.find((s) => s.id === tab.sessionId) ?? null))
                    .catch((err) => toast("error", errorMessage(err)));
                }}
              >
                <IconInfo />
              </button>
              {!tab.closed && (
                <button
                  className="icon"
                  title="SFTP (files) on this connection"
                  onClick={(e) => {
                    e.stopPropagation();
                    api.sftpFromSession(tab.sessionId).catch((err) => toast("error", errorMessage(err)));
                  }}
                >
                  <IconFolder />
                </button>
              )}
              <button className="icon" title="Open in a new window" onClick={(e) => (e.stopPropagation(), detach(tab))}>
                <IconDetach />
              </button>
              <button className="icon" title="Close (middle click: close without asking)" onClick={(e) => (e.stopPropagation(), closeTab(tab))}>
                <IconClose />
              </button>
            </div>
          ))}
        </div>
        <div className="term-area" ref={termArea}>
          {tabs.length === 0 && <div className="center muted">{t("main.noTabs")}</div>}
          {tabs.map((tab) => (
            <TerminalView
              key={tab.sessionId}
              sessionId={tab.sessionId}
              visible={tab.sessionId === active}
              onClosed={() => setTabs((ts) => ts.map((x) => (x.sessionId === tab.sessionId ? { ...x, closed: true } : x)))}
            />
          ))}
        </div>
      </main>

      {menu && (
        <div className="context-menu" style={{ left: menu.x, top: menu.y }} onClick={(e) => e.stopPropagation()}>
          {menu.host && (
            <>
              <button onClick={() => (setMenu(null), connectHost(menu.host!))}>{t("menu.connect")}</button>
              <button onClick={() => (setMenu(null), connectHost(menu.host!, "pick", true))}>{t("menu.connectRoot")}</button>
              <button onClick={() => (setMenu(null), connectHost(menu.host!, "pick"))}>{t("menu.otherCredential")}</button>
              <button onClick={() => (setMenu(null), connectHost(menu.host!, "all"))}>{t("menu.searchAll")}</button>
              <button onClick={() => (setMenu(null), startFlow({ target: { type: "host", host_id: menu.host!.id }, host: menu.host!, mode: "auto", asRoot: false, purpose: "sftp" }))}>
                {t("menu.sftp")}
              </button>
              <hr />
              {menu.host.missing && (
                <button onClick={() => (setMenu(null), hostAction(() => api.hostsKeep([menu.host!.id])))}>
                  Keep (no longer in the source file)
                </button>
              )}
              <button onClick={() => (setMenu(null), hostAction(() => api.hostClearAssociations(menu.host!.id)))}>{t("menu.clear")}</button>
              <button onClick={() => (setMenu(null), setEditHost(menu.host!))}>{t("menu.edit")}</button>
              <button
                className="danger"
                onClick={async () => {
                  const h = menu.host!;
                  setMenu(null);
                  if (await ask(`Remove ${h.address} from SSH Client? (The source file is never modified.)`, { ok: "Remove", danger: true }))
                    hostAction(() => api.hostRemove(h.id));
                }}
              >
                {t("menu.remove")}
              </button>
            </>
          )}
          {menu.profile && (
            <>
              <button onClick={() => (setMenu(null), connectProfile(menu.profile!))}>{t("menu.connect")}</button>
              <button onClick={() => (setMenu(null), connectProfile(menu.profile!, true))}>{t("menu.connectRoot")}</button>
              <button onClick={() => (setMenu(null), connectProfile(menu.profile!, false, "pick"))}>{t("menu.searchAll")}</button>
              <button
                onClick={() => (
                  setMenu(null),
                  startFlow({ target: { type: "profile", profile_id: menu.profile!.id }, profile: menu.profile!, mode: "auto", asRoot: false, purpose: "sftp" })
                )}
              >
                {t("menu.sftp")}
              </button>
              <hr />
              <button onClick={() => (setMenu(null), setEditProfile(menu.profile!))}>{t("menu.edit")}</button>
              <button onClick={() => (setMenu(null), hostAction(() => api.profileDuplicate(menu.profile!.id)))}>{t("menu.duplicate")}</button>
              <button
                className="danger"
                onClick={async () => {
                  const p = menu.profile!;
                  setMenu(null);
                  if (await ask(`Remove connection ${p.name}?`, { ok: "Remove", danger: true })) hostAction(() => api.profileDelete(p.id));
                }}
              >
                {t("menu.remove")}
              </button>
            </>
          )}
        </div>
      )}

      {flows.map((f) => (
        <ConnectFlow
          key={f.key}
          spec={f}
          toast={toast}
          reload={reload}
          providerName={(id) => st.providers.find((p) => p.id === id)?.name ?? "a password manager"}
          onConnected={(sid, title) => {
            setTabs((ts) => [...ts, { sessionId: sid, title, closed: false, hostKey: f.host?.id ?? (f.profile ? `p:${f.profile.id}` : undefined) }]);
            setActive(sid);
          }}
          onDone={() => setFlows((fs) => fs.filter((x) => x.key !== f.key))}
        />
      ))}

      {info && (
        <Modal title="Connection details" onClose={() => setInfo(null)}>
          <table className="small details">
            <tbody>
              <tr>
                <th>Server</th>
                <td className="mono">
                  {info.summary.user}@{info.summary.address}:{info.summary.port}
                </td>
              </tr>
              <tr>
                <th>Logged in with</th>
                <td>{info.summary.login}</td>
              </tr>
              {info.summary.detail && (
                <tr>
                  <th />
                  <td>{info.summary.detail}</td>
                </tr>
              )}
              <tr>
                <th>Server identity</th>
                <td className="mono">{info.summary.host_key}</td>
              </tr>
              <tr>
                <th>sudo</th>
                <td>{info.summary.sudo ?? "Not used"}</td>
              </tr>
              <tr>
                <th>Connected</th>
                <td>
                  {new Date(info.summary.connected_at * 1000).toLocaleString()}
                  {info.closed && " (closed)"}
                </td>
              </tr>
            </tbody>
          </table>
          <p className="muted small">Passwords and keys are never shown or stored; only where they came from.</p>
        </Modal>
      )}
      {importPaths && (
        <ImportDialog
          state={st}
          paths={importPaths}
          setPaths={setImportPaths}
          onClose={() => (setImportPaths(null), reload())}
          toast={toast}
        />
      )}
      {showSettings && <SettingsDialog state={st} version={props.version} reload={reload} toast={toast} onClose={() => setShowSettings(false)} />}
      {editHost && <HostEditor host={editHost} state={st} onClose={() => (setEditHost(null), reload())} toast={toast} />}
      {editProfile && (
        <ProfileEditor
          profile={editProfile === "new" ? null : editProfile}
          state={st}
          onClose={() => (setEditProfile(null), reload())}
          toast={toast}
        />
      )}
      <Toasts toasts={toasts} dismiss={(id) => setToasts((x) => x.filter((y) => y.id !== id))} />
      {dragging && <div className="drop-hint">Drop text files to import hosts</div>}
    </div>
  );
}
