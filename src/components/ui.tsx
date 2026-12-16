import { createContext, ReactNode, RefObject, useCallback, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";

/** True inside a dialog window (Settings, Import, editors): the top-level Modal is the whole
 * window instead of an overlay; Modals nested in it are overlays again. */
export const InWindow = createContext(false);

/**
 * Open modals of this window. Esc closes only the topmost one (the last in document order: a
 * nested modal comes after the one it is shown over, and the confirmation dialogs after the app).
 * A topmost modal without onClose ignores Esc (the ones under it stay open).
 */
interface OpenModal {
  el: { current: HTMLElement | null };
  close: (() => void) | undefined;
}
const openModals = new Set<OpenModal>();

function onEscape(e: KeyboardEvent) {
  if (e.key !== "Escape") return;
  let top: HTMLElement | null = null;
  let close: (() => void) | undefined;
  for (const m of openModals) {
    const el = m.el.current;
    if (!el?.isConnected) continue;
    if (!top || top.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING) {
      top = el;
      close = m.close;
    }
  }
  if (!close) return;
  // The rest of this key press goes nowhere: a terminal focused by the closing would send it.
  e.preventDefault();
  close();
}

export function Modal(props: { title: string; onClose?: () => void; children: ReactNode; wide?: boolean }) {
  const inWindow = useContext(InWindow);
  const elRef = useRef<HTMLDivElement>(null);
  const entry = useRef<OpenModal>({ el: elRef, close: undefined });
  entry.current.close = props.onClose;
  useLayoutEffect(() => {
    const m = entry.current;
    if (!openModals.size) window.addEventListener("keydown", onEscape);
    openModals.add(m);
    return () => {
      openModals.delete(m);
      if (!openModals.size) window.removeEventListener("keydown", onEscape);
    };
  }, []);
  if (inWindow)
    return (
      <InWindow.Provider value={false}>
        <div className="window-page" role="main" aria-label={props.title} ref={elRef}>
          <div className="modal-body">{props.children}</div>
        </div>
      </InWindow.Provider>
    );
  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-label={props.title} ref={elRef}>
      <div className={props.wide ? "modal wide" : "modal"}>
        <div className="modal-head">
          <h2>{props.title}</h2>
          {props.onClose && (
            <button className="icon" onClick={props.onClose} aria-label="Close">
              ×
            </button>
          )}
        </div>
        <div className="modal-body">{props.children}</div>
      </div>
    </div>
  );
}

/**
 * Password field that is cleared by the parent right after use; never logged. Uncontrolled inside:
 * React would copy a controlled value into the `value` attribute (visible in the DOM); here only
 * the element's `.value` property is set, when the parent changes the value (e.g. clears it).
 * `echo`: a visible text field (keyboard-interactive questions that are not secret).
 */
export function SecretInput(props: {
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  autoFocus?: boolean;
  onEnter?: () => void;
  label?: string;
  echo?: boolean;
  disabled?: boolean;
  inputRef?: (el: HTMLInputElement | null) => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el && el.value !== props.value) el.value = props.value;
  }, [props.value]);
  useEffect(() => {
    if (props.autoFocus) ref.current?.focus();
  }, [props.autoFocus]);
  const { inputRef } = props;
  const setRef = useCallback(
    (el: HTMLInputElement | null) => {
      ref.current = el;
      inputRef?.(el);
    },
    [inputRef],
  );
  return (
    <label className="field">
      {props.label && <span>{props.label}</span>}
      <input
        ref={setRef}
        type={props.echo ? "text" : "password"}
        autoComplete="off"
        spellCheck={false}
        disabled={props.disabled}
        placeholder={props.placeholder}
        onChange={(e) => props.onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && props.onEnter) {
            e.preventDefault();
            props.onEnter();
          }
        }}
      />
    </label>
  );
}

export function Field(props: { label: string; children: ReactNode; hint?: string }) {
  return (
    <label className="field">
      <span>{props.label}</span>
      {props.children}
      {props.hint && <small className="hint">{props.hint}</small>}
    </label>
  );
}

export type Toast = { id: number; kind: "info" | "error" | "ok"; text: string };

/** Toast list of a window: the last 5, each removed after 5 s (errors 9 s) or when clicked. */
export function useToasts() {
  const [toasts, setToasts] = useState<Toast[]>([]);
  const timers = useRef(new Set<number>());
  useEffect(() => {
    const t = timers.current;
    return () => {
      for (const id of t) window.clearTimeout(id);
      t.clear();
    };
  }, []);
  const toast = useCallback((kind: Toast["kind"], text: string) => {
    const id = Date.now() + Math.random();
    setToasts((x) => [...x.slice(-4), { id, kind, text }]);
    const timer = window.setTimeout(() => {
      timers.current.delete(timer);
      setToasts((x) => x.filter((y) => y.id !== id));
    }, kind === "error" ? 9000 : 5000);
    timers.current.add(timer);
  }, []);
  const dismiss = useCallback((id: number) => setToasts((x) => x.filter((y) => y.id !== id)), []);
  return { toasts, toast, dismiss };
}

export function Toasts(props: { toasts: Toast[]; dismiss: (id: number) => void }) {
  return (
    <div className="toasts">
      {props.toasts.map((t) => (
        <div key={t.id} className={`toast ${t.kind}`} onClick={() => props.dismiss(t.id)}>
          {t.text}
        </div>
      ))}
    </div>
  );
}

export function StateBadge(props: { state: string }) {
  const cls = props.state === "READY" ? "ok" : props.state === "ERROR" || props.state === "DENIED" ? "bad" : "warn";
  return <span className={`badge ${cls}`}>{props.state.replace(/_/g, " ").toLowerCase()}</span>;
}

/**
 * Keyboard in a context menu (`ref`, shown while `menu` is set; another menu in its place starts
 * again): the first item gets the focus, ↑/↓
 * Home/End move between items, Esc or Tab closes it (`close`) and gives the focus back to where it
 * was (the row or tab whose menu it was).
 */
export function useMenuKeys(ref: RefObject<HTMLElement | null>, menu: unknown, close: () => void) {
  const closeRef = useRef(close);
  closeRef.current = close;
  useEffect(() => {
    const el = ref.current;
    if (!menu || !el) return;
    const back = document.activeElement as HTMLElement | null;
    const items = () => [...el.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
    items()[0]?.focus();
    const key = (e: KeyboardEvent) => {
      const list = items();
      const i = list.indexOf(document.activeElement as HTMLButtonElement);
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        e.stopPropagation();
        const n = list.length;
        if (n) list[(i < 0 ? 0 : i + (e.key === "ArrowDown" ? 1 : n - 1)) % n].focus();
      } else if (e.key === "Home" || e.key === "End") {
        e.preventDefault();
        e.stopPropagation();
        list[e.key === "Home" ? 0 : list.length - 1]?.focus();
      } else if (e.key === "Escape" || e.key === "Tab") {
        e.preventDefault();
        e.stopPropagation();
        closeRef.current();
        if (back && back.isConnected) back.focus();
      }
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [ref, menu]);
}
