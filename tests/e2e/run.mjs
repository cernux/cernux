// GUI end-to-end tests through tauri-driver (W3C WebDriver), no npm dependencies.
// Needs: tauri-driver on :4444 (with WebKitWebDriver), an X display, the app binary
// (E2E_APP) and the disposable test SSH server (tests/sshd) on 127.0.0.1:2222.
// Elements are found by role/text/selectors, never by screen coordinates.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";

const OUT = process.env.E2E_OUT ?? "/tmp";

const APP = process.env.E2E_APP ?? "/usr/bin/ssh-client";
const DRIVER = process.env.E2E_DRIVER ?? "http://127.0.0.1:4444";
const MASTER = "e2e test master passphrase";
const ELEM = "element-6066-11e4-a52e-4f735466cecf";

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
const termText = () => js(`return [...document.querySelectorAll(".xterm-rows")].map(r => r.textContent).join("\\n")`);

const results = [];
async function step(name, fn) {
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

  await step("create the vault (first start)", async () => {
    const pw = await waitFor(async () => ((await find('input[type="password"]')).length >= 2 ? await find('input[type="password"]') : null), "setup form");
    await type(pw[0], MASTER);
    await type(pw[1], MASTER + ENTER);
    await waitFor(() => find(".sidebar").then((x) => x[0]), "main window");
  });

  await step("add a manual connection", async () => {
    await click((await find('.side-actions button[aria-label="Add"]'))[0]);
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
    await clickText(".modal button", "Save");
    await waitFor(() => byText(".sidebar .host", "test-srv"), "connection in the sidebar");
  });

  await step("connect: confirm server key, password, shell works", async () => {
    await clickText(".sidebar .host", "test-srv");
    await clickText(".modal button", "Trust and continue");
    const pw = await waitFor(async () => (await find('.modal input[type="password"]'))[0], "password prompt");
    await type(pw, "alice-pass-123" + ENTER);
    await waitFor(async () => (await termText()).includes("alice@"), "shell prompt");
    await keys("echo E2E-$((40+2))" + ENTER);
    await waitFor(async () => (await termText()).includes("E2E-42"), "command output");
  });

  await step("Recent section lists the connection", async () => {
    await waitFor(() => byText(".sidebar .group", "Recent"), "Recent group");
  });

  await step("Ctrl+Shift+F opens the terminal search", async () => {
    await click((await find(".xterm-helper-textarea"))[0]).catch(() => {});
    await chord([CTRL, SHIFT], "f");
    const input = await waitFor(async () => (await find(".term-search input"))[0], "search bar");
    await type(input, "E2E-42");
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

  await step("terminal font size setting applies to open terminals", async () => {
    const size = () => js(`const t=[...document.querySelectorAll(".terminal")].find(x=>x.style.display!=="none"); return t ? getComputedStyle(t.querySelector(".xterm-rows")).fontSize : ""`);
    const before = await size();
    await click((await find('.side-actions button[aria-label="Settings"]'))[0]);
    await clickText(".modal button", "General");
    const plus = await waitFor(
      () => js(`const f=[...document.querySelectorAll(".field")].find(x=>x.textContent.startsWith("Terminal font size")); return f ? [...f.querySelectorAll("button")].find(b=>b.textContent.trim()==="+") : null`),
      "font + button",
    );
    await click(plus[ELEM]);
    await click(plus[ELEM]);
    await keys(ESC);
    await waitFor(async () => (await size()) !== before, `font size change from ${before}`);
  });

  await step("Settings > Backup: export needs master + backup passwords", async () => {
    await click((await find('.side-actions button[aria-label="Settings"]'))[0]);
    await clickText(".modal button", "Backup");
    const exportBtn = await waitFor(() => byText(".modal button", "Export"), "Export button");
    const disabled = () => js("return arguments[0].disabled", { [ELEM]: exportBtn });
    assert.equal(await disabled(), true);
    const pws = await find('.modal input[type="password"]');
    await type(pws[0], MASTER);
    await type(pws[1], "backup password 123");
    await type(pws[2], "backup password 123");
    assert.equal(await disabled(), false);
    await keys(ESC);
  });

  await step("closing a tab disconnects without asking", async () => {
    const n = (await find(".tabs .tab")).length;
    await click((await find('.tabs .tab.active button[title^="Disconnect and close"]'))[0]);
    await waitFor(async () => (await find(".tabs .tab")).length === n - 1, "tab closed");
    assert.equal((await find(".modal")).length, 0, "no confirmation dialog");
  });

  await step("rename a context", async () => {
    await click((await find('.side-actions button[aria-label="Settings"]'))[0]);
    await clickText(".modal button", "Contexts");
    await clickText(".modal button", "New context");
    const first = await waitFor(async () => (await find(".modal-backdrop:last-child input"))[0], "new context dialog");
    await type(first, "Client A" + ENTER);
    await waitFor(async () => (await js(`return document.querySelector(".ctx-name")?.textContent`)) === "Client A", "context created");
    const before = "Client A";
    await click((await waitFor(() => find('button[aria-label="Rename context"]').then((x) => x[0]), "rename button")));
    const input = await waitFor(async () => (await find(".modal-backdrop:last-child input"))[0], "name dialog");
    await wd("POST", s(`/element/${input}/clear`), {});
    await type(input, "Client E2E" + ENTER);
    await waitFor(async () => (await js(`return document.querySelector(".ctx-name")?.textContent`)) === "Client E2E", `renamed from ${before}`);
    await keys(ESC);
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

  await step("lock and unlock", async () => {
    await click((await find('.side-actions button[aria-label="Lock"]'))[0]);
    const pw = await waitFor(async () => (await find('input[type="password"]'))[0], "lock screen");
    await type(pw, MASTER + ENTER);
    await waitFor(() => byText(".sidebar .host", "test-srv"), "main window again");
  });
  // Optional visual review: every Settings tab in every theme (E2E_SHOTS=1).
  if (process.env.E2E_SHOTS) {
    await step("screenshots of the Settings tabs in each theme", async () => {
      // X display capture (WebKitWebDriver's screenshot command crashes under Xvfb).
      const shot = async (name) => execFileSync("import", ["-window", "root", `${OUT}/${name}.png`]);
      for (const theme of ["light", "dark", "midnight", "taupe"]) {
        await click((await find('.side-actions button[aria-label="Settings"]'))[0]);
        await clickText(".modal button", "General");
        const sel = await waitFor(() => js(`return [...document.querySelectorAll(".modal select")].find(x => [...x.options].some(o => o.value === "taupe"))`), "theme select");
        await js(
          `Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], arguments[1]); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`,
          sel,
          theme,
        );
        await sleep(300);
        for (const tab of ["Password managers", "Contexts", "Source files", "General", "Known hosts", "Backup", "Security & about"]) {
          await clickText(".settings-tabs button", tab);
          await sleep(250);
          await shot(`theme-${theme}-${tab.split(" ")[0].toLowerCase()}`);
        }
        await keys(ESC);
        await sleep(200);
        await shot(`theme-${theme}-main`);
      }
    });
  }
} finally {
  if (sid) await wd("DELETE", `/session/${sid}`).catch(() => {});
  const failed = results.filter((r) => r[0] !== "ok").length;
  console.log(`\n${results.length - failed}/${results.length} GUI steps passed`);
  process.exitCode = failed || results.length === 0 ? 1 : 0;
}
