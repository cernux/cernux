import { createContext, ReactNode, useContext, useEffect, useRef } from "react";

/** True inside a dialog window (Settings, Import, editors): the top-level Modal is the whole
 * window instead of an overlay; Modals nested in it are overlays again. */
export const InWindow = createContext(false);

export function Modal(props: { title: string; onClose?: () => void; children: ReactNode; wide?: boolean }) {
  const inWindow = useContext(InWindow);
  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || !props.onClose) return;
      // A dialog window closes with Esc, but not while a confirmation is shown over it.
      if (inWindow && document.querySelector(".modal-backdrop")) return;
      props.onClose();
    };
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [props.onClose, inWindow]);
  if (inWindow)
    return (
      <InWindow.Provider value={false}>
        <div className="window-page" role="main" aria-label={props.title}>
          <div className="modal-body">{props.children}</div>
        </div>
      </InWindow.Provider>
    );
  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-label={props.title}>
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

/** Password field that is cleared by the parent right after use; never logged. */
export function SecretInput(props: {
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  autoFocus?: boolean;
  onEnter?: () => void;
  label?: string;
}) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (props.autoFocus) ref.current?.focus();
  }, [props.autoFocus]);
  return (
    <label className="field">
      {props.label && <span>{props.label}</span>}
      <input
        ref={ref}
        type="password"
        autoComplete="off"
        spellCheck={false}
        value={props.value}
        placeholder={props.placeholder}
        onChange={(e) => props.onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && props.onEnter) props.onEnter();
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
