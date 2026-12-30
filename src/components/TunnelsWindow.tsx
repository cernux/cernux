// The Tunnels window (D52): every SSH tunnel (local port forwarding), its state, start and stop.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { api, errorMessage } from "../api";
import { portNumber, sortByAddress } from "../logic";
import type { StateView, TunnelInput, TunnelView } from "../types";
import { ask } from "./dialogs";
import { Field, Modal, useMenuKeys } from "./ui";

type ToastFn = (k: "info" | "error" | "ok", t: string) => void;

const DOT: Record<TunnelView["phase"], string> = {
  stopped: "dot",
  connecting: "dot error",
  active: "dot connected",
  reconnecting: "dot error",
  needs_you: "dot error",
  failed: "dot failed",
};

const isLive = (t: TunnelView) => t.phase === "active" || t.phase === "connecting" || t.phase === "reconnecting";

/** An IPv6 address needs brackets before a port. */
const withPort = (host: string, port: number) => `${host.includes(":") ? `[${host}]` : host}:${port}`;
const label = (t: TunnelView) => t.name || withPort(t.dest_host, t.dest_port);

/** What the row says about the tunnel's state. */
export function tunnelState(t: TunnelView): { text: string; bad: boolean } {
  if (t.server === null) return { text: "Its server was removed from Cernux: edit the tunnel and choose another.", bad: true };
  switch (t.phase) {
    case "stopped":
      return { text: "Stopped", bad: false };
    case "connecting":
      return { text: "Connecting…", bad: false };
    case "active":
      if (t.problem) return { text: t.problem, bad: true };
      return { text: t.connections ? `Active, ${t.connections} ${t.connections === 1 ? "connection" : "connections"}` : "Active", bad: false };
    case "reconnecting":
      return { text: `${t.message ?? ""} Trying again every 30 s.`.trim(), bad: false };
    case "needs_you":
      return { text: `Needs you: ${t.message ?? ""}`, bad: true };
    case "failed":
      return { text: t.message ?? "Failed.", bad: true };
  }
}

export default function TunnelsWindow(props: { state: StateView; onClose: () => void; toast: ToastFn }) {
  const { toast } = props;
  const [list, setList] = useState<TunnelView[] | null>(null);
  // The form: a tunnel to change, or a new one ("from": a copy).
  const [edit, setEdit] = useState<{ tunnel?: TunnelView; from?: TunnelView } | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; tunnel: TunnelView } | null>(null);

  const fail = useCallback((e: unknown) => toast("error", errorMessage(e)), [toast]);
  const refresh = useCallback(() => api.tunnelsList().then(setList).catch(() => {}), []);
  useEffect(() => {
    refresh();
    // Many changes at once (a browser opening ten connections) are one refresh.
    let timer: number | undefined;
    const un = listen("tunnels-changed", () => {
      timer ??= window.setTimeout(() => {
        timer = undefined;
        refresh();
      }, 150);
    });
    return () => {
      window.clearTimeout(timer);
      un.then((f) => f());
    };
  }, [refresh]);
  // A server renamed or removed.
  useEffect(() => void refresh(), [props.state, refresh]);

  const menuRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!menu || !el) return;
    const r = el.getBoundingClientRect();
    el.style.left = `${Math.max(4, Math.min(menu.x, window.innerWidth - r.width - 4))}px`;
    el.style.top = `${Math.max(4, Math.min(menu.y, window.innerHeight - r.height - 4))}px`;
  }, [menu]);
  useMenuKeys(menuRef, menu, () => setMenu(null));
  useEffect(() => {
    const close = () => setMenu(null);
    window.addEventListener("click", close);
    return () => window.removeEventListener("click", close);
  }, []);

  const remove = async (t: TunnelView) => {
    if (!(await ask(`Remove the tunnel ${label(t)}?${isLive(t) ? " It is running: connections through it end." : ""}`, { ok: "Remove", danger: true }))) return;
    api.tunnelRemove(t.id).catch(fail);
  };

  return (
    <Modal title="Tunnels" onClose={edit || menu ? undefined : props.onClose}>
      <div className="tunnels">
        <div className="tunnels-head">
          <span className="muted small grow">A port of this computer that leads, through a server, to an address only it can reach.</span>
          <button className="primary" onClick={() => setEdit({})}>
            Add tunnel
          </button>
        </div>
        {list?.length === 0 && <p className="muted">No tunnels yet. For example: this computer's port 5432 to a database behind one of your servers.</p>}
        {list?.map((t) => {
          const s = tunnelState(t);
          return (
            <div
              key={t.id}
              className="tunnel"
              data-phase={t.phase}
              onContextMenu={(e) => {
                e.preventDefault();
                setMenu({ x: e.clientX, y: e.clientY, tunnel: t });
              }}
            >
              <span className={DOT[t.phase]} aria-hidden />
              <div className="grow">
                <div>
                  <b>{label(t)}</b>
                  {t.server && <span className="muted small"> via {t.server}</span>}
                  {t.autostart && <span className="badge">starts with Cernux</span>}
                </div>
                <div className="mono small">
                  127.0.0.1:{t.local_port} → {withPort(t.dest_host, t.dest_port)}
                </div>
                <div className={s.bad ? "small warn-text" : "small muted"} role="status">
                  {s.text}
                </div>
              </div>
              {t.phase === "active" && (
                <button
                  title={`Copy 127.0.0.1:${t.local_port}`}
                  onClick={() =>
                    writeText(`127.0.0.1:${t.local_port}`)
                      .then(() => toast("ok", "Copied."))
                      .catch(fail)
                  }
                >
                  Copy
                </button>
              )}
              {t.phase === "needs_you" && (
                <button className="primary" onClick={() => api.tunnelAnswer(t.id).catch(fail)}>
                  Continue…
                </button>
              )}
              {isLive(t) ? (
                <button onClick={() => api.tunnelStop(t.id).catch(fail)}>Stop</button>
              ) : (
                t.phase !== "needs_you" && (
                  <button disabled={t.server === null} onClick={() => api.tunnelStart(t.id).catch(fail)}>
                    Start
                  </button>
                )
              )}
              <button
                className="icon"
                aria-label={`More for ${label(t)}`}
                title="Edit, duplicate, remove"
                onClick={(e) => {
                  e.stopPropagation();
                  const r = e.currentTarget.getBoundingClientRect();
                  setMenu({ x: r.right, y: r.bottom, tunnel: t });
                }}
              >
                ⋯
              </button>
            </div>
          );
        })}
      </div>
      {menu && (
        <div className="context-menu" ref={menuRef} style={{ left: menu.x, top: menu.y }}>
          <button onClick={() => (setMenu(null), setEdit({ tunnel: menu.tunnel }))}>Edit</button>
          <button onClick={() => (setMenu(null), setEdit({ from: menu.tunnel }))}>Duplicate</button>
          {menu.tunnel.phase === "needs_you" && <button onClick={() => (setMenu(null), api.tunnelStop(menu.tunnel.id).catch(fail))}>Stop</button>}
          <hr />
          <button className="danger" onClick={() => (setMenu(null), remove(menu.tunnel))}>
            Remove
          </button>
        </div>
      )}
      {edit && <TunnelForm {...edit} state={props.state} toast={toast} onClose={() => setEdit(null)} />}
    </Modal>
  );
}

/** Hosts and manual connections in the sidebar's lists, for the server field. */
function servers(st: StateView, filter: string): { list: string; items: { value: string; text: string }[] }[] {
  const q = filter.trim().toLowerCase();
  const item = (value: string, name: string | null, address: string) => ({ value, text: name && name !== address ? `${name} (${address})` : address });
  const match = (x: { text: string }) => !q || x.text.toLowerCase().includes(q);
  const manual = st.profiles.map((p) => item(`p:${p.id}`, p.name, p.address)).filter(match);
  const lists = st.inventories.map((i) => ({
    list: i.name,
    items: sortByAddress(
      st.hosts.filter((h) => h.inventory_ids[0] === i.id),
      (h) => h.address,
    )
      .map((h) => item(h.id, h.label ?? h.hostname, h.address))
      .filter(match),
  }));
  return [{ list: "Manual connections", items: manual }, ...lists].filter((g) => g.items.length);
}

function TunnelForm(props: { tunnel?: TunnelView; from?: TunnelView; state: StateView; toast: ToastFn; onClose: () => void }) {
  const base = props.tunnel ?? props.from;
  const [name, setName] = useState(base?.name ?? "");
  const [target, setTarget] = useState(base && base.server !== null ? base.target : "");
  const [host, setHost] = useState(base?.dest_host ?? "localhost");
  const [port, setPort] = useState(base ? String(base.dest_port) : "");
  const [local, setLocal] = useState(props.tunnel ? String(props.tunnel.local_port) : "");
  const [autostart, setAutostart] = useState(props.tunnel?.autostart ?? false);
  const [filter, setFilter] = useState("");
  const [busy, setBusy] = useState(false);
  // The local port follows the destination's until it is typed (or the tunnel exists already).
  const own = useRef(!!props.tunnel);
  useEffect(() => {
    const wanted = portNumber(port);
    if (own.current || wanted === null) return;
    let alive = true;
    api
      .tunnelFreePort(wanted)
      .then((p) => alive && !own.current && p && setLocal(String(p)))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [port]);

  const total = props.state.hosts.length + props.state.profiles.length;
  const groups = servers(props.state, filter);
  // The chosen server stays selected while another is searched for.
  const shown = groups.some((g) => g.items.some((i) => i.value === target));

  const save = async () => {
    const [dest, from] = [portNumber(port), portNumber(local)];
    if (dest === null || from === null) return props.toast("error", "The port must be a number from 1 to 65535.");
    if (!target) return props.toast("error", "Choose the server the tunnel goes through.");
    const input: TunnelInput = { id: props.tunnel?.id ?? null, name, target, dest_host: host, dest_port: dest, local_port: from, autostart };
    setBusy(true);
    try {
      await api.tunnelSave(input);
      props.onClose();
    } catch (e) {
      props.toast("error", errorMessage(e));
      setBusy(false);
    }
  };

  return (
    <Modal title={props.tunnel ? "Edit tunnel" : "Add tunnel"} onClose={props.onClose}>
      <form
        className="tunnel-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy) save();
        }}
      >
        {total > 20 && (
          <Field label="Find a server">
            <input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="Name or address" />
          </Field>
        )}
        <Field label="Through server">
          <select value={shown ? target : ""} onChange={(e) => setTarget(e.target.value)} autoFocus>
            <option value="">{total ? "Choose…" : "Add a host or connection first"}</option>
            {groups.map((g, i) => (
              <optgroup key={i} label={g.list}>
                {g.items.map((x) => (
                  <option key={x.value} value={x.value}>
                    {x.text}
                  </option>
                ))}
              </optgroup>
            ))}
          </select>
        </Field>
        <div className="row">
          <label className="field grow">
            <span>Destination, as the server sees it</span>
            <input value={host} onChange={(e) => setHost(e.target.value)} spellCheck={false} placeholder="db.internal" />
          </label>
          <Field label="Destination port">
            <input value={port} maxLength={5} inputMode="numeric" onChange={(e) => setPort(e.target.value)} placeholder="5432" />
          </Field>
        </div>
        <small className="hint">localhost is the server itself.</small>
        <div className="row">
          <Field label="Local port">
            <input
              value={local}
              maxLength={5}
              inputMode="numeric"
              onChange={(e) => {
                own.current = true;
                setLocal(e.target.value);
              }}
            />
          </Field>
          <label className="field grow">
            <span>Name (optional)</span>
            <input value={name} maxLength={120} onChange={(e) => setName(e.target.value)} />
          </label>
        </div>
        <label className="check">
          <input type="checkbox" checked={autostart} onChange={(e) => setAutostart(e.target.checked)} />
          Start when Cernux starts
        </label>
        <small className="hint">Once you unlock Cernux. If it needs an answer from you, it waits in this window.</small>
        <div className="actions">
          <button className="primary" type="submit" disabled={busy}>
            Save
          </button>
          <button type="button" className="link" onClick={props.onClose}>
            Cancel
          </button>
        </div>
      </form>
    </Modal>
  );
}
