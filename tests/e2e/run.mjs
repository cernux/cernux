// GUI end-to-end tests through tauri-driver (W3C WebDriver), no npm dependencies.
// Needs: tauri-driver on :4444 (with WebKitWebDriver), an X display, the app binary
// (E2E_APP) and the disposable test SSH server (tests/sshd) on 127.0.0.1:2222.
// Elements are found by role/text/selectors, never by screen coordinates.
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, truncateSync, writeFileSync } from "node:fs";
import { execFileSync, spawn } from "node:child_process";

const OUT = process.env.E2E_OUT ?? "/tmp";

const APP = process.env.E2E_APP ?? "/usr/bin/cernux";
const DRIVER = process.env.E2E_DRIVER ?? "http://127.0.0.1:4444";
const MASTER = "e2e test master passphrase";
const ELEM = "element-6066-11e4-a52e-4f735466cecf";

// Simulated Releases page for the update check (D40): https://127.0.0.1:18443/latest.json with
// the certificate made by tests/e2e/update-cert.sh; the app (CERNUX_UPDATE_URL, SSL_CERT_FILE)
// trusts only its CA. It announces `updates.version` and records every request.
const UPDATE_DIR = process.env.E2E_UPDATE_DIR;
const updates = { version: "0.0.1", requests: [] };
if (UPDATE_DIR) {
  const https = await import("node:https");
  const srv = https.createServer({ cert: readFileSync(`${UPDATE_DIR}/cert.pem`), key: readFileSync(`${UPDATE_DIR}/key.pem`) }, (req, res) => {
    updates.requests.push({ url: req.url, headers: { ...req.headers } });
    if (req.url !== "/latest.json") {
      res.writeHead(404);
      return res.end();
    }
    res.writeHead(200, { "content-type": "application/json" });
    res.end(
      JSON.stringify({
        version: updates.version,
        notes: "Better things.\n* the first one",
        pub_date: "2026-12-01T10:00:00Z",
        platforms: { "linux-x86_64": { url: "https://127.0.0.1:18443/never.AppImage", signature: "unused: this copy cannot install" } },
      }),
    );
  });
  await new Promise((r) => srv.listen(18443, "127.0.0.1", r));
  srv.unref();
}

async function wd(method, path, body) {
  if (process.env.E2E_TRACE) console.log("  >", method, path.replace(/\/session\/[^/]+/, ""), body ? JSON.stringify(body).slice(0, 120) : "");
  const r = await fetch(DRIVER + path, {
    method,
    headers: { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(`${method} ${path}: ${JSON.stringify(j.value ?? j).slice(0, 400)}`);
  return j.value;
}

let sid;
const s = (p) => `/session/${sid}${p}`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitFor(fn, what, timeout = 20000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    try {
      const v = await fn();
      if (v) return v;
    } catch (e) {
      last = e;
    }
    await sleep(250);
  }
  throw new Error(`timeout waiting for ${what}${last ? `: ${last.message}` : ""}`);
}

const js = (script, ...args) => wd("POST", s("/execute/sync"), { script, args });
const find = async (css) => (await wd("POST", s("/elements"), { using: "css selector", value: css })).map((e) => e[ELEM]);
const click = (id) => wd("POST", s(`/element/${id}/click`), {});
const type = (id, text) => wd("POST", s(`/element/${id}/value`), { text });
// textContent through script: WebKit's getText depends on computed visibility.
const text = (id) => js("return arguments[0].textContent", { [ELEM]: id });

/** First visible element matching css whose text contains `t`. */
async function byText(css, t) {
  for (const id of await find(css)) {
    if ((await text(id).catch(() => "")).includes(t)) return id;
  }
  return null;
}
const clickText = async (css, t) => click(await waitFor(() => byText(css, t), `"${t}"`));
/** Input that follows a label with this text (inside .field). */
const inputByLabel = (label) =>
  waitFor(
    () =>
      js(
        `for (const l of document.querySelectorAll("label, .field")) { if (l.textContent.trim().startsWith(arguments[0])) { const i = l.querySelector("input, select, textarea"); if (i) return i; } } return null;`,
        label,
      ),
    `field ${label}`,
  ).then((e) => e[ELEM]);
const keys = (value) =>
  wd("POST", s("/actions"), {
    actions: [{ type: "key", id: "kb", actions: [...value].flatMap((c) => [{ type: "keyDown", value: c }, { type: "keyUp", value: c }]) }],
  });
const chord = (mods, key) =>
  wd("POST", s("/actions"), {
    actions: [
      {
        type: "key",
        id: "kb",
        actions: [...mods.map((m) => ({ type: "keyDown", value: m })), { type: "keyDown", value: key }, { type: "keyUp", value: key }, ...mods.reverse().map((m) => ({ type: "keyUp", value: m }))],
      },
    ],
  });
const CTRL = "", SHIFT = "", ENTER = "", ESC = "";
// The lines on screen of every terminal, whatever draws them (WebGL or the DOM renderer).
const termText = () =>
  js(`return [...document.querySelectorAll(".term-host")].map(h => h.cernuxLines ? h.cernuxLines().join("\\n") : [...h.querySelectorAll(".xterm-rows")].map(r => r.textContent).join("\\n")).join("\\n")`);
/** The lines on screen in the terminal shown now (not the hidden tabs'). */
const activeTermText = () =>
  js(`const h = [...document.querySelectorAll(".term-host")].find(h => h.style.display !== "none"); return h && h.cernuxLines ? h.cernuxLines().join("\\n") : "";`);

/** Synthetic pointer drag (the app uses pointer events for tabs): from element center to (x, y). */
const pointerDrag = (el, toX, toY) =>
  js(
    `const el = arguments[0], tx = arguments[1], ty = arguments[2];
     const r = el.getBoundingClientRect(), x0 = r.x + r.width / 2, y0 = r.y + r.height / 2;
     const ev = (type, x, y, target) => (target || window).dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 7, isPrimary: true, button: 0, buttons: type === "pointerup" ? 0 : 1, clientX: x, clientY: y }));
     ev("pointerdown", x0, y0, el);
     for (let i = 1; i <= 6; i++) ev("pointermove", x0 + ((tx - x0) * i) / 6, y0 + ((ty - y0) * i) / 6, el);
     ev("pointerup", tx, ty, el);`,
    el,
    toX,
    toY,
  );
// Dialog windows (Settings, Import, editors) are separate windows: switch to them by title.
let mainHandle;
const handles = () => wd("GET", s("/window/handles"));
const toMain = () => wd("POST", s("/window"), { handle: mainHandle });
/** Run fn inside the dialog window whose title starts with `title`, then come back to main. */
async function inDialog(title, fn) {
  await waitFor(async () => {
    for (const h of await handles()) {
      if (h === mainHandle) continue;
      await wd("POST", s("/window"), { handle: h });
      if (String(await wd("GET", s("/title")).catch(() => "")).startsWith(title)) return true;
    }
    await toMain();
    return false;
  }, `window "${title}"`);
  try {
    return await fn();
  } finally {
    await toMain().catch(() => {});
  }
}
const windowTitles = async () => {
  const out = [];
  for (const h of await handles()) {
    await wd("POST", s("/window"), { handle: h });
    out.push(await wd("GET", s("/title")).catch(() => ""));
  }
  await toMain();
  return out;
};
/** Wait until no window title starts with `title`. */
const windowGone = (title) => waitFor(async () => !(await windowTitles()).some((t) => String(t).startsWith(title)), `"${title}" closed`);
const openSettings = async (tab) => {
  await click((await find('.side-actions button[aria-label="Settings"]'))[0]);
  return tab;
};
const DLG = ".window-page";
/** Quit (as the tray's Quit or the OS would), start again and unlock. */
async function restartApp() {
  await wd("DELETE", `/session/${sid}`);
  sid = null;
  await sleep(1500);
  sid = (await wd("POST", "/session", { capabilities: { alwaysMatch: { "tauri:options": { application: APP } } } })).sessionId;
  mainHandle = await wd("GET", s("/window"));
  const pw = await waitFor(async () => (await find('input[type="password"]'))[0], "lock screen after restart");
  await type(pw, MASTER + ENTER);
  await waitFor(() => find(".sidebar").then((x) => x[0]), "main window after restart");
}
/** Replace a text field's content and press Enter (the field keeps the focus: no blur). */
async function setField(el, text) {
  await js("arguments[0].focus(); arguments[0].select();", el);
  await type(el[ELEM], text + ENTER);
}
/** SFTP window for test-srv (context menu > SFTP, password). */
async function openSftp() {
  const n = (await handles()).length;
  await js(
    `const h=[...document.querySelectorAll(".sidebar .host")].find(x=>x.textContent.includes("test-srv")); const r=h.getBoundingClientRect(); h.dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:r.x+10,clientY:r.y+10}));`,
  );
  await clickText(".context-menu button", "SFTP");
  const pw = await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt for SFTP");
  await type(pw, "alice-pass-123" + ENTER);
  await waitFor(async () => (await handles()).length === n + 1, "SFTP window");
}
const sftpPath = (side) => js(`return document.querySelector('.sftp-pane[data-side="${side}"] .sftp-path')?.value`);
const closeSelf = () => js(`window.__TAURI_INTERNALS__.invoke("window_close_self"); return true;`).catch(() => true);
/** Esc closes a dialog window (possibly before WebDriver finishes the key action). If the window
 * stays open, report whether the key reached the page at all, then retry with the focus moved. */
const escClose = async () => {
  const open = () => wd("GET", s("/title")).then(() => true, () => false);
  for (let i = 0; i < 3; i++) {
    await js(`window.__keys = []; if (!window.__rec) { window.__rec = 1; window.addEventListener("keydown", (e) => window.__keys.push(e.key + "@" + (document.activeElement?.tagName ?? "-")), true); }`).catch(() => {});
    try {
      await keys(ESC);
    } catch (e) {
      if (/no such window/.test(e.message)) return;
      throw e;
    }
    await sleep(400);
    if (!(await open())) return;
    console.log(`     (Esc attempt ${i + 1}: window still open; keys seen by the page: ${JSON.stringify(await js("return window.__keys").catch(() => "?"))})`);
    await js("document.activeElement && document.activeElement.blur && document.activeElement.blur()").catch(() => {});
  }
  throw new Error("Esc did not close the dialog window");
};
const tabSids = () => js(`return [...document.querySelectorAll(".tabs .tab")].map(t => t.dataset.sid)`);

const results = [];
// E2E_ONLY=<regex>: run only the matching steps (plus the setup steps they rely on).
const ONLY = process.env.E2E_ONLY ? new RegExp(process.env.E2E_ONLY, "i") : null;
const SETUP = /^(create the vault|add a manual connection|connect: confirm)/;
async function step(name, fn) {
  if (ONLY && !ONLY.test(name) && !SETUP.test(name)) return;
  const t0 = Date.now();
  try {
    await fn();
    results.push(["ok", name]);
    console.log(`ok   ${name} (${Date.now() - t0} ms)`);
  } catch (e) {
    results.push(["FAIL", name]);
    console.log(`FAIL ${name}: ${e.message}`);
    // Diagnostics: screenshot + visible dialog/toast texts (test data only).
    try {
      console.log("     visible:", await js(`return [...document.querySelectorAll(".modal, .toast, .error, .sidebar .host")].map(e => e.textContent).join(" | ").slice(0, 600)`));
      execFileSync("import", ["-window", "root", `${OUT}/e2e-failure.png`]);
      console.log(`     screenshot: ${OUT}/e2e-failure.png`);
    } catch (d) {
      console.log("     (diagnostics failed: " + d.message + ")");
    }
    throw e;
  }
}

try {
  const sess = await wd("POST", "/session", { capabilities: { alwaysMatch: { "tauri:options": { application: APP } } } });
  sid = sess.sessionId;
  mainHandle = await wd("GET", s("/window"));

  await step("create the vault (first start)", async () => {
    const pw = await waitFor(async () => ((await find('input[type="password"]')).length >= 2 ? await find('input[type="password"]') : null), "setup form");
    // Cernux identity (D35): logo above the form, in the active theme's colours.
    assert.equal(await wd("GET", s("/title")), "Cernux");
    assert.ok((await find('.lockscreen svg[aria-label^="Cernux"]')).length === 1, "logo on the setup screen");
    assert.ok(await byText(".lockscreen h1", "Create your Cernux master password"), "setup title");
    const v = await js(`const c = getComputedStyle(document.documentElement); return [c.getPropertyValue("--logo-hosts").trim(), c.getPropertyValue("--accent").trim()]`);
    assert.match(v[0], /^#[0-9a-f]{6}$/);
    assert.equal(v[0], v[1].toLowerCase(), "hosts antler = the theme's accent");
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/brand-setup.png`]);
    await type(pw[0], MASTER);
    await type(pw[1], MASTER + ENTER);
    await waitFor(() => find(".sidebar").then((x) => x[0]), "main window");
    // No terminal yet: the mark, the name and the tagline fill the empty area.
    assert.ok(await waitFor(() => byText(".empty-brand", "Where hosts meet credentials."), "empty area"));
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/brand-empty.png`]);
  });

  await step("add a manual connection (in its own window)", async () => {
    await click((await find('.side-actions button[aria-label="Add"]'))[0]);
    await inDialog("New manual connection", async () => {
    await type(await inputByLabel("Name"), "test-srv");
    await type(await inputByLabel("Host / IP"), "127.0.0.1");
    const port = await inputByLabel("Port");
    await wd("POST", s(`/element/${port}/clear`), {});
    await type(port, "2222");
    await type(await inputByLabel("Username"), "alice");
    const auth = await inputByLabel("Authentication");
    // React tracks the value through the native setter.
    await js(
      `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], "ask_password"); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
      { [ELEM]: auth },
    );
    await clickText(`${DLG} button`, "Save");
    });
    await windowGone("New manual connection");
    await waitFor(() => byText(".sidebar .host", "test-srv"), "connection in the sidebar");
  });

  await step("connect: confirm server key, password, shell works", async () => {
    await clickText(".sidebar .host", "test-srv");
    await clickText(".modal button", "Trust and continue");
    const pw = await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt");
    await type(pw, "alice-pass-123" + ENTER);
    await waitFor(async () => (await termText()).includes("alice@"), "shell prompt");
    // The typed password worked: Cernux offers to save it (D34); not for this one.
    await clickText(".modal button", "Never for this connection");
    await waitFor(async () => (await find(".modal")).length === 0, "save offer closed");
    await click((await find(".xterm-helper-textarea"))[0]).catch(() => {});
    await keys("echo E2E-$((40+2))" + ENTER);
    await waitFor(async () => (await termText()).includes("E2E-42"), "command output");
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/terminal.png`]);
  });

  await step("terminal fills its frame (no border, no uncovered strip)", async () => {
    const geo = await js(
      `const h=[...document.querySelectorAll(".term-host")].find(x=>x.style.display!=="none"); const a=h.getBoundingClientRect(); const x=h.querySelector(".xterm").getBoundingClientRect(); const bg=getComputedStyle(h).backgroundColor; const vp=getComputedStyle(h.querySelector(".xterm-viewport")).backgroundColor; return {a:[a.x,a.y,a.width,a.height], x:[x.x,x.y,x.width,x.height], bg, vp}`,
    );
    assert.deepEqual(geo.x, geo.a, `xterm element covers the terminal area: ${JSON.stringify(geo)}`);
    assert.ok(geo.vp === "rgba(0, 0, 0, 0)" || geo.vp === "transparent", `viewport is transparent: ${geo.vp}`);
  });

  if (process.env.E2E_REPLICATE) {
    await step("replicate: repeated clicks on the same host", async () => {
      const prompts = async () => (await find('.modal input[type="password"]')).length;
      const tabsN = async () => (await find(".tabs .tab")).length;
      // A) Five connections in a row (click, password, terminal), timed.
      const t0 = await tabsN();
      const times = [];
      for (let i = 1; i <= 5; i++) {
        const a = Date.now();
        await clickText(".sidebar .host", "test-srv");
        await type(await waitFor(async () => (await find('.modal input[type="password"]'))[0], "prompt"), "alice-pass-123" + ENTER);
        await waitFor(async () => (await tabsN()) === t0 + i, `tab ${i}`, 30000);
        times.push(Date.now() - a);
      }
      console.log(`     A) 5 connections in a row: ${times.map((t) => t + " ms").join(", ")}`);
      // B) Connect as root (sudo runs after the terminal opens), then click again at once.
      await js(`const h=[...document.querySelectorAll(".sidebar .host")].find(x=>x.textContent.includes("test-srv")); const r=h.getBoundingClientRect(); h.dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:r.x+10,clientY:r.y+10}));`);
      await clickText(".context-menu button", "root");
      await type(await waitFor(async () => (await find('.modal input[type="password"]'))[0], "prompt"), "alice-pass-123" + ENTER);
      await waitFor(async () => (await tabsN()) === t0 + 6, "root tab opened");
      const opened = Date.now();
      let free = null;
      while (Date.now() - opened < 70000) {
        await clickText(".sidebar .host", "test-srv");
        await sleep(400);
        if ((await prompts()) > 0) { free = Date.now() - opened; break; }
        await sleep(600);
      }
      console.log(`     B) after the root tab opened, clicks on the same host were ignored for ${free === null ? "> 70 s" : Math.round(free / 100) / 10 + " s"}`);
      const term = await termText();
      console.log(`     B) sudo state in the terminal: ${/root@|# $/m.test(term) ? "root prompt" : "no root prompt yet"}`);
      if ((await prompts()) > 0) await keys(ESC);
    });
  }

  await step("terminal scrollbar: thin, visible, scrolls with the wheel and by dragging", async () => {
    await click((await js(`return [...document.querySelectorAll(".term-host")].find(x=>x.style.display!=="none").querySelector(".xterm-screen")`))[ELEM]);
    await keys("seq -f 'line %g' 1 400" + ENTER);
    await waitFor(async () => (await termText()).includes("line 400"), "scrollback");
    await sleep(300);
    const probe = () =>
      js(`const h=[...document.querySelectorAll(".term-host")].find(x=>x.style.display!=="none");
        const sb=h.querySelector(".xterm-scrollable-element > .scrollbar.vertical"), sl=sb && sb.querySelector(".slider");
        const r=(e)=>{ if(!e) return null; const b=e.getBoundingClientRect(); return [Math.round(b.x),Math.round(b.y),Math.round(b.width),Math.round(b.height)]; };
        return { host: r(h), bar: r(sb), slider: r(sl), cls: sb && sb.className, opacity: sb && getComputedStyle(sb).opacity, sliderBg: sl && getComputedStyle(sl).backgroundColor, barBg: sb && getComputedStyle(sb).backgroundColor, first: h.cernuxLines ? h.cernuxLines()[0] : h.querySelector(".xterm-rows > div")?.textContent, renderer: h.dataset.renderer };`);
    const p0 = await probe();
    console.log("     scrollbar:", JSON.stringify(p0));
    // Mouse wheel up over the terminal.
    await js(`const h=[...document.querySelectorAll(".term-host")].find(x=>x.style.display!=="none"); const t=h.querySelector(".xterm-scrollable-element"); const b=t.getBoundingClientRect();
      for (let i=0;i<5;i++) t.dispatchEvent(new WheelEvent("wheel",{bubbles:true,cancelable:true,deltaY:-300,deltaMode:0,clientX:b.x+100,clientY:b.y+100}));`);
    await sleep(400);
    const p1 = await probe();
    console.log("     after wheel:", JSON.stringify({ first: p1.first, slider: p1.slider, cls: p1.cls }));
    // Drag the slider down to the bottom.
    await js(`const h=[...document.querySelectorAll(".term-host")].find(x=>x.style.display!=="none"); const sl=h.querySelector(".scrollbar.vertical .slider"); const b=sl.getBoundingClientRect(); const x=b.x+b.width/2, y=b.y+b.height/2;
      const ev=(t,yy,target)=> (target||sl).dispatchEvent(new PointerEvent(t,{bubbles:true,cancelable:true,pointerId:21,isPrimary:true,button:0,buttons:t==="pointerup"?0:1,clientX:x,clientY:yy,pointerType:"mouse"}));
      ev("pointerdown",y); ev("pointermove",y+150, window); ev("pointermove",y+2000, window); ev("pointerup",y+2000, window);`);
    await sleep(400);
    const p2 = await probe();
    console.log("     after slider drag:", JSON.stringify({ first: p2.first, slider: p2.slider }));
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/scrollbar.png`]);
    assert.ok(p1.first !== p0.first, "the wheel scrolled the terminal");
    assert.ok(p2.first !== p1.first, "dragging the slider scrolled the terminal");
    assert.ok(p0.bar && p0.bar[2] >= 6 && p0.bar[2] <= 8, `scrollbar 6-8 px wide: ${JSON.stringify(p0.bar)}`);
    assert.ok(p0.barBg !== "rgba(0, 0, 0, 0)", `scrollbar track visible: ${p0.barBg}`);
    // Still visible once the mouse is away and nothing scrolls.
    await sleep(1500);
    const p3 = await probe();
    assert.equal(p3.opacity, "1", `scrollbar stays visible: ${JSON.stringify(p3)}`);
    // The rest of the app uses the same thin scrollbars.
    const sbw = await js(`const d=document.createElement("div"); d.style.cssText="width:100px;height:100px;overflow:scroll;position:absolute;top:-500px"; document.body.appendChild(d); const w=d.offsetWidth-d.clientWidth; d.remove(); return w`);
    assert.ok(sbw === 8, `app scrollbars 8 px: ${sbw}`);
  });

  await step("OSC 52: a copy requested by the server asks first", async () => {
    await click((await find(".xterm-helper-textarea"))[0]).catch(() => {});
    await keys(`printf '\\033]52;c;%s\\a' "$(printf e2e-osc52 | base64)"` + ENTER);
    await waitFor(() => byText(".osc-ask", "copy"), "permission bar");
    assert.ok(await byText(".osc-preview", "e2e-osc52"), "the bar shows what would be copied");
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/osc52-bar.png`]);
    await clickText(".osc-ask button", "Copy");
    await waitFor(async () => (await find(".osc-ask")).length === 0, "bar closed");
    await waitFor(() => byText(".term-note", "Copied 9 characters"), "the notice that something was copied");
    const clip = await wd("POST", s("/execute/async"), {
      script: `const done = arguments[arguments.length - 1]; window.__TAURI_INTERNALS__.invoke("plugin:clipboard-manager|read_text").then(done, (e) => done("ERR " + e));`,
      args: [],
    });
    assert.equal(clip, "e2e-osc52");
  });

  await step("pasting cannot run hidden commands (escape sequences are removed)", async () => {
    // Clipboard text that would end the bracketed paste early and run the rest as typed.
    const evil = "echo SAFE\u001b[201~echo PWNED-$((40+2))\r";
    await wd("POST", s("/execute/async"), {
      script: `const done = arguments[arguments.length - 1]; window.__TAURI_INTERNALS__.invoke("plugin:clipboard-manager|write_text", { text: arguments[0] }).then(() => done(true), (e) => done("ERR " + e));`,
      args: [evil],
    });
    await click((await find(".xterm-helper-textarea"))[0]).catch(() => {});
    await chord([CTRL, SHIFT], "v");
    await sleep(1500);
    const out = await termText();
    await chord([CTRL], "c");
    assert.ok(out.includes("echo SAFE"), "the text was not pasted: nothing was tested");
    assert.ok(!out.includes("PWNED-42"), "the hidden command was executed");
  });

  await step("tabs: connection dot, no 'new window' button, root badge after Connect as root", async () => {
    assert.ok((await find(".tabs .tab.active .dot.connected")).length === 1, "green dot on the connected tab");
    assert.equal((await find('.tabs .tab button[title="Open in a new window"]')).length, 0, "no new-window button");
    const h = await js(`return document.querySelector(".tabs").getBoundingClientRect().height`);
    assert.ok(h <= 30, `tab bar height ${h}`);
    const n = (await find(".tabs .tab")).length;
    await js(`const h=[...document.querySelectorAll(".sidebar .host")].find(x=>x.textContent.includes("test-srv")); const r=h.getBoundingClientRect(); h.dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:r.x+10,clientY:r.y+10}));`);
    await clickText(".context-menu button", "root");
    await type(await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt"), "alice-pass-123" + ENTER);
    await waitFor(async () => (await find(".tabs .tab")).length === n + 1, "root tab");
    await waitFor(async () => (await find(".tabs .tab.active .tab-root")).length === 1, "root badge", 15000);
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/tabs-root.png`]);
    await click((await find('.tabs .tab.active button[title^="Disconnect and close"]'))[0]);
    await waitFor(async () => (await find(".tabs .tab")).length === n, "root tab closed");
  });

  await step("Recent section lists the connection", async () => {
    await waitFor(() => byText(".sidebar .group", "Recent"), "Recent group");
  });

  await step("search: user@host:port + Enter connects; ↓ Enter from the search; tab menu: Become root; Enter connects a dropped tab again, below its old output; a lost connection connects again by itself", async () => {
    const n = (await find(".tabs .tab")).length;
    const login = async (how) => {
      const pw = await waitFor(async () => (await find('.modal input[type="password"]'))[0], `password prompt (${how})`);
      await type(pw, "alice-pass-123" + ENTER);
      // Logged in: the dialog is gone and the tab is there (the other terminal already shows "alice@").
      await waitFor(async () => (await find(".modal")).length === 0 && (await find(".tabs .tab")).length === n + 1, `connected (${how})`);
      await waitFor(async () => (await termText()).includes("alice@"), `shell (${how})`);
    };
    const closeActive = async (how) => {
      await click((await find('.tabs .tab.active button[title^="Disconnect and close"]'))[0]);
      await waitFor(async () => (await find(".tabs .tab")).length === n, `tab closed (${how})`);
    };
    const search = { [ELEM]: (await find(".sidebar .search"))[0] };
    await setField(search, "alice@127.0.0.1:2222");
    await login("quick connect");
    await waitFor(async () => (await find(".tabs .tab")).length === n + 1, "tab opened by quick connect");
    assert.equal(await js(`return document.querySelector(".sidebar .search").value`), "", "search cleared");
    // The server ends the session: Enter in the ended terminal connects again, in the same tab.
    const sid = await js(`return document.querySelector(".tabs .tab.active")?.dataset.sid`);
    await click((await find(".xterm-helper-textarea"))[0]).catch(() => {});
    await keys("exit" + ENTER);
    await waitFor(async () => (await termText()).includes("Press Enter to connect again"), "ended terminal offers to connect again");
    await keys(ENTER);
    await login("connect again");
    await waitFor(async () => (await js(`return document.querySelector(".tabs .tab.active")?.dataset.sid`)) !== sid, "new session");
    assert.equal((await find(".tabs .tab")).length, n + 1, "in the same tab");
    // The new terminal goes on below the old one's output (D50).
    await waitFor(async () => (await activeTermText()).includes("[Connection closed (exit status 0).]"), "old output kept above the new session");
    // The connection is lost under the shell (its process on the server killed, as when the
    // server goes down): the tab says so, tries every 30 s and connects again by itself, in the
    // same tab, below the old output (the typed password is asked again: it is never kept).
    const sid2 = await js(`return document.querySelector(".tabs .tab.active")?.dataset.sid`);
    await keys("echo drop-$((6*7))" + ENTER);
    await waitFor(async () => (await activeTermText()).includes("\ndrop-42"), "output before the drop");
    await keys("kill -9 $PPID" + ENTER);
    await waitFor(async () => (await activeTermText()).includes("[Trying to connect every 30 s.]"), "says it tries again");
    assert.ok((await activeTermText()).includes("[Connection lost.] Press Enter to connect again."), "says the connection was lost");
    await waitFor(async () => (await find('.modal input[type="password"]')).length > 0, "connects again by itself", 45000);
    await login("after a lost connection");
    await waitFor(async () => (await js(`return document.querySelector(".tabs .tab.active")?.dataset.sid`)) !== sid2, "new session after the lost one");
    assert.equal((await find(".tabs .tab")).length, n + 1, "still the same tab");
    const after = await activeTermText();
    assert.ok(after.includes("drop-42") && after.includes("[Connection lost.]"), after);
    // Tab menu (right click): Become root, the host's way. The password typed at login is not
    // kept: sudo's prompt is left to the user (the bar says so), who types it in the terminal.
    await js(`const t=document.querySelector(".tabs .tab.active"); const r=t.getBoundingClientRect(); t.dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:r.left+10,clientY:r.top+10}));`);
    await clickText(".context-menu button", "Become root");
    await waitFor(async () => (await find(".sudo-bar")).length > 0, "sudo password bar", 20000);
    // The terminal takes the focus by itself (the menu is gone): type straight away.
    assert.ok(await js(`return !!document.activeElement?.closest(".term-host")`), "terminal focused for the sudo password");
    await keys("alice-pass-123" + ENTER);
    await waitFor(async () => (await find(".tabs .tab.active .tab-root")).length === 1, "root badge after Become root", 20000);
    await closeActive("become root");
    // A plain word filters; ↓ goes to the first row, Enter connects it.
    await js("arguments[0].focus(); arguments[0].select();", search);
    await type(search[ELEM], "test-srv");
    await keys("\uE015");
    assert.ok(await js(`return document.activeElement?.classList.contains("host") && document.activeElement.textContent.includes("test-srv")`), "row focused");
    // Its menu from the keyboard (Shift+F10): the first item has the focus, ↓ moves, Esc closes
    // it and gives the focus back to the row.
    const press = (key, shift = false) => js(`document.activeElement.dispatchEvent(new KeyboardEvent("keydown",{key:${JSON.stringify(key)},shiftKey:${shift},bubbles:true,cancelable:true}))`);
    await press("F10", true);
    await waitFor(() => js(`return document.activeElement === document.querySelector(".context-menu button:not(:disabled)")`), "first menu item focused");
    await press("ArrowDown");
    assert.ok(await js(`return document.activeElement === document.querySelectorAll(".context-menu button:not(:disabled)")[1]`), "↓ moves to the next item");
    await press("Escape");
    await waitFor(async () => (await find(".context-menu")).length === 0, "menu closed by Esc");
    assert.ok(await js(`return document.activeElement?.classList.contains("host") && document.activeElement.textContent.includes("test-srv")`), "focus back on the row");
    await keys(ENTER);
    await login("keyboard");
    await closeActive("keyboard");
    // Esc in the search clears it (sent to the field itself; WebDriver sometimes drops a key).
    const searchValue = () => js(`return document.querySelector(".sidebar .search").value`);
    for (let i = 0; i < 3 && (await searchValue()) !== ""; i++) {
      await type(search[ELEM], "\uE00C");
      await waitFor(async () => (await searchValue()) === "", "search cleared by Esc", 2000).catch(() => {});
    }
    assert.equal(await searchValue(), "", "search cleared by Esc");
  });

  await step("Ctrl+Shift+F searches the terminal (match found and highlighted; the clipboard is left alone)", async () => {
    const clipboard = (cmd, args) =>
      wd("POST", s("/execute/async"), {
        script: `const done = arguments[arguments.length - 1]; window.__TAURI_INTERNALS__.invoke(arguments[0], arguments[1]).then((v) => done(v ?? true), (e) => done("ERR " + e));`,
        args: [cmd, args ?? {}],
      });
    await clipboard("plugin:clipboard-manager|write_text", { text: "e2e-clipboard-before-search" });
    await click((await find(".xterm-helper-textarea"))[0]).catch(() => {});
    await chord([CTRL, SHIFT], "f");
    const input = await waitFor(async () => (await find(".term-search input"))[0], "search bar");
    await type(input, "E2E-42");
    // "E2E-42" was printed by the first connection step: found, selected, "n of m" shown (the
    // highlights are xterm.js decorations: without allowProposedApi, finding a match threw).
    const state = await waitFor(
      () =>
        js(`const b = document.querySelector(".term-search"); if (!b) return null;
          const count = b.querySelector(".term-search-count")?.textContent ?? "";
          return b.dataset.found === "true" && /^\\d+ of \\d+$/.test(count) && !b.querySelector("input").classList.contains("not-found") ? { count } : null;`),
      "search match",
      5000,
    );
    console.log("     search:", state.count);
    await sleep(500);
    assert.equal(await clipboard("plugin:clipboard-manager|read_text"), "e2e-clipboard-before-search", "searching must not copy the match");
    await keys(ESC);
    await waitFor(async () => (await find(".term-search")).length === 0, "search bar closed");
  });

  await step("second tab of the same host is numbered; Ctrl+PageUp/PageDown switch tabs", async () => {
    await clickText(".sidebar .host", "test-srv");
    const pw = await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt");
    await type(pw, "alice-pass-123" + ENTER);
    await waitFor(async () => (await find(".tabs .tab")).length === 2, "two tabs");
    const labels = await js(`return [...document.querySelectorAll(".tabs .tab")].map(t => t.textContent)`);
    assert.ok(labels.some((l) => l.includes("(2)")), `numbered tabs: ${labels}`);
    const activeIdx = () => js(`return [...document.querySelectorAll(".tabs .tab")].findIndex(t => t.classList.contains("active"))`);
    assert.equal(await activeIdx(), 1);
    await chord([CTRL], "\uE00E"); // PageUp
    await waitFor(async () => (await activeIdx()) === 0, "previous tab");
    await chord([CTRL], "\uE00F"); // PageDown
    await waitFor(async () => (await activeIdx()) === 1, "next tab");
  });

  await step("drag a tab along the tab bar to reorder", async () => {
    const before = await tabSids();
    const tabs = await find(".tabs .tab");
    const first = await js("const r=arguments[0].getBoundingClientRect(); return [r.x + 4, r.y + r.height / 2]", { [ELEM]: tabs[0] });
    await pointerDrag({ [ELEM]: tabs[1] }, first[0], first[1]);
    await waitFor(async () => (await tabSids())[0] === before[1], `reordered from ${before}`);
    const labels = await js(`return [...document.querySelectorAll(".tabs .tab")].map(t => t.textContent)`);
    assert.ok(labels[0].includes("(2)"), `the moved tab keeps its number: ${labels}`);
  });

  await step("drag a tab away from the tab bar opens it in a new window, which connects again by itself after a lost connection; re-attach brings it back", async () => {
    const n = (await find(".tabs .tab")).length;
    const main = await wd("GET", s("/window"));
    const tab = (await find(".tabs .tab"))[0];
    const h = await js("return window.innerHeight");
    await pointerDrag({ [ELEM]: tab }, 300, h - 60);
    await waitFor(async () => (await find(".tabs .tab")).length === n - 1, "tab left the main window");
    const hsAll = await waitFor(async () => {
      const hs = await wd("GET", s("/window/handles"));
      return hs.length > 1 ? hs : null;
    }, "detached window", 10000);
    const detachedHandle = hsAll.find((x) => x !== main);
    await wd("POST", s("/window"), { handle: detachedHandle });
    await waitFor(async () => (await termText()).includes("alice@"), "terminal in the detached window");
    // SFTP button of the detached window: an SFTP window on the same connection (no login).
    const before = (await handles()).length;
    await click((await waitFor(async () => (await find('.reattach[aria-label="SFTP"]'))[0], "SFTP button")));
    await waitFor(async () => (await handles()).length === before + 1, "SFTP window from the detached window");
    await inDialog("SFTP", async () => {
      await waitFor(async () => (await sftpPath("remote"))?.length > 0, "SFTP listing");
      await closeSelf();
    });
    await windowGone("SFTP");
    await wd("POST", s("/window"), { handle: detachedHandle });
    // A terminal in its own window whose connection is lost (D50): it says so, tries every 30 s
    // and connects again by itself in the same window, below its old output (the connecting,
    // and a typed password if one is asked, happen in the main window).
    await click((await find(".xterm-helper-textarea"))[0]).catch(() => {});
    await keys("echo win-$((6*7))" + ENTER);
    await waitFor(async () => (await termText()).includes("\nwin-42"), "output in the window before the drop");
    await keys("kill -9 $PPID" + ENTER);
    await waitFor(async () => (await termText()).includes("[Trying to connect every 30 s.]"), "the window says it tries again");
    assert.ok((await termText()).includes("[Connection lost.] Press Enter to connect again."), "the window says the connection was lost");
    const windows = (await handles()).length;
    let typed = false;
    await waitFor(
      async () => {
        await wd("POST", s("/window"), { handle: main });
        const pw = typed ? null : (await find('.modal input[type="password"]'))[0];
        if (pw) {
          await type(pw, "alice-pass-123" + ENTER);
          typed = true;
        }
        await wd("POST", s("/window"), { handle: detachedHandle });
        return /win-42[^]*\[Connection lost\.\]\s*\n[^]*alice@/.test(await termText());
      },
      "the window connects again by itself",
      60000,
    );
    await click((await find(".xterm-helper-textarea"))[0]).catch(() => {});
    await keys("echo after-$((6*7))" + ENTER);
    await waitFor(async () => (await termText()).includes("\nafter-42"), "the new session in the same window");
    assert.equal((await handles()).length, windows, "no other window opened");
    await wd("POST", s("/window"), { handle: main });
    assert.equal((await find(".tabs .tab")).length, n - 1, "no tab added in the main window");
    await wd("POST", s("/window"), { handle: detachedHandle });
    // Re-attach: the handle where the title bar cannot be used (Wayland/macOS), else the same
    // command the title-bar drop uses.
    const handle = (await find('.reattach[aria-label="Re-attach"]'))[0];
    if (handle) await click(handle);
    else {
      console.log("     (title-bar drag supported here: no re-attach handle; re-attaching through the command)");
      await js(`window.__TAURI_INTERNALS__.invoke("window_reattach"); return true;`).catch(() => true);
    }
    await wd("POST", s("/window"), { handle: main });
    await waitFor(async () => (await find(".tabs .tab")).length === n, "tab back in the main window");
  });

  // Optional measurements (E2E_PERF=1): memory (PSS of the app and its WebKit processes) and how
  // long windows take to open, in this test environment.
  if (process.env.E2E_PERF) {
    await step("measure memory and window opening times", async () => {
      const { readdirSync, readFileSync } = await import("node:fs");
      const pss = () => {
        let kb = 0;
        let procs = 0;
        for (const pid of readdirSync("/proc").filter((x) => /^\d+$/.test(x))) {
          try {
            const comm = readFileSync(`/proc/${pid}/comm`, "utf8").trim();
            if (!/cernux|WebKit/.test(comm)) continue;
            const m = readFileSync(`/proc/${pid}/smaps_rollup`, "utf8").match(/^Pss:\s+(\d+)/m);
            if (m) (kb += Number(m[1])), procs++;
          } catch {
            /* process gone */
          }
        }
        return `${Math.round(kb / 1024)} MiB in ${procs} processes`;
      };
      const tabsN = (await find(".tabs .tab")).length;
      await sleep(1000);
      console.log(`     main window + ${tabsN} tabs: ${pss()}`);
      const n = (await handles()).length;
      let t0 = Date.now();
      await openSettings();
      await waitFor(async () => (await handles()).length === n + 1, "settings window");
      await inDialog("Settings", () => waitFor(async () => (await find(".window-page")).length === 1, "settings content", 10000));
      console.log(`     Settings window open and rendered: ${Date.now() - t0} ms`);
      await sleep(1000);
      console.log(`     with the Settings window: ${pss()}`);
      await inDialog("Settings", escClose);
      await windowGone("Settings");
      t0 = Date.now();
      await click((await find('.side-actions button[aria-label="Separate windows"]'))[0]);
      await waitFor(async () => (await handles()).length === n + tabsN, "terminal windows");
      console.log(`     separate windows mode, ${tabsN} terminal windows created: ${Date.now() - t0} ms`);
      await sleep(1500);
      console.log(`     separate windows mode (${tabsN} terminal windows): ${pss()}`);
      await click((await find('.side-actions button[aria-label="Separate windows"]'))[0]);
      await waitFor(async () => (await find(".tabs .tab")).length === tabsN, "back as tabs");
      await waitFor(async () => (await handles()).length === n, "windows closed");
      await sleep(1500);
      console.log(`     back to tabs: ${pss()}`);

      // Dragging a tab out of the tab bar with 3000 hosts in the sidebar: time per frame.
      await click((await find('.side-actions button[aria-label="Import"]'))[0]);
      await inDialog("Import hosts", async () => {
        const ips = Array.from({ length: 3000 }, (_, i) => `10.${50 + Math.floor(i / 65025)}.${Math.floor(i / 255) % 255}.${(i % 255) + 1}`).join("\n");
        const ta = await waitFor(async () => (await find(`${DLG} textarea`))[0], "paste box");
        await js(
          `Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(arguments[0], arguments[1]); arguments[0].dispatchEvent(new Event("input", { bubbles: true }));`,
          { [ELEM]: ta },
          ips,
        );
        const ctxName = await js(`for (const l of document.querySelectorAll(".field")) if (l.textContent.startsWith("New context name")) return l.querySelector("input"); return null;`);
        if (ctxName) await type(ctxName[ELEM], "Perf");
        await type(await inputByLabel("List name"), "Big list");
        await clickText(`${DLG} button.primary`, "Import");
        await waitFor(() => byText(DLG, "3000"), "import report", 60000);
        await escClose();
      });
      await waitFor(async () => (await find(".sidebar .host")).length > 3000, "3000 hosts in the sidebar", 30000);
      const frame = await wd("POST", s("/execute/async"), {
        script: `const done = arguments[arguments.length - 1];
          const tab = document.querySelector(".tabs .tab"), r = tab.getBoundingClientRect();
          const ev = (t, x, y, target) => (target || window).dispatchEvent(new PointerEvent(t, { bubbles: true, cancelable: true, pointerId: 9, isPrimary: true, button: 0, buttons: 1, clientX: x, clientY: y }));
          ev("pointerdown", r.x + 20, r.y + 10, tab);
          const raf = () => new Promise((res) => requestAnimationFrame(() => res()));
          (async () => {
            await raf();
            const t0 = performance.now();
            for (let i = 0; i < 60; i++) { ev("pointermove", 300 + i * 3, innerHeight - 80, tab); await raf(); }
            const per = (performance.now() - t0) / 60;
            ev("pointercancel", 480, innerHeight - 80, tab);
            done(Math.round(per * 10) / 10);
          })();`,
        args: [],
      });
      console.log(`     dragging a tab out, 3000 hosts in the sidebar: ${frame} ms per frame (16.7 = smooth 60 fps)`);
      // Remove the big list again.
      await openSettings();
      await inDialog("Settings", async () => {
        await clickText(`${DLG} .settings-tabs button`, "Lists");
        await click(await waitFor(async () => (await find('button[aria-label="Delete list Big list"]'))[0], "delete Big list"));
        await clickText(".modal button", "Delete");
        await waitFor(async () => (await find('button[aria-label="Delete list Big list"]')).length === 0, "Big list deleted", 30000);
        // ...and the context the import created, if any.
        await js(`const b=[...document.querySelectorAll(".provider-block")].find(x=>x.querySelector(".ctx-name")?.textContent==="Perf"); b && [...b.querySelectorAll("button")].find(x=>x.textContent.trim()==="Delete").click();`);
        await waitFor(async () => !(await js(`return [...document.querySelectorAll(".ctx-name")].some(x=>x.textContent==="Perf")`)), "Perf context deleted");
        await escClose();
      });
      await windowGone("Settings");
    });
  }

  await step("separate windows mode: tabs become windows, new terminals open in a window, back to tabs", async () => {
    const n = (await find(".tabs .tab")).length;
    // A window closed by the previous step (the re-attached terminal) may still be listed for a
    // moment: count only once the main window is alone, or the expected totals are off by one.
    await waitFor(async () => (await handles()).length === 1, "only the main window open", 10000);
    const before = (await handles()).length;
    const toggle = async () => click((await find('.side-actions button[aria-label="Separate windows"]'))[0]);
    await toggle();
    await waitFor(async () => (await handles()).length === before + n, `${n} terminal window(s)`);
    assert.equal((await find(".tabs")).length, 0, "no tab bar in the main window");
    // No remembered places yet: the list on the left (full height), the terminals side by side.
    const rects = async () => {
      const out = [];
      for (const h of await handles()) {
        await wd("POST", s("/window"), { handle: h });
        out.push({ h, main: h === mainHandle, ...(await wd("GET", s("/window/rect"))) });
      }
      await toMain();
      return out;
    };
    const noOverlap = (rs) =>
      rs.every((a, i) => rs.slice(i + 1).every((b) => a.x + a.width <= b.x + 2 || b.x + b.width <= a.x + 2 || a.y + a.height <= b.y + 2 || b.y + b.height <= a.y + 2));
    const screen = await js("return { w: screen.width, h: screen.height }");
    const arranged = await waitFor(async () => {
      const rs = await rects();
      const m = rs.find((r) => r.main);
      const terms = rs.filter((r) => !r.main && r.width > 0).slice(-n);
      const ok = m.x <= 2 && m.height >= screen.h - 40 && terms.every((t) => t.x >= m.x + m.width - 2 && t.height >= screen.h - 40) && noOverlap([m, ...terms]);
      return ok ? { m, terms } : null;
    }, "windows arranged", 10000);
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/arranged-2.png`]);
    assert.ok(arranged.terms.every((t) => t.width >= 400), `terminal widths: ${JSON.stringify(arranged.terms)}`);
    await waitFor(async () => (await js("return window.innerWidth")) < 500, "main window narrowed to the sidebar");
    // Right click near the edge of the narrow window: the menu stays inside the window.
    await js(
      `const h=[...document.querySelectorAll(".sidebar .host")].find(x=>x.textContent.includes("test-srv")); const r=h.getBoundingClientRect(); h.dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:innerWidth-15,clientY:r.y+10}));`,
    );
    const box = await waitFor(() => js(`const m=document.querySelector(".context-menu"); if(!m) return null; const r=m.getBoundingClientRect(); return {l:r.left, r:r.right, t:r.top, b:r.bottom, w:innerWidth, h:innerHeight}`), "context menu");
    assert.ok(box.l >= 0 && box.r <= box.w && box.t >= 0 && box.b <= box.h, `menu inside the window: ${JSON.stringify(box)}`);
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/narrow-menu.png`]);
    await js(`window.dispatchEvent(new MouseEvent("click"))`);
    await waitFor(async () => (await find(".context-menu")).length === 0, "menu closed");
    await clickText(".sidebar .host", "test-srv");
    const pw = await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt");
    await type(pw, "alice-pass-123" + ENTER);
    await waitFor(async () => (await handles()).length === before + n + 1, "the new terminal opened in a window");
    assert.equal((await find(".tabs")).length, 0, "still no tab bar");
    // Windows opened one after another never land on top of each other (no "Organize" needed).
    const separate = (count) =>
      waitFor(async () => {
        const rs = (await rects()).filter((r) => r.width > 0);
        return rs.length === count && noOverlap(rs) ? rs : null;
      }, `${count} windows, none on top of another`, 10000);
    await separate(before + n + 1);
    await clickText(".sidebar .host", "test-srv");
    await type(await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt"), "alice-pass-123" + ENTER);
    await waitFor(async () => (await handles()).length === before + n + 2, "fourth terminal window");
    await separate(before + n + 2);
    // "Organize windows" re-tiles everything: no window on top of another.
    await click((await find('.side-actions button[aria-label="Organize windows"]'))[0]);
    await waitFor(async () => {
      const rs = (await rects()).filter((r) => r.width > 0);
      return rs.length === before + n + 2 && noOverlap(rs) && rs.every((r) => r.x >= -2 && r.x + r.width <= screen.w + 2 && r.y + r.height <= screen.h + 2);
    }, "organized: no overlaps, all on screen", 10000);
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/arranged-3.png`]);
    await sleep(800);
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/separate-windows.png`]);
    await toggle();
    await waitFor(async () => (await find(".tabs .tab")).length === n + 2, "terminal windows back as tabs");
    await waitFor(async () => (await handles()).length === before, "terminal windows closed");
    await waitFor(async () => (await js("return window.innerWidth")) > 700, "normal size again");
  });

  await step("SFTP: type to filter the selected side; resizable columns; folders remembered", async () => {
    // The local side starts in the home folder, which is empty in CI (a fresh HOME): give it entries.
    for (const f of ["e2e-local-a.txt", "e2e-local-b.txt"]) writeFileSync(`${process.env.HOME}/${f}`, "e2e\n");
    await openSftp();
    await inDialog("SFTP", async () => {
      await waitFor(async () => (await sftpPath("remote"))?.length > 0, "remote folder listed");
      const remotePath = async () => (await find('.sftp-pane[data-side="remote"] .sftp-path'))[0];
      await setField({ [ELEM]: await remotePath() }, "/");
      await waitFor(async () => (await sftpPath("remote")) === "/", "server root listed");
      // Select the server side (click its title), then type a letter: the filter starts and
      // takes the next keys.
      await click((await find('.sftp-pane[data-side="remote"] .sftp-head b'))[0]);
      const filterValue = () => js(`return document.querySelector('.sftp-pane[data-side="remote"] .sftp-filter').value`);
      await keys("t");
      const typed = await waitFor(async () => (await filterValue()) === "t", "filter started", 2000).catch(() => false);
      if (!typed) {
        console.log("     (WebDriver key did not reach the SFTP window; sending the key event from the page)");
        await js(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "t", bubbles: true }))`);
        await waitFor(async () => (await filterValue()) === "t", "filter started (page event)");
      }
      assert.equal(await js(`return document.activeElement?.classList.contains("sftp-filter")`), true, "the filter field has the focus");
      await type((await find('.sftp-pane[data-side="remote"] .sftp-filter'))[0], "m");
      await waitFor(async () => (await filterValue()) === "tm", "filter typed");
      const names = await js(`return [...document.querySelectorAll('.sftp-pane[data-side="remote"] .sftp-list .sftp-name')].map(x=>x.textContent)`);
      assert.ok(names.length >= 1 && names.every((n) => n.toLowerCase().includes("tm")), `filtered: ${names}`);
      const localCount = await js(`return document.querySelectorAll('.sftp-pane[data-side="local"] .sftp-list .sftp-name').length`);
      assert.ok(localCount > 1, "the other side is not filtered");
      if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/sftp-filter.png`]);
      // Wildcards: "t*p" = names starting with t and ending with p.
      await js(`const i=document.querySelector('.sftp-pane[data-side="remote"] .sftp-filter'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(i, "t*p"); i.dispatchEvent(new Event("input", { bubbles: true }));`);
      await waitFor(async () => {
        const n = await js(`return [...document.querySelectorAll('.sftp-pane[data-side="remote"] .sftp-list .sftp-name')].map(x=>x.textContent)`);
        return n.length >= 1 && n.every((x) => /^t.*p$/i.test(x));
      }, "wildcard filter");
      await keys(ESC);
      await waitFor(async () => (await js(`return document.querySelector('.sftp-pane[data-side="remote"] .sftp-filter').value`)) === "", "filter cleared");
      // Column width: drag the Name|Size separator of the server side 60 px to the left.
      const handle = await js(`return document.querySelector('.sftp-pane[data-side="remote"] .sftp-col.name .sftp-resize')`);
      await js(
        `const el = arguments[0], r = el.getBoundingClientRect(), x = r.x + 3, y = r.y + 5;
         const ev = (t, dx) => el.dispatchEvent(new PointerEvent(t, { bubbles: true, cancelable: true, pointerId: 11, isPrimary: true, button: 0, buttons: 1, clientX: x + dx, clientY: y }));
         ev("pointerdown", 0); ev("pointermove", -30); ev("pointermove", -60); ev("pointerup", -60);`,
        handle,
      );
      await waitFor(async () => (await js(`return document.querySelector('.sftp-pane[data-side="remote"]').style.getPropertyValue("--c-size")`)) === "140px", "Size column wider");
      await setField({ [ELEM]: await remotePath() }, "/tmp");
      await setField({ [ELEM]: (await find('.sftp-pane[data-side="local"] .sftp-path'))[0] }, "/tmp");
      await waitFor(async () => (await sftpPath("remote")) === "/tmp" && (await sftpPath("local")) === "/tmp", "both sides in /tmp");
      await sleep(1200); // remembered shortly after a change
      await closeSelf();
    });
    await windowGone("SFTP");
    await openSftp();
    await inDialog("SFTP", async () => {
      await waitFor(async () => (await sftpPath("remote")) === "/tmp", "server folder remembered");
      assert.equal(await sftpPath("local"), "/tmp", "local folder remembered");
      assert.equal(await js(`return document.querySelector('.sftp-pane[data-side="remote"]').style.getPropertyValue("--c-size")`), "140px", "column width remembered");
      await closeSelf();
    });
    await windowGone("SFTP");
  });

  await step("SFTP keyboard: arrows, Shift+→ copies, Ctrl+↓ recent folders, transfer queue with ×", async () => {
    // Local test files (the app runs in this container): two small, three large sparse files.
    mkdirSync("/tmp/e2e-kb", { recursive: true });
    writeFileSync("/tmp/e2e-kb/a.txt", "a");
    writeFileSync("/tmp/e2e-kb/to-bin.txt", "x");
    writeFileSync("/tmp/e2e-kb/to-delete.txt", "y");
    writeFileSync("/tmp/e2e-kb/b.txt", "b");
    for (const n of ["big1.bin", "big2.bin", "big3.bin"]) {
      writeFileSync(`/tmp/e2e-kb/${n}`, "");
      truncateSync(`/tmp/e2e-kb/${n}`, 600 * 1024 * 1024);
    }
    const K = { up: "\uE013", down: "\uE015", left: "\uE012", right: "\uE014", end: "\uE010" };
    const cursorName = (side) => js(`return document.querySelector('.sftp-pane[data-side="${side}"] .sftp-row.cursor')?.dataset.name ?? null`);
    const selected = (side) => js(`return [...document.querySelectorAll('.sftp-pane[data-side="${side}"] .sftp-row.selected')].map(r => r.dataset.name)`);
    const focused = () => js(`return document.querySelector(".sftp-pane.focused")?.dataset.side`);
    const remoteNames = () => js(`return [...document.querySelectorAll('.sftp-pane[data-side="remote"] .sftp-row')].map(r => r.dataset.name).filter(Boolean)`);
    const states = () => js(`return [...document.querySelectorAll(".sftp-transfer")].map(r => r.dataset.state)`);
    const row = async (side, name) => (await js(`return document.querySelector('.sftp-pane[data-side="${side}"] .sftp-row[data-name="${name}"]')`))[ELEM];
    await openSftp();
    await inDialog("SFTP", async () => {
      await waitFor(async () => (await sftpPath("remote")) === "/tmp", "server side in /tmp");
      await setField({ [ELEM]: (await find('.sftp-pane[data-side="local"] .sftp-path'))[0] }, "/tmp/e2e-kb");
      await waitFor(async () => (await sftpPath("local")) === "/tmp/e2e-kb", "local test folder");
      await click((await find('.sftp-pane[data-side="local"] .sftp-head b'))[0]);
      // ↓ moves, Shift+↓ extends, Shift+→ copies to the server.
      await keys(K.down);
      await waitFor(async () => (await cursorName("local")) === "a.txt", "cursor on a.txt");
      await chord([SHIFT], K.down);
      await waitFor(async () => (await selected("local")).join() === "a.txt,b.txt", "two selected");
      await chord([SHIFT], K.right);
      await waitFor(async () => { const n = await remoteNames(); return n.includes("a.txt") && n.includes("b.txt"); }, "copied to the server");
      await waitFor(async () => (await states()).includes("done"), "transfer listed as done");
      // ←/→ change side.
      await keys(K.right);
      await waitFor(async () => (await focused()) === "remote", "server side selected");
      await keys(K.left);
      await waitFor(async () => (await focused()) === "local", "local side selected");
      // Ctrl+↓ (release Ctrl): the most recent folder other than the one shown.
      await chord([CTRL], K.down);
      await waitFor(async () => (await sftpPath("local")) === "/tmp", "recent folder opened");
      await chord([CTRL], K.down);
      await waitFor(async () => (await sftpPath("local")) === "/tmp/e2e-kb", "back with Ctrl+↓");
      // The mouse's back / forward buttons (3 / 4) on a side.
      const mouseNav = (b) => js(`document.querySelector('.sftp-pane[data-side="local"] .sftp-list').dispatchEvent(new MouseEvent("mouseup", { bubbles: true, cancelable: true, button: ${b} }))`);
      await mouseNav(3);
      await waitFor(async () => (await sftpPath("local")) === "/tmp", "mouse back");
      await mouseNav(4);
      await waitFor(async () => (await sftpPath("local")) === "/tmp/e2e-kb", "mouse forward");
      // × removes an entry from the recent list (which stays open).
      await click((await find('.sftp-pane[data-side="local"] .sftp-recent-btn'))[0]);
      const recentCount = () => js(`return document.querySelectorAll('.sftp-pane[data-side="local"] .sftp-recent-item').length`);
      const before = await waitFor(async () => { const c = await recentCount(); return c > 1 ? c : null; }, "recent list");
      await click((await find('.sftp-pane[data-side="local"] .sftp-recent-item:last-child .sftp-recent-x'))[0]);
      await waitFor(async () => (await recentCount()) === before - 1, "entry removed, list still open");
      await keys(ESC);
      // Three transfers: two run, the third waits.
      await click(await row("local", "big3.bin"));
      await waitFor(async () => (await cursorName("local")) === "big3.bin", "cursor on big3.bin");
      await chord([SHIFT], K.right);
      await keys(K.up);
      await chord([SHIFT], K.right);
      await keys(K.up);
      await chord([SHIFT], K.right);
      await waitFor(async () => { const st = await states(); return st.filter((x) => x === "running").length === 2 && st.includes("queued"); }, "2 running + 1 waiting", 8000);
      if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/sftp-transfers.png`]);
      // × on the waiting one removes it; × on the running ones cancels them.
      await click((await find('.sftp-transfer[data-state="queued"] button'))[0]);
      await waitFor(async () => !(await states()).includes("queued"), "waiting transfer removed");
      for (const b of await find('.sftp-transfer[data-state="running"] button')) await click(b).catch(() => {});
      await waitFor(async () => (await states()).filter((x) => x === "cancelled").length === 2, "both cancelled", 15000);
      await waitFor(async () => !(await remoteNames()).some((n) => n.startsWith("big")), "no half-copied file left on the server", 10000);
      // Delete: this computer → Trash; Shift+Delete → permanently; server → deleted (after asking).
      const localNames = () => js(`return [...document.querySelectorAll('.sftp-pane[data-side="local"] .sftp-row')].map(r => r.dataset.name).filter(Boolean)`);
      await click(await row("local", "to-bin.txt"));
      await keys("\uE017");
      // Keyboard in the confirmation: it starts on the action; → selects Cancel, ← back, Enter.
      await waitFor(async () => (await js(`return document.querySelector(".modal button.selected")?.textContent`))?.startsWith("Move to the"), "action selected");
      await keys("\uE014");
      await waitFor(async () => (await js(`return document.querySelector(".modal button.selected")?.textContent`)) === "Cancel", "→ selects Cancel");
      await keys("\uE012" + ENTER);
      await waitFor(async () => !(await localNames()).includes("to-bin.txt"), "moved to the trash");
      assert.ok(existsSync(`${process.env.XDG_DATA_HOME || `${process.env.HOME}/.local/share`}/Trash/files/to-bin.txt`), "the file is in the Trash");
      await click(await row("local", "to-delete.txt"));
      await chord([SHIFT], "\uE017");
      // Irreversible: starts on Cancel.
      await waitFor(async () => (await js(`return document.querySelector(".modal button.selected")?.textContent`)) === "Cancel", "Cancel selected first");
      await clickText(".modal button", "Delete permanently");
      await waitFor(async () => !(await localNames()).includes("to-delete.txt"), "deleted permanently");
      assert.ok(!existsSync(`${process.env.XDG_DATA_HOME || `${process.env.HOME}/.local/share`}/Trash/files/to-delete.txt`), "not in the Trash");
      await click(await row("remote", "a.txt"));
      await keys("\uE017");
      await clickText(".modal button", "Delete");
      await waitFor(async () => !(await remoteNames()).includes("a.txt"), "deleted on the server");
      // Rename in place: Ctrl+R on the server, F2 on this computer (the name before the extension
      // is selected, typing replaces it).
      const nameInput = () => js(`const i=document.querySelector(".sftp-name-input"); return i ? { v: i.value, s: i.selectionStart, e: i.selectionEnd } : null`);
      await click(await row("remote", "b.txt"));
      await chord([CTRL], "r");
      const ni = await waitFor(nameInput, "name editable in place");
      assert.deepEqual(ni, { v: "b.txt", s: 0, e: 5 }, "the whole name is selected, extension included");
      await keys("renamed.txt" + ENTER);
      await waitFor(async () => (await remoteNames()).includes("renamed.txt"), "renamed on the server");
      await click(await row("local", "b.txt"));
      await keys("\uE032");
      await waitFor(nameInput, "local name editable");
      await keys("b2.txt" + ENTER);
      await waitFor(async () => (await localNames()).includes("b2.txt"), "renamed on this computer");
      // Right click: on an item (rename / delete…), on the empty area: New folder.
      const rightClick = (el) => js(`const e=arguments[0], r=e.getBoundingClientRect(); e.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.x + 20, clientY: r.y + Math.min(10, r.height / 2) }))`, el);
      await rightClick({ [ELEM]: await row("remote", "renamed.txt") });
      const menuItems = () => js(`return [...document.querySelectorAll(".context-menu button")].map(b => b.textContent.replace(/\\s+\\(.*$/, "").trim())`);
      await waitFor(async () => { const m = await menuItems(); return m.includes("Rename") && m.includes("Delete") && m.includes("New folder") && m.includes("Open") && m.includes("Copy path"); }, "item menu");
      await keys(ESC);
      await waitFor(async () => (await find(".context-menu")).length === 0, "menu closed");
      await js(`const l=document.querySelector('.sftp-pane[data-side="remote"] .sftp-list'), r=l.getBoundingClientRect(); l.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.x + 30, clientY: r.bottom - 20 }))`);
      await waitFor(async () => { const m = await menuItems(); return m.includes("New folder") && m.includes("Copy folder path") && !m.includes("Rename"); }, "empty-area menu");
      await clickText(".context-menu button", "New folder");
      await type(await waitFor(async () => (await find(".modal input"))[0], "folder name"), "e2e-new" + ENTER);
      await waitFor(async () => (await remoteNames()).includes("e2e-new"), "folder created on the server");
      // Double-click a server file (D45): a read-only copy is made (a transfer row "Open …"), then
      // handed to xdg-open (missing or without an application in the test image: that error).
      await js(`arguments[0].dispatchEvent(new MouseEvent("dblclick", { bubbles: true }))`, { [ELEM]: await row("remote", "renamed.txt") });
      const opened = await waitFor(
        () => js(`const t=[...document.querySelectorAll(".sftp-transfer")].find(x => x.querySelector(".sftp-transfer-label")?.textContent === "Open renamed.txt"); return t && t.dataset.state !== "running" ? { state: t.dataset.state, text: t.textContent } : null`),
        "file opened",
      );
      assert.ok(opened.state === "done" || (opened.state === "failed" && /xdg-open/.test(opened.text)), JSON.stringify(opened));
      // Double-click on a folder still shows it.
      await js(`arguments[0].dispatchEvent(new MouseEvent("dblclick", { bubbles: true }))`, { [ELEM]: await row("remote", "e2e-new") });
      await waitFor(async () => (await js(`return document.querySelector('.sftp-pane[data-side="remote"] .sftp-path').value`)).endsWith("/e2e-new"), "folder shown");
      await keys("\uE003"); // Backspace: back to the parent folder
      await waitFor(async () => (await remoteNames()).includes("e2e-new"), "parent folder again");
      // Narrow window: no horizontal scroll, the sides stacked.
      await wd("POST", s("/window/rect"), { width: 660, height: 620 }).catch(() => {});
      await waitFor(async () => {
        const g = await js(`const l=document.querySelector('.sftp-pane[data-side="local"]').getBoundingClientRect(), r=document.querySelector('.sftp-pane[data-side="remote"]').getBoundingClientRect(); return { over: document.documentElement.scrollWidth - innerWidth, stacked: r.top >= l.bottom - 2, w: innerWidth }`);
        return g.w <= 700 && g.over <= 0 && g.stacked;
      }, "narrow window: stacked, no horizontal scroll");
      if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/sftp-narrow.png`]);
      await wd("POST", s("/window/rect"), { width: 1100, height: 680 }).catch(() => {});
      await closeSelf();
    });
    await windowGone("SFTP");
  });

  await step("terminal font size setting applies to open terminals", async () => {
    const size = () => js(`const t=[...document.querySelectorAll(".term-host")].find(x=>x.style.display!=="none"); return !t ? "" : t.cernuxFont ? t.cernuxFont()[0] : getComputedStyle(t.querySelector(".xterm-rows")).fontSize`);
    const before = await size();
    await openSettings();
    await inDialog("Settings", async () => {
      await clickText(`${DLG} button`, "General");
      const plus = await waitFor(
        () => js(`const f=[...document.querySelectorAll(".field")].find(x=>x.textContent.startsWith("Terminal font size")); return f ? [...f.querySelectorAll("button")].find(b=>b.textContent.trim()==="+") : null`),
        "font + button",
      );
      await click(plus[ELEM]);
      await click(plus[ELEM]);
      await escClose();
    });
    await windowGone("Settings");
    await waitFor(async () => (await size()) !== before, `font size change from ${before}`);
  });

  await step("terminal fonts: each bundled font loads and applies to open terminals", async () => {
    const fam = () =>
      js(`const t=[...document.querySelectorAll(".term-host")].find(x=>x.style.display!=="none"); return !t ? "" : (t.cernuxFont ? t.cernuxFont()[1] : getComputedStyle(t.querySelector(".xterm-rows")).fontFamily).replace(/"/g, "")`);
    // Box drawing, blocks and accents on screen, for the screenshots.
    const screen = await js(`return [...document.querySelectorAll(".term-host")].find(x=>x.style.display!=="none").querySelector(".xterm-screen")`);
    await click(screen[ELEM]);
    // (typed as octal escapes: the test server's shell is not in a UTF-8 locale)
    await keys("clear; printf '\\342\\225\\255\\342\\224\\200 a\\303\\247\\303\\243o \\342\\224\\200\\342\\225\\256 \\342\\226\\210\\342\\226\\223\\342\\226\\221 0O 1lI {}[] =>\\n\\342\\225\\260\\342\\224\\200\\342\\224\\200\\342\\224\\200\\342\\224\\200\\342\\224\\200\\342\\224\\200\\342\\224\\200\\342\\224\\200\\342\\225\\257\\n'" + ENTER);
    await waitFor(async () => (await termText()).includes("╰"), "box drawing printed");
    await openSettings();
    // Keep the terminal visible next to Settings (for the screenshots).
    await inDialog("Settings", () => wd("POST", s("/window/rect"), { x: 760, y: 420, width: 500, height: 360 }).catch(() => {}));
    for (const [id, family] of [["jetbrains", "JetBrains Mono"], ["fira", "Fira Code"], ["source", "Source Code Pro"], ["maple", "Maple Mono"], ["system", "DejaVu Sans Mono"], ["cascadia", "Cascadia Mono"]]) {
      await inDialog("Settings", async () => {
        await clickText(`${DLG} button`, "General");
        const sel = await waitFor(() => js(`return [...document.querySelectorAll(".window-page select")].find(x => [...x.options].some(o => o.value === "maple"))`), "font select");
        await js(
          `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], arguments[1]); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
          sel,
          id,
        );
        await waitFor(async () => (await js(`return document.querySelector(".font-preview")?.style.fontFamily.replace(/"/g, "")`))?.startsWith(family), "preview in the font");
      });
      await waitFor(async () => (await fam()).startsWith(family), `terminal in ${family}`);
      if (id !== "system") assert.ok(await js(`return document.fonts.check('16px "${family}"', "a─")`), `${family} loaded in the main window`);
      if (process.env.E2E_SHOTS) {
        await sleep(300);
        execFileSync("import", ["-window", "root", `${OUT}/font-${id}.png`]);
      }
    }
    await inDialog("Settings", escClose);
    await windowGone("Settings");
  });

  await step("Settings > Backup: export needs master + backup passwords", async () => {
    await openSettings();
    await inDialog("Settings", async () => {
      await clickText(`${DLG} .settings-tabs button`, "Security");
      const exportBtn = await waitFor(() => byText(`${DLG} button`, "Export"), "Export button");
      const disabled = () => js("return arguments[0].disabled", { [ELEM]: exportBtn });
      assert.equal(await disabled(), true);
      // The Backup section (the master password one comes first in this tab).
      const pws = await find(`${DLG} .settings-section:last-of-type input[type="password"]`);
      assert.equal(pws.length, 3, "backup password fields");
      await type(pws[0], MASTER);
      await type(pws[1], "backup password 123");
      await type(pws[2], "backup password 123");
      assert.equal(await disabled(), false);
      await escClose();
    });
    await windowGone("Settings");
  });

  await step("closing a tab disconnects without asking; the other tabs keep their numbers", async () => {
    const labels = () => js(`return [...document.querySelectorAll(".tabs .tab")].map(t => t.querySelector(".tab-title")?.textContent ?? "")`);
    const before = await labels();
    const n = before.length;
    // Close the "(1)" tab: the "(2)" one stays "(2)".
    const idx = before.findIndex((l) => l.endsWith("(1)"));
    assert.ok(idx >= 0 && before.some((l) => l.endsWith("(2)")), `numbered tabs: ${before}`);
    await click((await find(".tabs .tab"))[idx]);
    await click((await find('.tabs .tab.active button[title^="Disconnect and close"]'))[0]);
    await waitFor(async () => (await find(".tabs .tab")).length === n - 1, "tab closed");
    assert.equal((await find(".modal")).length, 0, "no confirmation dialog");
    const after = await labels();
    assert.ok(after.some((l) => l.endsWith("(2)")) && !after.some((l) => l.endsWith("(1)")), `numbers kept: ${after}`);
  });

  await step("Settings > Lists: Proxmox VE (simulated) with a self-signed certificate; VMs listed with their names", async () => {
    const dir = `${OUT}/pve-mock`;
    mkdirSync(dir, { recursive: true });
    execFileSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1", "-keyout", `${dir}/key.pem`, "-out", `${dir}/cert.pem`], { stdio: "ignore" });
    const mock = spawn("node", [new URL("./mock-proxmox.mjs", import.meta.url).pathname], {
      env: { ...process.env, PVE_CERT: `${dir}/cert.pem`, PVE_KEY: `${dir}/key.pem`, PVE_PORT: "18006" },
      stdio: ["ignore", "pipe", "inherit"],
    });
    await new Promise((res, rej) => {
      mock.stdout.once("data", res);
      mock.once("exit", () => rej(new Error("the simulated Proxmox did not start")));
    });
    try {
      await openSettings();
      await inDialog("Settings", async () => {
        await clickText(`${DLG} .settings-tabs button`, "Lists");
        await clickText(`${DLG} button`, "+ Proxmox VE");
        await type(await inputByLabel("Server address"), "https://127.0.0.1:18006");
        await type(await inputByLabel("Token ID"), "cernux@pve!e2e");
        await type(await inputByLabel("Token secret"), "0f0e0d0c-0b0a-0908-0706-050403020100");
        await clickText(`${DLG} button`, "Test connection");
        // Self-signed: the fingerprint is shown and must be confirmed explicitly.
        await waitFor(() => byText(`${DLG} .provider-block .mono`, ":"), "certificate fingerprint");
        if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/sources-fingerprint.png`]);
        await clickText(`${DLG} button`, "They are identical");
        await waitFor(() => byText(`${DLG} .ok-text`, "2 hosts found"), "connected after trusting the certificate");
        await clickText(`${DLG} button`, "Save");
        await waitFor(() => byText(`${DLG} .source-row`, "2 hosts"), "source listed with its hosts");
      });
      await waitFor(() => byText(".sidebar .host", "pve-web01"), "VM in the sidebar, with its name");
      assert.ok(await byText(".sidebar .host", "pve-dns01"), "container in the sidebar");
      assert.ok(await byText(".sidebar .group-head", "Proxmox VE"), "a list named after the source");
      await inDialog("Settings", escClose);
      await windowGone("Settings");
    } finally {
      mock.kill();
    }
  });

  await step("rename a context", async () => {
    await openSettings();
    await inDialog("Settings", async () => {
    await clickText(`${DLG} .settings-tabs button`, "Lists");
    await clickText(`${DLG} button`, "New context");
    const first = await waitFor(async () => (await find(".modal-backdrop:last-child input"))[0], "new context dialog");
    await type(first, "Client A" + ENTER);
    const ctxNames = () => js(`return [...document.querySelectorAll("button.ctx-name")].map(x => x.textContent)`);
    await waitFor(async () => (await ctxNames()).includes("Client A"), "context created");
    // Click the name to rename it in place (no pencil); the name is selected, typing replaces it.
    await clickText("button.ctx-name", "Client A");
    const input = await waitFor(async () => (await find(".ctx-name-input"))[0], "name field");
    await type(input, "Client E2E" + ENTER);
    await waitFor(async () => (await ctxNames()).includes("Client E2E"), "context renamed");
    assert.ok(!(await ctxNames()).includes("Client A"), "old name gone");
    await escClose();
    });
    await windowGone("Settings");
  });

  await step("rename a list by clicking its pill", async () => {
    await click((await find('.side-actions button[aria-label="Add"]'))[0]);
    await inDialog("New manual connection", async () => {
    await type(await inputByLabel("Name"), "list-srv");
    await type(await inputByLabel("Host / IP"), "127.0.0.2");
    await type(await inputByLabel("Username"), "alice");
    const list = await inputByLabel("Show in list");
    await js(
      `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], "__new"); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
      { [ELEM]: list },
    );
    await type(await inputByLabel("New list name"), "List A");
    await clickText(`${DLG} button`, "Save");
    });
    await waitFor(() => byText(".sidebar .group-head", "List A"), "new list in the sidebar");
    await openSettings();
    await inDialog("Settings", async () => {
    await clickText(`${DLG} .settings-tabs button`, "Lists");
    await clickText(".chip-name", "List A");
    // The name is selected when the editor opens: typing replaces it. (WebDriver's "clear"
    // would also blur the field, which cancels an empty name.)
    const input = await waitFor(async () => (await find(".chip-name-input"))[0], "pill editor");
    await type(input, "List B" + ENTER);
    await waitFor(() => byText(".chip-name", "List B"), "renamed pill");
    });
    // The main window refreshes by itself (the change was made in the Settings window).
    await waitFor(() => byText(".sidebar .group-head", "List B"), "renamed list in the sidebar");
    assert.ok((await windowTitles()).some((t) => String(t).startsWith("Settings")), "Settings window still open");
    await inDialog("Settings", escClose);
    await windowGone("Settings");
  });

  await step("a list's menu applies the same settings to all its hosts and connections (D44)", async () => {
    const state = () =>
      wd("POST", s("/execute/async"), {
        script: `const done = arguments[arguments.length - 1]; window.__TAURI_INTERNALS__.invoke("state_get").then(done, (e) => done("ERR " + e));`,
        args: [],
      });
    const listSrv = async () => (await state()).profiles.find((p) => p.name === "list-srv");
    assert.equal((await listSrv()).sudo.enabled, false, "not root before");
    await js(`const h=[...document.querySelectorAll(".sidebar .group-head")].find(x=>x.textContent.includes("List B")); const r=h.getBoundingClientRect(); h.dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:r.x+10,clientY:r.y+10}));`);
    await clickText(".context-menu button", "Apply to all in this list");
    await waitFor(() => byText(".modal", "All in List B"), "dialog");
    const choose = async (label, value) =>
      js(
        `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], arguments[1]); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
        { [ELEM]: await inputByLabel(label) },
        value,
      );
    const applyBtn = async () => byText(".modal button", "Apply to");
    assert.equal(await js("return arguments[0].disabled", { [ELEM]: await applyBtn() }), true, "nothing chosen yet");
    await choose("Become root after login", "on");
    await choose("How to become root", "sudo_s");
    assert.match(await text(await applyBtn()), /Apply to 1$/);
    await click(await applyBtn());
    await waitFor(() => byText(".toast", "Applied to 1 in List B"), "applied");
    assert.equal((await find(".modal")).length, 0, "dialog closed");
    const p = await listSrv();
    assert.ok(p.sudo.enabled && p.sudo.method === "sudo_s", JSON.stringify(p.sudo));
    // Only that list: test-srv (manual connections) keeps its own settings.
    assert.equal((await state()).profiles.find((x) => x.name === "test-srv").sudo.method, "sudo_i", "other connections unchanged");
  });

  await step("Settings opens once: a second click brings the same window to the front", async () => {
    const n = (await handles()).length;
    await openSettings();
    await inDialog("Settings", async () => {});
    await openSettings();
    await sleep(500);
    assert.equal((await handles()).length, n + 1, "one Settings window");
    await inDialog("Settings", escClose);
    await windowGone("Settings");
  });

  await step("Cernux brand: logo, in-app icon and the X11 window icon follow the theme (D35)", async () => {
    const logoVar = (k) => js(`return getComputedStyle(document.documentElement).getPropertyValue(arguments[0]).trim()`, k);
    // _NET_WM_ICON of the main window as 32-bit values (ARGB pixels after the sizes).
    const iconHas = (hex) => {
      try {
        const out = execFileSync("xprop", ["-name", "Cernux", "-f", "_NET_WM_ICON", "32c", " = $0+\\n", "_NET_WM_ICON"], { encoding: "utf8" });
        return out.split(/[\s,=]+/).includes(String((0xff000000 | parseInt(hex.slice(1), 16)) >>> 0));
      } catch {
        return false;
      }
    };
    const dataHome = process.env.XDG_DATA_HOME || `${process.env.HOME}/.local/share`;
    const brandFile = `${dataHome}/io.github.cernux.desktop/brand.json`;
    const themeSelect = () => js(`return [...document.querySelectorAll(".window-page select")].find(x => [...x.options].some(o => o.value === "cernux"))`);
    const pickTheme = async (id, hosts) => {
      await openSettings();
      await inDialog("Settings", async () => {
        await clickText(`${DLG} button`, "General");
        await js(
          `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], arguments[1]); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
          await waitFor(themeSelect, "theme select"),
          id,
        );
        // The icon preview in Settings changes at once (inline SVG + CSS variables).
        assert.equal((await find(".brand-preview svg")).length, 2, "icon preview");
        await waitFor(async () => (await logoVar("--logo-hosts")) === hosts, "Settings window logo colours");
        await clickText(".settings-tabs button", "About");
        assert.ok((await find('.about svg[aria-label^="Cernux"]')).length === 1, "logo in About");
        assert.ok(await byText(`${DLG} .about`, "Where hosts meet credentials."), "tagline in About");
        await escClose();
      });
      await windowGone("Settings");
    };
    await pickTheme("plum", "#c792ea");
    // The main window follows (storage event), without a restart.
    await waitFor(async () => (await logoVar("--logo-hosts")) === "#c792ea", "main window logo colours");
    assert.equal(await logoVar("--logo-credentials"), "#e0af68");
    await waitFor(() => existsSync(brandFile) && readFileSync(brandFile, "utf8").includes("#c792ea"), "palette remembered for the next start");
    await waitFor(() => iconHas("#c792ea") && iconHas("#e0af68"), "X11 window icon recoloured");
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/brand-plum.png`]);
    await pickTheme("cernux", "#97d8a7");
    await waitFor(async () => (await logoVar("--logo-hosts")) === "#97d8a7", "official palette");
    await waitFor(() => iconHas("#97d8a7") && iconHas("#dcc18d") && !iconHas("#c792ea"), "official window icon colours");
  });

  await step("a typed password can be saved in Cernux; the next connection does not ask (D34)", async () => {
    await click((await find('.side-actions button[aria-label="Add"]'))[0]);
    await inDialog("New manual connection", async () => {
      await type(await inputByLabel("Name"), "saved-srv");
      await type(await inputByLabel("Host / IP"), "127.0.0.1");
      const port = await inputByLabel("Port");
      await js("arguments[0].focus(); arguments[0].select();", { [ELEM]: port });
      await type(port, "2222");
      await type(await inputByLabel("Username"), "alice");
      await js(
        `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], "ask_password"); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
        { [ELEM]: await inputByLabel("Authentication") },
      );
      await clickText(`${DLG} button`, "Save");
    });
    await windowGone("New manual connection");
    await waitFor(() => byText(".sidebar .host", "saved-srv"), "saved-srv in the sidebar");
    const tabsN = async () => (await find(".tabs .tab")).length;
    const n = await tabsN();
    await clickText(".sidebar .host", "saved-srv");
    await type(await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt"), "alice-pass-123" + ENTER);
    await waitFor(() => byText(".modal", "Save the password"), "save offer");
    assert.ok(await byText(".modal label", "In Cernux"), "Cernux offered (no password manager configured)");
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/save-password.png`]);
    await clickText(".modal button", "Save");
    await waitFor(async () => (await find(".modal")).length === 0 && (await tabsN()) === n + 1, "saved, connected");
    await click((await find('.tabs .tab.active button[title^="Disconnect and close"]'))[0]);
    await waitFor(async () => (await tabsN()) === n, "tab closed");
    // Again: connects without asking.
    await clickText(".sidebar .host", "saved-srv");
    let asked = false;
    await waitFor(async () => {
      if ((await find('.modal input[type="password"]')).length) asked = true;
      return (await tabsN()) === n + 1;
    }, "connected with the saved password");
    assert.ok(!asked, "no password asked");
    await click((await find('.tabs .tab.active button[title^="Disconnect and close"]'))[0]);
    await waitFor(async () => (await tabsN()) === n, "closed");
  });

  await step("removing asks for confirmation (in-app dialog) and Cancel keeps it", async () => {
    await js(
      `const h=[...document.querySelectorAll(".sidebar .host")].find(x=>x.textContent.includes("test-srv")); const r=h.getBoundingClientRect(); h.dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:r.x+10,clientY:r.y+10}));`,
    );
    await clickText(".context-menu button", "Remove");
    await waitFor(() => byText(".modal", "Remove connection test-srv?"), "confirmation dialog");
    await clickText(".modal button", "Cancel");
    await sleep(500);
    assert.ok(await byText(".sidebar .host", "test-srv"), "connection still there");
  });

  await step("lock and unlock (the open tabs come back, one of them active)", async () => {
    const before = (await find(".tabs .tab")).length;
    await click((await find('.side-actions button[aria-label="Lock"]'))[0]);
    const pw = await waitFor(async () => (await find('input[type="password"]'))[0], "lock screen");
    await type(pw, MASTER + ENTER);
    await waitFor(() => byText(".sidebar .host", "test-srv"), "main window again");
    await waitFor(async () => (await find(".tabs .tab")).length === before, `the ${before} tabs again`);
    if (before) assert.equal((await find(".tabs .tab.active")).length, 1, "one tab active");
  });
  // Optional visual review: every Settings tab in every theme (E2E_SHOTS=1).
  if (process.env.E2E_SHOTS) {
    await step("screenshots of the Settings tabs in each theme", async () => {
      // X display capture (WebKitWebDriver's screenshot command crashes under Xvfb).
      const shot = async (name) => execFileSync("import", ["-window", "root", `${OUT}/${name}.png`]);
      const themeSelect = () => js(`return [...document.querySelectorAll(".window-page select")].find(x => [...x.options].some(o => o.value === "taupe"))`);
      await openSettings();
      const themes = await inDialog("Settings", async () => {
        await clickText(`${DLG} button`, "General");
        const list = await js("return [...arguments[0].options].map(o => o.value)", await waitFor(themeSelect, "theme select"));
        await escClose();
        return list;
      });
      await windowGone("Settings");
      assert.ok(themes.length >= 11, `themes: ${themes}`);
      for (const theme of themes) {
        await openSettings();
        await inDialog("Settings", async () => {
        await clickText(`${DLG} button`, "General");
        const sel = await waitFor(themeSelect, "theme select");
        await js(
          `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], arguments[1]); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
          sel,
          theme,
        );
        await sleep(300);
        for (const tab of ["Password managers", "Lists", "General", "AI assistants", "Security", "About"]) {
          await clickText(".settings-tabs button", tab);
          await sleep(250);
          await shot(`theme-${theme}-${tab.split(" ")[0].toLowerCase()}`);
        }
        await escClose();
        });
        await windowGone("Settings");
        await sleep(200);
        await shot(`theme-${theme}-main`);
      }
    });
  }
  await step("collapsed sidebar groups and the separate windows mode survive an app restart", async () => {
    const manualHosts = () =>
      js(`const g=[...document.querySelectorAll(".sidebar .group")].find(x=>x.querySelector(".group-head")?.textContent.includes("Manual connections")); return g ? g.querySelectorAll(".host").length : -1`);
    assert.ok((await manualHosts()) > 0, "manual connections listed");
    await clickText(".sidebar .group-head", "Manual connections");
    await waitFor(async () => (await manualHosts()) === 0, "group collapsed");
    // The separate windows mode is remembered too.
    await click((await find('.side-actions button[aria-label="Separate windows"]'))[0]);
    await waitFor(async () => (await js("return window.innerWidth")) < 500, "separate windows mode on");
    await sleep(300);
    await restartApp();
    await waitFor(() => byText(".sidebar .group-head", "Manual connections"), "main window after restart");
    await sleep(500);
    assert.equal(await manualHosts(), 0, "Manual connections still collapsed after restart");
    const mode = await find('.side-actions button[aria-label="Separate windows"][aria-pressed="true"]');
    assert.equal(mode.length, 1, "separate windows mode still on after restart");
    await waitFor(async () => (await js("return window.innerWidth")) < 500, "main window narrowed after restart");
    // No terminal window yet: the narrow main window alone, then a connection prompt in it.
    await sleep(300);
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/separate-windows-sidebar.png`]);
    const n = (await handles()).length;
    await clickText(".sidebar .host", "test-srv");
    const pw2 = await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt in the narrow window");
    if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/separate-windows-prompt.png`]);
    await type(pw2, "alice-pass-123" + ENTER);
    await waitFor(async () => (await handles()).length === n + 1, "terminal window");
    await click(mode[0]);
    await waitFor(async () => (await find(".tabs .tab")).length === 1, "back as a tab");
    await waitFor(async () => (await js("return window.innerWidth")) > 700, "back to normal size");
    await clickText(".sidebar .group-head", "Manual connections");
    await waitFor(async () => (await manualHosts()) > 0, "group expanded again");
  });

  await step("after a restart: window positions (per layout) and SFTP folders are remembered", async () => {
    const rect = () => wd("GET", s("/window/rect"));
    const near = (a, b) => Math.abs(a - b) <= 3;
    let canMove = true;
    await wd("POST", s("/window/rect"), { x: 60, y: 40, width: 1000, height: 700 }).catch((e) => {
      canMove = false;
      console.log(`     (WebDriver cannot move windows here: positions not checked: ${e.message.slice(0, 80)})`);
    });
    if (canMove) {
      await waitFor(async () => { const r = await rect(); return near(r.x, 60) && near(r.width, 1000); }, "main window moved");
      // The narrow layout has its own place.
      await click((await find('.side-actions button[aria-label="Separate windows"]'))[0]);
      await waitFor(async () => (await js("return window.innerWidth")) < 500, "narrow layout");
      await wd("POST", s("/window/rect"), { x: 700, y: 50, width: 300, height: 650 });
      await waitFor(async () => near((await rect()).x, 700), "narrow window moved");
      await click((await find('.side-actions button[aria-label="Separate windows"]'))[0]);
      await waitFor(async () => { const r = await rect(); return near(r.x, 60) && near(r.width, 1000); }, "normal layout back in its place");
      await openSettings();
      await inDialog("Settings", async () => {
        await wd("POST", s("/window/rect"), { x: 150, y: 120, width: 760, height: 560 });
        await waitFor(async () => near((await rect()).x, 150), "settings moved");
      });
      await sleep(2500); // written every 2 s
    }
    await restartApp();
    if (canMove) {
      const r = await rect();
      assert.ok(near(r.x, 60) && near(r.y, 40) && near(r.width, 1000) && near(r.height, 700), `main window where it was: ${JSON.stringify(r)}`);
      await click((await find('.side-actions button[aria-label="Separate windows"]'))[0]);
      await waitFor(async () => near((await rect()).x, 700), "narrow layout where it was");
      assert.ok(near((await rect()).width, 300), "narrow layout width remembered");
      await click((await find('.side-actions button[aria-label="Separate windows"]'))[0]);
      await waitFor(async () => near((await rect()).x, 60), "normal layout again");
      await openSettings();
      await inDialog("Settings", async () => {
        const sr = await waitFor(async () => { const x = await rect(); return near(x.x, 150) ? x : null; }, "settings where it was");
        assert.ok(near(sr.width, 760) && near(sr.height, 560), `settings size: ${JSON.stringify(sr)}`);
        await escClose();
      });
    }
    await openSftp();
    await inDialog("SFTP", async () => {
      await waitFor(async () => (await sftpPath("remote")) === "/tmp", "server folder remembered after restart");
      await closeSelf();
    });
  });

  if (UPDATE_DIR)
    await step("updates: the daily check sends nothing about the user; card, notes, Later, Check now", async () => {
      // The automatic check ran some seconds after unlocking: only the URL and the plugin's name.
      await waitFor(() => updates.requests.length > 0, "automatic update check", 60000);
      for (const r of updates.requests) {
        assert.equal(r.url, "/latest.json");
        assert.match(r.headers["user-agent"] ?? "", /^tauri-plugin-updater\/\d/);
        const extra = Object.keys(r.headers).filter((h) => !["host", "user-agent", "accept", "accept-encoding", "connection"].includes(h));
        assert.deepEqual(extra, [], `unexpected request headers: ${JSON.stringify(r.headers)}`);
      }
      assert.equal((await find(".update-card")).length, 0, "no card: the announced version is older");
      updates.version = "9.9.9";
      await openSettings();
      await inDialog("Settings", async () => {
        await clickText(`${DLG} button`, "General");
        await clickText(`${DLG} button`, "Check now");
        await waitFor(() => byText(`${DLG} span`, "Cernux 9.9.9 is available"), "check result");
      });
      const card = await waitFor(async () => (await find(".update-card"))[0], "update card in the main window");
      assert.match(await text(card), /Cernux 9\.9\.9 is available/);
      // This test binary was not installed from a package: it can only point to the download.
      assert.ok(await byText(".update-card button", "Copy download link"), "download link instead of install");
      await clickText(".update-card button", "What's new");
      const notes = await waitFor(() => byText(".modal .update-notes", "Better things."), "release notes");
      assert.match(await text(notes), /\* the first one/);
      assert.ok(await byText(".modal p", "published on 2026-12-01"), "publication day");
      await clickText(".modal button", "Close");
      await clickText(".update-card button", "Later");
      await waitFor(async () => (await find(".update-card")).length === 0, "card hidden");
      updates.version = "0.0.1";
      await inDialog("Settings", async () => {
        await clickText(`${DLG} button`, "Check now");
        await waitFor(() => byText(`${DLG} span`, "You have the latest version"), "up to date");
        await escClose();
      });
      await windowGone("Settings");
    });

  await step("AI assistants (D43): registered in Settings, settings per host, consent and approval bars, wrong key refused", async () => {
    // 1. Settings > AI assistants: register one assistant (Cernux then listens), read its key from the setup.
    let key;
    await openSettings();
    await inDialog("Settings", async () => {
      await clickText(`${DLG} .settings-tabs button`, "AI assistants");
      await waitFor(() => byText(`${DLG} .hint`, "Off: nothing listens"), "off by default");
      await js(
        `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], "other"); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
        (await waitFor(() => js(`return document.querySelector('select[aria-label="Which assistant"]')`), "kind")),
      );
      await type((await find(`${DLG} input[aria-label="Its name in Cernux"]`))[0], "E2E Agent");
      await clickText(`${DLG} button`, "Add");
      await waitFor(() => byText(`${DLG} .hint`, "Listening"), "listening once one is registered");
      const env = await waitFor(() => byText(`${DLG} .ai-snippet`, "CERNUX_AI_KEY"), "setup with the key");
      key = JSON.parse(await text(env)).mcpServers.cernux.env.CERNUX_AI_KEY;
      assert.match(key, /^[0-9a-f]{64}$/);
      assert.ok(await byText(`${DLG} .ai-clients`, "E2E Agent"), "listed");
      if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/ai-settings.png`]);
      await escClose();
    });
    await windowGone("Settings");

    // 2. test-srv's settings for this assistant: not decided yet (asked), may read and type in my
    // tab; the option to open its terminal as root is there.
    await js(`const h=[...document.querySelectorAll(".sidebar .host")].find(x=>x.textContent.includes("test-srv")); const r=h.getBoundingClientRect(); h.dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:r.x+10,clientY:r.y+10}));`);
    await clickText(".context-menu button", "Edit");
    await inDialog("Edit test-srv", async () => {
      const setSel = async (label, v) =>
        js(
          `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], arguments[1]); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
          await waitFor(() => js(`return document.querySelector('select[aria-label="' + arguments[0] + '"]')`, label), label),
          v,
        );
      await setSel("E2E Agent's access to my tab", "read_write");
      assert.ok(await js(`return !!document.querySelector('input[type=checkbox][aria-label$="terminal opens as root"]')`), "root option");
      await clickText(`${DLG} button`, "Save");
    });
    await windowGone("Edit test-srv");

    // 3. A session, and an MCP client on the real bridge (`cernux mcp`, key in the environment).
    const tabsN = async () => (await find(".tabs .tab")).length;
    const n = await tabsN();
    await clickText(".sidebar .host", "test-srv");
    await type(await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt"), "alice-pass-123" + ENTER);
    await waitFor(async () => (await tabsN()) === n + 1 && (await termText()).includes("alice@"), "test-srv connected");
    const userSid = await js(`return document.querySelector(".tabs .tab.active").dataset.sid`);
    const short = userSid.slice(0, 8);
    /** My tab, clicked on its title (the tab's buttons sit beside it). */
    const toMyTab = async () => {
      await click((await js(`return document.querySelector('.tabs .tab[data-sid="' + arguments[0] + '"] .tab-title')`, userSid))[ELEM]);
      await waitFor(async () => (await js(`return document.querySelector(".tabs .tab.active").dataset.sid`)) === userSid, "my tab active");
    };
    const mcp = (k) => {
      const p = spawn(APP, ["mcp"], { env: { ...process.env, CERNUX_AI_KEY: k }, stdio: ["pipe", "pipe", "pipe"] });
      const pending = new Map();
      let buf = "", next = 1, err = "";
      p.stderr.on("data", (d) => (err += d));
      p.stdout.on("data", (d) => {
        buf += d;
        for (let i; (i = buf.indexOf("\n")) >= 0; ) {
          const line = buf.slice(0, i);
          buf = buf.slice(i + 1);
          if (!line.trim()) continue;
          const m = JSON.parse(line);
          pending.get(m.id)?.(m);
          pending.delete(m.id);
        }
      });
      const request = (method, params) =>
        new Promise((res, rej) => {
          const id = next++;
          const t = setTimeout(() => rej(new Error(`no answer to ${method} (bridge stderr: ${err.slice(-300)})`)), 60000);
          pending.set(id, (m) => (clearTimeout(t), res(m)));
          p.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
        });
      const call = async (name, args = {}) => {
        const r = await request("tools/call", { name, arguments: args });
        assert.ok(r.result, JSON.stringify(r));
        return { text: r.result.content.map((c) => c.text).join("\n"), error: !!r.result.isError };
      };
      return { p, request, call, notify: (method) => p.stdin.write(JSON.stringify({ jsonrpc: "2.0", method }) + "\n") };
    };
    const ai = mcp(key);
    try {
      const init = await ai.request("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "e2e-client", version: "1.0" } });
      assert.equal(init.result.protocolVersion, "2025-06-18");
      ai.notify("notifications/initialized");
      assert.equal((await ai.request("tools/list", {})).result.tools.length, 11);
      let r = await ai.call("list_sessions");
      assert.ok(!r.error && r.text.includes(short) && r.text.includes("not authorized yet"), r.text);

      // 4. First command: the consent bar in the user's tab, with the registered name and the
      // host's settings preselected (the answer is saved in them).
      const run = ai.call("run_command", { session: short, command: "echo AI-$((20+3))", reason: "e2e check" });
      const bar = await waitFor(() => byText(".ai-bar", "asks to use"), "consent bar");
      const t = await text(bar);
      assert.ok(t.includes("E2E Agent") && t.includes("(e2e-client 1.0)") && t.includes("alice@"), t);
      assert.ok(await js(`return !document.activeElement || !document.activeElement.closest(".ai-bar")`), "the bar never takes the focus");
      assert.ok(await js(`return [...document.querySelectorAll(".ai-bar button[aria-pressed=true]")].map((b) => b.textContent).join("|")`).then((x) => x.includes("I approve each one") && x.includes("Read and type")), "host settings preselected");
      if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/ai-consent.png`]);
      await sleep(400);
      await clickText(".ai-bar button", "Allow");
      await waitFor(async () => !(await byText(".ai-bar", "asks to use")), "consent bar closed");

      // 5. Its own tab opens next to mine, not activated; the approval waits there: a notice in
      // my tab shows it; Run after reading the command.
      await waitFor(() => js(`return [...document.querySelectorAll(".tabs .tab")].some((t) => t.textContent.includes("test-srv · E2E Agent"))`), "assistant's tab");
      assert.equal(await js(`return document.querySelector(".tabs .tab.active").dataset.sid`), userSid, "my tab stays active");
      await clickText(".ai-notice button", "Show it");
      const ap = await waitFor(() => byText(".ai-bar.approval", "wants to run in its own tab"), "approval bar");
      assert.equal(await text((await find(".ai-bar.approval .ai-cmd"))[0]), "echo AI-$((20+3))");
      assert.ok((await text(ap)).includes("e2e check"), "its reason shown");
      if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/ai-approval.png`]);
      await sleep(400);
      await clickText(".ai-bar.approval button", "Run");
      r = await run;
      assert.ok(!r.error && r.text.includes("exit status 0") && r.text.includes("AI-23"), r.text);
      await waitFor(async () => (await termText()).includes("AI-23"), "output in the assistant's tab");
      assert.ok(await js(`return !!document.querySelector(".tabs .tab .tab-ai")`), "badge on the tabs");

      // 6. Typing in my tab: always approved, marked in the history.
      await toMyTab();
      const typed = ai.call("run_in_user_tab", { session: short, command: "echo USER-TAB-$((1+1))", reason: "e2e" });
      await waitFor(() => byText(".ai-bar.approval", "type in THIS tab"), "approval for my tab");
      await sleep(400);
      await clickText(".ai-bar.approval button", "Run");
      r = await typed;
      assert.ok(!r.error, r.text);
      await waitFor(async () => (await termText()).includes(": e2e-agent; echo USER-TAB-$((1+1))") && (await termText()).includes("USER-TAB-2"), "typed with the mark");

      // 7. Refused: Cancel.
      const refused = ai.call("run_command", { session: short, command: "touch /tmp/e2e-never", reason: "e2e" });
      await clickText(".ai-notice button", "Show it");
      await waitFor(() => byText(".ai-bar.approval", "touch /tmp/e2e-never"), "second approval");
      await sleep(400);
      await clickText(".ai-bar.approval button", "Cancel");
      r = await refused;
      assert.ok(r.error && r.text.includes("did not approve"), r.text);

      // 7b. Nothing hidden in the bar: invisible characters refused; a long command shows its line
      // count and Run waits until its end has been in view; letters outside ASCII highlighted.
      r = await ai.call("run_command", { session: short, command: "cd /tmp\u{E0020}\nls", reason: "e2e" });
      assert.ok(r.error && r.text.includes("invisible"), r.text);
      const long = ai.call("run_command", { session: short, command: "echo Olá\n" + "true\n".repeat(60) + "echo HIDDEN-PART", reason: "e2e" });
      await toMyTab();
      await clickText(".ai-notice button", "Show it");
      await waitFor(() => byText(".ai-bar.approval .ai-head", "(62 lines)"), "line count");
      assert.equal(await js(`return document.querySelector(".ai-bar.approval .ai-cmd mark.ai-nonascii")?.textContent`), "á", "non-ASCII highlighted");
      await sleep(400);
      const runBtn = async () => (await js(`return [...document.querySelectorAll(".ai-bar.approval button")].find((b) => b.textContent === "Run")`))[ELEM];
      assert.equal(await js(`return arguments[0].disabled`, { [ELEM]: await runBtn() }), true, "Run disabled before the end was seen");
      await js(`const p = document.querySelector(".ai-bar.approval .ai-cmd"); p.scrollTop = p.scrollHeight; p.dispatchEvent(new Event("scroll"));`);
      await waitFor(async () => (await js(`return arguments[0].disabled`, { [ELEM]: await runBtn() })) === false, "Run enabled once the end was seen");
      await clickText(".ai-bar.approval button", "Cancel");
      r = await long;
      assert.ok(r.error && r.text.includes("did not approve"), r.text);

      // 7c. Root: become_root is always approved (cancelled here).
      await toMyTab();
      const root = ai.call("become_root", { session: short, reason: "e2e root" });
      await clickText(".ai-notice button", "Show it");
      await waitFor(() => byText(".ai-bar.approval", "to become root with"), "become root bar");
      assert.ok(await byText(".ai-bar.approval code", "sudo -i"), "the command Cernux types");
      if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/ai-root.png`]);
      await sleep(400);
      await clickText(".ai-bar.approval button", "Cancel");
      r = await root;
      assert.ok(r.error && r.text.includes("did not approve"), r.text);

      // 7d. Another conversation of the same assistant: test-srv is decided now, so it is not
      // asked again. It lists the saved servers and opens a connection, as if I had clicked it.
      const ai2 = mcp(key);
      try {
        await ai2.request("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "e2e-client", version: "2.0" } });
        ai2.notify("notifications/initialized");
        r = await ai2.call("request_access", { session: short });
        assert.ok(!r.error && r.text.includes("Authorized"), r.text);
        assert.ok(!(await byText(".ai-bar", "asks to use")), "not asked again");
        r = await ai2.call("list_hosts");
        const line = r.text.split("\n").find((l) => l.includes('"test-srv"') && l.includes("open: session") && l.includes(short));
        assert.ok(line && line.includes("approved by the user"), r.text);
        const opened = ai2.call("open_connection", { host: line.match(/^- (\S+): "/)[1], reason: "e2e open" });
        await type(await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt"), "alice-pass-123" + ENTER);
        r = await opened;
        assert.ok(!r.error && /Connected: session [0-9a-f]{8}/.test(r.text), r.text);
        await waitFor(async () => (await tabsN()) === n + 3 && (await termText()).includes("alice@"), "its tab, active");
        await click((await find('.tabs .tab.active button[title^="Disconnect and close"]'))[0]);
        await waitFor(async () => (await tabsN()) === n + 2, "closed");
        // A server still "Ask me" for it: listed without account or address, and I am asked
        // before it connects (Cancel: nothing opened).
        const askLine = (await ai2.call("list_hosts")).text.split("\n").find((l) => l.includes("asked before you connect"));
        // saved-srv (D34 step) is still "Ask me" for it: then the check must run.
        assert.ok(askLine || !(await byText(".sidebar .host", "saved-srv")), "saved-srv listed as Ask me");
        if (askLine) {
          console.log(`     ("Ask me" server checked: ${askLine.slice(0, 60)}...)`);
          assert.ok(!/@|127\.0\.0\.1/.test(askLine), askLine);
          const asked = ai2.call("open_connection", { host: askLine.match(/^- (\S+): "/)[1], reason: "e2e ask" });
          await waitFor(() => byText(".modal", "wants to connect"), "asked before the assistant connects");
          await clickText(".modal button", "Cancel");
          r = await asked;
          assert.ok(r.error && r.text.includes("not opened"), r.text);
          assert.equal(await tabsN(), n + 2, "no tab opened");
        }
      } finally {
        ai2.p.stdin.end();
      }

      // 8. Revoke from my tab: asked again next time.
      await toMyTab();
      await click((await waitFor(async () => (await find(".tabs .tab.active .ai-revoke"))[0], "Revoke button")));
      r = await ai.call("list_sessions");
      assert.ok(r.text.includes("not authorized yet"), r.text);

      // 9. Another key: refused.
      const intruder = mcp("ab".repeat(32));
      try {
        r = await intruder.call("list_sessions");
        assert.ok(r.error && r.text.includes("not registered"), r.text);
      } finally {
        intruder.p.stdin.end();
      }

      // 10. Closing my tab closes the assistant's terminal and its tab.
      await toMyTab();
      await click((await find('.tabs .tab.active button[title^="Disconnect and close"]'))[0]);
      await waitFor(async () => (await tabsN()) === n, "both tabs closed");

      // 11. Separate windows mode: the assistant's terminal opens as a window behind mine; closing
      // my window (as the window's close button does) closes the assistant's window too.
      const toggle = async () => click((await find('.side-actions button[aria-label="Separate windows"]'))[0]);
      await waitFor(async () => (await handles()).length === 1, "only the main window open", 10000);
      await toggle();
      await waitFor(async () => (await handles()).length === 1 + n, `${n} terminal window(s)`);
      const known = await handles();
      // The main window is still being narrowed and moved: a click that missed is repeated (a
      // second click on a connection already starting is ignored by the app).
      let pw = null;
      for (let i = 0; i < 3 && !pw; i++) {
        await clickText(".sidebar .host", "test-srv");
        pw = await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt", 4000).catch(() => null);
      }
      assert.ok(pw, "password prompt");
      await type(pw, "alice-pass-123" + ENTER);
      const mine = await waitFor(async () => (await handles()).find((h) => !known.includes(h)), "my terminal window");
      const inMine = async (fn) => {
        await wd("POST", s("/window"), { handle: mine });
        try {
          return await fn();
        } finally {
          await toMain();
        }
      };
      const sid2 = await inMine(() => waitFor(() => js(`return window.__TAURI_INTERNALS__.invoke("window_session")`), "my window's session"));
      await inMine(() => waitFor(async () => (await termText()).includes("alice@"), "shell in my window"));
      const free = ai.call("run_command", { session: sid2.slice(0, 8), command: "echo WIN-$((5+5))", reason: "e2e windows" });
      // test-srv is decided for this assistant (step 4): not asked; the approval waits in the
      // assistant's window, opened behind mine.
      const theirs = await waitFor(async () => (await handles()).find((h) => !known.includes(h) && h !== mine), "the assistant's window");
      await wd("POST", s("/window"), { handle: theirs });
      try {
        await waitFor(() => byText(".ai-bar.approval", "WIN-"), "approval in the assistant's window");
        await sleep(400);
        await clickText(".ai-bar.approval button", "Run");
      } finally {
        await toMain();
      }
      r = await free;
      assert.ok(!r.error && r.text.includes("WIN-10"), r.text);
      await waitFor(async () => (await handles()).length === known.length + 2, "the assistant's window");
      // The window closes while the script runs: its result may never come back.
      await inMine(() => js(`const i = window.__TAURI_INTERNALS__.invoke; i("session_close", { sessionId: arguments[0] }).then(() => i("window_close_self")); return true`, sid2)).catch(() => {});
      await waitFor(async () => (await handles()).length === known.length, "my window and the assistant's closed");
      await toggle();
      await waitFor(async () => (await handles()).length === 1, "back to tabs");
      await waitFor(async () => (await tabsN()) === n, "tabs as before");
      await waitFor(async () => (await js("return window.innerWidth")) > 700, "normal size again");

      // 12. Turned off, then removed in Settings: refused at once; its host settings go too.
      await openSettings();
      await inDialog("Settings", async () => {
        await clickText(`${DLG} .settings-tabs button`, "AI assistants");
        const on = await waitFor(() => js(`return [...document.querySelectorAll(".ai-clients label.check")].find((l) => l.textContent.includes("On"))?.querySelector("input")`), "On switch");
        await click(on[ELEM]);
        await waitFor(() => js(`return arguments[0].checked === false`, on), "turned off");
      });
      r = await ai.call("list_sessions");
      assert.ok(r.error, r.text);
      await inDialog("Settings", async () => {
        await clickText(`${DLG} .ai-clients button`, "Remove");
        // The confirmation is an in-app dialog of this window.
        await waitFor(() => byText(".modal", "Remove E2E Agent?"), "confirmation");
        await clickText(".modal button", "Remove");
        await waitFor(() => byText(`${DLG} p`, "None yet"), "removed");
        // None left: nothing listens.
        await waitFor(() => byText(`${DLG} .hint`, "Off: nothing listens"), "off");
        await escClose();
      });
      await windowGone("Settings");
    } finally {
      ai.p.stdin.end();
    }

  });

  // Last: from here on a password manager is configured (the D34 step expects none).
  await step("become root: sudo asks for root's password; an entry chosen from the bar is remembered and typed next time (D42)", async () => {
    // Bitwarden through a simulated bw CLI (tests/e2e/fake-bw): one entry, root of the test server.
    await openSettings();
    await inDialog("Settings", async () => {
      await clickText(`${DLG} .settings-tabs button`, "Password managers");
      await clickText(`${DLG} button`, "+ Bitwarden / Vaultwarden");
      const name = await inputByLabel("Display name");
      await js("arguments[0].focus(); arguments[0].select();", { [ELEM]: name });
      await type(name, "E2E Vault");
      await type(await inputByLabel("Server URL"), "https://vault.example.test");
      await type(await inputByLabel("Personal API key client_id"), "user.e2e-client");
      await type(await inputByLabel("client_secret"), "e2e-client-secret");
      await type(await inputByLabel("Path to the bw executable"), new URL("./fake-bw", import.meta.url).pathname);
      await clickText(`${DLG} button`, "Save");
      await waitFor(() => byText(`${DLG} .provider-block`, "E2E Vault"), "password manager listed");
      await type(await waitFor(async () => (await find(`${DLG} input[placeholder="Bitwarden master password"]`))[0], "unlock field"), "e2e bw master");
      await clickText(`${DLG} .provider-block button`, "Unlock");
      await waitFor(() => js(`return [...document.querySelectorAll(".provider-block")].some((b) => b.textContent.includes("E2E Vault") && /ready/i.test(b.textContent))`), "password manager unlocked", 30000);
      await escClose();
    });
    await windowGone("Settings");
    // gina: `Defaults rootpw`, so sudo asks for root's password, not for hers (the login password).
    await click((await find('.side-actions button[aria-label="Add"]'))[0]);
    await inDialog("New manual connection", async () => {
      await type(await inputByLabel("Name"), "rootpw-srv");
      await type(await inputByLabel("Host / IP"), "127.0.0.1");
      const port = await inputByLabel("Port");
      await js("arguments[0].focus(); arguments[0].select();", { [ELEM]: port });
      await type(port, "2222");
      await type(await inputByLabel("Username"), "gina");
      await js(
        `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], "ask_password"); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
        { [ELEM]: await inputByLabel("Authentication") },
      );
      await clickText(`${DLG} button`, "Save");
    });
    await windowGone("New manual connection");
    await waitFor(() => byText(".sidebar .host", "rootpw-srv"), "rootpw-srv in the sidebar");
    const tabsN = async () => (await find(".tabs .tab")).length;
    const n = await tabsN();
    /** "Connect as root" from the context menu; the login password typed when asked. */
    const connectAsRoot = async () => {
      await js(`const h=[...document.querySelectorAll(".sidebar .host")].find(x=>x.textContent.includes("rootpw-srv")); const r=h.getBoundingClientRect(); h.dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:r.x+10,clientY:r.y+10}));`);
      await clickText(".context-menu button", "root");
      await type(await waitFor(async () => (await find('.modal input[type="password"]'))[0], "login password prompt"), "gina-pass-123" + ENTER);
      await waitFor(async () => (await tabsN()) === n + 1, "root tab");
    };
    const bar = () => byText(".sudo-bar", "");
    await connectAsRoot();
    // The typed login password worked: the save offer (D34) comes first; not for this one.
    const offer = await waitFor(async () => (await byText(".modal button", "Never for this connection")) || (await bar()), "save offer or sudo bar");
    if (await byText(".modal button", "Never for this connection")) {
      await click(offer);
      await waitFor(async () => (await find(".modal")).length === 0, "save offer closed");
    }
    const ask = await waitFor(bar, "sudo bar", 20000);
    assert.match(await text(ask), /sudo -i asks for root's password/);
    // Above the terminal: never under the toasts (bottom right) nor over the prompt (last lines).
    const pos = await js(`const b = arguments[0].getBoundingClientRect(), p = arguments[0].offsetParent.getBoundingClientRect(); return [b.top - p.top, p.height]`, { [ELEM]: ask });
    assert.ok(pos[0] < pos[1] / 4, `sudo bar at the top of the terminal: ${JSON.stringify(pos)}`);
    assert.equal((await find(".tabs .tab.active .tab-root")).length, 0, "no root badge before the password");
    await clickText(".sudo-bar button", "Choose an entry");
    await waitFor(() => byText(".modal .small", "Prompt:"), "chooser sees the sudo prompt");
    await click(await waitFor(() => byText(".modal .pw-row", "test-srv root"), "the root entry offered"));
    await clickText(".modal button", "Send password");
    const remember = await waitFor(() => byText(".sudo-bar", "Root shell opened with"), "offer to remember the entry", 20000);
    assert.match(await text(remember), /test-srv root/);
    await waitFor(async () => (await find(".tabs .tab.active .tab-root")).length === 1, "root badge", 15000);
    await clickText(".sudo-bar button", "Use it");
    await waitFor(async () => !(await bar()), "bar closed");
    assert.ok(!(await termText()).includes("root-pass-123"), "the password is never shown");
    await click((await find('.tabs .tab.active button[title^="Disconnect and close"]'))[0]);
    await waitFor(async () => (await tabsN()) === n, "root tab closed");
    // Next time the remembered entry is typed into sudo's prompt: no bar, root at once.
    await connectAsRoot();
    let barSeen = false;
    await waitFor(async () => {
      if (await bar()) barSeen = true;
      return (await find(".tabs .tab.active .tab-root")).length === 1;
    }, "root badge with the remembered entry", 20000);
    assert.ok(!barSeen, "no bar: the remembered entry answered sudo");
    await click((await find(".xterm-helper-textarea"))[0]).catch(() => {});
    await keys('echo "WHO=$(id -un)"' + ENTER);
    await waitFor(async () => (await termText()).includes("WHO=root"), "id -un prints root");
    await click((await find('.tabs .tab.active button[title^="Disconnect and close"]'))[0]);
    await waitFor(async () => (await tabsN()) === n, "closed");
  });

  await step("an entry chosen in the editor; with its manager locked, unlocking connects with it (D48)", async () => {
    await click((await find('.side-actions button[aria-label="Add"]'))[0]);
    await inDialog("New manual connection", async () => {
      await type(await inputByLabel("Name"), "entry-srv");
      await type(await inputByLabel("Host / IP"), "127.0.0.1");
      const port = await inputByLabel("Port");
      await js("arguments[0].focus(); arguments[0].select();", { [ELEM]: port });
      await type(port, "2222");
      await js(
        `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], "provider_ref"); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
        { [ELEM]: await inputByLabel("Authentication") },
      );
      await click(await waitFor(() => byText(`${DLG} .entry-chooser .candidate`, "test-srv alice"), "entries listed", 20000));
      await clickText(`${DLG} button`, "Save");
    });
    await windowGone("New manual connection");
    await openSettings();
    await inDialog("Settings", async () => {
      await clickText(`${DLG} .settings-tabs button`, "Password managers");
      await js(`[...[...document.querySelectorAll(".provider-block")].find((b) => b.textContent.includes("E2E Vault")).querySelectorAll("button")].find((b) => b.textContent.trim() === "Lock").click()`);
      await waitFor(() => js(`return [...document.querySelectorAll(".provider-block")].some((b) => b.textContent.includes("E2E Vault") && /locked/i.test(b.textContent))`), "locked", 20000);
      await escClose();
    });
    await windowGone("Settings");
    const n = (await find(".tabs .tab")).length;
    await click(await waitFor(() => byText(".sidebar .host", "entry-srv"), "entry-srv in the sidebar"));
    const pw = await waitFor(async () => (await find('.modal input[placeholder="E2E Vault master password"]'))[0], "asked for the manager's password", 20000);
    assert.equal((await find(".modal .candidate")).length, 0, "nothing to choose: an entry is chosen");
    await type(pw, "e2e bw master" + ENTER);
    await waitFor(async () => (await find(".tabs .tab")).length === n + 1, "connected", 30000);
    await click((await find(".xterm-helper-textarea"))[0]).catch(() => {});
    await keys('echo "WHO=$(id -un)"' + ENTER);
    await waitFor(async () => (await termText()).includes("WHO=alice"), "logged in with the chosen entry");
    await click((await find('.tabs .tab.active button[title^="Disconnect and close"]'))[0]);
  });

  await step("tunnels (D52): asks what it needs, carries data, starts with Cernux; Cernux starts with the computer", async () => {
    const net = await import("node:net");
    /** What the destination says first through a local port; null: refused or closed without a word. */
    const greeting = (port) =>
      new Promise((done) => {
        const c = net.connect(port, "127.0.0.1");
        c.setTimeout(8000, () => (c.destroy(), done(null)));
        c.once("data", (d) => (c.destroy(), done(String(d).slice(0, 4))));
        c.once("error", () => done(null));
        c.once("close", () => done(null));
      });
    const openTunnels = async () => click((await find('.side-actions button[aria-label="Tunnels"]'))[0]);
    const row = (name, phase) => waitFor(() => js(`return [...document.querySelectorAll(".tunnel")].some((t) => t.textContent.includes(arguments[0]) && t.dataset.phase === arguments[1])`, name, phase), `${name} ${phase}`);
    const press = (name, button) => js(`[...[...document.querySelectorAll(".tunnel")].find((t) => t.textContent.includes(arguments[0])).querySelectorAll("button")].find((b) => b.textContent.trim() === arguments[1]).click()`, name, button);
    const add = async (name, server, auto) => {
      await clickText(`${DLG} button`, "Add tunnel");
      await js(
        `const o = [...arguments[0].options].find((o) => o.textContent.includes(arguments[1])); Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], o.value); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
        { [ELEM]: await inputByLabel("Through server") },
        server,
      );
      await type(await inputByLabel("Destination port"), "2222");
      const local = await inputByLabel("Local port");
      // 2222 is the test server's own port on this computer: the next free one is offered.
      const port = await waitFor(async () => {
        const v = Number(await js("return arguments[0].value", { [ELEM]: local }));
        return v > 2222 ? v : null;
      }, "a free local port");
      await type(await inputByLabel("Name (optional)"), name);
      if (auto) await click(await inputByLabel("Start when Cernux starts"));
      if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/tunnel-form.png`]);
      await clickText(".tunnel-form button", "Save");
      await row(name, "stopped");
      return port;
    };

    await openTunnels();
    const [saved, asks] = await inDialog("Tunnels", async () => {
      const a = await add("by itself", "saved-srv", true);
      const b = await add("asks first", "test-srv", false);
      assert.notEqual(a, b, "each its own port");
      assert.equal(await greeting(a), null, "not started yet");
      await press("by itself", "Start");
      await row("by itself", "active");
      assert.equal(await greeting(a), "SSH-", "the destination answers through it");
      await press("asks first", "Start");
      return [a, b];
    });
    // Its password is not saved: the main window asks, and the tunnel gets the connection.
    const tabs = (await find(".tabs .tab")).length;
    await type(await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password asked for the tunnel"), "alice-pass-123" + ENTER);
    await inDialog("Tunnels", async () => {
      await row("asks first", "active");
      if (process.env.E2E_SHOTS) execFileSync("import", ["-window", "root", `${OUT}/tunnels.png`]);
    });
    assert.equal(await greeting(asks), "SSH-");
    assert.equal((await find(".tabs .tab")).length, tabs, "no terminal opened");
    await waitFor(async () => (await find(".modal")).length === 0, "nothing left open");
    // Locked, both go on; the window closes.
    await click((await find('.side-actions button[aria-label="Lock"]'))[0]);
    const pw = await waitFor(async () => (await find('input[type="password"]'))[0], "lock screen");
    assert.equal(await greeting(saved), "SSH-", "goes on while locked");
    await type(pw, MASTER + ENTER);
    await waitFor(() => find(".sidebar").then((x) => x[0]), "unlocked");
    await windowGone("Tunnels");
    await openTunnels();
    await inDialog("Tunnels", async () => {
      await press("asks first", "Stop");
      await row("asks first", "stopped");
      assert.equal(await greeting(asks), null, "stopped");
      await escClose();
    });
    await windowGone("Tunnels");

    // Start with the computer: the desktop's own list.
    const entry = `${process.env.XDG_CONFIG_HOME ?? `${process.env.HOME}/.config`}/autostart/io.github.cernux.desktop.desktop`;
    const box = () => inputByLabel("Start Cernux when I sign in");
    await openSettings();
    await inDialog("Settings", async () => {
      await clickText(`${DLG} .settings-tabs button`, "General");
      await click(await box());
      await waitFor(() => existsSync(entry), "autostart entry");
      assert.match(readFileSync(entry, "utf8"), new RegExp(`^Exec="${APP}"$`, "m"));
      await click(await box());
      await waitFor(() => !existsSync(entry), "autostart entry removed");
      await escClose();
    });
    await windowGone("Settings");

    // Started again: nothing before the unlock, then only the one that starts with Cernux.
    await wd("DELETE", `/session/${sid}`);
    sid = null;
    await waitFor(async () => (await greeting(saved)) === null, "ended with Cernux");
    sid = (await wd("POST", "/session", { capabilities: { alwaysMatch: { "tauri:options": { application: APP } } } })).sessionId;
    mainHandle = await wd("GET", s("/window"));
    const pw2 = await waitFor(async () => (await find('input[type="password"]'))[0], "lock screen after restart");
    assert.equal(await greeting(saved), null, "not before the unlock");
    await type(pw2, MASTER + ENTER);
    await waitFor(async () => (await greeting(saved)) === "SSH-", "started after the unlock");
    assert.equal(await greeting(asks), null, "the other one waits for the user");
    await openTunnels();
    await inDialog("Tunnels", async () => {
      await row("by itself", "active");
      await js(`[...document.querySelectorAll(".tunnel")].find((t) => t.textContent.includes("by itself")).querySelector('button[aria-label^="More"]').click()`);
      await clickText(".context-menu button", "Remove");
      await clickText(".modal button", "Remove");
      await waitFor(async () => (await find(".tunnel")).length === 1, "removed");
      assert.equal(await greeting(saved), null, "removed: its port is closed");
      await escClose();
    });
  });
} finally {
  if (sid) await wd("DELETE", `/session/${sid}`).catch(() => {});
  const failed = results.filter((r) => r[0] !== "ok").length;
  console.log(`\n${results.length - failed}/${results.length} GUI steps passed`);
  process.exitCode = failed || results.length === 0 ? 1 : 0;
}
