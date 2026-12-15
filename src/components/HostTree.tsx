import { memo } from "react";
import { t } from "../i18n";
import { hostBadge, type HostBadge } from "../logic";
import type { Host, Inventory, Profile, StateView } from "../types";

const NO_HOSTS: Host[] = [];
const NO_PROFILES: Profile[] = [];
type RowMenu = (e: React.MouseEvent, target: { host?: Host; profile?: Profile; list?: Inventory }) => void;

/**
 * Keyboard in the list: ↑/↓ Home/End move, Enter opens (a row connects, a list header folds),
 * the menu key or Shift+F10 opens the row's menu; ↑ on the first row goes back to the search.
 * Rows are focusable but not Tab stops (thousands of them).
 */
function onTreeKey(e: React.KeyboardEvent<HTMLDivElement>) {
  const el = e.target as HTMLElement;
  if (!el.matches(".host, .group-head")) return;
  if (e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    el.click();
  } else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
    e.preventDefault();
    const r = el.getBoundingClientRect();
    el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.left + 24, clientY: r.bottom }));
  } else if (["ArrowDown", "ArrowUp", "Home", "End"].includes(e.key)) {
    e.preventDefault();
    const rows = [...e.currentTarget.querySelectorAll<HTMLElement>(".host, .group-head")];
    const i = rows.indexOf(el);
    const next = e.key === "Home" ? 0 : e.key === "End" ? rows.length - 1 : i + (e.key === "ArrowDown" ? 1 : -1);
    if (next < 0) document.querySelector<HTMLElement>(".sidebar .search")?.focus();
    else rows[Math.min(next, rows.length - 1)]?.focus();
  }
}

/** The sidebar list (memoized: it re-renders only when its data changes). */
export const HostTree = memo(function HostTree(props: {
  st: StateView;
  query: string;
  hostsByList: Map<string, Host[]>;
  profilesByList: Map<string, Profile[]>;
  recentItems: (Host | Profile)[];
  collapsed: Record<string, boolean>;
  connected: Set<string>;
  onToggle: (id: string) => void;
  onHost: (h: Host) => void;
  onProfile: (p: Profile) => void;
  onMenu: RowMenu;
}) {
  const { st, connected } = props;
  const query = props.query.trim();
  // A search looks in every group: what it finds is shown, folded or not.
  const folded = (id: string) => !query && !!props.collapsed[id];
  const toggle = (id: string) => !query && props.onToggle(id);
  const hostRow = (h: Host, key = h.id) => <HostRow key={key} h={h} badge={hostBadge(h, connected.has(h.id))} onClick={props.onHost} onMenu={props.onMenu} />;
  const profileRow = (p: Profile, key = p.id) => (
    <ProfileRow key={key} p={p} connected={connected.has(`p:${p.id}`)} onClick={props.onProfile} onMenu={props.onMenu} />
  );
  return (
    <div className="tree" onKeyDown={onTreeKey}>
      {!query && props.recentItems.length > 0 && (
        <div className="group">
          <div className="group-head" role="button" tabIndex={-1} onClick={() => toggle("__recent")}>
            <span className="caret">{folded("__recent") ? "▸" : "▾"}</span> <b>{t("main.recent")}</b>
          </div>
          {!folded("__recent") &&
            props.recentItems.map((x) => ("inventory_ids" in x ? hostRow(x as Host, `r:${x.id}`) : profileRow(x as Profile, `r:${x.id}`)))}
        </div>
      )}
      {st.contexts.map((ctx) =>
        st.inventories
          .filter((i) => i.context_id === ctx.id)
          .map((inv) => {
            const hosts = props.hostsByList.get(inv.id) ?? NO_HOSTS;
            const listProfiles = props.profilesByList.get(inv.id) ?? NO_PROFILES;
            if (query && !hosts.length && !listProfiles.length) return null;
            const c = folded(inv.id);
            return (
              <div key={inv.id} className="group">
                <div
                  className="group-head"
                  role="button"
                  tabIndex={-1}
                  onClick={() => toggle(inv.id)}
                  onContextMenu={(e) => props.onMenu(e, { list: inv })}
                  title={inv.sources.join(", ")}
                >
                  <span className="caret">{c ? "▸" : "▾"}</span> <b>{inv.name}</b>
                  {st.contexts.length > 1 && <span className="muted small"> · {ctx.name}</span>}
                </div>
                {!c && hosts.map((h) => hostRow(h))}
                {!c && listProfiles.map((p) => profileRow(p))}
              </div>
            );
          }),
      )}
      <div className="group">
        <div className="group-head" role="button" tabIndex={-1} onClick={() => toggle("__manual")}>
          <span className="caret">{folded("__manual") ? "▸" : "▾"}</span> <b>{t("main.manual")}</b>
        </div>
        {!folded("__manual") && (props.profilesByList.get("") ?? NO_PROFILES).map((p) => profileRow(p))}
      </div>
      {!st.hosts.length && !st.profiles.length && <p className="muted small pad">{t("main.empty")}</p>}
    </div>
  );
});

type HostRowProps = { h: Host; badge: HostBadge; onClick: (h: Host) => void; onMenu: RowMenu };
// Every reload brings new host objects: a row is redrawn only when something it shows changed
// (the handlers look up the latest data of the host by its id).
const sameHostRow = (a: HostRowProps, b: HostRowProps) =>
  a.badge === b.badge &&
  a.onClick === b.onClick &&
  a.onMenu === b.onMenu &&
  a.h.id === b.h.id &&
  a.h.label === b.h.label &&
  a.h.hostname === b.h.hostname &&
  a.h.entry_title === b.h.entry_title &&
  a.h.address === b.h.address &&
  a.h.port === b.h.port &&
  a.h.missing === b.h.missing;

const HostRow = memo(function HostRow(props: HostRowProps) {
  const { h } = props;
  const name = h.label ?? h.hostname ?? h.entry_title;
  const addr = `${h.address}${h.port !== 22 ? `:${h.port}` : ""}`;
  return (
    <div
      className="host"
      role="button"
      tabIndex={-1}
      onClick={() => props.onClick(h)}
      onContextMenu={(e) => props.onMenu(e, { host: h })}
      title={`${h.address}:${h.port}${h.hostname ? ` (${h.hostname})` : ""}${h.missing ? " — no longer in its source (Settings › Lists)" : ""}`}
    >
      <span className={`dot ${props.badge}`} />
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
}, sameHostRow);

type ProfileRowProps = { p: Profile; connected: boolean; onClick: (p: Profile) => void; onMenu: RowMenu };
const sameProfileRow = (a: ProfileRowProps, b: ProfileRowProps) =>
  a.connected === b.connected &&
  a.onClick === b.onClick &&
  a.onMenu === b.onMenu &&
  a.p.id === b.p.id &&
  a.p.name === b.p.name &&
  a.p.username === b.p.username &&
  a.p.address === b.p.address &&
  a.p.port === b.p.port;

const ProfileRow = memo(function ProfileRow(props: ProfileRowProps) {
  const { p } = props;
  return (
    <div
      className="host"
      role="button"
      tabIndex={-1}
      onClick={() => props.onClick(p)}
      onContextMenu={(e) => props.onMenu(e, { profile: p })}
      title={`${p.username ? `${p.username}@` : ""}${p.address}:${p.port}`}
    >
      <span className={`dot ${props.connected ? "connected" : "never"}`} />
      <span className="host-text">
        <span className="host-name">{p.name}</span>
        <span className="host-sub mono">
          {p.address}
          {p.port !== 22 ? `:${p.port}` : ""}
        </span>
      </span>
    </div>
  );
}, sameProfileRow);
