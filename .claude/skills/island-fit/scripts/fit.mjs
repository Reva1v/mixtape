// Shoots Mixtape's demo scenes the way Droplet Island shows them (a frame, `?host=island`) and in Mixtape's own
// window, headless and muted, and reports what does not fit. Run from anywhere:
//   node .claude/skills/island-fit/scripts/fit.mjs [options] <scene>...
// A scene is the mock's query: `scene=about`, `scene=aboutpage&about=long`, `lang=en&scene=eq&eq=expert`, and optional
// steps after `@`: `scene=aboutpage@scroll=600`, `scene=home@click=[data-player-more]` (a CSS selector), several with `@`.
// Options: --out <dir> (default: a new temp folder), --views island,window,small (default island,window),
//   phone (384x830), phone-small (360x640), phone-text (360x640, text 130 %) shoot ../mixtape-android with its own scenes,
//   --lang ru|uk|en (default ru; `lang=` in a scene wins), --reduced (prefers-reduced-motion).
// Always checks that every command of the session has its permission in the island. Exit 1: something was found.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "../../../..");
const ISLAND = resolve(REPO, "../../Droplet-projects/droplet-island");
const PHONE = resolve(REPO, "../mixtape-android");
// Width, height, what the view adds to the query; the phone ones shoot the phone app's own interface.
const VIEWS = {
  island: [900, 600, "&host=island"],
  window: [1280, 800, ""],
  small: [940, 600, ""],
  phone: [384, 830, "&frame=off"],
  "phone-small": [360, 640, "&frame=off"],
  "phone-text": [360, 640, "&frame=off&text=130"],
};
const isPhone = (view) => view.startsWith("phone");
const CHROME = ["C:/Program Files/Google/Chrome/Application/chrome.exe", "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe"].find(existsSync);

const opt = { out: "", views: "island,window", lang: "ru", reduced: false };
const scenes = [];
for (let a = process.argv.slice(2), i = 0; i < a.length; i++) {
  if (a[i] === "--reduced") opt.reduced = true;
  else if (a[i].startsWith("--") && a[i].slice(2) in opt) opt[a[i].slice(2)] = a[++i];
  else scenes.push(a[i]);
}
const views = opt.views.split(",");
if (views.some((v) => !VIEWS[v])) throw new Error(`--views: ${Object.keys(VIEWS).join(", ")}`);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const freePort = () =>
  new Promise((r) => {
    const s = createServer().listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => r(port));
    });
  });
let bad = 0;
const problem = (text) => (bad++, console.log(`  ! ${text}`));

/** Commands the interface can call that the island would refuse. */
function permissions() {
  const caps = join(ISLAND, "src-tauri/capabilities/mixtape-embed.json");
  if (!existsSync(caps)) return console.log(`permissions: not checked, no ${caps}`);
  const src = readFileSync(join(REPO, "crates/session/src/lib.rs"), "utf8").match(/generate_handler!\[([\s\S]*?)\n\s*\]\)/)?.[1] ?? "";
  // What a feature switches on (`#[cfg(feature = "rooms")]`) the island does not build.
  const commands = src.replace(/\/\/.*/g, "").replace(/#\[cfg[^\n]*\]\s*[\w:]+,?/g, "").split(",").map((c) => c.trim().split("::").at(-1)).filter(Boolean);
  if (commands.length < 50) return problem("permissions: the list of commands was not understood, fix permissions() in fit.mjs");
  const allowed = readFileSync(caps, "utf8");
  const missing = commands.filter((c) => !allowed.includes(`"mixtape:allow-${c.replaceAll("_", "-")}"`));
  console.log(`permissions: ${commands.length} commands, missing in the island: ${missing.length}`);
  if (missing.length) problem(missing.join(", "));
}

/** One headless browser with one page. Separate browsers, not tabs: Chrome freezes the animations of a hidden tab. */
async function browser(profile) {
  const port = await freePort();
  const args = ["--headless=new", "--mute-audio", "--no-first-run", `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, "about:blank"];
  const proc = spawn(CHROME, args, { stdio: "ignore" });
  let tab;
  for (let i = 0; i < 80 && !tab; i++) {
    tab = await fetch(`http://127.0.0.1:${port}/json`).then((r) => r.json()).then((l) => l.find((t) => t.type === "page"), () => null);
    if (!tab) await sleep(150);
  }
  if (!tab) throw new Error("the browser did not start");
  const ws = new WebSocket(tab.webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  const waiting = new Map();
  const on = { errors: [], paused: null };
  let id = 0;
  const call = (method, params = {}) =>
    new Promise((r) => {
      waiting.set(++id, r);
      ws.send(JSON.stringify({ id, method, params }));
    });
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id) waiting.get(m.id)?.(m.result ?? {});
    else if (m.method === "Runtime.exceptionThrown") on.errors.push(m.params.exceptionDetails.exception?.description?.split("\n")[0]);
    else if (m.method === "Fetch.requestPaused") on.paused?.(m.params);
  };
  const run = async (expression) => {
    const r = await call("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? "evaluate failed");
    return r.result?.value;
  };
  await call("Runtime.enable");
  await call("Page.enable");
  if (opt.reduced) await call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  return { call, run, on, stop: () => proc.kill() };
}

// Runs in the page; `d` is the document of the interface itself.
const DOC = "(document.querySelector('iframe#mixtape')?.contentDocument ?? document)";
const SETTLED = `(async () => {
  const d = ${DOC}, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  let still = 0;
  // What moves for over 1.5 s in one place (the progress bar of a playing track) never ends: not waited for.
  const seen = new Map();
  for (let i = 0; i < 60 && still < 4; i++) {
    await sleep(150);
    const moving = new Set(d.getAnimations().filter((a) => a.playState === 'running' && a.effect?.getComputedTiming().endTime !== Infinity).map((a) => a.effect.target));
    for (const e of moving) seen.set(e, (seen.get(e) ?? 0) + 1);
    const busy = [...moving].some((e) => seen.get(e) <= 10);
    still = d.body?.querySelector('button') && !busy ? still + 1 : 0;
  }
  return still >= 4;
})()`;
const LOOK = `(() => {
  const d = ${DOC}, w = d.defaultView, out = [];
  const name = (e) => (e.getAttribute('aria-label') || e.textContent).trim().replace(/\\s+/g, ' ').slice(0, 40);
  const shown = (e) => { const r = e.getBoundingClientRect(), s = w.getComputedStyle(e); return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && e.checkVisibility({ opacityProperty: true }); };
  // A horizontal carousel or a scrolled list may run past the edge; the page itself may not.
  const scrolls = (e) => { for (let p = e.parentElement; p; p = p.parentElement) if (p.scrollWidth > p.clientWidth + 1 && /auto|scroll|hidden/.test(w.getComputedStyle(p).overflowX) && p !== d.body && p !== d.documentElement) return true; return false; };
  const scroller = (e) => { for (let p = e.parentElement; p; p = p.parentElement) if (p.scrollHeight > p.clientHeight + 1 && /auto|scroll/.test(w.getComputedStyle(p).overflowY)) return p; return null; };
  for (const e of d.querySelectorAll('button, a, input, h1, h2, h3, [role=tablist]')) {
    if (!shown(e)) continue;
    const r = e.getBoundingClientRect();
    if ((r.right > w.innerWidth + 1 || r.left < -1) && !scrolls(e)) out.push('past the edge: ' + name(e));
  }
  if (d.documentElement.scrollWidth > w.innerWidth + 1) out.push('the page scrolls sideways');
  // An overlay over (nearly) everything hides what is under it on purpose; so does a button in a button's place.
  const overlay = (e) => { for (let p = e; p && p !== d.body; p = p.parentElement) { const r = p.getBoundingClientRect(); if (/fixed|absolute/.test(w.getComputedStyle(p).position) && r.width * r.height > 0.55 * w.innerWidth * w.innerHeight && !main.contains(p)) return true; } return false; };
  const main = d.querySelector('main') ?? d.createElement('i');
  // The buttons along the top edge must be on top and free.
  for (const b of d.querySelectorAll('button')) {
    const r = b.getBoundingClientRect();
    if (!shown(b) || b.disabled || r.top > 60 || r.bottom < 0 || r.right < 0 || r.left > w.innerWidth) continue;
    const top = d.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    if (top && !b.contains(top) && !top.contains(b) && !top.closest('button') && !overlay(top) && !scroller(b)) out.push('covered: ' + name(b) + ' by ' + (name(top) || top.tagName));
  }
  const texts = d.createTreeWalker(d.body, NodeFilter.SHOW_TEXT);
  const corner = [...d.querySelectorAll('button')].filter((b) => { const r = b.getBoundingClientRect(); if (!shown(b) || scroller(b) || r.top > 60 || r.width > 60) return false; const at = d.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return !!at && b.contains(at); });
  while (texts.nextNode()) {
    const n = texts.currentNode, e = n.parentElement;
    if (!n.data.trim() || !e || !shown(e) || scroller(e)?.scrollTop > 0) continue;
    const range = d.createRange(); range.selectNodeContents(n);
    // A cut line («Neon Har…») is as wide as its box, not as its words.
    const all = range.getBoundingClientRect(), box = e.getBoundingClientRect(), cut = w.getComputedStyle(e).overflowX !== 'visible';
    const r = cut ? { left: Math.max(all.left, box.left), right: Math.min(all.right, box.right), top: all.top, bottom: all.bottom, height: all.height } : all;
    const seen = [r.left + 2, r.right - 2].some((x) => { const at = d.elementFromPoint(x, r.top + r.height / 2); return at && (e.contains(at) || at.contains(e)) && at !== d.documentElement; });
    if (!seen) continue;
    for (const b of corner) { const c = b.getBoundingClientRect(); if (!b.contains(e) && r.left < c.right - 1 && r.right > c.left + 1 && r.top < c.bottom - 1 && r.bottom > c.top + 1) out.push('text under the button «' + name(b) + '»: ' + n.data.trim().slice(0, 40)); }
  }
  return [...new Set(out)];
})()`;

async function shoot(b, base, view, scene, file) {
  const [query, ...steps] = scene.split("@");
  const [w, h, extra] = VIEWS[view];
  const url = `${base}/?mock&${query}${/(^|&)lang=/.test(query) ? "" : `&lang=${opt.lang}`}${extra}`;
  b.on.errors.length = 0;
  await b.call("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: isPhone(view) ? 2 : 1, mobile: isPhone(view) });
  if (view === "island") {
    // The island's page: same origin here, so the script can look inside.
    const html = `<body style="margin:0;background:#000"><iframe id="mixtape" style="border:0;width:${w}px;height:${h}px" src="${url.replaceAll("&", "&amp;")}"></iframe>`;
    b.on.paused = (p) =>
      b.call("Fetch.fulfillRequest", { requestId: p.requestId, responseCode: 200, responseHeaders: [{ name: "content-type", value: "text/html" }], body: Buffer.from(html).toString("base64") });
    await b.call("Fetch.enable", { patterns: [{ urlPattern: "*/__island" }] });
    await b.call("Page.navigate", { url: `${base}/__island` });
  } else {
    await b.call("Fetch.disable");
    await b.call("Page.navigate", { url });
  }
  await sleep(300);
  let settled = await b.run(SETTLED);
  for (const step of steps) {
    const at = step.indexOf("=");
    const [kind, value] = [step.slice(0, at), step.slice(at + 1)];
    const done =
      kind === "scroll"
        ? await b.run(`(() => { const d = ${DOC}; let n = 0; for (const e of d.querySelectorAll('*')) if (e.scrollHeight > e.clientHeight + 40 && /auto|scroll/.test(d.defaultView.getComputedStyle(e).overflowY)) { e.scrollTop = ${Number(value)}; n++; } return n; })()`)
        : kind === "click" && (await b.run(`(() => { const e = ${DOC}.querySelector(${JSON.stringify(value)}); e?.click(); return !!e; })()`));
    if (!done) problem(`step ${step}: nothing to do it on`);
    settled = await b.run(SETTLED);
  }
  const shot = await b.call("Page.captureScreenshot", { format: "png" });
  writeFileSync(file, Buffer.from(shot.data, "base64"));
  const found = await b.run(LOOK);
  console.log(`${file}`);
  if (!settled) problem("still moving after 9 s (or nothing was drawn)");
  for (const f of found) problem(f);
  for (const e of new Set(b.on.errors)) problem(`error: ${e}`);
}

if (views.some((v) => !isPhone(v))) permissions();
if (scenes.length) {
  if (!CHROME) throw new Error("no Chrome or Edge found");
  const out = resolve(opt.out || mkdtempSync(join(tmpdir(), "island-fit-")));
  mkdirSync(out, { recursive: true });
  const profiles = mkdtempSync(join(tmpdir(), "island-fit-chrome-"));
  const servers = [];
  /** Starts the interface in `cwd`; its address. */
  async function serve(cwd) {
    const port = await freePort();
    servers.push(spawn(process.execPath, ["node_modules/vite/bin/vite.js", "--port", String(port), "--strictPort", "--host", "127.0.0.1"], { cwd, stdio: "ignore" }));
    const base = `http://127.0.0.1:${port}`;
    for (let i = 0; i < 100; i++) {
      if (await fetch(base).then((r) => r.ok, () => false)) return base;
      await sleep(200);
    }
    throw new Error(`vite did not start in ${cwd}`);
  }
  const jobs = scenes.flatMap((s) => views.map((v) => [v, s]));
  const browsers = [];
  try {
    const pc = views.some((v) => !isPhone(v)) && (await serve(join(REPO, "ui")));
    const phone = views.some(isPhone) && (await serve(PHONE));
    for (let i = 0; i < Math.min(3, jobs.length); i++) browsers.push(await browser(join(profiles, String(i))));
    // The first page of a cold server loads for long and may reload itself: spend it before the shots.
    for (const base of [pc, phone].filter(Boolean)) {
      await browsers[0].call("Page.navigate", { url: `${base}/?mock&scene=home` });
      let drawn = false;
      for (let i = 0; i < 8 && !drawn; i++) drawn = await sleep(1000).then(() => browsers[0].run(SETTLED)).catch(() => false);
      if (!drawn) throw new Error(`nothing is drawn at ${base}: look at \`pnpm dev\` there`);
    }
    let next = 0;
    await Promise.all(
      browsers.map(async (b) => {
        while (next < jobs.length) {
          const n = next++;
          const [v, s] = jobs[n];
          const name = `${String(n + 1).padStart(2, "0")}-${v}-${s.replace(/scene=|lang=/g, "").replace(/[^\w.-]+/g, "-").slice(0, 60)}.png`;
          await shoot(b, isPhone(v) ? phone : pc, v, s, join(out, name)).catch((e) => problem(`${v} ${s}: ${e.message}`));
        }
      }),
    );
  } finally {
    browsers.forEach((b) => b.stop());
    servers.forEach((s) => s.kill());
    await sleep(500);
    try {
      rmSync(profiles, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
    } catch {}
  }
}
console.log(bad ? `found: ${bad}` : "nothing found");
process.exit(bad ? 1 : 0);
