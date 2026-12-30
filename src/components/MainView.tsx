import { Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { api, errorKind, errorMessage } from "../api";
import { ask } from "./dialogs";
import { useActivityPing } from "../activity";
import { t } from "../i18n";
import { filterHosts, parseQuickTarget, profileMatches, sortByAddress } from "../logic";
import type { AiOpenRequest, Host, Inventory, Profile, SessionInfo, StateView, SyncReport, SaveOffer, Target } from "../types";
import { HostWait } from "../hostWait";
import ConnectFlow, { FlowSpec } from "./ConnectFlow";
import SavePasswordDialog from "./SavePasswordDialog";
import TerminalView from "./LazyTerminal";
import { Modal, Toasts, useMenuKeys, useToasts } from "./ui";
import { AiTabButtons, useAiStatus } from "./Ai";
import { IconClose, IconDetach, IconFolder, IconGrid, IconImport, IconInfo, IconLock, IconPlus, IconSettings, IconTunnel, IconWindows } from "./icons";
import { CernuxMark } from "./Brand";
import UpdateCard from "./UpdateCard";
import { clearLegacyCollapsed, getSidebarWidth, getZoom, setSidebarWidth, SIDEBAR_MAX, SIDEBAR_MIN, takeLegacyCollapsed, terminalTheme } from "../prefs";
import { HostTree } from "./HostTree";
import { FirstRun } from "./FirstRun";
import { ListApplyDialog } from "./ListApply";
import { openSftp } from "./sftp/open";

interface Tab {
  sessionId: string;
  title: string;
  closed: boolean;
  hostKey?: string;
  /** "web01 (2)": fixed when the tab opens (the lowest number free for that title), kept when
   * tabs are reordered or others close. */
  num: number;
  /** An AI assistant's terminal (D43): the user's session it works on. In separate-windows mode
   * its window opens behind; it closes with the user's tab. */
  aiOf?: string;
  /** Connected again by itself: it does not take the keyboard. */
  auto?: boolean;
}

/** Lowest number not used by an open tab with the same title. */
function nextNum(ts: Tab[], title: string): number {
  const used = new Set(ts.filter((t) => t.title === title).map((t) => t.num));
  let n = 1;
  while (used.has(n)) n++;
  return n;
}

type Menu = { x: number; y: number; host?: Host; profile?: Profile; tab?: Tab; list?: Inventory };

/** The latest version of a host or connection (by id), or itself if it is gone. */
const latest = <T extends { id: string }>(x: T, all: T[] | undefined): T => all?.find((y) => y.id === x.id) ?? x;

export default function MainView() {
  const [st, setSt] = useState<StateView | null>(null);
  const [query, setQuery] = useState("");
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [active, setActive] = useState<string | null>(null);
  const [flows, setFlows] = useState<FlowSpec[]>([]);
  const [menu, setMenu] = useState<Menu | null>(null);
  // "Apply to all in this list" (list header menu).
  const [listApply, setListApply] = useState<Inventory | null>(null);
  // "Separate windows" mode: every terminal in its own window, this window shows the sidebar.
  const [windowMode, setWindowMode] = useState(false);
  // Hosts / manual connections with an open session in any window (sidebar dots).
  const [liveKeys, setLiveKeys] = useState<string[]>([]);
  // Typed passwords that worked: "save it?" questions, one at a time (D34).
  const [saveOffers, setSaveOffers] = useState<SaveOffer[]>([]);
  // Sessions running a root shell ("Become root" recognised it; cleared when it is left): "root" badge.
  const [rootSids, setRootSids] = useState<string[]>([]);
  // Collapsed sidebar groups: kept in the vault (written a few seconds later, part of backups).
  const [collapsed, setCollapsedState] = useState<Record<string, boolean>>({});
  const collapsedLoaded = useRef(false);
  const toggleGroup = (id: string) => {
    const n = { ...collapsed, [id]: !collapsed[id] };
    setCollapsedState(n);
    api.uiSetCollapsed(Object.keys(n).filter((k) => n[k])).catch((e) => toast("error", errorMessage(e)));
  };
  const { toasts, toast, dismiss } = useToasts();
  const [dragging, setDragging] = useState(false);
  const [info, setInfo] = useState<SessionInfo | null>(null);
  const [sideWidth, setSideWidth] = useState(getSidebarWidth());
  const termArea = useRef<HTMLDivElement>(null);
  const tabsBar = useRef<HTMLDivElement>(null);
  // Tab dragged away from the tab bar (opens in a new window when released there). Moved
  // directly in the DOM: no re-render of the window (and its host list) on every mouse move.
  const ghostRef = useRef<HTMLDivElement>(null);
  // A detached window's tab handle is over this window: where its tab would go (index), or null.
  // Only changes of the index re-render.
  const [dropIndex, setDropIndex] = useState<number | null>(null);

  const reload = useCallback(() => {
    api
      .stateGet()
      .then(setSt)
      .catch((e) => toast("error", errorMessage(e)));
  }, [toast]);

  // First state load: collapsed groups (migrating the per-computer choice of older versions).
  useEffect(() => {
    if (!st || collapsedLoaded.current) return;
    collapsedLoaded.current = true;
    setWindowMode(st.window_mode);
    let ids = st.collapsed;
    const legacy = takeLegacyCollapsed();
    if (!ids.length && legacy.length) {
      ids = legacy;
      api.uiSetCollapsed(legacy).then(clearLegacyCollapsed, () => {});
    } else if (legacy.length) clearLegacyCollapsed();
    setCollapsedState(Object.fromEntries(ids.map((i) => [i, true])));
  }, [st]);

  /** Insertion index for a tab dropped at clientX (tabs other than `skip`), from layout
   * positions (not the animated ones). */
  const tabIndexAt = (clientX: number, skip?: string) => {
    const bar = tabsBar.current;
    if (!bar) return 0;
    const origin = bar.getBoundingClientRect().left - bar.scrollLeft;
    let i = 0;
    for (const el of bar.querySelectorAll<HTMLElement>(".tab")) {
      if (el.dataset.sid === skip) continue;
      if (clientX > origin + el.offsetLeft + el.offsetWidth / 2) i++;
    }
    return i;
  };

  // Reordering animation: the dragged tab follows the mouse (lifted); the others slide to their
  // new place (FLIP: from where they were to where they are now).
  const dragTab = useRef<{ sid: string; grab: number; x: number; away: boolean } | null>(null);
  const [draggingSid, setDraggingSid] = useState<string | null>(null);
  const tabLefts = useRef(new Map<string, number>());
  const placeDragged = () => {
    const d = dragTab.current;
    const bar = tabsBar.current;
    const el = d && bar?.querySelector<HTMLElement>(`.tab[data-sid="${d.sid}"]`);
    if (!d || !bar || !el) return;
    const left = bar.getBoundingClientRect().left - bar.scrollLeft + el.offsetLeft;
    el.style.transition = "none";
    el.style.transform = d.away ? "" : `translateX(${d.x - d.grab - left}px)`;
  };
  const tabOrder = tabs.map((t) => t.sessionId).join(",");
  useLayoutEffect(() => {
    const bar = tabsBar.current;
    if (!bar) return;
    const next = new Map<string, number>();
    for (const el of bar.querySelectorAll<HTMLElement>(".tab")) {
      const sid = el.dataset.sid ?? "";
      next.set(sid, el.offsetLeft);
      const old = tabLefts.current.get(sid);
      if (old === undefined || old === el.offsetLeft || sid === dragTab.current?.sid) continue;
      el.style.transition = "none";
      el.style.transform = `translateX(${old - el.offsetLeft}px)`;
      requestAnimationFrame(() => {
        el.style.transition = "transform 160ms ease";
        el.style.transform = "";
      });
    }
    tabLefts.current = next;
    placeDragged();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tabOrder]);

  // Initial load + sessions kept by the backend (e.g. after unlock).
  useEffect(() => {
    reload();
    api
      .sessionList()
      .then((list) => {
        const out: Tab[] = [];
        for (const s of list.filter((x) => !x.window || x.window === "main"))
          out.push({ sessionId: s.id, title: s.title, closed: s.closed, hostKey: s.subject || undefined, num: nextNum(out, s.title), aiOf: s.ai_of || undefined });
        setTabs(out);
        // One of the tabs shown here (the user's own first, an open one if any).
        const first = out.find((t) => !t.aiOf && !t.closed) ?? out.find((t) => !t.aiOf) ?? out[0];
        if (first) setActive(first.sessionId);
      })
      .catch(() => {});
    // A detached window came back (its re-attach button, its tab handle dropped here at x, or
    // the window was closed while locked).
    const un = listen<{ session_id: string; x: number | null }>("session-reattach", (e) => {
      const at = e.payload.x === null ? null : tabIndexAt(e.payload.x / getZoom());
      setDropIndex(null);
      if (windowSids.current.delete(e.payload.session_id)) stopWaitRef.current(e.payload.session_id, true);
      api.sessionList().then((list) => {
        const s = list.find((x) => x.id === e.payload.session_id);
        // Already shown by another window again (a late event): it does not come back as a tab.
        if (!s || (s.window && s.window !== "main")) return;
        setTabs((tabs) => {
          if (tabs.some((t) => t.sessionId === s.id)) return tabs;
          const n = [...tabs];
          n.splice(at ?? n.length, 0, { sessionId: s.id, title: s.title, closed: s.closed, hostKey: s.subject || undefined, num: nextNum(tabs, s.title), aiOf: s.ai_of || undefined });
          return n;
        });
        setActive(s.id);
      });
    });
    const unHover = listen<{ x: number | null }>("tab-drag-hover", (e) =>
      setDropIndex(e.payload.x === null ? null : tabIndexAt(e.payload.x / getZoom())),
    );
    // An AI assistant opened its terminal on a session (D43): a new tab right after that
    // session's, not activated (the user's keys stay where they are). In separate-windows mode it
    // becomes a window like the others (opened without taking the focus).
    const unAi = listen("ai-state", () => {
      api
        .sessionList()
        .then((list) => {
          const fresh = list.filter((x) => x.ai_of && !x.closed && (!x.window || x.window === "main"));
          if (!fresh.length) return;
          const alive = new Set(list.filter((x) => !x.closed).map((x) => x.id));
          // Old terminal -> its replacement (the assistant became root in a new shell).
          const swapped = new Map<string, string>();
          setTabs((tabs) => {
            let n = tabs;
            for (const s of fresh) {
              if (n.some((t) => t.sessionId === s.id)) continue;
              const tab = { sessionId: s.id, title: s.title, closed: false, hostKey: s.subject || undefined, num: nextNum(n, s.title), aiOf: s.ai_of! };
              const old = n.findIndex((t) => t.aiOf === s.ai_of && t.title === s.title && !alive.has(t.sessionId));
              if (old >= 0) {
                swapped.set(n[old].sessionId, s.id);
                n = n.map((t, i) => (i === old ? { ...tab, num: t.num } : t));
                continue;
              }
              const at = n.findIndex((t) => t.sessionId === s.ai_of);
              n = at < 0 ? [...n, tab] : [...n.slice(0, at + 1), tab, ...n.slice(at + 1)];
            }
            return n;
          });
          setActive((a) => (a && swapped.get(a)) || a);
        })
        .catch(() => {});
    });
    // Data changed (here or in a dialog window).
    const unState = listen("state-changed", () => reload());
    // Source files changed on disk and were synced in the background.
    const unSync = listen("sources-synced", async () => {
      reload();
      const reports: SyncReport[] = await api.sourcesReportsTake().catch(() => []);
      for (const r of reports) {
        if (r.error) toast("error", `${r.file_name}: ${r.error}`);
        else if (r.added || r.missing)
          toast("info", `${r.inventory_name}: ${r.added} new host(s)${r.missing ? `, ${r.missing} no longer in ${r.file_name}` : ""}.`);
      }
    });
    // Native file drag & drop (gives real paths, needed to keep files in sync).
    const unDrop = getCurrentWebview().onDragDropEvent((ev) => {
      const p = ev.payload;
      if (p.type === "enter" || p.type === "over") setDragging(true);
      else if (p.type === "leave") setDragging(false);
      else if (p.type === "drop") {
        setDragging(false);
        if (p.paths.length) api.dialogOpen("import", null, p.paths).catch((e) => toast("error", errorMessage(e)));
      }
    });
    return () => {
      un.then((f) => f());
      unHover.then((f) => f());
      unState.then((f) => f());
      unAi.then((f) => f());
      unSync.then((f) => f());
      unDrop.then((f) => f());
    };
  }, [reload, toast]);

  // Activity heartbeat for the backend inactivity lock (throttled).
  useActivityPing();
  // The AI assistants' state of each tab (D43).
  const aiStatus = useAiStatus();
  // An assistant's own tab (shown here) waiting for an approval, for the notice in the user's tab.
  const aiWaiting = (sid: string) => {
    const w = Object.values(aiStatus).find(
      (c) => c.terminal_of && c.user_session === sid && c.state === "approval" && tabs.some((t) => t.sessionId === c.session_id),
    );
    return w ? { name: w.terminal_of!, sessionId: w.session_id, show: () => setActive(w.session_id) } : undefined;
  };

  const openDialog = (kind: "settings" | "import" | "tunnels" | "host" | "profile", id: string | null = null, paths: string[] | null = null) =>
    api.dialogOpen(kind, id, paths).catch((e) => toast("error", errorMessage(e)));

  // Sessions open in any window (detached windows too), for the sidebar dots.
  const refreshLive = useCallback(() => {
    api
      .sessionList()
      .then((l) => {
        const next = l.filter((s) => !s.closed && s.subject).map((s) => s.subject as string);
        setLiveKeys((prev) => (prev.join() === next.join() ? prev : next));
        const roots = l.filter((s) => !s.closed && s.summary.elevated).map((s) => s.id);
        setRootSids((prev) => (prev.join() === roots.join() ? prev : roots));
        // Terminal windows' sessions trying to connect again: not when that window is gone (closed,
        // back as a tab here).
        for (const sid of [...windowSids.current.keys()]) {
          const s = l.find((x) => x.id === sid);
          if (s?.closed && s.window && s.window !== "main") continue;
          stopWaitRef.current(sid, true);
          windowSids.current.delete(sid);
        }
      })
      .catch(() => {});
  }, []);
  useEffect(() => {
    const t = window.setInterval(refreshLive, 4000);
    return () => window.clearInterval(t);
  }, [refreshLive]);
  useEffect(refreshLive, [tabs, refreshLive]);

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
  // The context menu always fits in the window (moved left/up; in the narrow "separate windows"
  // layout it is also narrowed and its items wrap), before it is painted.
  const menuRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!menu || !el) return;
    const r = el.getBoundingClientRect();
    el.style.left = `${Math.max(4, Math.min(menu.x, window.innerWidth - r.width - 4))}px`;
    el.style.top = `${Math.max(4, Math.min(menu.y, window.innerHeight - r.height - 4))}px`;
  }, [menu]);
  useMenuKeys(menuRef, menu, () => setMenu(null));

  const termSize = () => {
    const el = termArea.current;
    const w = el?.clientWidth ?? 900;
    const h = el?.clientHeight ?? 500;
    return { cols: Math.max(20, Math.floor(w / 7.8)), rows: Math.max(5, Math.floor(h / 17)) };
  };

  const flowSeq = useRef(0);
  /** False when one to the same server is being connected already. */
  const startFlow = (spec: Omit<FlowSpec, "key" | "subject" | "size">): boolean => {
    const subject =
      (spec.target.type === "host" ? `h:${spec.target.host_id}` : `p:${spec.target.profile_id}`) + (spec.purpose === "sftp" ? ":sftp" : spec.tunnel ? `:tunnel:${spec.tunnel}` : "");
    // One at a time (a double-click). A connection already open that is still becoming root does
    // not stop another one to the same server.
    if (flows.some((f) => f.subject === subject && !f.connected)) return false;
    setFlows((f) => [...f, { ...spec, subject, key: `${subject}#${++flowSeq.current}`, size: termSize() }]);
    return true;
  };

  // A tunnel needs an answer from the user (D52): the normal dialogs, and it gets the connection.
  // `choose`: its login was refused, so another one is chosen (the same is not sent again).
  const tunnelConnect = async ({ tunnel_id, choose }: { tunnel_id: string; choose: boolean }) => {
    try {
      const [state, list] = await Promise.all([api.stateGet(), api.tunnelsList()]);
      const tunnel = list.find((x) => x.id === tunnel_id);
      if (!tunnel) return;
      const p = tunnel.target.startsWith("p:") ? state.profiles.find((x) => `p:${x.id}` === tunnel.target) : undefined;
      const h = p ? undefined : state.hosts.find((x) => x.id === tunnel.target);
      const spec = { mode: choose ? ("pick" as const) : ("auto" as const), asRoot: false, purpose: "tunnel" as const, tunnel: tunnel_id };
      if (p) startFlowRef.current({ ...spec, target: { type: "profile", profile_id: p.id }, profile: p });
      else if (h) startFlowRef.current({ ...spec, target: { type: "host", host_id: h.id }, host: h });
      else toast("error", "The server of this tunnel no longer exists.");
    } catch (e) {
      toast("error", errorMessage(e));
    }
  };
  const startFlowRef = useRef(startFlow);
  startFlowRef.current = startFlow;
  const tunnelConnectRef = useRef(tunnelConnect);
  tunnelConnectRef.current = tunnelConnect;
  useEffect(() => {
    const un = listen<{ tunnel_id: string; choose: boolean }>("tunnel-connect", (e) => void tunnelConnectRef.current(e.payload));
    return () => {
      un.then((f) => f());
    };
  }, []);

  const connectHost = (h: Host, mode: FlowSpec["mode"] = "auto", asRoot = false) =>
    startFlow({ target: { type: "host", host_id: h.id }, host: h, mode, asRoot });
  // Quick connect (Enter in the search on `user@host:port`): the saved connection to that address,
  // else a new manual connection filled in from it, connected once you save it.
  const quickPending = useRef<{ address: string; port: number; username: string; known: Set<string>; at: number } | null>(null);
  /** `listed`: rows the search shows now. */
  const quickConnect = (text: string, listed: number): boolean => {
    const q = parseQuickTarget(text);
    if (!q || !st) return false;
    const same = (a: string) => a.toLowerCase() === q.address.toLowerCase();
    // No port typed: that address on any port.
    const portOk = (p: number) => q.port === null || p === q.port;
    // A saved host logs in with its own entry: it matches only when no user was typed.
    const hosts = q.username ? [] : st.hosts.filter((h) => same(h.address) && portOk(h.port));
    const profiles = st.profiles.filter((p) => same(p.address) && portOk(p.port) && (!q.username || p.username === q.username));
    if (hosts.length + profiles.length === 1) {
      setQuery("");
      if (hosts.length) connectHost(hosts[0]);
      else connectProfile(profiles[0]);
    } else if (hosts.length + profiles.length > 1) {
      // The list shows them all (searched by that address).
      setQuery(q.address);
      toast("info", "More than one saved connection goes there: choose one in the list.");
    } else if (!q.username && q.port === null && listed > 0) {
      // A name the search already finds (a label, a host name): an ordinary search.
      return false;
    } else {
      quickPending.current = {
        address: q.address.toLowerCase(),
        port: q.port ?? st.settings.default_port,
        username: q.username,
        known: new Set(st.profiles.map((p) => p.id)),
        at: Date.now(),
      };
      openDialog("profile", "new", [text.trim()]);
    }
    return true;
  };
  // When that new-connection window closes: the connection saved there, if any, connects
  // (nothing else saved meanwhile connects by itself).
  const quickCheck = useRef<() => void>(() => {});
  quickCheck.current = () => {
    const q = quickPending.current;
    quickPending.current = null;
    if (!q || Date.now() - q.at > 15 * 60_000) return;
    api
      .stateGet()
      .then((s) => {
        // The one saved there (also if its address was changed before saving it).
        const fresh = s.profiles.filter((x) => !q.known.has(x.id));
        const p =
          fresh.find((x) => x.address.toLowerCase() === q.address && x.port === q.port && (!q.username || x.username === q.username)) ??
          (fresh.length === 1 ? fresh[0] : undefined);
        if (p) {
          setQuery("");
          connectProfile(p);
        }
      })
      .catch(() => {});
  };
  useEffect(() => {
    const un = listen<string>("dialog-closed", (e) => e.payload === "dlg-profile-new" && quickCheck.current());
    return () => {
      un.then((f) => f());
    };
  }, []);
  const onSearchKey = (e: React.KeyboardEvent<HTMLInputElement>) => {
    const rows = () => [...document.querySelectorAll<HTMLElement>(".sidebar .tree .host")];
    if (e.key === "ArrowDown") {
      e.preventDefault();
      rows()[0]?.focus();
    } else if (e.key === "Escape" && query) {
      setQuery("");
    } else if (e.key === "Enter" && query.trim()) {
      e.preventDefault();
      if (quickConnect(query, rows().length)) return;
      const r = rows();
      if (r.length === 1) r[0].click();
    }
  };
  // A dropped tab connects again in its place (Enter in it, or its menu): same host or
  // connection, the same checks as a click; the new terminal goes on below the old output (D50).
  // "busy": another connection to the same server is being made (it may start later).
  // `auto`: by itself, not asked by the user.
  const connectAgain = (sid: string, auto = false): "started" | "busy" | "no" => {
    const tab = tabsRef.current.find((x) => x.sessionId === sid);
    // A tab here, or an ended session in a terminal window (it asked, see windowReconnect).
    const k = tab ? (tab.closed && !tab.aiOf ? tab.hostKey : undefined) : windowSids.current.get(sid);
    if (!st || !k) return "no";
    const p = k.startsWith("p:") ? st.profiles.find((x) => `p:${x.id}` === k) : undefined;
    const h = p ? undefined : st.hosts.find((x) => x.id === k);
    const started = p
      ? startFlow({ target: { type: "profile", profile_id: p.id }, profile: p, mode: "auto", asRoot: p.sudo.enabled, replaces: sid, auto })
      : h
        ? startFlow({ target: { type: "host", host_id: h.id }, host: h, mode: "auto", asRoot: false, replaces: sid, auto })
        : null;
    if (started === null) toast("error", "This host or connection no longer exists.");
    return started ? "started" : started === false ? "busy" : "no";
  };
  const connectAgainRef = useRef(connectAgain);
  connectAgainRef.current = connectAgain;

  // Dropped tabs that try to connect again by themselves (D50), by session id: a lost connection
  // (Settings › General), or "connect again" that could not reach the server. Only the check
  // runs meanwhile; once the server answers, it connects as "connect again" does.
  const waits = useRef(new Map<string, HostWait>());
  const [waiting, setWaiting] = useState<string[]>([]);
  // Ended sessions shown in terminal windows (separate windows, or a tab dragged out) that connect
  // again through this window, by session id: their host or connection. Their terminal is told
  // whether it is trying (window_session_waiting), and the new session takes its window.
  const windowSids = useRef(new Map<string, string>());
  // quiet: the window is not told (it shows the new session).
  const stopWait = (sid: string, quiet = false) => {
    const w = waits.current.get(sid);
    w?.stop();
    waits.current.delete(sid);
    setWaiting((l) => (l.includes(sid) ? l.filter((x) => x !== sid) : l));
    if (w && !quiet && windowSids.current.has(sid)) api.windowSessionWaiting(sid, false).catch(() => {});
  };
  const stopWaitRef = useRef(stopWait);
  stopWaitRef.current = stopWait;
  const waitForServer = (sid: string, hostKey: string) => {
    const old = waits.current.get(sid);
    if (old) return old.resume();
    const target: Target = hostKey.startsWith("p:") ? { type: "profile", profile_id: hostKey.slice(2) } : { type: "host", host_id: hostKey };
    const w = new HostWait(
      () => api.hostProbe(target),
      // It answers: connect again. Another tab of the same server connecting first (both dropped
      // with it): this one tries again later.
      () => {
        const r = connectAgainRef.current(sid, true);
        if (r === "busy") waits.current.get(sid)?.resume();
        else if (r === "no") stopWait(sid);
      },
      (e) => {
        stopWait(sid);
        toast("error", errorMessage(e));
      },
    );
    waits.current.set(sid, w);
    setWaiting((l) => [...l, sid]);
    if (windowSids.current.has(sid)) api.windowSessionWaiting(sid, true).catch(() => {});
  };
  // A tab's session ended: a lost connection tries to connect again by itself.
  const tabClosed = (tab: Tab, lost: boolean) => {
    setTabs((ts) => ts.map((x) => (x.sessionId === tab.sessionId ? { ...x, closed: true } : x)));
    if (lost && tab.hostKey && !tab.aiOf && st?.settings.reconnect_dropped) waitForServer(tab.sessionId, tab.hostKey);
  };
  // Waits of tabs that are gone (closed, connected again, moved to a window) end; all end when the
  // window goes (locked).
  useEffect(() => {
    for (const sid of [...waits.current.keys()])
      if (!windowSids.current.has(sid) && !tabs.some((t) => t.sessionId === sid && t.closed)) stopWait(sid);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tabs]);
  useEffect(
    () => () => {
      for (const w of waits.current.values()) w.stop();
    },
    [],
  );

  const reconnect = (sid: string) => void connectAgain(sid);
  // A terminal window's ended session (its Enter: now; or its connection was lost): as for a tab.
  const windowReconnect = (sid: string, now: boolean) =>
    api
      .sessionList()
      .then((list) => {
        const s = list.find((x) => x.id === sid);
        if (!s?.closed || !s.subject || s.ai_of || !s.window || s.window === "main") return;
        windowSids.current.set(sid, s.subject);
        if (now) connectAgain(sid);
        else if (st?.settings.reconnect_dropped) waitForServer(sid, s.subject);
      })
      .catch(() => {});
  const windowReconnectRef = useRef(windowReconnect);
  windowReconnectRef.current = windowReconnect;
  useEffect(() => {
    const un = listen<{ session_id: string; now: boolean }>("window-reconnect", (e) => windowReconnectRef.current(e.payload.session_id, e.payload.now));
    return () => {
      un.then((f) => f());
    };
  }, []);
  const reconnectRef = useRef(reconnect);
  reconnectRef.current = reconnect;
  const onReconnect = useCallback((sid: string) => reconnectRef.current(sid), []);
  // "Become root" in an open tab (the host's method and password source, as at connection).
  const becoming = useRef(new Set<string>());
  const becomeRoot = (sid: string) => {
    if (becoming.current.has(sid)) return;
    becoming.current.add(sid);
    api
      .sessionBecomeRoot(sid, false)
      .catch(async (e) => {
        // The tab may be on another server by now: its sudo would get this one's password.
        if (errorKind(e) !== "confirm") throw e;
        if (!(await ask(errorMessage(e), { title: "Become root", ok: "Become root there", danger: true }))) return null;
        return api.sessionBecomeRoot(sid, true);
      })
      .then((m) => m && toast("ok", m))
      .catch((e) => toast("error", errorMessage(e)))
      .finally(() => {
        becoming.current.delete(sid);
        refreshLive();
      });
  };
  const connectProfile = (p: Profile, asRoot = false, mode: FlowSpec["mode"] = "auto") =>
    startFlow({
      target: { type: "profile", profile_id: p.id },
      profile: asRoot ? { ...p, sudo: { ...p.sudo, enabled: true } } : p,
      mode,
      asRoot: asRoot || p.sudo.enabled,
    });

  // An AI assistant asked to open a connection (D43): as if the user had clicked the host.
  const aiOpen = useRef<(p: AiOpenRequest) => void>(() => {});
  const flowsRef = useRef(flows);
  flowsRef.current = flows;
  aiOpen.current = async (p) => {
    const h = p.subject.startsWith("p:") ? undefined : st?.hosts.find((x) => x.id === p.subject);
    const pr = p.subject.startsWith("p:") ? st?.profiles.find((x) => `p:${x.id}` === p.subject) : undefined;
    const key = h ? `h:${h.id}` : pr ? `p:${pr.id}` : "";
    const busy = () => flowsRef.current.some((f) => f.subject === key && !f.connected);
    if ((!h && !pr) || busy()) {
      api.aiOpenDone(p.id).catch(() => {});
      return;
    }
    const why = p.reason ? ` Its reason (not verified): ${p.reason}` : "";
    if (p.ask) {
      // "Ask me" for this assistant: nothing is sent to the server before the user agrees.
      const ok = await ask(`${p.ai} wants to connect to ${p.name}${p.as_root ? " as root" : ""}.${why}`, { ok: "Connect" });
      if (!ok || busy()) {
        api.aiOpenDone(p.id).catch(() => {});
        return;
      }
    } else toast("info", `${p.ai} is opening a connection to ${p.name}${p.as_root ? " as root" : ""}.${why}`);
    if (h) startFlow({ target: { type: "host", host_id: h.id }, host: h, mode: "auto", asRoot: p.as_root, aiRequest: p.id });
    else if (pr)
      startFlow({
        target: { type: "profile", profile_id: pr.id },
        profile: p.as_root ? { ...pr, sudo: { ...pr.sudo, enabled: true } } : pr,
        mode: "auto",
        asRoot: p.as_root || pr.sudo.enabled,
        aiRequest: p.id,
      });
  };
  useEffect(() => {
    const un = listen<AiOpenRequest>("ai-open", (e) => aiOpen.current(e.payload));
    return () => {
      un.then((f) => f());
    };
  }, []);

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

  // Closing a tab disconnects immediately (no confirmation, by the owner's choice).
  const closeTab = async (tab: Tab) => {
    stopWait(tab.sessionId);
    await api.sessionClose(tab.sessionId).catch(() => {});
    setTabs((ts) => {
      // The AI assistants' terminals on this session ended with it: their tabs go too (D43).
      const gone = (t: Tab) => t.sessionId === tab.sessionId || t.aiOf === tab.sessionId;
      const rest = ts.filter((t) => !gone(t));
      // The tab active now (not when the close started: the user may have switched meanwhile).
      if (ts.some((t) => gone(t) && t.sessionId === activeRef.current)) setActive(rest[rest.length - 1]?.sessionId ?? null);
      return rest;
    });
  };

  // Separate windows mode: every tab goes to its own window (on entering the mode, after unlock,
  // for new connections and for sessions coming back); ended sessions are just closed.
  // Then the new windows are arranged (D33): remembered places win, the others go to free cells.
  const detaching = useRef(new Set<string>());
  // Terminal windows in tab order (for arranging), and the main window's layout change.
  const windowOrder = useRef<string[]>([]);
  const layoutReady = useRef<Promise<unknown>>(Promise.resolve());
  const sidebarLogical = () => Math.round(sideWidth * getZoom());
  useEffect(() => {
    if (!windowMode) return;
    const started: Promise<unknown>[] = [];
    for (const t of tabs) {
      if (detaching.current.has(t.sessionId)) continue;
      detaching.current.add(t.sessionId);
      if (!t.closed && !windowOrder.current.includes(t.sessionId)) windowOrder.current.push(t.sessionId);
      started.push((t.closed ? closeTab(t) : detach(t)).finally(() => detaching.current.delete(t.sessionId)));
    }
    if (started.length)
      Promise.allSettled(started)
        .then(() => layoutReady.current)
        .then(() => api.windowsArrange(false, windowOrder.current, sidebarLogical()))
        .catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [windowMode, tabs]);
  const organizeWindows = () => api.windowsArrange(true, windowOrder.current, sidebarLogical()).catch((e) => toast("error", errorMessage(e)));
  // Tell the backend where the tab bar is: a detached window dragged by its title bar and released
  // over it comes back as a tab there.
  useEffect(() => {
    const el = tabsBar.current;
    if (windowMode || !el) return;
    const report = () => {
      const r = el.getBoundingClientRect();
      const z = getZoom();
      api.mainTabbarRect([r.x * z, r.y * z, r.width * z, r.height * z]).catch(() => {});
    };
    report();
    const ro = new ResizeObserver(report);
    ro.observe(el);
    window.addEventListener("resize", report);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", report);
      api.mainTabbarRect(null).catch(() => {});
    };
  }, [windowMode]);
  // Main window size follows the mode (the sidebar keeps its width).
  useEffect(() => {
    layoutReady.current = api.mainWindowLayout(windowMode, Math.round(sideWidth * getZoom()) + 1).catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [windowMode]);
  const toggleWindowMode = async () => {
    const on = !windowMode;
    try {
      await api.uiSetWindowMode(on);
    } catch (e) {
      return toast("error", errorMessage(e));
    }
    setWindowMode(on);
    // Leaving the mode: the terminal windows come back as tabs.
    if (!on) {
      windowOrder.current = [];
      api.windowsReattachAll().catch((e) => toast("error", errorMessage(e)));
    }
  };

  const detach = async (tab: Tab, atCursor = false) => {
    try {
      await api.windowDetach(tab.sessionId, tab.title, atCursor, terminalTheme().background, !!tab.aiOf && !atCursor);
      setTabs((ts) => {
        const rest = ts.filter((t) => t.sessionId !== tab.sessionId);
        if (activeRef.current === tab.sessionId) setActive(rest[rest.length - 1]?.sessionId ?? null);
        return rest;
      });
    } catch (e) {
      toast("error", errorMessage(e));
    }
  };

  // Drag a tab: along the tab bar reorders, released away from it (below it, or outside the
  // window) opens it in a new window at that place. Pointer events, not HTML drag and drop
  // (the window's native file drop owns HTML drag and drop).
  const onTabPointerDown = (e: React.PointerEvent, tab: Tab) => {
    if (e.button !== 0 || (e.target as HTMLElement).closest("button")) return;
    const x0 = e.clientX;
    const y0 = e.clientY;
    const grab = x0 - (e.currentTarget as HTMLElement).getBoundingClientRect().left;
    let on = false;
    const ghost = ghostRef.current;
    const showGhost = (ev: PointerEvent | null) => {
      if (!ghost) return;
      ghost.style.display = ev ? "flex" : "none";
      if (ev) ghost.style.transform = `translate(${ev.clientX + 14}px, ${ev.clientY + 10}px)`;
    };
    const away = (ev: PointerEvent) => {
      const r = tabsBar.current?.getBoundingClientRect();
      if (!r) return false;
      return ev.clientY < r.top - 24 || ev.clientY > r.bottom + 40 || ev.clientX < 0 || ev.clientX > window.innerWidth;
    };
    const move = (ev: PointerEvent) => {
      if (!on) {
        if (Math.hypot(ev.clientX - x0, ev.clientY - y0) < 6) return;
        on = true;
        document.body.classList.add("tab-dragging");
        dragTab.current = { sid: tab.sessionId, grab, x: ev.clientX, away: false };
        setDraggingSid(tab.sessionId);
        const label = ghost?.querySelector(".tab-ghost-text");
        if (label) label.textContent = `${tabLabel(tab)} — release for a new window`;
        // Captured only once dragging (a plain click must still reach the tab), so the drag
        // goes on when the mouse leaves the window.
        try {
          tabsBar.current?.setPointerCapture(ev.pointerId);
        } catch {
          /* synthetic pointer */
        }
      }
      const d = dragTab.current;
      if (d) {
        d.x = ev.clientX;
        d.away = away(ev);
        placeDragged();
      }
      if (away(ev)) {
        showGhost(ev);
        return;
      }
      showGhost(null);
      const to = tabIndexAt(ev.clientX, tab.sessionId);
      setTabs((ts) => {
        const from = ts.findIndex((t) => t.sessionId === tab.sessionId);
        if (from < 0 || from === to) return ts;
        const n = [...ts];
        const [x] = n.splice(from, 1);
        n.splice(to, 0, x);
        return n;
      });
    };
    const end = (ev: PointerEvent) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", end);
      window.removeEventListener("pointercancel", end);
      document.body.classList.remove("tab-dragging");
      showGhost(null);
      // The dragged tab settles into its place.
      const el = tabsBar.current?.querySelector<HTMLElement>(`.tab[data-sid="${tab.sessionId}"]`);
      dragTab.current = null;
      setDraggingSid(null);
      if (el) {
        el.style.transition = "transform 160ms ease";
        el.style.transform = "";
      }
      if (on && ev.type === "pointerup" && away(ev)) {
        const t = tabsRef.current.find((x) => x.sessionId === tab.sessionId);
        if (t) detach(t, true);
      }
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", end);
    window.addEventListener("pointercancel", end);
  };

  // Host list data, recomputed only when the state, the search or the open sessions change (not on
  // every render: splitter drags, toasts, tab switches...). Hosts are sorted once (keys computed
  // once per host), then grouped by list in that order.
  const filtered = useMemo(() => (st ? filterHosts(st.hosts, st.inventories, query) : []), [st, query]);
  const hostsByList = useMemo(() => {
    const m = new Map<string, Host[]>();
    for (const h of sortByAddress(filtered, (x) => x.address))
      for (const id of h.inventory_ids) {
        const l = m.get(id);
        if (l) l.push(h);
        else m.set(id, [h]);
      }
    return m;
  }, [filtered]);
  // Manual connections by list ("" = Manual connections: no list, or a list that no longer exists).
  const profilesByList = useMemo(() => {
    const lists = new Map(st?.inventories.map((i) => [i.id, i.name]));
    const m = new Map<string, Profile[]>();
    for (const p of st?.profiles ?? []) {
      const k = p.list_id && lists.has(p.list_id) ? p.list_id : "";
      if (!profileMatches(p, lists.get(k) ?? "", query)) continue;
      const l = m.get(k);
      if (l) l.push(p);
      else m.set(k, [p]);
    }
    return m;
  }, [st, query]);
  // Recently connected (no search active), most recent first.
  const recentItems = useMemo(() => {
    if (!st) return [];
    const hosts = new Map(st.hosts.map((h) => [h.id, h]));
    const profiles = new Map(st.profiles.map((p) => [`p:${p.id}`, p]));
    return st.recent
      .slice(0, 5)
      .map((r) => (r.startsWith("p:") ? profiles.get(r) : hosts.get(r)))
      .filter((x): x is Host | Profile => !!x);
  }, [st]);
  // Hosts / manual connections with an open session (tabs here, or windows): only a change of the
  // set itself re-renders the list (not reordering tabs).
  const connectedKey = [...new Set([...tabs.filter((t) => !t.closed && t.hostKey).map((t) => t.hostKey!), ...liveKeys])].sort().join("\n");
  const connected = useMemo(() => new Set(connectedKey ? connectedKey.split("\n") : []), [connectedKey]);
  // Stable handlers for the (memoized) list rows: they call the latest functions, with the
  // latest data of the row's host or connection (a row is not redrawn when only fields it does
  // not show change).
  const rowActions = useRef({ connectHost, connectProfile, toggleGroup, st });
  rowActions.current = { connectHost, connectProfile, toggleGroup, st };
  const onHostClick = useCallback((h: Host) => rowActions.current.connectHost(latest(h, rowActions.current.st?.hosts)), []);
  const onProfileClick = useCallback((p: Profile) => rowActions.current.connectProfile(latest(p, rowActions.current.st?.profiles)), []);
  const onToggleGroup = useCallback((id: string) => rowActions.current.toggleGroup(id), []);
  const onRowMenu = useCallback((e: React.MouseEvent, target: { host?: Host; profile?: Profile; list?: Inventory }) => {
    e.preventDefault();
    const s = rowActions.current.st;
    setMenu({
      x: e.clientX,
      y: e.clientY,
      host: target.host && latest(target.host, s?.hosts),
      profile: target.profile && latest(target.profile, s?.profiles),
      list: target.list,
    });
  }, []);
  // Terminals: Ctrl+PageUp/PageDown are kept from the server only when they switch tabs here.
  const tabKeys = useCallback(() => tabsRef.current.length > 1 && !document.querySelector(".modal-backdrop"), []);
  const termError = useCallback((m: string) => toast("error", m), [toast]);

  // Same host open twice: "web01 (1)", "web01 (2)"... Each tab keeps its number: with 1 2 3 4
  // open, closing 3 leaves 1 2 4 (the next one opened gets 3).
  const tabLabel = (tab: Tab) => {
    const same = tabs.filter((t) => t.title === tab.title).length;
    return same > 1 || tab.num > 1 ? `${tab.title} (${tab.num})` : tab.title;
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
    <div className={"layout" + (dragging ? " dragging" : "") + (windowMode ? " sidebar-only" : "")}>
      <aside className="sidebar" style={windowMode ? undefined : { width: sideWidth }}>
        <input
          className="search"
          placeholder={t("main.search")}
          title="Type user@host:port and Enter to connect; ↓ goes to the list"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={onSearchKey}
        />
        <HostTree
          st={st}
          query={query}
          hostsByList={hostsByList}
          profilesByList={profilesByList}
          recentItems={recentItems}
          collapsed={collapsed}
          connected={connected}
          onToggle={onToggleGroup}
          onHost={onHostClick}
          onProfile={onProfileClick}
          onMenu={onRowMenu}
        />
        <UpdateCard toast={toast} />
        <div className="side-actions">
          <button className="icon-btn" title="Add manual connection" aria-label={t("main.add")} onClick={() => openDialog("profile", "new")}>
            <IconPlus />
          </button>
          <button className="icon-btn" title="Import hosts" aria-label={t("main.import")} onClick={() => openDialog("import")}>
            <IconImport />
          </button>
          <button
            className={windowMode ? "icon-btn on" : "icon-btn"}
            title={windowMode ? "Back to tabs" : "One window per terminal"}
            aria-label="Separate windows"
            aria-pressed={windowMode}
            onClick={toggleWindowMode}
          >
            <IconWindows />
          </button>
          {windowMode && (
            <button
              className="icon-btn"
              title="Organize windows"
              aria-label="Organize windows"
              onClick={organizeWindows}
            >
              <IconGrid />
            </button>
          )}
          <button className="icon-btn" title="Tunnels" aria-label="Tunnels" onClick={() => openDialog("tunnels")}>
            <IconTunnel />
          </button>
          <button className="icon-btn" title="Settings" aria-label={t("main.settings")} onClick={() => openDialog("settings")}>
            <IconSettings />
          </button>
          <button className="icon-btn" title="Lock now" aria-label={t("main.lock")} onClick={() => api.vaultLock()}>
            <IconLock />
          </button>
        </div>
      </aside>
      {!windowMode && (
        <div className="splitter" onMouseDown={startResize} onDoubleClick={() => (setSideWidth(280), setSidebarWidth(280))} />
      )}

      {!windowMode && (
      <main className="content">
        <div className={dropIndex !== null ? "tabs drop-target" : "tabs"} ref={tabsBar}>
          {tabs.map((tab, i) => (
            <div
              key={tab.sessionId}
              data-sid={tab.sessionId}
              className={
                (tab.sessionId === active ? "tab active" : "tab") +
                (tab.sessionId === draggingSid ? " dragging" : "") +
                (dropIndex === i ? " drop-before" : "") +
                (dropIndex !== null && dropIndex >= tabs.length && i === tabs.length - 1 ? " drop-after" : "")
              }
              onPointerDown={(e) => onTabPointerDown(e, tab)}
              onClick={() => setActive(tab.sessionId)}
              onContextMenu={(e) => {
                e.preventDefault();
                setMenu({ x: e.clientX, y: e.clientY, tab });
              }}
              // Middle click closes the tab immediately.
              onMouseDown={(e) => e.button === 1 && e.preventDefault()}
              onAuxClick={(e) => {
                if (e.button === 1) {
                  e.preventDefault();
                  closeTab(tab);
                }
              }}
            >
              <span
                className={tab.closed ? "dot never" : "dot connected"}
                title={tab.closed ? "Disconnected" : "Connected"}
                aria-label={tab.closed ? "Disconnected" : "Connected"}
              />
              <span className="tab-title">{tabLabel(tab)}</span>
              {rootSids.includes(tab.sessionId) && !tab.closed && (
                <span className="tab-root" title="Root shell">
                  root
                </span>
              )}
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
                  title="SFTP on this connection"
                  onClick={(e) => {
                    e.stopPropagation();
                    openSftp(tab.sessionId).catch((err) => toast("error", errorMessage(err)));
                  }}
                >
                  <IconFolder />
                </button>
              )}
              {!tab.closed && <AiTabButtons status={aiStatus[tab.sessionId]} sessionId={tab.sessionId} onError={(m) => toast("error", m)} />}
              <button className="icon" title="Disconnect and close" onClick={(e) => (e.stopPropagation(), closeTab(tab))}>
                <IconClose />
              </button>
            </div>
          ))}
        </div>
        <div className="term-area" ref={termArea}>
          {tabs.length === 0 && (
            <div className="center empty-brand">
              <CernuxMark size={136} />
              <div className="empty-brand-name">{t("appName")}</div>
              <div className="empty-brand-tagline">{t("tagline")}</div>
              <div className="muted">{t("main.noTabs")}</div>
              <FirstRun
                state={st}
                openSettings={() => openDialog("settings")}
                openImport={() => openDialog("import")}
                addConnection={() => openDialog("profile", "new")}
              />
            </div>
          )}
          <Suspense fallback={null}>
            {tabs.map((tab) => (
              <TerminalView
                key={tab.sessionId}
                sessionId={tab.sessionId}
                visible={tab.sessionId === active}
                keepKeyboard={tab.auto}
                tabKeys={tabKeys}
                onError={termError}
                onClosed={(_, lost) => tabClosed(tab, lost)}
                onReconnect={tab.hostKey && !tab.aiOf ? onReconnect : undefined}
                waiting={waiting.includes(tab.sessionId)}
                aiWaiting={aiWaiting(tab.sessionId)}
              />
            ))}
          </Suspense>
        </div>
      </main>
      )}

      {menu && (
        <div className="context-menu" ref={menuRef} role="menu" style={{ left: menu.x, top: menu.y }} onClick={(e) => e.stopPropagation()}>
          {menu.tab && (() => {
            const tab = menu.tab;
            const live = tabs.find((x) => x.sessionId === tab.sessionId);
            if (!live) return null;
            return (
              <>
                {live.closed && live.hostKey && !live.aiOf && (
                  <button onClick={() => (setMenu(null), reconnect(live.sessionId))}>Connect again</button>
                )}
                {!live.closed && !live.aiOf && !rootSids.includes(live.sessionId) && (
                  <button onClick={() => (setMenu(null), becomeRoot(live.sessionId))}>Become root</button>
                )}
                {!live.closed && (
                  <button onClick={() => (setMenu(null), openSftp(live.sessionId).catch((err) => toast("error", errorMessage(err))))}>
                    SFTP on this connection
                  </button>
                )}
                <button
                  onClick={() => {
                    setMenu(null);
                    api
                      .sessionList()
                      .then((l) => setInfo(l.find((s) => s.id === live.sessionId) ?? null))
                      .catch((err) => toast("error", errorMessage(err)));
                  }}
                >
                  Connection details
                </button>
                <hr />
                <button className="danger" onClick={() => (setMenu(null), closeTab(live))}>
                  {live.closed ? "Close" : "Disconnect and close"}
                </button>
              </>
            );
          })()}
          {menu.list && (
            <button onClick={() => (setMenu(null), setListApply(menu.list!))}>Apply to all in this list…</button>
          )}
          {menu.host && (
            <>
              <button onClick={() => (setMenu(null), connectHost(menu.host!))}>{t("menu.connect")}</button>
              <button onClick={() => (setMenu(null), connectHost(menu.host!, "auto", true))}>{t("menu.connectRoot")}</button>
              <button onClick={() => (setMenu(null), connectHost(menu.host!, "pick"))}>{t("menu.otherCredential")}</button>
              <button onClick={() => (setMenu(null), connectHost(menu.host!, "all"))}>{t("menu.searchAll")}</button>
              <button onClick={() => (setMenu(null), startFlow({ target: { type: "host", host_id: menu.host!.id }, host: menu.host!, mode: "auto", asRoot: false, purpose: "sftp" }))}>
                {t("menu.sftp")}
              </button>
              <hr />
              {menu.host.missing && (
                <button title="No longer in its source" onClick={() => (setMenu(null), hostAction(() => api.hostsKeep([menu.host!.id])))}>
                  Keep host
                </button>
              )}
              <button onClick={() => (setMenu(null), hostAction(() => api.hostClearAssociations(menu.host!.id)))}>{t("menu.clear")}</button>
              <button onClick={() => (setMenu(null), openDialog("host", menu.host!.id))}>{t("menu.edit")}</button>
              <button
                className="danger"
                onClick={async () => {
                  const h = menu.host!;
                  setMenu(null);
                  if (await ask(`Remove ${h.address}? The source file is not changed.`, { ok: "Remove", danger: true }))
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
              <button onClick={() => (setMenu(null), openDialog("profile", menu.profile!.id))}>{t("menu.edit")}</button>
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

      <div className="tab-ghost" ref={ghostRef} style={{ display: "none" }} aria-hidden="true">
        <IconDetach /> <span className="tab-ghost-text" />
      </div>

      {flows.map((f) => (
        <ConnectFlow
          key={f.key}
          spec={f}
          toast={toast}
          reload={reload}
          providerName={(id) => st.providers.find((p) => p.id === id)?.name ?? "a password manager"}
          onSessionChanged={refreshLive}
          // "Connect again" that cannot reach the server: the tab tries again by itself (D50).
          onUnreachable={
            f.replaces
              ? () => {
                  const r = f.replaces!;
                  const k = tabsRef.current.find((x) => x.sessionId === r && x.closed)?.hostKey ?? windowSids.current.get(r);
                  if (k) waitForServer(r, k);
                }
              : undefined
          }
          onConnected={(sid, title) => {
            setFlows((fs) => fs.map((x) => (x.key === f.key ? { ...x, connected: true } : x)));
            const old = f.replaces;
            const addTab = () => {
              setTabs((ts) => [...ts, { sessionId: sid, title, closed: false, hostKey: f.host?.id ?? (f.profile ? `p:${f.profile.id}` : undefined), num: nextNum(ts, title) }]);
              setActive(sid);
            };
            // Connected again for a terminal window: the new session takes that window (below the
            // old output), and the ended one is closed for good. A window closed meanwhile: a tab.
            if (old && windowSids.current.has(old)) {
              windowSids.current.delete(old);
              stopWait(old, true);
              api.windowSessionSwap(old, sid).then(
                (ok) => (ok ? api.sessionClose(old).catch(() => {}) : addTab()),
                () => addTab(),
              );
              return;
            }
            if (old) stopWait(old);
            // The dropped session it replaces is closed for good (its output is no longer kept).
            if (old && tabsRef.current.some((x) => x.sessionId === old && x.closed)) api.sessionClose(old).catch(() => {});
            setTabs((ts) => {
              const tab: Tab = { sessionId: sid, title, closed: false, auto: f.auto, hostKey: f.host?.id ?? (f.profile ? `p:${f.profile.id}` : undefined), num: nextNum(ts, title) };
              // Connected again: in the dropped tab's place (and number).
              const i = f.replaces ? ts.findIndex((x) => x.sessionId === f.replaces && x.closed) : -1;
              if (i < 0) return [...ts, tab];
              const next = [...ts];
              next[i] = { ...tab, num: ts[i].title === title ? ts[i].num : tab.num };
              return next;
            });
            // By itself: the tab in use stays in front (what is being typed would go to this one).
            setActive((a) => (f.auto && a !== old ? a : sid));
          }}
          onSaveOffer={(o) => setSaveOffers((x) => [...x, o])}
          onDone={() => {
            if (f.aiRequest) api.aiOpenDone(f.aiRequest).catch(() => {});
            // Connecting again after the server answered did not go through (cancelled, refused):
            // the tab stops trying.
            if (f.replaces && waits.current.get(f.replaces)?.active === false) stopWait(f.replaces);
            setFlows((fs) => fs.filter((x) => x.key !== f.key));
          }}
        />
      ))}

      {listApply && st && (
        <ListApplyDialog inv={listApply} state={st} toast={toast} onClose={() => setListApply(null)} />
      )}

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
                <th>Host key</th>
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
          <p className="muted small">Passwords and keys are never shown or stored, only their source.</p>
        </Modal>
      )}
      {saveOffers.length > 0 && flows.length === 0 && (
        <SavePasswordDialog
          key={saveOffers[0].token}
          offer={saveOffers[0]}
          toast={toast}
          onDone={() => {
            setSaveOffers((x) => x.slice(1));
            reload();
          }}
        />
      )}
      <Toasts toasts={toasts} dismiss={dismiss} />
      {dragging && <div className="drop-hint">Drop text files to import hosts</div>}
    </div>
  );
}
