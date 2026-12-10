import { useState } from "react";
import { errorMessage } from "../../api";
import { CernuxLogo } from "../Brand";
import { BRAND } from "../../brand";

export function About(props: { version: string }) {
  return (
    <div className="settings-tab about">
      <CernuxLogo width={240} className="about-logo" />
      <h3>
        {BRAND.name} {props.version}
      </h3>
      <p className="small">
        <b>{BRAND.tagline}</b> An open-source SSH client that matches your hosts with entries in the password managers you already use.
      </p>
      <p className="small muted">
        The name joins Cernunnos, the antlered Celtic figure, and Unix; the logo's antlers are your host sources and password managers.
      </p>
      <p className="small">Local-first: no telemetry, no online account, no cloud.</p>
      <p className="small muted">
        Passwords stay in your password managers; {BRAND.name} stores entry references and only the passwords you save in it, encrypted.
      </p>
      <p className="small">
        Copyright (C) 2026 The Cernux authors. {BRAND.name} is free software: you can redistribute it and/or modify it under the terms of the GNU
        General Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any
        later version. It comes with <b>absolutely no warranty</b>. Source code: github.com/cernux/cernux
      </p>
      <Licences />
    </div>
  );
}

/** Licences and notices of the third-party code and fonts shipped with the app (bundled files). */
function Licences() {
  const [text, setText] = useState<string | null>(null);
  const [err, setErr] = useState("");
  const show = async (file: string) => {
    try {
      const r = await fetch(`licenses/${file}`);
      if (!r.ok) throw new Error(`HTTP ${r.status}`);
      setText(await r.text());
      setErr("");
    } catch (e) {
      setErr(`Could not open the licence file (${errorMessage(e)}).`);
    }
  };
  return (
    <>
      <div className="actions">
        <button onClick={() => show("GPL-3.0.txt")}>Licence (GPL-3.0)</button>
        <button onClick={() => show("THIRD-PARTY.txt")}>Third-party licences</button>
        <button onClick={() => show("fonts.txt")}>Font licences</button>
        {text !== null && <button onClick={() => setText(null)}>Hide</button>}
      </div>
      {err && <p className="warn-text small">{err}</p>}
      {text !== null && <pre className="licences mono small">{text}</pre>}
    </>
  );
}
