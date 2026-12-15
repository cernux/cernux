import { useRef, useState } from "react";
import { api, errorMessage } from "../../api";
import { ask, askText } from "../dialogs";
import type { Context, Inventory, StateView } from "../../types";
import { IconTrash } from "../icons";
import type { ToastFn } from "./types";

/**
 * Contexts: one row per context (client / environment) with its name (click to rename), the
 * password managers its hosts may use (pills) and its lists (pills: click to rename, × deletes).
 * What contexts are for is said at the top: the same address in two contexts is two machines
 * (trusted server keys and entry associations are kept apart), and a context limits which
 * password managers are searched for its hosts.
 */
export function Contexts(props: { state: StateView; reload: () => void; toast: ToastFn }) {
  const st = props.state;
  // One change after the other, each over the context as it is then: two quick clicks add up
  // (what is shown here arrives a moment after a change).
  const last = useRef<Promise<unknown>>(Promise.resolve());
  const change = (id: string, to: (c: Context, managers: string[]) => Partial<Pick<Context, "name" | "allowed_providers">>): Promise<void> => {
    const job = last.current.then(async () => {
      const now = await api.stateGet();
      const c = now.contexts.find((x) => x.id === id);
      if (!c) return;
      const n = { ...c, ...to(c, now.providers.map((p) => p.id)) };
      await api.contextUpdate(id, n.name, n.allowed_providers);
      props.reload();
    });
    last.current = job.catch(() => {});
    return job;
  };
  const allow = (id: string, to: (allowed: string[] | null, managers: string[]) => string[] | null) =>
    change(id, (c, managers) => ({ allowed_providers: to(c.allowed_providers, managers) })).catch((e) => props.toast("error", errorMessage(e)));
  // One context: it is not shown as such (its managers and lists are); a second one shows them all.
  const single = st.contexts.length === 1;
  return (
    <div className="settings-tab">
      {!single && <p className="muted small">A context is a client or environment, with its own known hosts and entries.</p>}
      {st.contexts.map((c) => {
        const lists = st.inventories.filter((i) => i.context_id === c.id);
        const all = c.allowed_providers === null;
        const allowed = c.allowed_providers ?? [];
        // Toggle one manager: from "all" it becomes "all except this one".
        const toggle = (pid: string) =>
          allow(c.id, (now, managers) => {
            const base = now ?? managers;
            return base.includes(pid) ? base.filter((x) => x !== pid) : [...base, pid];
          });
        return (
          <div key={c.id} className="ctx-row">
            {!single && (
              <InlineName
                value={c.name}
                className="ctx-name"
                label="Context name"
                onSave={(n) => change(c.id, () => ({ name: n }))}
                toast={props.toast}
              />
            )}
            <div className="ctx-group">
              <span className="ctx-label">Password managers</span>
              {st.providers.length === 0 ? (
                <span className="muted small">none configured</span>
              ) : (
                <>
                  <button
                    className={all ? "pill-toggle on" : "pill-toggle"}
                    title="All, including those added later"
                    aria-pressed={all}
                    onClick={() => allow(c.id, (now, managers) => (now === null ? managers : null))}
                  >
                    All
                  </button>
                  {st.providers.map((p) => (
                    <button
                      key={p.id}
                      className={all ? "pill-toggle on dim" : allowed.includes(p.id) ? "pill-toggle on" : "pill-toggle"}
                      aria-pressed={all || allowed.includes(p.id)}
                      title={all ? "Included in All" : undefined}
                      onClick={() => toggle(p.id)}
                    >
                      {p.name}
                    </button>
                  ))}
                  {!all && allowed.length === 0 && <span className="warn-text small">none: password or key only</span>}
                </>
              )}
            </div>
            <div className="ctx-group">
              <span className="ctx-label">Lists</span>
              {lists.length === 0 && <span className="muted small">none</span>}
              {lists.map((i) => (
                <InventoryChip key={i.id} inv={i} reload={props.reload} toast={props.toast} />
              ))}
            </div>
            {!single && (
            <button
              className="icon ctx-delete"
              title={lists.length ? "Delete its lists first" : `Delete context ${c.name}`}
              aria-label={`Delete context ${c.name}`}
              disabled={lists.length > 0}
              onClick={async () => {
                if (!(await ask(`Delete context ${c.name}?`, { ok: "Delete", danger: true }))) return;
                api
                  .contextDelete(c.id)
                  .then(props.reload)
                  .catch((e) => props.toast("error", errorMessage(e)));
              }}
            >
              <IconTrash />
            </button>
            )}
          </div>
        );
      })}
      {single && <p className="muted small">Working for several clients or environments? Give each a context: its own known hosts and entries.</p>}
      <button
        onClick={async () => {
          const n = await askText("New context name");
          if (n) await api.contextCreate(n).then(props.reload).catch((e) => props.toast("error", errorMessage(e)));
        }}
      >
        + New context
      </button>
    </div>
  );
}

/** A name shown as text: click it to edit in place (Enter or leaving the field saves, Esc
 * cancels; an empty name is not saved). */
function InlineName(props: {
  value: string;
  className: string;
  label: string;
  onSave: (name: string) => Promise<unknown>;
  toast: ToastFn;
}) {
  const [editing, setEditing] = useState(false);
  const [name, setName] = useState(props.value);
  const done = useRef(false);
  const finish = async (save: boolean) => {
    if (done.current) return;
    done.current = true;
    setEditing(false);
    const n = name.trim();
    if (!save || !n || n === props.value) {
      setName(props.value);
      return;
    }
    try {
      await props.onSave(n);
    } catch (e) {
      setName(props.value);
      props.toast("error", errorMessage(e));
    }
  };
  if (editing)
    return (
      <input
        className={`inline-name-input ${props.className}-input`}
        aria-label={props.label}
        autoFocus
        value={name}
        maxLength={120}
        size={Math.max(4, [...name].length + 1)}
        onChange={(e) => setName(e.target.value)}
        onFocus={(e) => e.currentTarget.select()}
        onKeyDown={(e) => {
          if (e.key === "Enter") finish(true);
          else if (e.key === "Escape") {
            e.stopPropagation(); // do not close Settings
            finish(false);
          }
        }}
        onBlur={() => finish(true)}
      />
    );
  return (
    <button
      className={`inline-name ${props.className}`}
      onClick={() => {
        done.current = false;
        setName(props.value);
        setEditing(true);
      }}
    >
      {props.value}
    </button>
  );
}

/** List pill: click the name to rename it in place; × deletes the list. */
function InventoryChip(props: { inv: Inventory; reload: () => void; toast: ToastFn }) {
  const { inv } = props;
  return (
    <span className="chip">
      <InlineName
        value={inv.name}
        className="chip-name"
        label="List name"
        onSave={(n) => api.inventoryRename(inv.id, n).then(props.reload)}
        toast={props.toast}
      />
      <button
        className="icon"
        title="Delete list"
        aria-label={`Delete list ${inv.name}`}
        onClick={async () => {
          if (await ask(`Delete list ${inv.name}? Hosts only in this list are removed.`, { ok: "Delete", danger: true }))
            api
              .inventoryDelete(inv.id)
              .then(props.reload)
              .catch((e) => props.toast("error", errorMessage(e)));
        }}
      >
        ×
      </button>
    </span>
  );
}
