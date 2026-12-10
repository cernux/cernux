import { useState } from "react";
import type { StateView } from "../types";
import { Modal } from "./ui";
import { Providers } from "./settings/Providers";
import { Contexts } from "./settings/Contexts";
import { SourceFiles } from "./settings/SourceFiles";
import { General } from "./settings/General";
import { AiAssistants } from "./settings/AiAssistants";
import { KnownHosts } from "./settings/KnownHosts";
import { Security } from "./settings/Security";
import { About } from "./settings/About";
import { Backup } from "./settings/Backup";
import type { ToastFn } from "./settings/types";

/** Settings, one window: six tabs (several sections in Lists and Security). */
export default function SettingsDialog(props: { state: StateView; version: string; reload: () => void; toast: ToastFn; onClose: () => void }) {
  const [tab, setTab] = useState<"providers" | "lists" | "general" | "ai" | "security" | "about">("providers");
  return (
    <Modal title="Settings" onClose={props.onClose} wide>
      <div className="settings-tabs">
        {(
          [
            ["providers", "Password managers"],
            ["lists", "Lists"],
            ["general", "General"],
            ["ai", "AI assistants"],
            ["security", "Security"],
            ["about", "About"],
          ] as const
        ).map(([k, l]) => (
          <button key={k} className={tab === k ? "active" : ""} onClick={() => setTab(k)}>
            {l}
          </button>
        ))}
      </div>
      {tab === "providers" && <Providers {...props} />}
      {tab === "lists" && (
        <>
          <Section title={props.state.contexts.length > 1 ? "Contexts and lists" : "Lists"}>
            <Contexts {...props} />
          </Section>
          <Section title="Sources">
            <SourceFiles {...props} />
          </Section>
          <Section title="Known hosts">
            <KnownHosts {...props} />
          </Section>
        </>
      )}
      {tab === "general" && <General {...props} />}
      {tab === "ai" && <AiAssistants {...props} />}
      {tab === "security" && (
        <>
          <Section title="Master password">
            <Security {...props} />
          </Section>
          <Section title="Backup">
            <Backup {...props} />
          </Section>
        </>
      )}
      {tab === "about" && <About version={props.version} />}
    </Modal>
  );
}

function Section(props: { title: string; children: React.ReactNode }) {
  return (
    <section className="settings-section">
      <h3>{props.title}</h3>
      {props.children}
    </section>
  );
}
