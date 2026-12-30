import { useEffect, useRef, useState } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { TERM_FONTS, termFontStack } from "../../fonts";
import { getGpuTerminal, getOsc52, getTermFont, setTermFont, getTermFontSize, getTheme, getZoom, setGpuTerminal, setOsc52, setTermFontSize, setTheme, setZoom, TERM_FONT_MAX, TERM_FONT_MIN, THEMES, ThemeName, ZOOM_MAX, ZOOM_MIN } from "../../prefs";
import { api, errorMessage } from "../../api";
import { portNumber } from "../../logic";
import type { Settings, StateView } from "../../types";
import { Field } from "../ui";
import { CernuxMark } from "../Brand";
import type { ToastFn } from "./types";

function Appearance() {
  const [theme, setThemeState] = useState<ThemeName>(getTheme());
  const [zoom, setZoomState] = useState(getZoom());
  useEffect(() => {
    // Ctrl +/- may change the scale while Settings is open (here or in another window).
    const update = () => setZoomState(getZoom());
    window.addEventListener("ui-zoom", update);
    return () => window.removeEventListener("ui-zoom", update);
  }, []);
  const z = (v: number) => {
    setZoom(v);
    setZoomState(getZoom());
  };
  return (
    <div className="provider-block">
      <b className="small">Appearance (this computer)</b>
      <div className="row">
        <Field label="Theme">
          <select
            value={theme}
            onChange={(e) => {
              setTheme(e.target.value as ThemeName);
              setThemeState(e.target.value as ThemeName);
            }}
          >
            {THEMES.map((t) => (
              <option key={t.id} value={t.id}>
                {t.label}
              </option>
            ))}
          </select>
        </Field>
        <Field label="App icon">
          <div
            className="row brand-preview"
            title="Follows the theme where supported; shortcuts keep the official icon."
          >
            <CernuxMark size={32} background />
            <CernuxMark size={16} background />
          </div>
        </Field>
        <Field label="Interface scale (Ctrl +/-/0)">
          <div className="row">
            <button onClick={() => z(zoom - 0.1)} disabled={zoom <= ZOOM_MIN}>
              −
            </button>
            <span className="mono">{Math.round(zoom * 100)}%</span>
            <button onClick={() => z(zoom + 0.1)} disabled={zoom >= ZOOM_MAX}>
              +
            </button>
            <button className="link" onClick={() => z(1)}>
              Reset
            </button>
          </div>
        </Field>
        <TermFont />
      </div>
      <TermFontFamily />
      <Osc52Pref />
      <GpuPref />
    </div>
  );
}

/** Terminal font, with a preview in that font. */
function TermFontFamily() {
  const [id, setId] = useState(getTermFont());
  return (
    <div className="row">
      <Field label="Terminal font">
        <select
          value={id}
          onChange={(e) => {
            setTermFont(e.target.value);
            setId(e.target.value);
          }}
        >
          {TERM_FONTS.map((f) => (
            <option key={f.id} value={f.id}>
              {f.label}
            </option>
          ))}
        </select>
      </Field>
      <div className="font-preview" style={{ fontFamily: termFontStack(id) }} aria-label="Font preview">
        <div>
          user@server:~$ ls -la <b>/var/log</b>
        </div>
        <div>0O 1lI |{"{}"}[]() =&gt; café ─│╭╮█▓░</div>
      </div>
    </div>
  );
}

function GpuPref() {
  const [on, setOn] = useState(getGpuTerminal());
  return (
    <label className="check" title="Faster with heavy output. Turn it off if the terminal looks wrong. Applies to terminals opened next.">
      <input
        type="checkbox"
        checked={on}
        onChange={(e) => {
          setGpuTerminal(e.target.checked);
          setOn(e.target.checked);
        }}
      />
      Draw terminals with the graphics card (WebGL)
    </label>
  );
}

function Osc52Pref() {
  const [on, setOn] = useState(getOsc52());
  return (
    <>
      <label className="check" title="Shift-select (Option on macOS) always uses the terminal's own selection.">
        <input
          type="checkbox"
          checked={on}
          onChange={(e) => {
            setOsc52(e.target.checked);
            setOn(e.target.checked);
          }}
        />
        Let servers copy to the clipboard (OSC 52)
      </label>
      <small className="hint">Only right after you use that terminal, with a notice. The clipboard is never read. Off: asks each time.</small>
    </>
  );
}

function TermFont() {
  const [size, setSize] = useState(getTermFontSize());
  const f = (n: number) => {
    setTermFontSize(n);
    setSize(getTermFontSize());
  };
  return (
    <Field label="Terminal font size">
      <div className="row">
        <button onClick={() => f(size - 1)} disabled={size <= TERM_FONT_MIN}>
          −
        </button>
        <span className="mono">{size}px</span>
        <button onClick={() => f(size + 1)} disabled={size >= TERM_FONT_MAX}>
          +
        </button>
        <button className="link" onClick={() => f(13)}>
          Reset
        </button>
      </div>
    </Field>
  );
}

const NUMBERS = ["auto_lock_minutes", "default_port", "keepalive_secs", "max_import_mib"] as const;
type NumKey = (typeof NUMBERS)[number];

/** Saved as you change it: a box at once, a number when you leave its field (or press Enter). */
export function General(props: { state: StateView; version: string; reload: () => void; toast: ToastFn }) {
  const [s, setS] = useState<Settings>(props.state.settings);
  // Settings changed elsewhere (another window, a restore) are shown here too; a field being
  // typed in keeps its text unless that same setting changed.
  const prev = useRef(props.state.settings);
  useEffect(() => {
    const was = prev.current;
    const now = props.state.settings;
    prev.current = now;
    if (was === now) return;
    setS((x) => {
      const n = { ...x } as Record<string, unknown>;
      for (const k of Object.keys(now) as (keyof Settings)[]) if (now[k] !== was[k]) n[k] = now[k];
      return n as unknown as Settings;
    });
  }, [props.state.settings]);
  // Only the field changed is written, over the latest settings (other windows may change others).
  const save = (patch: Partial<Settings>, said?: string) =>
    api
      .settingsPatch(patch)
      .then(() => (said && props.toast("ok", said), props.reload()))
      .catch((e) => (props.toast("error", errorMessage(e)), setS((x) => ({ ...x, ...pick(props.state.settings, patch) }))));
  const saveNum = async (k: NumKey) => {
    if (s[k] === props.state.settings[k]) return;
    if (k === "default_port" && portNumber(String(s[k])) === null) {
      props.toast("error", "The port must be a number from 1 to 65535.");
      return setS((x) => ({ ...x, [k]: props.state.settings[k] }));
    }
    await save({ [k]: s[k] }, "Saved.");
  };
  const num = (k: NumKey) => ({
    value: s[k],
    maxLength: 5,
    onChange: (e: React.ChangeEvent<HTMLInputElement>) => setS({ ...s, [k]: Number(e.target.value.replace(/\D/g, "")) }),
    onBlur: () => saveNum(k),
    // Esc closes the window: what was typed is kept, as when leaving the field in any other way.
    onKeyDown: (e: React.KeyboardEvent) => (e.key === "Enter" || e.key === "Escape") && saveNum(k),
  });
  // Closed with the window's own ×: the field being typed in never loses the focus first.
  const flush = useRef<() => Promise<unknown>>(async () => {});
  flush.current = () => Promise.all(NUMBERS.map(saveNum));
  useEffect(() => {
    const un = getCurrentWebviewWindow().onCloseRequested(async (e) => {
      e.preventDefault(); // it closes itself through the backend (no window permissions)
      await Promise.race([flush.current().catch(() => {}), new Promise((r) => window.setTimeout(r, 2000))]);
      await api.windowCloseSelf().catch(() => {});
    });
    return () => {
      un.then((f) => f());
    };
  }, []);
  const box = (k: "disconnect_on_lock" | "check_updates" | "reconnect_dropped") => ({
    checked: s[k],
    onChange: (e: React.ChangeEvent<HTMLInputElement>) => (setS({ ...s, [k]: e.target.checked }), save({ [k]: e.target.checked })),
  });
  return (
    <div className="settings-tab">
      <Appearance />
      <div className="row">
        <Field label="Auto-lock (idle minutes)">
          <input {...num("auto_lock_minutes")} />
        </Field>
        <Field label="Default SSH port">
          <input {...num("default_port")} />
        </Field>
      </div>
      <div className="row">
        <Field label="SSH keepalive (seconds, 0 = off)">
          <input {...num("keepalive_secs")} />
        </Field>
        <Field label="Max import size (MiB)">
          <input {...num("max_import_mib")} />
        </Field>
      </div>
      <StartWithSystem toast={props.toast} />
      <label className="check">
        <input type="checkbox" {...box("disconnect_on_lock")} />
        Disconnect all sessions and tunnels when Cernux locks
      </label>
      <label className="check">
        <input type="checkbox" {...box("reconnect_dropped")} />
        Connect again by itself when a connection is lost
      </label>
      <small className="hint">Tries every 30 s until the server answers (after a reboot, for example), in the same tab. Tunnels too.</small>
      <label className="check">
        <input type="checkbox" {...box("check_updates")} />
        Check for updates once a day
      </label>
      <small className="hint">Contacts GitHub only; nothing about you is sent. Installing waits for you.</small>
      <CheckNow version={props.version} />
    </div>
  );
}

function CheckNow(props: { version: string }) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const check = () => {
    setBusy(true);
    setResult(null);
    api
      .updateCheck()
      .then((u) =>
        setResult({
          ok: true,
          text: u ? `Cernux ${u.version} is available: see the main window.` : `You have the latest version (${props.version}).`,
        }),
      )
      .catch((e) => setResult({ ok: false, text: errorMessage(e) }))
      .finally(() => setBusy(false));
  };
  return (
    <div className="row">
      <button onClick={check} disabled={busy}>
        {busy ? "Checking…" : "Check now"}
      </button>
      {result && <span className={result.ok ? "small" : "small error"}>{result.text}</span>}
    </div>
  );
}

/** Kept by the system for this computer, not in the vault. */
function StartWithSystem(props: { toast: ToastFn }) {
  const [on, setOn] = useState<boolean | null>(null);
  useEffect(() => {
    api
      .autostartGet()
      .then(setOn)
      .catch(() => {});
  }, []);
  return (
    <>
      <label className="check">
        <input
          type="checkbox"
          checked={!!on}
          disabled={on === null}
          onChange={(e) => {
            const want = e.target.checked;
            setOn(want);
            api.autostartSet(want).catch((err) => (props.toast("error", errorMessage(err)), setOn(!want)));
          }}
        />
        Start Cernux when I sign in to this computer
      </label>
      <small className="hint">It opens asking for your master password; tunnels set to start with Cernux follow.</small>
    </>
  );
}

/** The values of `patch`'s keys in `from` (to undo a change the backend refused). */
function pick(from: Settings, patch: Partial<Settings>): Partial<Settings> {
  return Object.fromEntries(Object.keys(patch).map((k) => [k, from[k as keyof Settings]])) as Partial<Settings>;
}
