// Cernux demo recorder: drives the app like a person would (visible pointer moved with xdotool,
// typing at human speed) against fictitious hosts and a real KeePassXC demo database, takes the
// screenshots of the website/README and records the video clips with ffmpeg.
// Runs inside tests/demo/Dockerfile (scripts/record-demo.sh). Fictitious data only.
//   DEMO_MODE=setup  set up and take screenshots of each step (to check the flows)
//   DEMO_MODE=full   set up, then record the scenes (clips in /out/clips) and the screenshots
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, readFileSync } from "node:fs";

const OUT = process.env.DEMO_OUT ?? "/out";
const APP = process.env.DEMO_APP ?? "/work/src-tauri/target/release/cernux";
const DRIVER = "http://127.0.0.1:4444";
const ELEM = "element-6066-11e4-a52e-4f735466cecf";
const MASTER = "correct horse battery staple";
const MODE = process.env.DEMO_MODE ?? "full";
const SCREEN = { w: 2560, h: 1600 };
mkdirSync(`${OUT}/shots`, { recursive: true });
mkdirSync(`${OUT}/clips`, { recursive: true });
mkdirSync(`${OUT}/debug`, { recursive: true });

// --- WebDriver -----------------------------------------------------------------------------------
async function wd(method, path, body) {
  const r = await fetch(DRIVER + path, { method, headers: { "content-type": "application/json" }, body: body ? JSON.stringify(body) : undefined });
  const j = await r.json().catch(() => ({}));
  if (!r.ok || j.value?.error) throw new Error(`${method} ${path}: ${j.value?.error ?? r.status} ${j.value?.message ?? ""}`);
  return j.value;
}
let sid;
let mainHandle;
const s = (p) => `/session/${sid}${p}`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function waitFor(fn, what, timeout = 20000) {
  const t0 = Date.now();
  let last;
  while (Date.now() - t0 < timeout) {
    try {
      const v = await fn();
      if (v) return v;
    } catch (e) {
      last = e;
    }
    await sleep(120);
  }
  throw new Error(`timeout waiting for ${what}${last ? `: ${last.message}` : ""}`);
}
const js = (script, ...args) => wd("POST", s("/execute/sync"), { script, args });
const find = async (css) => (await wd("POST", s("/elements"), { using: "css selector", value: css })).map((e) => e[ELEM]);
const text = (id) => js("return arguments[0].textContent", { [ELEM]: id });
async function byText(css, t) {
  for (const id of await find(css)) if ((await text(id).catch(() => "")).includes(t)) return id;
  return null;
}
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
  wd("POST", s("/actions"), { actions: [{ type: "key", id: "kb", actions: [...value].flatMap((c) => [{ type: "keyDown", value: c }, { type: "keyUp", value: c }]) }] });
const ENTER = "\uE007", ESC = "\uE00C";
/** Esc closes a dialog window, possibly before WebDriver finishes the key action. */
const closeSelf = () => js(`window.__TAURI_INTERNALS__.invoke("window_close_self"); return true;`).catch(() => true);
const escClose = () => keys(ESC).catch((e) => { if (!/no such window/.test(e.message)) throw e; });
const termText = () => js(`return [...document.querySelectorAll(".xterm-rows")].map(r => r.textContent).join("\\n")`);
const handles = () => wd("GET", s("/window/handles"));
const toMain = () => wd("POST", s("/window"), { handle: mainHandle });
async function inWindow(title, fn) {
  await waitFor(async () => {
    for (const h of await handles()) {
      await wd("POST", s("/window"), { handle: h });
      if (String(await wd("GET", s("/title")).catch(() => "")).startsWith(title)) return true;
    }
    return false;
  }, `window "${title}"`);
  try {
    return await fn();
  } finally {
    await toMain().catch(() => {});
  }
}
const setSelect = (el, value) =>
  js(`Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(arguments[0], arguments[1]); arguments[0].dispatchEvent(new Event("change", { bubbles: true }));`, { [ELEM]: el }, value);
const setInput = (el, value) =>
  js(`Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(arguments[0], arguments[1]); arguments[0].dispatchEvent(new Event("input", { bubbles: true }));`, { [ELEM]: el }, value);
/** The Settings window at the same place and size in every clip (no window manager). */
const settingsFrame = () => wd("POST", s("/window/rect"), { x: 140, y: 40, width: 1000, height: 720 }).catch(() => {});
const setTextarea = (el, value) =>
  js(`Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(arguments[0], arguments[1]); arguments[0].dispatchEvent(new Event("input", { bubbles: true }));`, { [ELEM]: el }, value);

// --- the visible pointer and human-speed typing ---------------------------------------------------
const xdo = (...args) => execFileSync("xdotool", args.map(String), { encoding: "utf8" }).trim();
let mouse = { x: SCREEN.w / 2, y: SCREEN.h - 120 };
xdo("mousemove", mouse.x, mouse.y);
async function moveMouse(x, y, ms = 500) {
  const steps = Math.max(10, Math.round(ms / 16));
  const { x: sx, y: sy } = mouse;
  for (let i = 1; i <= steps; i++) {
    const t = i / steps;
    const e = t < 0.5 ? 2 * t * t : 1 - (-2 * t + 2) ** 2 / 2;
    xdo("mousemove", Math.round(sx + (x - sx) * e), Math.round(sy + (y - sy) * e));
    await sleep(ms / steps);
  }
  mouse = { x, y };
}
/** Screen position (device pixels) of an element's centre, in the current window. */
async function centre(el, dx = 0.5, dy = 0.5) {
  const r = await js(
    "arguments[0].scrollIntoView({block:'nearest'}); const r=arguments[0].getBoundingClientRect(); return [r.x+r.width*arguments[1], r.y+r.height*arguments[2], window.screenX, window.screenY, window.devicePixelRatio]",
    { [ELEM]: el },
    dx,
    dy,
  );
  return [Math.round((r[2] + r[0]) * r[4]), Math.round((r[3] + r[1]) * r[4])];
}
async function point(el, ms) {
  const [x, y] = await centre(el);
  await moveMouse(x, y, ms);
}
/** Move the pointer to the element, then click it (WebDriver delivers the click). */
async function clickEl(el, { ms = 550, after = 250 } = {}) {
  await point(el, ms);
  await sleep(120);
  await wd("POST", s(`/element/${el}/click`), {});
  await sleep(after);
}
const clickCss = async (css, opts) => clickEl(await waitFor(async () => (await find(css))[0], css), opts);
const clickText = async (css, t, opts) => clickEl(await waitFor(() => byText(css, t), `"${t}"`), opts);
async function typeSlow(el, str, { min = 45, max = 110 } = {}) {
  for (const ch of str) {
    await wd("POST", s(`/element/${el}/value`), { text: ch });
    await sleep(min + Math.random() * (max - min));
  }
}
async function keysSlow(str, { min = 55, max = 120 } = {}) {
  for (const ch of str) {
    await keys(ch);
    await sleep(min + Math.random() * (max - min));
  }
}

// --- screenshots and recording ---------------------------------------------------------------------
const shot = (name, dir = "shots") => execFileSync("import", ["-window", "root", `${OUT}/${dir}/${name}.png`]);
const debug = (name) => MODE === "setup" && shot(name, "debug");
let rec = null;
async function recStart(name) {
  rec = spawn(
    "ffmpeg",
    ["-loglevel", "error", "-y", "-f", "x11grab", "-draw_mouse", "1", "-framerate", "30", "-video_size", `${SCREEN.w}x${SCREEN.h}`, "-i", process.env.DISPLAY,
      "-c:v", "libx264", "-preset", "ultrafast", "-crf", "8", "-pix_fmt", "yuv444p", `${OUT}/clips/${name}.mkv`],
    { stdio: ["pipe", "inherit", "inherit"] },
  );
  await sleep(700);
}
async function recStop() {
  if (!rec) return;
  await sleep(600);
  const p = rec;
  rec = null;
  const done = new Promise((r) => p.on("exit", r));
  p.stdin.write("q");
  await done;
}
const scene = async (name, fn) => {
  console.log(`scene ${name}`);
  if (MODE === "full") await recStart(name);
  try {
    await fn();
    await rest(450);
    await sleep(400);
  } finally {
    if (MODE === "full") await recStop();
  }
};

// --- app helpers -----------------------------------------------------------------------------------
const DLG = ".window-page";
async function startApp() {
  sid = (await wd("POST", "/session", { capabilities: { alwaysMatch: { "tauri:options": { application: APP } } } })).sessionId;
  mainHandle = await wd("GET", s("/window"));
  await wd("POST", s("/window/rect"), { x: 0, y: 0, width: SCREEN.w / 2, height: SCREEN.h / 2 }).catch(() => {});
}
async function stopApp() {
  await wd("DELETE", `/session/${sid}`).catch(() => {});
  sid = null;
  await sleep(1500);
}
/** KeePassXC stays out of the picture (no window manager: move its windows off screen). */
function hideKeePassXC() {
  for (const w of xdo("search", "--class", "keepassxc").split("\n").filter(Boolean)) {
    try {
      xdo("windowmove", w, SCREEN.w + 100, 0);
    } catch {}
  }
}
/** KeePassXC's "New key association request" dialog: name the key "Cernux" and allow access. */
async function approveAssociation() {
  const w = await waitFor(() => {
    try {
      return xdo("search", "--onlyvisible", "--name", "association").split("\n")[0];
    } catch {
      return null;
    }
  }, "KeePassXC association dialog", 15000);
  debug("05-kpxc-association");
  xdo("windowfocus", "--sync", w);
  await sleep(300);
  xdo("key", "--clearmodifiers", "ctrl+a");
  xdo("type", "--delay", "40", "Cernux");
  await sleep(200);
  xdo("key", "Return");
}
/** Pointer to a neutral spot (no tooltip), bottom right of the terminal area. */
const rest = (ms = 500) => moveMouse(SCREEN.w - 260, SCREEN.h - 200, ms);
/** Type a command in the active terminal at human speed, then Enter. */
async function terminalType(cmd, { fast = false } = {}) {
  const ta = await js(`return [...document.querySelectorAll(".xterm-helper-textarea")].find((t) => t.closest(".xterm")?.offsetParent !== null) ?? null`);
  if (ta) await js("arguments[0].focus()", ta);
  if (fast) await keys(cmd);
  else await keysSlow(cmd);
  await sleep(250);
  await keys(ENTER);
}
/** Connection flow with a password manager: pick the credential whose text contains `who`,
 * optionally "become root", Connect, and trust the (new) server key when asked. */
async function connectWith(who, { root, shotName }) {
  let picked = false;
  await waitFor(async () => {
    const trust = await byText(".modal button", "Trust and continue");
    if (trust) {
      await sleep(900);
      await clickEl(trust);
      return picked;
    }
    if (!picked) {
      const cand = await byText(".modal .candidate", who);
      if (cand) {
        await sleep(700);
        await point(cand);
        await sleep(700);
        if (shotName) shot(shotName);
        await clickEl(cand, { ms: 150 });
        if (root) {
          await sleep(300);
          await clickEl(await waitFor(() => byText(".modal label.check", "Become root"), "become root"));
        }
        await sleep(500);
        await clickText(".modal button", "Connect");
        picked = true;
      }
    }
    return picked && (await find(".modal")).length === 0;
  }, `connect with ${who}`, 40000);
}
const INVENTORY = readFileSync("/work/tests/demo/inventory-production.ini", "utf8");

// --- the demo --------------------------------------------------------------------------------------
try {
  await startApp();
  hideKeePassXC();

  // Setup (not recorded): master password, KeePassXC pairing, theme.
  const pw = await waitFor(async () => ((await find('input[type="password"]')).length >= 2 ? await find('input[type="password"]') : null), "setup form");
  debug("01-setup-form");
  shot("setup");
  await wd("POST", s(`/element/${pw[0]}/value`), { text: MASTER });
  await wd("POST", s(`/element/${pw[1]}/value`), { text: MASTER + ENTER });
  await waitFor(() => find(".sidebar").then((x) => x[0]), "main window");
  await sleep(800);
  debug("02-main-empty");
  await clickCss('.side-actions button[aria-label="Settings"]', { ms: 150 });
  await inWindow("Settings", async () => {
    await clickText(`${DLG} .settings-tabs button`, "Password managers", { ms: 150 });
    await clickText(`${DLG} button`, "+ KeePassXC", { ms: 150 });
    debug("03-kpxc-form");
    await clickText(`${DLG} button`, "Save", { ms: 150 });
    await waitFor(() => byText(`${DLG} .provider-block`, "KeePassXC"), "provider listed");
    debug("04-kpxc-added");
    await clickText(`${DLG} .provider-block button`, "Pair", { ms: 150 });
    await approveAssociation();
    hideKeePassXC();
    await waitFor(() => byText(`${DLG} button`, "Forget pairing"), "paired", 20000);
    debug("06-kpxc-paired");
    await clickText(`${DLG} .settings-tabs button`, "General", { ms: 150 });
    await setSelect(await inputByLabel("Theme"), "cernux");
    await sleep(500);
    debug("07-theme");
    await closeSelf();
  });
  await sleep(800);

  // Restart: the next start shows the lock screen; unlock (not recorded).
  await stopApp();
  await startApp();
  hideKeePassXC();
  const lockField = await waitFor(async () => (await find('input[type="password"]'))[0], "lock screen");
  await sleep(1200);
  debug("08-lock");
  shot("lock");
  await wd("POST", s(`/element/${lockField}/value`), { text: MASTER + ENTER });
  await waitFor(() => find(".sidebar").then((x) => x[0]), "main window");
  await sleep(1200);
  shot("empty");

  await scene("import", async () => {
    await clickCss('.side-actions button[aria-label="Import"]');
    await inWindow("Import", async () => {
      await sleep(600);
      const ta = await waitFor(async () => (await find(`${DLG} textarea`))[0], "paste field");
      await clickEl(ta);
      await setTextarea(ta, INVENTORY);
      await sleep(900);
      const ctx = await inputByLabel("Context / environment");
      await point(ctx);
      await setSelect(ctx, "__new");
      await sleep(400);
      const name = await inputByLabel("New context name");
      await clickEl(name);
      await typeSlow(name, "Production");
      const list = await inputByLabel("List name");
      await clickEl(list);
      await typeSlow(list, "inventory.ini");
      await sleep(400);
      if (MODE !== "full") debug("09-import-form");
      else shot("import");
      await clickText(`${DLG} button`, "Import");
      await sleep(1800);
      debug("10-import-report");
      await clickText(`${DLG} button`, "Done");
    });
    await waitFor(() => byText(".sidebar .host", "10.20.0.11"), "hosts in the sidebar");
    await sleep(1500);
  });
  debug("11-hosts");

  await scene("connect", async () => {
    await clickEl(await waitFor(() => byText(".sidebar .host", "10.20.0.11"), "web01 in the list"));
    await connectWith("deploy", { root: false, shotName: "credentials" });
    await waitFor(async () => (await termText()).includes("deploy@web01"), "shell prompt", 25000);
    await sleep(900);
    await terminalType("uptime");
    await sleep(1200);
    await terminalType("ls -l app");
    await sleep(1500);
    await terminalType("htop");
    await sleep(2500);
    shot("terminal");
    await sleep(1500);
    await keys("q");
    await sleep(800);
  });

  await scene("root", async () => {
    await clickEl(await waitFor(() => byText(".sidebar .host", "10.20.0.21"), "db01 in the list"));
    await connectWith("admin", { root: true, shotName: "credentials-root" });
    await waitFor(async () => (await termText()).includes("root@db01"), "root prompt", 25000);
    await sleep(900);
    await terminalType("id");
    await sleep(1500);
    shot("root");
    await sleep(800);
  });

  await scene("sftp", async () => {
    await clickEl(await waitFor(() => byText(".tabs .tab", "10.20.0.11"), "web01 tab"));
    await sleep(500);
    const tab = await byText(".tabs .tab", "10.20.0.11");
    const btn = await js(`return arguments[0].querySelector('button[title^="SFTP"]')`, { [ELEM]: tab });
    await clickEl(btn[ELEM]);
    await inWindow("SFTP", async () => {
      await wd("POST", s("/window/rect"), { x: 110, y: 50, width: 1060, height: 700 }).catch(() => {});
      const row = (side, name) => waitFor(() => js(`return document.querySelector('.sftp-pane[data-side="${side}"] .sftp-row[data-name="${name}"]')`), `${side} ${name}`).then((e) => e[ELEM]);
      await sleep(1200);
      await clickEl(await row("remote", "app"));
      await keys(ENTER);
      await sleep(1200);
      await clickEl(await row("remote", "deploy.sh"));
      await sleep(500);
      await wd("POST", s("/actions"), { actions: [{ type: "key", id: "kb", actions: [{ type: "keyDown", value: "" }, { type: "keyDown", value: "" }, { type: "keyUp", value: "" }, { type: "keyUp", value: "" }] }] });
      await waitFor(() => js(`return !!document.querySelector('.sftp-pane[data-side="local"] .sftp-row[data-name="deploy.sh"]')`), "copied to this computer", 15000);
      await sleep(1500);
      shot("sftp");
      await sleep(500);
      await closeSelf();
    });
    await sleep(800);
  });

  await scene("sources", async () => {
    await clickCss('.side-actions button[aria-label="Settings"]');
    await inWindow("Settings", async () => {
      await settingsFrame();
      await clickText(`${DLG} .settings-tabs button`, "Sources");
      await sleep(700);
      await clickText(`${DLG} button`, "+ Proxmox VE");
      await sleep(600);
      const url = await inputByLabel("Server address");
      await clickEl(url);
      await typeSlow(url, "https://10.20.0.8:8006", { min: 30, max: 70 });
      const tid = await inputByLabel("Token ID");
      await clickEl(tid);
      await typeSlow(tid, "cernux@pve!demo", { min: 30, max: 70 });
      const sec = await inputByLabel("Token secret");
      await clickEl(sec);
      await wd("POST", s(`/element/${sec}/value`), { text: "7d1c2a90-5b3e-4f6a-9c8d-1e2f3a4b5c6d" });
      await sleep(500);
      const ctx = await inputByLabel("Context");
      await point(ctx);
      await setSelect(ctx, "__new");
      await sleep(400);
      const nc = await inputByLabel("New context name");
      await clickEl(nc);
      await typeSlow(nc, "Staging");
      await sleep(300);
      await clickText(`${DLG} button`, "Test connection");
      const trust = await waitFor(() => byText(`${DLG} button`, "They are identical"), "certificate fingerprint", 20000);
      await point(trust);
      await sleep(2200);
      shot("sources-fingerprint");
      await clickEl(trust, { ms: 150 });
      await waitFor(() => byText(`${DLG} .ok-text`, "3 hosts found"), "connected", 20000);
      await sleep(1800);
      shot("sources-connected");
      await clickText(`${DLG} button`, "Save");
      await waitFor(() => byText(`${DLG} .source-row`, "3 hosts"), "source listed", 20000);
      await sleep(1800);
      shot("sources-list");
      await closeSelf();
    });
    await waitFor(() => byText(".sidebar .host", "stg-web01"), "VMs in the sidebar", 20000);
    await point(await byText(".sidebar .host", "stg-web01"));
    await sleep(2000);
  });

  await scene("themes", async () => {
    await clickCss('.side-actions button[aria-label="Settings"]');
    await inWindow("Settings", async () => {
      await settingsFrame();
      await clickText(`${DLG} .settings-tabs button`, "General");
      const sel = await inputByLabel("Theme");
      await point(sel);
      for (const t of ["midnight", "light", "ember", "ocean", "cernux"]) {
        await setSelect(sel, t);
        await sleep(1300);
      }
      await sleep(300);
      await closeSelf();
    });
    await sleep(600);
  });

  await scene("lock", async () => {
    await clickCss('.side-actions button[aria-label="Settings"]');
    await inWindow("Settings", async () => {
      await settingsFrame();
      await clickText(`${DLG} .settings-tabs button`, "General");
      const al = await inputByLabel("Auto-lock after inactivity");
      await clickEl(al);
      await setInput(al, "");
      await typeSlow(al, "5");
      await sleep(900);
      shot("autolock");
      await clickText(`${DLG} button`, "Save");
      await sleep(1200);
      await closeSelf();
    });
    await sleep(700);
    await clickCss('.side-actions button[aria-label="Lock"]');
    const f = await waitFor(async () => (await find('input[type="password"]'))[0], "lock screen");
    await sleep(1800);
    await clickEl(f);
    await typeSlow(f, MASTER, { min: 35, max: 70 });
    await sleep(300);
    await keys(ENTER);
    await waitFor(() => find(".sidebar").then((x) => x[0]), "main window");
    await sleep(1500);
  });

  // Extra screenshots (not recorded): the main window with terminals in several themes.
  await clickEl(await waitFor(() => byText(".tabs .tab", "10.20.0.11"), "web01 tab"), { ms: 100 });
  await terminalType("clear; ls -l app; cat app/app.env", { fast: true });
  await sleep(800);
  for (const t of ["cernux", "light", "midnight", "ember", "mint", "ocean"]) {
    await clickCss('.side-actions button[aria-label="Settings"]', { ms: 50 });
    await inWindow("Settings", async () => {
      await clickText(`${DLG} .settings-tabs button`, "General", { ms: 50 });
      await setSelect(await inputByLabel("Theme"), t);
      await sleep(300);
      await closeSelf();
    });
    await rest(50);
    await sleep(900);
    shot(`theme-${t}`);
  }
} catch (e) {
  console.log("FAILED:", e.message);
  try {
    shot("failure", "debug");
  } catch {}
  process.exitCode = 1;
} finally {
  await recStop().catch(() => {});
  if (sid) await wd("DELETE", `/session/${sid}`).catch(() => {});
}
