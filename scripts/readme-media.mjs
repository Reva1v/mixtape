// Shoots the pictures and the GIFs of both READMEs (this repo and ../mixtape-android) from the demo data:
// invented artists, generated covers, headless and muted. Run from anywhere, about two minutes:
//   node scripts/readme-media.mjs [pc] [phone] [stills] [gif]     (nothing named: all of it)
// Needs Chrome and ffmpeg. Overwrites docs/images, docs/media here and docs/screenshots in the phone's repo.
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const PHONE = resolve(REPO, "../mixtape-android");
const CHROME = "C:/Program Files/Google/Chrome/Application/chrome.exe";
const asked = process.argv.slice(2);
const wants = (a, b) => !asked.includes(b) || asked.includes(a);
const pc = wants("pc", "phone"), phone = wants("phone", "pc"), stills = wants("stills", "gif"), gifs = wants("gif", "stills");

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const tmp = mkdtempSync(join(tmpdir(), "readme-media-"));
const children = [];
const freePort = () =>
  new Promise((r) => {
    const s = createServer().listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => r(port));
    });
  });

async function serve(cwd) {
  const port = await freePort();
  children.push(spawn(process.execPath, ["node_modules/vite/bin/vite.js", "--port", String(port), "--strictPort", "--host", "127.0.0.1"], { cwd, stdio: "ignore" }));
  const base = `http://127.0.0.1:${port}`;
  for (let i = 0; i < 100; i++) {
    if (await fetch(base).then((r) => r.ok, () => false)) return base;
    await sleep(200);
  }
  throw new Error(`no dev server for ${cwd}`);
}

async function browser() {
  const port = await freePort();
  children.push(spawn(CHROME, ["--headless=new", "--mute-audio", "--no-first-run", "--hide-scrollbars", `--remote-debugging-port=${port}`, `--user-data-dir=${join(tmp, "chrome")}`, "about:blank"], { stdio: "ignore" }));
  let tab;
  for (let i = 0; i < 80 && !tab; i++) {
    tab = await fetch(`http://127.0.0.1:${port}/json`).then((r) => r.json()).then((l) => l.find((t) => t.type === "page"), () => null);
    if (!tab) await sleep(150);
  }
  const ws = new WebSocket(tab.webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  const waiting = new Map();
  let id = 0;
  const b = { frame: null };
  b.call = (method, params = {}) =>
    new Promise((r) => {
      waiting.set(++id, r);
      ws.send(JSON.stringify({ id, method, params }));
    });
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id) return waiting.get(m.id)?.(m.result ?? {});
    if (m.method === "Page.screencastFrame") {
      b.frame?.(m.params);
      void b.call("Page.screencastFrameAck", { sessionId: m.params.sessionId });
    }
  };
  b.run = async (expression) => {
    const r = await b.call("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? "evaluate failed");
    return r.result?.value;
  };
  await b.call("Page.enable");
  await b.call("Runtime.enable");
  return b;
}

const GRADIENT = "linear-gradient(125deg,#262c3e,#687696)";
/** A page of the server's own origin holding `apps` ({ url, x, y, w, h, scale, radius }) on the gradient. */
async function stage(b, base, { w, h, dpr = 1, apps, background = GRADIENT, touch = false }) {
  await b.call("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: dpr, mobile: false });
  await b.call("Emulation.setTouchEmulationEnabled", { enabled: touch });
  await b.call("Page.navigate", { url: `${base}/readme-stage-404.txt` });
  await sleep(500);
  const frames = apps
    .map(
      (a, i) =>
        `<div style="position:absolute;left:${a.x}px;top:${a.y}px;width:${a.w * a.scale}px;height:${a.h * a.scale}px;border-radius:${a.radius ?? 12}px;overflow:hidden;background:#000;box-shadow:0 18px 50px rgb(0 0 0/.45);transition:opacity .45s;opacity:${a.hidden ? "0;pointer-events:none" : 1}" id="box${i}"><iframe id="app${i}" style="border:0;width:${a.w}px;height:${a.h}px;transform:scale(${a.scale});transform-origin:0 0"></iframe></div>`,
    )
    .join("");
  await b.run(`(() => {
    document.documentElement.innerHTML = '<head></head><body></body>';
    document.body.style.cssText = 'margin:0;overflow:hidden;height:100vh;background:${background};font-family:Inter,"Segoe UI",sans-serif;color:#fff';
    document.body.innerHTML = ${JSON.stringify(frames)} + '<div id="cap" style="position:absolute;transition:opacity .3s;text-align:center"></div><div id="cur" style="position:absolute;left:0;top:0;z-index:9;pointer-events:none;opacity:0"></div>';
  })()`);
  // Loaded, painted and at rest: only what moves for ever (the progress) may still run.
  // One after another: a cold dev server serves hundreds of modules to each.
  for (let i = 0; i < apps.length; i++) {
    await b.run(`void (document.getElementById('app${i}').src = ${JSON.stringify(apps[i].url)})`);
    const ok = await b.run(`(async () => {
      for (let n = 0; n < 400; n++) {
        const d = document.getElementById('app${i}').contentDocument;
        if (d?.querySelector('button') && [...d.images].every((m) => m.complete || m.loading === 'lazy')) return true;
        await new Promise((r) => setTimeout(r, 200));
      }
      const d = document.getElementById('app${i}').contentDocument;
      return [d?.location.href, d?.querySelectorAll('button').length, d?.images.length].join(' ');
    })()`);
    if (ok !== true) throw new Error(`the scene did not load: ${ok}`);
  }
  await sleep(2200);
}

async function still(b, file) {
  const { data } = await b.call("Page.captureScreenshot", { format: "png" });
  mkdirSync(dirname(file), { recursive: true });
  const raw = join(tmp, "still.png");
  writeFileSync(raw, Buffer.from(data, "base64"));
  // 256 colours with dithering: a third of the size and the same to the eye.
  execFileSync("ffmpeg", ["-v", "error", "-y", "-i", raw, "-vf", "split[a][b];[a]palettegen=stats_mode=full[p];[b][p]paletteuse=dither=sierra2_4a", file]);
  console.log(`${file}  ${Math.round(statSync(file).size / 1024)} KB`);
}

/** Records what `play` does into a GIF. */
async function gif(b, file, { width, fps }, play) {
  const shots = [];
  b.frame = (f) => {
    const name = join(tmp, `f${String(shots.length).padStart(5, "0")}.jpg`);
    writeFileSync(name, Buffer.from(f.data, "base64"));
    shots.push({ name, at: f.metadata.timestamp });
  };
  await b.call("Page.startScreencast", { format: "jpeg", quality: 95, everyNthFrame: 1 });
  await play();
  // A still ending sends no frames: the last one is held until here.
  shots.push({ name: shots.at(-1).name, at: Math.max(Date.now() / 1000, shots.at(-1).at) });
  await b.call("Page.stopScreencast");
  b.frame = null;
  const list = shots.map((s, i) => `file '${s.name.replaceAll("\\", "/")}'\nduration ${Math.max(0.001, (shots[i + 1]?.at ?? s.at + 0.1) - s.at).toFixed(4)}`).join("\n");
  writeFileSync(join(tmp, "list.txt"), list);
  mkdirSync(dirname(file), { recursive: true });
  const look = `fps=${fps},scale=${width}:-1:flags=lanczos`;
  execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "concat", "-safe", "0", "-i", join(tmp, "list.txt"), "-vf", `${look},split[a][b];[a]palettegen=max_colors=160:stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle`, file]);
  console.log(`${file}  ${Math.round(statSync(file).size / 1024)} KB, ${(shots.at(-1).at - shots[0].at).toFixed(1)} s, ${shots.length} frames`);
}

const inApp = (i, js) => `(() => { const d = document.getElementById('app${i}').contentDocument, w = d.defaultView; ${js} })()`;
/** The middle of an element of app `i`, on the stage. */
async function at(b, i, find) {
  let p;
  // A menu may still be on its way.
  for (let n = 0; n < 40 && !p; n++) {
    if (n) await sleep(100);
    p = await b.run(`(() => { const f = document.getElementById('app${i}'), d = f.contentDocument, e = ${find}; if (!e) return null; const r = e.getBoundingClientRect(), o = f.getBoundingClientRect(), k = o.width / f.offsetWidth; return [o.left + (r.left + r.width / 2) * k, o.top + (r.top + r.height / 2) * k]; })()`);
  }
  if (!p) throw new Error(`nothing found: ${find}`);
  return p;
}
const ease = (x) => (x < 0.5 ? 4 * x ** 3 : 1 - (-2 * x + 2) ** 3 / 2);

async function pcGif(b, base) {
  const W = 1000, H = 690, scale = 0.7, x = (W - 1280 * scale) / 2;
  const app = (q, hidden) => ({ url: `${base}/?mock&lang=en&${q}`, x, y: 22, w: 1280, h: 800, scale, radius: 10, hidden });
  await stage(b, base, { w: W, h: H, apps: [app("scene=home"), app("scene=home&room=hosting", true)], background: "radial-gradient(120% 90% at 50% 0,#33413a,#0b0d0c)" });
  await b.run(`(() => { const c = document.getElementById('cur'); c.style.opacity = 1; c.innerHTML = '<svg width="22" height="22" viewBox="0 0 24 24"><path d="M4 2l15 11-7 1-3 7z" fill="#111" stroke="#fff" stroke-width="1.6"/></svg>'; const k = document.getElementById('cap'); k.style.cssText += ';left:0;right:0;top:${22 + 800 * scale + 20}px'; })()`);
  let pos = [W * 0.6, H * 0.55];
  const mouse = (type, more = {}) => b.call("Input.dispatchMouseEvent", { type, x: pos[0], y: pos[1], button: "none", ...more });
  const move = async (to, ms = 600, held = false) => {
    const from = pos, t0 = performance.now();
    for (let k = 0; k < 1; ) {
      k = Math.min(1, (performance.now() - t0) / ms);
      pos = [from[0] + (to[0] - from[0]) * ease(k), from[1] + (to[1] - from[1]) * ease(k)];
      await Promise.all([mouse("mouseMoved", held ? { button: "left", buttons: 1 } : {}), b.run(`void (document.getElementById('cur').style.transform = 'translate(${pos[0]}px,${pos[1]}px)')`)]);
      await sleep(12);
    }
  };
  const press = () => mouse("mousePressed", { button: "left", buttons: 1, clickCount: 1 });
  const release = () => mouse("mouseReleased", { button: "left", clickCount: 1 });
  const click = async (find, ms) => {
    await move(await at(b, 0, find), ms);
    await press();
    await sleep(60);
    await release();
  };
  const say = async (title, text) => {
    await b.run(`void (document.getElementById('cap').style.opacity = 0)`);
    await sleep(220);
    await b.run(`(() => { const k = document.getElementById('cap'); k.innerHTML = ${JSON.stringify(`<div style="font-size:21px;font-weight:650">${title}</div><div style="font-size:14.5px;margin-top:5px;color:#b9c2bd">${text}</div>`)}; k.style.opacity = 1; })()`);
  };
  await move(pos, 1);
  await gif(b, join(REPO, "docs/media/mixtape-promo.gif"), { width: 860, fps: 12 }, async () => {
    await say("A home that feels alive", "Your library and YouTube Music shelves, tinted by the cover that’s playing");
    await move(await at(b, 0, `[...d.querySelectorAll('main img, main canvas')][7] ?? d.querySelector('main button')`), 700);
    await sleep(900);
    await say("Your buttons, your order", "Choose what stands in the player bar and drag it into place");
    await click(`d.querySelector('[data-player-more]')`, 700);
    await sleep(550);
    await click(`[...d.querySelectorAll('[role=menuitem]')].at(-1)`, 450);
    await sleep(700);
    await click(`d.querySelector('[data-bar-row=eq] [role=switch]')`, 500);
    await sleep(700);
    await move(await at(b, 0, `d.querySelector('[data-bar-move=eq]')`), 450);
    const top = await at(b, 0, `d.querySelector('[data-bar-row=shuffle]')`);
    await press();
    await move([pos[0], top[1]], 900, true);
    await sleep(250);
    await release();
    await sleep(900);
    await b.run(inApp(0, "d.body.dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true }))"));
    await sleep(350);
    await say("Lyrics that keep time", "The full-screen player, synced line by line");
    await b.run(inApp(0, "d.body.dispatchEvent(new w.KeyboardEvent('keydown', { key: 't', code: 'KeyT', bubbles: true }))"));
    await sleep(3000);
    await say("Listen together", "Send one link: friends hear the same moment, and nobody sees an IP address");
    await b.run(`(() => { document.getElementById('box1').style.opacity = 1; document.getElementById('cur').style.opacity = 0; })()`);
    await sleep(3000);
  });
}

async function phoneGif(b, base) {
  const W = 420, H = 860, scale = 0.93, x = (W - 384 * scale) / 2, y = 20;
  await stage(b, base, { w: W, h: H, touch: true, apps: [{ url: `${base}/?mock&frame=off&lang=en&scene=home`, x, y, w: 384, h: 812, scale, radius: 30 }] });
  await b.run(`(() => { const k = document.getElementById('cap'); k.style.cssText += ';left:0;right:0;bottom:22px;font-size:16px;font-weight:650'; document.getElementById('cur').innerHTML = '<div style="width:34px;height:34px;margin:-17px;border-radius:50%;background:rgb(255 255 255/.45);box-shadow:0 0 0 1.5px rgb(255 255 255/.7)"></div>'; })()`);
  const say = (text) => b.run(`void (document.getElementById('cap').textContent = ${JSON.stringify(text)})`);
  const touch = (type, p) => b.call("Input.dispatchTouchEvent", { type, touchPoints: p ? [{ x: p[0], y: p[1] }] : [] });
  const dot = (p) => b.run(`(() => { const c = document.getElementById('cur'); c.style.opacity = ${p ? 1 : 0}; ${p ? `c.style.transform = 'translate(${p[0]}px,${p[1]}px)'` : ""}; })()`);
  const swipe = async (from, dx, dy, ms) => {
    await Promise.all([touch("touchStart", from), dot(from)]);
    const t0 = performance.now();
    for (let k = 0; k < 1; ) {
      k = Math.min(1, (performance.now() - t0) / ms);
      const p = [from[0] + dx * ease(k), from[1] + dy * ease(k)];
      await Promise.all([touch("touchMove", p), dot(p)]);
      await sleep(12);
    }
    await touch("touchEnd");
    await dot(null);
  };
  const card = () => at(b, 0, `d.querySelector('.lift')`);
  await gif(b, join(PHONE, "docs/screenshots/gestures.gif"), { width: 360, fps: 14 }, async () => {
    await say("Swipe up: the player");
    await sleep(900);
    await swipe(await card(), 0, -150, 380);
    await sleep(1600);
    await say("Swipe down: back");
    await swipe([W / 2, 300], 0, 330, 420);
    await sleep(1100);
    await say("Sideways: the next track");
    await swipe(await card(), -210, 0, 340);
    await sleep(1500);
    await say("Down: stop and clear the queue");
    await swipe(await card(), 0, 60, 480);
    await sleep(1700);
  });
}

let open;
try {
  const [pcBase, phoneBase, b] = await Promise.all([pc && serve(join(REPO, "ui")), phone && serve(PHONE), browser()]);
  open = b;
  if (stills)
    for (const lang of ["en", "ru", "uk"]) {
      if (pc) {
        const app = (q, x, scale, click) => ({ url: `${pcBase}/?mock&lang=${lang}&${q}`, x, y: 28, w: 1280, h: 800, scale, click });
        await stage(b, pcBase, { w: 1016, h: 656, dpr: 2, apps: [app("scene=queue", 28, 0.75)] });
        await still(b, join(REPO, `docs/images/overview-${lang}.png`));
        const pair = (l, r) => ({ w: 1336, h: 456, dpr: 2, apps: [app(l, 28, 0.49), app(r, 1336 - 28 - 1280 * 0.49, 0.49)] });
        await stage(b, pcBase, pair("scene=album", "scene=fullscreen"));
        await still(b, join(REPO, `docs/images/album-lyrics-${lang}.png`));
        // The panels stand in the lower right corner: that part of the window, larger.
        const corner = (q, x) => ({ url: `${pcBase}/?mock&lang=${lang}&${q}`, x, y: 28, w: 780, h: 690, scale: 0.8 });
        await stage(b, pcBase, { w: 1332, h: 608, dpr: 2, apps: [corner("scene=home&room=hosting", 28), corner("scene=home", 1332 - 28 - 780 * 0.8)] });
        await b.run(inApp(1, "d.querySelector('[data-player-more]').click(); return 1"));
        await sleep(500);
        await b.run(inApp(1, "[...d.querySelectorAll('[role=menuitem]')].at(-1).click(); return 1"));
        await sleep(900);
        await still(b, join(REPO, `docs/images/together-bar-${lang}.png`));
      }
      if (phone) {
        const app = (q, i) => ({ url: `${phoneBase}/?mock&frame=off&lang=${lang}&${q}`, x: 28 + i * (384 * 0.72 + 24), y: 28, w: 384, h: 830, scale: 0.72, radius: 22 });
        await stage(b, phoneBase, { w: Math.round(28 * 2 + 4 * 384 * 0.72 + 3 * 24), h: Math.round(56 + 830 * 0.72), dpr: 2, apps: [app("scene=home", 0), app("scene=player", 1), app("room=host", 2), app("scene=stats", 3)] });
        await still(b, join(PHONE, `docs/screenshots/overview-${lang}.png`));
      }
    }
  if (gifs && pc) await pcGif(b, pcBase);
  if (gifs && phone) await phoneGif(b, phoneBase);
} catch (e) {
  console.error(e);
  process.exitCode = 1;
} finally {
  await Promise.race([open?.call("Browser.close"), sleep(1500)]);
  await sleep(700);
  for (const c of children) c.kill();
  try {
    rmSync(tmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
  } catch {
    console.log(`left behind: ${tmp}`);
  }
  process.exit();
}
