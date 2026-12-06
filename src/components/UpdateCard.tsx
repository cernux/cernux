// A newer version of Cernux (D40): a small card at the bottom of the list, the release notes on
// request, and "Update and restart" (always the user's choice). The backend downloads the package,
// checks its signature, installs it and restarts; a copy built from source only gets the link.
import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { api, errorMessage } from "../api";
import type { UpdateInfo } from "../types";
import { ask } from "./dialogs";
import { Modal } from "./ui";

type Progress = { done: number; total: number | null };
type OpenWork = Awaited<ReturnType<typeof api.updateOpenWork>>;

const count = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** What the restart closes, as the start of the confirmation ("Cernux closes 2 SSH sessions, …"). */
export function closingText(w: OpenWork | null): string {
  if (!w) return "Cernux closes its SSH sessions, SFTP transfers and other windows (unsaved changes in open dialogs are lost),";
  const parts = [
    w.sessions ? `closes ${count(w.sessions, "SSH session")}` : "",
    w.transfers ? `stops ${count(w.transfers, "running SFTP transfer")}` : "",
    w.windows ? `closes ${count(w.windows, "terminal or SFTP window")}` : "",
    w.dialogs ? `closes ${count(w.dialogs, "open dialog")} (unsaved changes there are lost)` : "",
  ].filter(Boolean);
  if (!parts.length) return "Cernux";
  const list = parts.length === 1 ? parts[0] : `${parts.slice(0, -1).join(", ")} and ${parts[parts.length - 1]}`;
  return `Cernux ${list},`;
}

const HOW: Record<NonNullable<UpdateInfo["install"]>, string> = {
  nsis: "The installer runs and opens the new version.",
  msi: "Windows asks for administrator permission (the MSI installs for all users), then the installer runs and opens the new version. If you decline, Cernux stays closed: start it again from the Start menu.",
  app: "Cernux is replaced and opens again.",
  appimage: "The AppImage is replaced and opens again.",
  deb: "Your system asks for the administrator password to install the package.",
  rpm: "Your system asks for the administrator password to install the package.",
};

export default function UpdateCard(props: { toast: (kind: "info" | "error" | "ok", text: string) => void }) {
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  // "Later": hidden until the next daily check finds it again, or the next start.
  const [hidden, setHidden] = useState(false);
  const [notes, setNotes] = useState(false);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<Progress | null>(null);

  useEffect(() => {
    let alive = true;
    api
      .updateStatus()
      .then((u) => alive && u && setInfo(u))
      .catch(() => {});
    // The installer could not start last time (Windows): Cernux restarted the current version.
    api
      .updateTakeFailure()
      .then((why) => why && props.toast("error", why))
      .catch(() => {});
    const off = [
      listen<UpdateInfo>("update-available", (e) => {
        setInfo(e.payload);
        setHidden(false);
      }),
      listen<Progress>("update-progress", (e) => setProgress(e.payload)),
    ];
    return () => {
      alive = false;
      off.forEach((p) => p.then((f) => f()).catch(() => {}));
    };
  }, []);

  if (!info || hidden) return null;

  const install = async () => {
    if (!info.install) {
      await writeText(info.url).catch(() => {});
      props.toast("info", `Link copied: ${info.url}`);
      return;
    }
    const open = await api.updateOpenWork().catch(() => null);
    const ok = await ask(`${closingText(open)} installs version ${info.version} and opens again. ${HOW[info.install]}`, {
      title: "Update Cernux",
      ok: "Update and restart",
    });
    if (!ok) return;
    setNotes(false);
    setBusy(true);
    setProgress(null);
    try {
      // On success Cernux restarts: this only returns on failure.
      await api.updateInstall();
    } catch (e) {
      props.toast("error", errorMessage(e));
    } finally {
      setBusy(false);
      setProgress(null);
    }
  };

  const pct = progress?.total ? Math.min(100, Math.round((100 * progress.done) / progress.total)) : null;
  const action = info.install ? "Update and restart" : "Copy download link";
  return (
    <div className="update-card" role="status" aria-label="Update available">
      <div>
        <b>Cernux {info.version}</b> is available
      </div>
      {busy ? (
        <div className="update-progress">
          <progress value={pct ?? undefined} max={100} />
          <small className="muted">{pct === null || pct < 100 ? `Downloading…${pct === null ? "" : ` ${pct}%`}` : "Installing…"}</small>
        </div>
      ) : (
        <div className="update-actions">
          <button className="primary" onClick={install}>
            {action}
          </button>
          <button className="link" onClick={() => setNotes(true)}>
            What's new
          </button>
          <button className="link" onClick={() => setHidden(true)}>
            Later
          </button>
        </div>
      )}
      {notes && (
        <Modal title={`What's new in Cernux ${info.version}`} onClose={() => setNotes(false)} wide>
          <p className="small muted">
            You have {info.current}
            {info.date ? `; ${info.version} was published on ${info.date}` : ""}.
            {!info.install && " This copy was not installed from a Cernux package: download the new version from the Releases page."}
          </p>
          <pre className="update-notes">{info.notes || "No release notes."}</pre>
          <div className="actions">
            <button className="primary" onClick={install} disabled={busy}>
              {action}
            </button>
            <button onClick={() => setNotes(false)}>Close</button>
          </div>
        </Modal>
      )}
    </div>
  );
}
