// Cernux demo recorder: drives the app like a person would (visible pointer moved with xdotool,
// typing at human speed) against fictitious hosts and a real KeePassXC demo database, takes the
// screenshots of the website/README and records the video clips with ffmpeg.
// Runs inside tests/demo/Dockerfile (scripts/record-demo.sh). Fictitious data only.
//   DEMO_MODE=setup  set up and take screenshots of each step (to check the flows)
//   DEMO_MODE=full   set up, then record the scenes (clips in /out/clips) and the screenshots
//   DEMO_ONLY=<name> with full: record only that scene, and stop after it
import { execFileSync, spawn } from "node:child_process";
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";

const OUT = process.env.DEMO_OUT ?? "/out";
const APP = process.env.DEMO_APP ?? "/work/src-tauri/target/release/cernux";
const DRIVER = "http://127.0.0.1:4444";
const ELEM = "element-6066-11e4-a52e-4f735466cecf";
const MASTER = "correct horse battery staple";
const MODE = process.env.DEMO_MODE ?? "full";
const ONLY = process.env.DEMO_ONLY || null;
/** Thrown after the only scene wanted: nothing failed. */
class Done extends Error {}
/** The app's interface scale (Settings › General, Ctrl +/-) in the video: bigger text on the website. */
const ZOOM = parseFloat(process.env.DEMO_ZOOM || "1.8");
const SCREEN = { w: 2880, h: 1800 };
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
/** The text of the terminals (drawn by WebGL: read through the app's own hook, as the GUI tests do). */
const termText = () =>
  js(`return [...document.querySelectorAll(".term-host")].map(h => h.cernuxLines ? h.cernuxLines().join("\\n") : [...h.querySelectorAll(".xterm-rows")].map(r => r.textContent).join("\\n")).join("\\n")`);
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
/** A dialog window centred on the screen, big enough for its content at the interface scale
 *  (a user would resize it once; Cernux remembers the size). Logical pixels; 25 for the title bar. */
const dialogFrame = (width, height) =>
  wd("POST", s("/window/rect"), { x: Math.round((SCREEN.w / 2 - width) / 2), y: Math.max(8, Math.round((SCREEN.h / 2 - height - 25) / 2)), width, height }).catch(() => {});
/** Dialog size for the interface scale, at most the screen (1440x900) minus the title bar. */
const scaled = (w, h) => [Math.min(1400, Math.round(w * ZOOM)), Math.min(860, Math.round(h * ZOOM))];
const settingsFrame = () => dialogFrame(...scaled(870, 560));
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
/** Where the current window's page is on the screen (device pixels), from the X server: the
 *  window manager's frame and the app's interface scale need no guessing. */
function pageGeometry(title) {
  const info = execFileSync("xwininfo", ["-name", title], { encoding: "utf8" });
  const n = (re) => Number(re.exec(info)[1]);
  return { x: n(/Absolute upper-left X:\s+(-?\d+)/), y: n(/Absolute upper-left Y:\s+(-?\d+)/), w: n(/Width:\s+(\d+)/) };
}
/** Screen position (device pixels) of an element's centre, in the current window. */
async function centre(el, dx = 0.5, dy = 0.5) {
  const r = await js(
    "arguments[0].scrollIntoView({block:'nearest'}); const r=arguments[0].getBoundingClientRect(); return [r.x+r.width*arguments[1], r.y+r.height*arguments[2], window.innerWidth]",
    { [ELEM]: el },
    dx,
    dy,
  );
  const g = pageGeometry(await wd("GET", s("/title")));
  const k = g.w / r[2];
  return [Math.round(g.x + r[0] * k), Math.round(g.y + r[1] * k)];
}
async function point(el, ms) {
  const [x, y] = await centre(el);
  await moveMouse(x, y, ms);
}
/** Move the pointer to the element, then click there with the real mouse (as a person would;
 *  WebDriver's own click ignores the interface scale and would land elsewhere). */
async function clickEl(el, { ms = 550, after = 250 } = {}) {
  await point(el, ms);
  await sleep(120);
  xdo("click", "1");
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
  const record = MODE === "full" && (!ONLY || ONLY === name);
  if (record) await recStart(name);
  try {
    await fn();
    await rest(450);
    await sleep(400);
  } finally {
    if (record) await recStop();
  }
  if (ONLY === name) throw new Done();
};

// --- app helpers -----------------------------------------------------------------------------------
const DLG = ".window-page";
async function startApp() {
  sid = (await wd("POST", "/session", { capabilities: { alwaysMatch: { "tauri:options": { application: APP } } } })).sessionId;
  mainHandle = await wd("GET", s("/window"));
  // The main window fills the screen (maximized, under its title bar).
  await wd("POST", s("/window/maximize"), {}).catch(() => wd("POST", s("/window/rect"), { x: 0, y: 0, width: SCREEN.w / 2, height: SCREEN.h / 2 }).catch(() => {}));
  await sleep(800);
}
async function stopApp() {
  await wd("DELETE", `/session/${sid}`).catch(() => {});
  sid = null;
  await sleep(1500);
}
/** KeePassXC stays out of the picture (minimized, and off screen in case it comes back). */
function hideKeePassXC() {
  for (const w of xdo("search", "--class", "keepassxc").split("\n").filter(Boolean)) {
    try {
      xdo("windowmove", w, SCREEN.w + 100, 0);
    } catch {}
    try {
      xdo("windowminimize", w);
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
          const label = await waitFor(() => byText(".modal label.check", "Become root"), "become root");
          // "Connect as root" opens the chooser with it already ticked: only tick it if needed.
          if (!(await js("return arguments[0].querySelector('input').checked", { [ELEM]: label }))) await clickEl(label);
          else await point(label);
        }
        await sleep(500);
        await clickText(".modal button", "Connect");
        picked = true;
      }
    }
    return picked && (await find(".modal")).length === 0;
  }, `connect with ${who}`, 40000);
}
const INVENTORY = readFileSync("/work/tests/demo/inventory-lab.ini", "utf8");
// Fictitious token, accepted only by the simulated Zabbix (mock-zabbix.mjs) inside the demo container.
const ZBX_TOKEN = "3f9a1c7e5b2d4f6081a3c5e7f9b1d3f5a7c9e1b3d5f7a9c1e3b5d7f9a1c3e5b7"; // gitleaks:allow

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
    // Its size for the whole video (remembered by Cernux).
    await settingsFrame();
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
    // A second password manager: "Vaultwarden" (simulated bw CLI, fictitious team vault).
    await clickText(`${DLG} button`, "+ Bitwarden / Vaultwarden", { ms: 150 });
    const nameField = await inputByLabel("Display name");
    await setInput(nameField, "Vaultwarden");
    await wd("POST", s(`/element/${await inputByLabel("Server URL")}/value`), { text: "https://vault.example.test" });
    await wd("POST", s(`/element/${await inputByLabel("Personal API key client_id")}/value`), { text: "user.demo-client" });
    await wd("POST", s(`/element/${await inputByLabel("client_secret")}/value`), { text: "demo-client-secret" });
    await wd("POST", s(`/element/${await inputByLabel("Path to the bw executable")}/value`), { text: "/work/tests/demo/fake-bw" });
    await clickText(`${DLG} button`, "Save", { ms: 150 });
    await waitFor(() => byText(`${DLG} .provider-block`, "Vaultwarden"), "Vaultwarden listed");
    debug("06b-vaultwarden");
    await clickText(`${DLG} .settings-tabs button`, "General", { ms: 150 });
    await setSelect(await inputByLabel("Theme"), "cernux");
    await sleep(500);
    debug("07-theme");
    await closeSelf();
  });
  await sleep(800);
  // The Import window's size for the video (remembered by Cernux).
  await clickCss('.side-actions button[aria-label="Import"]', { ms: 50 });
  await inWindow("Import", async () => {
    await dialogFrame(...scaled(800, 547));
    await sleep(2500); // window positions are written every 2 s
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
  // Interface scale for the video (as Ctrl + would do; every window follows it).
  await js(
    `for (let i = 0; i < 20 && Math.abs(parseFloat(localStorage.getItem("ui.zoom") || "1") - arguments[0]) > 0.05; i++)
       window.dispatchEvent(new KeyboardEvent("keydown", { key: parseFloat(localStorage.getItem("ui.zoom") || "1") < arguments[0] ? "=" : "-", ctrlKey: true }));
     return localStorage.getItem("ui.zoom");`,
    ZOOM,
  ).then((z) => console.log(`interface scale ${z}`));
  // The list keeps room for two columns of terminal windows (2 x 480 logical px) in "separate
  // windows" mode: at large scales it is a little narrower (the user can drag its edge).
  const listWidth = Math.min(280, Math.floor((SCREEN.w / 2 - 2 * 495) / ZOOM));
  if (listWidth < 280) {
    await js(`localStorage.setItem("ui.sidebarWidth", String(arguments[0])); return true;`, listWidth);
    // Lock and unlock so the main window lays itself out again with it (not recorded).
    await clickCss('.side-actions button[aria-label="Lock"]', { ms: 50 });
    const again = await waitFor(async () => (await find('input[type="password"]'))[0], "lock screen");
    await wd("POST", s(`/element/${again}/value`), { text: MASTER + ENTER });
    await waitFor(() => find(".sidebar").then((x) => x[0]), "main window");
    console.log(`list width ${listWidth}`);
  }
  await sleep(1200);
  shot("empty");

  // Unlock Vaultwarden (its CLI session does not survive the restart); not recorded.
  await clickCss('.side-actions button[aria-label="Settings"]', { ms: 50 });
  await inWindow("Settings", async () => {
    await clickText(`${DLG} .settings-tabs button`, "Password managers", { ms: 50 });
    const pw = await waitFor(async () => (await find(`${DLG} input[placeholder="Bitwarden master password"]`))[0], "Vaultwarden unlock field");
    await wd("POST", s(`/element/${pw}/value`), { text: "demo vault master" });
    await clickText(`${DLG} .provider-block button`, "Unlock", { ms: 50 });
    await waitFor(() => js(`return [...document.querySelectorAll(".provider-block")].some((b) => b.textContent.includes("Vaultwarden") && /ready/i.test(b.textContent))`), "Vaultwarden unlocked", 30000);
    debug("08b-vaultwarden-ready");
    await closeSelf();
  });
  await sleep(800);

  // Hero, part 1: Zabbix brings the hosts, with their names.
  await scene("zabbix", async () => {
    await clickCss('.side-actions button[aria-label="Settings"]');
    await inWindow("Settings", async () => {
      await settingsFrame();
      await clickText(`${DLG} .settings-tabs button`, "Lists");
      await sleep(600);
      await clickText(`${DLG} button`, "+ Zabbix");
      await sleep(600);
      const url = await inputByLabel("Server address");
      await clickEl(url);
      await typeSlow(url, "https://10.20.0.7/zabbix", { min: 30, max: 70 });
      const tok = await inputByLabel("API token");
      await clickEl(tok);
      await wd("POST", s(`/element/${tok}/value`), { text: ZBX_TOKEN });
      await sleep(400);
      const nc = await inputByLabel("New context name");
      await clickEl(nc);
      await typeSlow(nc, "Production");
      await sleep(300);
      await clickText(`${DLG} button`, "Test connection");
      await waitFor(() => byText(`${DLG} .ok-text`, "5 hosts found"), "connected to Zabbix", 20000);
      await point(await byText(`${DLG} .ok-text`, "5 hosts found"));
      await sleep(1800);
      shot("zabbix-connected");
      await clickText(`${DLG} button`, "Save");
      await waitFor(() => byText(`${DLG} .source-row`, "5 hosts"), "Zabbix listed", 20000);
      await sleep(1200);
      await closeSelf();
    });
    await waitFor(() => byText(".sidebar .host", "cache01"), "Zabbix hosts in the sidebar", 20000);
    await point(await byText(".sidebar .group-head", "Zabbix"));
    await sleep(2200);
  });
  shot("zabbix-hosts");

  // Hero, part 2: two password managers know web01; pick one, it is remembered.
  await scene("pick", async () => {
    await clickEl(await waitFor(() => byText(".sidebar .host", "web01"), "web01"));
    const vw = await waitFor(() => byText(".modal .candidate", "team vault"), "credentials from both managers", 30000);
    await sleep(900);
    await point(await byText(".modal .provider-block", "KeePassXC"), 600);
    await sleep(1000);
    await point(vw, 600);
    await sleep(800);
    shot("credentials");
    await clickEl(vw, { ms: 150 });
    await sleep(400);
    await point(await byText(".modal label.check", "Remember this choice"), 500);
    await sleep(1600);
    await clickText(".modal button", "Connect");
    const trust = await waitFor(() => byText(".modal button", "Trust and continue"), "server key", 20000);
    await sleep(900);
    await clickEl(trust);
    await waitFor(async () => (await termText()).includes("deploy@web01"), "shell prompt", 25000);
    await sleep(600);
    await terminalType("uptime");
    await sleep(1800);
  });

  // The other four connections are not recorded (the same steps again).
  for (const [ip, who, cmd] of [["10.20.0.12", "web02 - deploy", "uptime"], ["10.20.0.13", "web03 - deploy", "df -h /"], ["10.20.0.21", "db01 - admin", "uptime"], ["10.20.0.31", "cache01 - deploy", "free -h"]]) {
    await clickEl(await waitFor(() => byText(".sidebar .host", ip), ip), { ms: 80 });
    await connectWith(who, { root: false });
    await sleep(1500);
    await terminalType(cmd, { fast: true });
    await sleep(500);
  }
  await clickEl(await waitFor(() => byText(".tabs .tab", "@web01"), "web01 tab"), { ms: 80 });
  await rest(80);
  await sleep(600);

  // Hero, part 3: five servers, five tabs.
  await scene("tabs", async () => {
    await sleep(900);
    for (const name of ["@web02", "@db01", "@cache01", "@web01"]) {
      await clickEl(await byText(".tabs .tab", name), { ms: 400, after: 900 });
    }
    shot("tabs");
    await sleep(500);
  });

  // Hero, part 4: every terminal in its own window, then back together.
  await scene("windows", async () => {
    const before = (await handles()).length;
    await clickCss('.side-actions button[aria-label="Separate windows"]');
    // The pointer leaves the button for an empty spot (no tooltip over the windows).
    await rest(500);
    await waitFor(async () => (await handles()).length >= before + 5, "five terminal windows", 20000);
    await sleep(2600);
    shot("windows");
    await sleep(800);
    await clickCss('.side-actions button[aria-label="Separate windows"]');
    await rest(500);
    await waitFor(async () => (await find(".tabs .tab")).length === 5, "back to tabs", 20000);
    await sleep(1800);
  });

  await scene("root", async () => {
    const db = await waitFor(() => byText(".sidebar .host", "db01"), "db01");
    await point(db);
    await js(`const r=arguments[0].getBoundingClientRect(); arguments[0].dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:r.x+20,clientY:r.y+10}));`, { [ELEM]: db });
    await sleep(700);
    await clickText(".context-menu button", "root");
    // Remembered credential: straight to the root shell (or the chooser, if not remembered).
    await waitFor(async () => {
      if ((await termText()).includes("root@db01")) return true;
      const cand = await byText(".modal .candidate", "db01 - admin");
      if (cand) await connectWith("db01 - admin", { root: true });
      return false;
    }, "root prompt", 30000);
    await sleep(900);
    await terminalType("id");
    await sleep(1500);
    shot("root");
    await sleep(600);
  });

  await scene("sftp", async () => {
    await clickEl(await waitFor(() => byText(".tabs .tab", "deploy@web01"), "web01 tab"));
    await sleep(500);
    const tab = await byText(".tabs .tab", "deploy@web01");
    const btn = await js(`return arguments[0].querySelector('button[title^="SFTP"]')`, { [ELEM]: tab });
    await clickEl(btn[ELEM]);
    await inWindow("SFTP", async () => {
      await dialogFrame(...scaled(880, 560));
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

  // AI assistants (D43). The assistant is simulated: a small MCP client (below) on the real
  // `cernux mcp` bridge, with the key Cernux gives it; its commands are scripted here.
  const hostMenu = async (name, item) => {
    const row = await waitFor(() => byText(".sidebar .host", name), name);
    await point(row);
    await js(`const r=arguments[0].getBoundingClientRect(); arguments[0].dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:r.x+20,clientY:r.y+10}));`, { [ELEM]: row });
    await sleep(600);
    await clickText(".context-menu button", item);
  };
  // The Edit host window's size for the video, wide enough for a row of AI settings (remembered
  // by Cernux); not recorded.
  await hostMenu("web02", "Edit");
  await inWindow("Edit", async () => {
    await dialogFrame(...scaled(760, 560));
    await sleep(2500); // window positions are written every 2 s
    await closeSelf();
  });
  await rest(80);
  await sleep(800);
  let aiKey = null;
  await scene("ai-add", async () => {
    await clickCss('.side-actions button[aria-label="Settings"]');
    await inWindow("Settings", async () => {
      await settingsFrame();
      await clickText(`${DLG} .settings-tabs button`, "AI assistants");
      await sleep(900);
      // Claude Code is the first choice; its name in Cernux defaults to it.
      await point(await waitFor(async () => (await find(`${DLG} select[aria-label="Which assistant"]`))[0], "which assistant"), 600);
      await sleep(900);
      await clickEl(await waitFor(async () => (await find(`${DLG} .ai-tab .row button`))[0], "Add"));
      const snippet = await waitFor(() => byText(`${DLG} .ai-snippet`, "CERNUX_AI_KEY="), "its setup, with its key");
      aiKey = /CERNUX_AI_KEY=([0-9a-f]{64})/.exec(await text(snippet))[1];
      await waitFor(() => byText(`${DLG} .hint`, "Listening"), "listening");
      await sleep(900);
      await point(await byText(`${DLG} .hint`, "Listening"), 500);
      await sleep(1200);
      await point(snippet, 600);
      await sleep(1000);
      const copy = await waitFor(() => js(`return [...document.querySelectorAll(".ai-step button")].find((b) => b.textContent === "Copy") ?? null`), "Copy");
      await clickEl(copy[ELEM]);
      await sleep(1600);
      shot("ai-settings");
      await closeSelf();
    });
    await sleep(600);
  });

  const editHost = async (name, fn) => {
    await hostMenu(name, "Edit");
    await inWindow("Edit", async () => {
      await sleep(900);
      await fn();
      await clickText(`${DLG} button`, "Save");
    });
    await sleep(700);
  };
  const aiSelect = (label) => waitFor(() => js(`return document.querySelector('select[aria-label="' + arguments[0] + '"]')`, label), label).then((e) => e[ELEM]);
  await scene("ai-host", async () => {
    // db01 (the database): hidden from the assistant.
    await editHost("db01", async () => {
      const sel = await aiSelect("What Claude Code may do");
      await point(sel, 600);
      await sleep(1200);
      await setSelect(sel, "forbidden");
      await sleep(1600);
      shot("ai-host");
      await sleep(400);
    });
  });

  // The assistant connects (as Claude Code would once set up), and asks to run a command on web01.
  const mcp = spawn(APP, ["mcp"], { env: { ...process.env, CERNUX_AI_KEY: aiKey }, stdio: ["pipe", "pipe", "inherit"] });
  const pending = new Map();
  let chatWin = null;
  let mcpBuf = "", mcpNext = 1;
  mcp.stdout.on("data", (d) => {
    mcpBuf += d;
    for (let i; (i = mcpBuf.indexOf("\n")) >= 0; ) {
      const line = mcpBuf.slice(0, i);
      mcpBuf = mcpBuf.slice(i + 1);
      if (!line.trim()) continue;
      const m = JSON.parse(line);
      pending.get(m.id)?.(m);
      pending.delete(m.id);
    }
  });
  const mcpRequest = (method, params) =>
    new Promise((res, rej) => {
      const id = mcpNext++;
      const t = setTimeout(() => rej(new Error(`MCP: no answer to ${method}`)), 120000);
      pending.set(id, (m) => (clearTimeout(t), res(m)));
      mcp.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    });
  const aiCall = async (name, args = {}) => {
    const r = await mcpRequest("tools/call", { name, arguments: args });
    return (r.result?.content ?? []).map((c) => c.text).join("\n");
  };
  try {
    await mcpRequest("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "", version: "" } });
    mcp.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
    const web01 = await waitFor(() => byText(".tabs .tab", "deploy@web01"), "web01 tab");
    const fullSid = await js("return arguments[0].dataset.sid", { [ELEM]: web01 });
    const sid01 = fullSid.slice(0, 8);
    /** My web01 tab (the assistant's own tab, next to it, has a similar title). */
    const myTab = () => js(`return document.querySelector('.tabs .tab[data-sid="' + arguments[0] + '"]')`, fullSid).then((e) => e[ELEM]);
    await clickEl(web01, { ms: 80 });
    await rest(80);
    await sleep(500);
    let ran = null;
    await scene("ai-ask", async () => {
      await sleep(1200);
      ran = aiCall("run_command", { session: sid01, command: "df -h /", reason: "Check the free disk space on web01" });
      const bar = await waitFor(() => byText(".ai-bar", "asks to use"), "the question, the first time", 30000);
      await sleep(1400);
      await point(bar, 600);
      await sleep(1600);
      await clickText(".ai-bar button", "I approve each one", { ms: 500, after: 700 });
      await clickText(".ai-bar button", "Read", { ms: 500, after: 900 });
      shot("ai-consent");
      await point(await byText(".ai-bar .small", "Saved for this host"), 500);
      await sleep(1200);
      await clickText(".ai-bar button", "Allow", { ms: 500 });
      await waitFor(async () => !(await byText(".ai-bar", "asks to use")), "answered");
      await sleep(900);
    });
    await scene("ai-run", async () => {
      // Its own tab opened next to mine; the command waits for me there.
      await point(await waitFor(() => byText(".tabs .tab", "Claude Code"), "its tab"), 600);
      await sleep(1000);
      await clickText(".ai-notice button", "Show it");
      await waitFor(() => byText(".ai-bar.approval", "wants to run"), "the command, for approval");
      await sleep(900);
      await point((await find(".ai-bar.approval .ai-cmd"))[0], 600);
      await sleep(1400);
      await point(await byText(".ai-bar.approval .ai-reason", "Check the free disk space"), 500);
      await sleep(1300);
      shot("ai-approval");
      await clickText(".ai-bar.approval button", "Run", { ms: 500 });
      await ran;
      await waitFor(async () => (await termText()).includes("Use%"), "its output");
      await rest(500);
      await sleep(2200);
    });
    // Not recorded: my tab again, Cernux in the upper part of the screen and the conversation with
    // the assistant below it (a plain terminal window that shows a file; its words are scripted
    // here, what it reads is real).
    await clickEl(await js(`return arguments[0].querySelector(".tab-title") ?? arguments[0]`, { [ELEM]: await myTab() }).then((e) => e[ELEM]), { ms: 80 });
    await terminalType("clear", { fast: true });
    await wd("POST", s("/window/rect"), { x: 0, y: 0, width: SCREEN.w / 2, height: 545 });
    const CHAT = "/tmp/chat.txt";
    writeFileSync(CHAT, "");
    chatWin = spawn("xterm", ["-T", "AI assistant", "-fa", "DejaVu Sans Mono", "-fs", "17", "-bg", "#101915", "-fg", "#E4EFE6", "-xrm", "*color10: #97D8A7", "-xrm", "*color11: #DCC18D", "-xrm", "*color8: #8FA396", "-b", "14", "+sb", "-e", "sh", "-c", `printf '\\033[?25l'; stty -echo; exec tail -n +1 -s 0.05 -f ${CHAT}`], { stdio: "inherit" });
    const chatId = await waitFor(() => {
      try {
        return xdo("search", "--onlyvisible", "--name", "^AI assistant$").split("\n")[0];
      } catch {
        return null;
      }
    }, "the conversation window");
    const top = 1150; // below Cernux and its title bar
    xdo("windowmove", chatId, 0, top);
    xdo("windowsize", chatId, SCREEN.w - 4, SCREEN.h - top - 52);
    const say = (t) => appendFileSync(CHAT, t);
    const GREEN = "\x1b[1;32m", GOLD = "\x1b[1;33m", DIM = "\x1b[90m", OFF = "\x1b[0m";
    await rest(80);
    await sleep(800);
    xdo("windowfocus", "--sync", xdo("search", "--onlyvisible", "--name", "^Cernux").split("\n")[0]);
    await scene("ai-watch", async () => {
      const t0 = Date.now();
      await terminalType("./backup.sh");
      await sleep(Math.max(0, 5200 - (Date.now() - t0))); // the caption is gone by then
      say(`${GREEN}You${OFF}     `);
      for (const ch of "Read my web01 terminal every 10 seconds until what is running there\n        finishes, and tell me if it went well.") {
        say(ch);
        await sleep(25 + Math.random() * 35);
      }
      await sleep(500);
      say(`\n\n${GOLD}Claude${OFF}  I'll watch it and tell you when it ends.\n`);
      let screen = "";
      for (let n = 0; ; n++) {
        if (n) await sleep(10000);
        screen = await aiCall("read_screen", { session: sid01, terminal: "user" });
        const lines = screen.split("\n").map((l) => l.trim());
        const done = lines.find((l) => l.startsWith("Backup finished"));
        const now = done ?? lines.filter((l) => /^\d\d:\d\d:\d\d /.test(l)).at(-1);
        if (!now) throw new Error(`nothing to report in: ${screen}`);
        say(`${DIM}        read web01  ${OFF}${now}\n`);
        if (done) break;
        if (n > 8) throw new Error("the job did not end");
      }
      if (!screen.includes("3 databases, 0 errors")) throw new Error(`unexpected end: ${screen}`);
      await sleep(1100);
      say(`\n${GOLD}Claude${OFF}  It finished and went well: 3 databases dumped and compressed, 0 errors.`);
      await sleep(4200);
      shot("ai-watch");
    });
    chatWin.kill();
    await wd("POST", s("/window/maximize"), {}).catch(() => {});
    await sleep(800);
    await scene("ai-stop", async () => {
      // Stop and Revoke sit on the tab, next to SFTP.
      const tab = await myTab();
      await clickEl(await js(`return arguments[0].querySelector(".tab-title") ?? arguments[0]`, { [ELEM]: tab }).then((e) => e[ELEM]), { ms: 500, after: 800 });
      await point(await js(`return arguments[0].querySelector(".tab-ai")`, { [ELEM]: tab }).then((e) => e[ELEM]), 600);
      await sleep(1300);
      await point(await js(`return arguments[0].querySelector(".ai-stop")`, { [ELEM]: tab }).then((e) => e[ELEM]), 400);
      await sleep(1000);
      await clickEl(await js(`return arguments[0].querySelector(".ai-revoke")`, { [ELEM]: tab }).then((e) => e[ELEM]), { ms: 400, after: 900 });
      await waitFor(async () => (await aiCall("list_sessions")).includes("not authorized yet"), "access taken back");
      await rest(500);
      await sleep(1800);
    });
  } finally {
    chatWin?.kill();
    mcp.stdin.end();
  }
  // Its terminal tab is closed again (not recorded).
  await sleep(800);
  const theirs = await byText(".tabs .tab", "Claude Code");
  if (theirs) {
    const close = await js(`return arguments[0].querySelector('button[title^="Disconnect and close"], button[title^="Close"]')`, { [ELEM]: theirs });
    if (close) await clickEl(close[ELEM], { ms: 80 });
  }
  await sleep(800);

  await scene("sources", async () => {
    await clickCss('.side-actions button[aria-label="Settings"]');
    await inWindow("Settings", async () => {
      await settingsFrame();
      await clickText(`${DLG} .settings-tabs button`, "Lists");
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

  await scene("import", async () => {
    await clickCss('.side-actions button[aria-label="Import"]');
    await inWindow("Import", async () => {
      await sleep(600);
      const ta = await waitFor(async () => (await find(`${DLG} textarea`))[0], "paste field");
      await clickEl(ta);
      await setTextarea(ta, INVENTORY);
      await sleep(900);
      const ctx = await inputByLabel("Context");
      await point(ctx);
      await setSelect(ctx, "__new");
      await sleep(400);
      const name = await inputByLabel("New context name");
      await clickEl(name);
      await typeSlow(name, "Lab");
      const list = await inputByLabel("List name");
      await clickEl(list);
      await typeSlow(list, "lab.ini");
      await sleep(400);
      shot("import");
      await clickText(`${DLG} button`, "Import");
      await sleep(1800);
      await clickText(`${DLG} button`, "Done");
    });
    await waitFor(() => byText(".sidebar .host", "10.40.0.11"), "lab hosts in the sidebar");
    await point(await byText(".sidebar .group-head", "lab.ini"));
    await sleep(1800);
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
      const al = await inputByLabel("Auto-lock (idle minutes)");
      await clickEl(al);
      await setInput(al, "");
      await typeSlow(al, "5");
      await sleep(600);
      await keys(ENTER);
      await sleep(900);
      shot("autolock");
      await sleep(900);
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
  await clickEl(await waitFor(() => byText(".tabs .tab", "deploy@web01"), "web01 tab"), { ms: 100 });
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
  if (!(e instanceof Done)) {
    console.log("FAILED:", e.message);
    try {
      shot("failure", "debug");
    } catch {}
    process.exitCode = 1;
  }
} finally {
  await recStop().catch(() => {});
  if (sid) await wd("DELETE", `/session/${sid}`).catch(() => {});
}
