// Spike 052: the real Mixtape interface, framed as in the island, on the engine, in headless Edge.
// The parent page runs the island's own embed-bridge.ts; a small relay here stands for the
// island's Rust side (calls, events, channels, covers over the pipe).
// node frame.mjs <engine.exe> <ui/dist> <embed-bridge.ts> <work-dir with data/> <out-dir>
import { spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import path from "node:path";
import { stripTypeScriptTypes } from "node:module";

const [engineExe, dist, bridgeTs, work, out] = process.argv.slice(2);
const pipe = `\\\\.\\pipe\\mx-spike-frame-${process.pid}`;
const env = { ...process.env, MIXTAPE_DATA_DIR: path.join(work, "data"), MIXTAPE_ENGINE_NO_SMTC: "1",
  HTTP_PROXY: "http://127.0.0.1:9", HTTPS_PROXY: "http://127.0.0.1:9", ALL_PROXY: "http://127.0.0.1:9", NO_PROXY: "" };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const engine = spawn(engineExe, [pipe, "60"], { env, windowsHide: true, stdio: "ignore" });
let browser, server;
const counts = { channel: 0, event: 0, cover: 0 };

function connect() {
  return new Promise((resolve, reject) => {
    const s = net.connect(pipe, () => resolve(s));
    s.on("error", reject);
  });
}

async function main() {
  let sock;
  for (let i = 0; i < 100 && !sock; i++) sock = await connect().catch(() => sleep(50));
  const waiting = new Map();
  let next = 1, buf = "", stream;
  sock.on("data", (d) => {
    buf += d;
    let at;
    while ((at = buf.indexOf("\n")) >= 0) {
      const m = JSON.parse(buf.slice(0, at));
      buf = buf.slice(at + 1);
      if ((m.t === "result" || m.t === "cover") && waiting.has(m.id)) {
        waiting.get(m.id)(m);
        waiting.delete(m.id);
      } else {
        if (m.t in counts) counts[m.t]++;
        stream?.write(`data: ${JSON.stringify(m)}\n\n`);
      }
    }
  });
  const ask = (msg) => new Promise((resolve) => {
    const id = next++;
    waiting.set(id, resolve);
    sock.write(JSON.stringify({ ...msg, id }) + "\n");
  });

  const bridgeJs = stripTypeScriptTypes(fs.readFileSync(bridgeTs, "utf8"));
  const host = `<!doctype html><meta charset=utf-8><body style="margin:0;background:#000">
<iframe id=f style="width:900px;height:520px;border:0"></iframe>
<script type=module>
import { createBridge } from "/bridge.js";
const callbacks = new Map(), events = new Map(); let cb = 1;
window.calls = [];
const post = (u, b) => fetch(u, { method: "POST", body: JSON.stringify(b) }).then((r) => r.json());
const frame = document.getElementById("f");
const bridge = createBridge({
  async invoke(cmd, args) {
    const t = performance.now();
    const r = await post("/invoke", { cmd, args });
    calls.push({ cmd, ok: r.ok, ms: performance.now() - t, value: r.ok ? undefined : r.value });
    if (!r.ok) throw r.value;
    return r.value;
  },
  transformCallback(f) { const id = cb++; callbacks.set(id, f); return id; },
  unregisterCallback(id) { callbacks.delete(id); },
  async listen(event, f) { events.set(event, f); await post("/listen", { event }); return () => events.delete(event); },
}, (m) => frame.contentWindow.postMessage(m, location.origin), { keys() {}, close() {}, standalone() {} });
addEventListener("message", (e) => { if (e.source === frame.contentWindow && e.data?.mt === 1) bridge.handle(e.data); });
const s = new EventSource("/stream");
s.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.t === "channel") callbacks.get(m.channel)?.(m.raw);
  if (m.t === "event") events.get(m.event)?.({ event: m.event, id: 0, payload: m.payload });
};
s.onopen = () => { if (!frame.src) frame.src = "/?host=island"; };
</script>`;

  const types = { ".js": "text/javascript", ".css": "text/css", ".html": "text/html", ".svg": "image/svg+xml",
    ".woff2": "font/woff2", ".png": "image/png" };
  server = http.createServer((req, res) => {
    const url = new URL(req.url, "http://x");
    const send = (type, body) => { res.writeHead(200, { "content-type": type }); res.end(body); };
    if (url.pathname === "/host.html") return send("text/html", host);
    if (url.pathname === "/bridge.js") return send("text/javascript", bridgeJs);
    if (url.pathname === "/stream") {
      res.writeHead(200, { "content-type": "text/event-stream" });
      res.write(":\n\n");
      stream = res;
      return;
    }
    if (req.method === "POST") {
      let body = "";
      req.on("data", (d) => (body += d));
      req.on("end", async () => {
        const msg = JSON.parse(body);
        if (url.pathname === "/listen") await ask({ t: "listen", event: msg.event });
        let r = { ok: true, value: null };
        if (url.pathname === "/invoke") {
          if (msg.cmd.startsWith("plugin:mixtape|")) {
            r = await ask({ t: "call", cmd: msg.cmd.slice("plugin:mixtape|".length), args: msg.args });
          } else r = { ok: true, value: msg.cmd === "app_version" ? "0.0.0-spike" : null };
        }
        send("application/json", JSON.stringify({ ok: r.ok, value: r.value }));
      });
      return;
    }
    const file = path.join(dist, url.pathname === "/" ? "index.html" : url.pathname);
    if (file.startsWith(path.resolve(dist)) && fs.existsSync(file)) {
      return send(types[path.extname(file)] ?? "application/octet-stream", fs.readFileSync(file));
    }
    res.writeHead(404).end();
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const origin = `http://127.0.0.1:${server.address().port}`;

  const profile = path.join(out, "edge-profile");
  browser = spawn("C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", ["--headless=new", "--mute-audio",
    "--no-first-run", "--disable-gpu", `--user-data-dir=${profile}`, "--remote-debugging-port=0", "--window-size=900,520",
    "about:blank"], { stdio: "ignore" });
  const portFile = path.join(profile, "DevToolsActivePort");
  for (let i = 0; i < 200 && !fs.existsSync(portFile); i++) await sleep(50);
  await sleep(200);
  const port = fs.readFileSync(portFile, "utf8").split("\n")[0];
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const ws = new WebSocket(targets.find((t) => t.type === "page").webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let n = 1;
  const pending = new Map(), errors = [];
  const cdp = (method, params = {}) => new Promise((resolve) => {
    const id = n++;
    pending.set(id, resolve);
    ws.send(JSON.stringify({ id, method, params }));
  });
  ws.onmessage = async (e) => {
    const m = JSON.parse(e.data);
    if (m.id) return pending.get(m.id)?.(m.result);
    if (m.method === "Runtime.exceptionThrown") errors.push(m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text);
    if (m.method === "Fetch.requestPaused") {
      const u = new URL(m.params.request.url);
      const r = await ask({ t: "cover", path: u.pathname });
      counts.cover++;
      cdp("Fetch.fulfillRequest", { requestId: m.params.requestId, responseCode: r.status,
        responseHeaders: [{ name: "Content-Type", value: r.type ?? "image/jpeg" }], body: r.body });
    }
  };
  await cdp("Runtime.enable");
  await cdp("Fetch.enable", { patterns: [{ urlPattern: "http://cover.localhost/*" }] });
  await cdp("Page.enable");
  await cdp("Page.navigate", { url: `${origin}/host.html` });
  const evaluate = async (expression) => (await cdp("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true }))?.result?.value;
  const shot = async (name) => {
    const r = await cdp("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(out, name), Buffer.from(r.data, "base64"));
  };
  await sleep(4000);
  await shot("frame-loaded.png");
  // Play through the interface itself: a double click on the track's title.
  const clicked = await evaluate(`(() => { const d = document.getElementById("f").contentDocument;
    const el = [...d.querySelectorAll("*")].find((e) => e.children.length === 0 && e.textContent.trim() === "One");
    if (!el) return d.body.innerText.slice(0, 600);
    for (const t of ["pointerdown", "mousedown", "pointerup", "mouseup", "click", "dblclick"])
      el.dispatchEvent(new (d.defaultView[t.startsWith("pointer") ? "PointerEvent" : "MouseEvent"])(t, { bubbles: true, button: 0 }));
    return "clicked " + el.tagName + " " + el.className; })()`);
  await sleep(3000);
  await shot("frame-playing.png");
  const calls = await evaluate("calls");
  fs.writeFileSync(path.join(out, "frame-calls.json"), JSON.stringify(calls, null, 1));
  const ms = calls.map((c) => c.ms).sort((a, b) => a - b);
  const by = {};
  for (const c of calls) by[c.cmd.replace("plugin:mixtape|", "")] = (by[c.cmd.replace("plugin:mixtape|", "")] ?? 0) + 1;
  console.log("click:", clicked);
  console.log(`calls ${calls.length}, failed ${calls.filter((c) => !c.ok).length}, relay p95 ${ms[Math.floor(ms.length * 0.95) - 1]?.toFixed(1)} ms`);
  console.log(JSON.stringify(by));
  for (const c of calls.filter((c) => !c.ok)) console.log("failed:", c.cmd, JSON.stringify(c.value).slice(0, 160));
  console.log("pipe messages:", JSON.stringify(counts), "page errors:", errors.length, errors.slice(0, 3).join(" | ").slice(0, 400));
  ws.close();
  sock.write(JSON.stringify({ t: "quit" }) + "\n");
  await sleep(1000);
}

const stop = setTimeout(() => { console.log("deadline"); finish(1); }, 60000);
function finish(code) {
  clearTimeout(stop);
  server?.close();
  browser?.kill();
  if (engine.exitCode === null) engine.kill();
  process.exit(code);
}
main().then(() => finish(0), (e) => { console.log(e); finish(1); });
