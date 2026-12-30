"""Spike 052 driver. `drive.py <work-dir> <target-debug-dir> m1|m2|m5`. Everything runs on a
synthetic library in <work-dir>, with the network pointed at a dead proxy."""
import json, os, pathlib, shutil, struct, subprocess, sys, time, wave

sys.stdout.reconfigure(encoding="utf-8")
work, exe_dir, what = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), sys.argv[3]
here = pathlib.Path(__file__).resolve().parent
data, seed, wavs = work / "data", work / "seed", work / "wav"
PIPE = rf"\\.\pipe\mx-spike-{os.getpid()}"
ENV = dict(os.environ, MIXTAPE_DATA_DIR=str(data), HTTP_PROXY="http://127.0.0.1:9",
           HTTPS_PROXY="http://127.0.0.1:9", ALL_PROXY="http://127.0.0.1:9", NO_PROXY="",
           WEBVIEW2_USER_DATA_FOLDER=str(work / "webview"), MIXTAPE_ENGINE_NO_SMTC="1")
NO_WINDOW = 0x08000000


class Engine:
    def __init__(self, env=ENV):
        self.proc = subprocess.Popen([str(exe_dir / "mixtape-engine.exe"), PIPE, "60"], env=env,
                                     creationflags=NO_WINDOW)
        STARTED.append(self.proc)
        self.buf, self.n, self.seen = b"", 0, []
        for _ in range(200):
            try:
                self.f = open(PIPE, "r+b", buffering=0)
                return
            except OSError:
                if self.proc.poll() is not None:
                    raise SystemExit(f"engine exited {self.proc.returncode}")
                time.sleep(0.05)
        raise SystemExit("no pipe")

    def send(self, msg):
        self.f.write((json.dumps(msg) + "\n").encode())

    def read(self):
        while b"\n" not in self.buf:
            chunk = self.f.read(1 << 16)
            if not chunk:
                raise SystemExit("pipe closed")
            self.buf += chunk
        line, self.buf = self.buf.split(b"\n", 1)
        return json.loads(line)

    def ask(self, msg):
        self.n += 1
        self.send(dict(msg, id=self.n))
        while True:
            m = self.read()
            if m.get("id") == self.n and m["t"] in ("result", "cover"):
                return m
            self.seen.append(m)

    def call(self, cmd, args=None):
        return self.ask({"t": "call", "cmd": cmd, "args": args or {}})

    def quit(self):
        self.send({"t": "quit"})
        try:
            self.proc.wait(15)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        self.f.close()


def make_seed():
    """A library of three silent files, imported once; every run starts from a copy of it."""
    if seed.exists():  # a release build has no import command: it takes a debug run's library
        return
    shutil.rmtree(work, ignore_errors=True)
    wavs.mkdir(parents=True)
    for i, name in enumerate(["Alpha - One", "Beta - Two", "Gamma - Three"]):
        subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo",
                        "-t", str(3 + i), "-c:a", "libopus", str(wavs / f"{name}.ogg")],
                       check=True, creationflags=NO_WINDOW)
        subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=orange:s=600x600",
                        "-frames:v", "1", str(wavs / f"{name}.jpg")], check=True, creationflags=NO_WINDOW)
    e = Engine()
    r = e.call("dev_import_folder", {"path": str(wavs)})
    assert r["ok"] and r["value"] == 3, r
    e.quit()
    shutil.copytree(data, seed)


def reset():
    for _ in range(100):
        shutil.rmtree(data, ignore_errors=True)
        if not data.exists():
            break
        time.sleep(0.1)
    shutil.copytree(seed, data)


# Not called for real: what it would do outside the process.
EXCLUDED = {
    "account_connect_webview": "opens a sign-in window",
    "peer_firewall_add": "asks for UAC",
    "peer_pair_start": "opens a listening socket (firewall prompt)",
    "open_data_dir": "opens Explorer",
    "extension_open_folder": "opens Explorer",
    "recognize_settings": "opens Windows settings",
    "recognize_start": "records the microphone",
    "eq_credit_open": "opens a browser",
    "open_url": "opens a browser",
}


def cases():
    reset()
    e = Engine()
    view = e.call("library_view", {"kind": "tracks"})["value"]
    rows = e.call("library_rows", {"viewId": view["viewId"], "offset": 0, "limit": 10})["value"]
    e.quit()
    items = rows.get("rows") or rows.get("items") or rows.get("tracks")
    ids = [t["id"] for t in items]
    assert len(ids) == 3, rows
    track, other = ids[0], ids[1]
    by_type = {"String": "x", "TrackId": track, "AlbumId": "nope", "ArtistId": "nope",
               "PlaylistId": "nope", "u32": 0, "u64": 0, "i32": 180, "f32": 0.5, "bool": True,
               "Vec<TrackId>": [track, other]}
    over = {
        "library_view": {"kind": "tracks"},
        "library_rows": {"viewId": view["viewId"], "offset": 0, "limit": 10},
        "library_search": {"query": "alp", "limit": 5},
        "play": {"source": {"kind": "tracks", "trackIds": ids}, "startIndex": 0},
        "queue_add": {"trackIds": [track], "position": "next"},
        "playlist_edit": {"edit": {"op": "create", "title": "Spike"}},
        "catalog_search": {"query": "x", "kind": "all"},
        "catalog_more": {"kind": "tracks", "continuation": "x"},
        "catalog_download": {"kind": "album", "id": "x"},
        "prefs_set": {"prefs": {}},
        "player_set_repeat": {"repeat": "all"},
        "player_sleep_set": {"request": {"kind": "after", "minutes": 30}},
        "stats_get": {"period": "week", "tzOffsetMin": 180},
        "link_parse": {"text": "https://music.youtube.com/watch?v=abcdefghijk"},
        "link_share_url": {"kind": "track", "id": "abcdefghijk"},
        "player_subscribe": {"channel": "__CHANNEL__:11"},
        "downloads_subscribe": {"channel": "__CHANNEL__:12"},
        "eq_spectrum": {"channel": "__CHANNEL__:13"},
        "recent_add": {"item": {"kind": "query", "text": "hello"}},
        "recent_remove": {"item": {"kind": "query", "text": "hello"}},
        "recent_import": {"items": []},
        "sync_start": {"liked": False, "playlistIds": [], "albums": False, "artists": False},
        "download_retry": {"jobId": 1},
        "discover_start": {"size": 5},
        "discover_judge": {"roundId": "x", "trackId": track, "verdict": "skip"},
        "eq_text_parse": {"text": "Preamp: -3 dB\nFilter 1: ON PK Fc 100 Hz Gain 2 dB Q 1.0"},
        "eq_text_format": {"bands": []},
        "spotify_import": {"source": {"kind": "lines", "text": "Alpha - One", "name": "s"}},
        "dev_import_folder": {"path": str(wavs)},
        "import_url": {"url": "not a url"},
    }
    sigs = json.loads((here.parent / "commands.json").read_text(encoding="utf-8"))
    out, skipped = [], []
    for c in sigs:
        name, params = c["name"], c["params"]
        if params:  # the error path: nothing runs without its arguments
            required = any(not t.startswith("Option<") for _, t in params)
            if required:
                out.append({"cmd": name, "args": {}, "label": f"{name}:missing"})
                key, t = params[0]
                if "Channel" not in t and t not in ("String", "Option<String>"):
                    out.append({"cmd": name, "args": {key: {"bad": 1}}, "label": f"{name}:badtype"})
        if name in EXCLUDED:
            skipped.append((name, EXCLUDED[name]))
            continue
        args = over.get(name)
        if args is None:
            args = {}
            for key, t in params:
                base = t.split("<", 1)[1][:-1] if t.startswith("Option<") else t
                if not t.startswith("Option<"):
                    args[key] = by_type.get(base, {})
        out.append({"cmd": name, "args": args, "label": name})
    out.append({"cmd": "no_such_command", "args": {}, "label": "no_such_command"})
    return out, skipped


def normal(label, v):
    """Differences that are time, not the engine."""
    volatile = {"viewId", "positionMs", "uid", "sentAt", "at", "ts", "checkedAt", "updatedAt",
                "startedAt", "endsAt", "remainingMs", "addedAt", "createdAt", "deadlineMs", "fadeStartMs"}
    if isinstance(v, str) and v.startswith("local:"):  # a new playlist's id is made from the time
        return "local:~"
    if label == "queue_get" and isinstance(v, dict) and "items" in v:
        # The cases switch shuffle on, so the order after the current track is random in each run.
        v = dict(v, items=v["items"][:1] + sorted(v["items"][1:], key=lambda i: i["track"]["id"]))
    if isinstance(v, dict):
        return {k: ("~" if k in volatile else normal(label, x)) for k, x in v.items()}
    if isinstance(v, list):
        return [normal(label, x) for x in v]
    return v


def m1():
    make_seed()
    all_cases, skipped = cases()
    (work / "cases.json").write_text(json.dumps(all_cases), encoding="utf-8")
    reset()
    subprocess.run([str(exe_dir / "probe.exe"), str(work / "cases.json"), str(work / "builtin.json")],
                   env=ENV, check=True, timeout=900, creationflags=NO_WINDOW)
    builtin = json.loads((work / "builtin.json").read_text(encoding="utf-8"))
    reset()
    e = Engine()
    engine = []
    for c in all_cases:
        r = e.call(c["cmd"], c["args"])
        engine.append({"label": c["label"], "cmd": c["cmd"], "ok": r["ok"], "value": r["value"]})
    channels = sorted({m["channel"] for m in e.seen if m["t"] == "channel"})
    e.quit()
    (work / "engine.json").write_text(json.dumps(engine, indent=1), encoding="utf-8")
    lines, same = ["| case | built-in | engine | same |", "|---|---|---|---|"], 0
    def short(r):
        s = json.dumps(r["value"], ensure_ascii=False)
        return ("ok " if r["ok"] is True else "err " if r["ok"] is False else "timeout ") + \
            s[:70].replace("|", "\\|")
    differ = []
    for b, g in zip(builtin, engine):
        eq = b["ok"] == g["ok"] and normal(b["label"], b["value"]) == normal(g["label"], g["value"])
        if b["label"] == "no_such_command":
            eq = b["ok"] is False and g["ok"] is False
        same += eq
        if not eq:
            differ.append({"label": b["label"], "builtin": b, "engine": g})
        lines.append(f"| {b['label']} | {short(b)} | {short(g)} | {'yes' if eq else 'NO'} |")
    lines += ["", "Not run for real: " + ", ".join(f"{n} ({w})" for n, w in skipped)]
    (here / "m1-table.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    (work / "differ.json").write_text(json.dumps(differ, indent=1), encoding="utf-8")
    cmds = {c["cmd"] for c in all_cases if c["label"] == c["cmd"]} - {"no_such_command"}
    print(f"cases {len(builtin)} same {same} differ {len(differ)}; commands run for real {len(cmds)}, "
          f"not run {len(skipped)}; ok answers {sum(r['ok'] is True for r in engine)}; channels {channels}")
    for d in differ:
        print(" ", d["label"], "| built-in:", short(d["builtin"]), "| engine:", short(d["engine"]))


def p95(ms):
    s = sorted(ms)
    return s[int(len(s) * 0.95) - 1]


def m2():
    """Added time of the pipe: the same 200 calls (four kinds) built-in and over the pipe."""
    view = None
    kinds = [("net_status", {}), ("prefs_get", {}), ("library_rows", None), ("player_toggle", {})]
    reset()
    e = Engine()
    view = e.call("library_view", {"kind": "tracks"})["value"]["viewId"]
    e.quit()
    kinds[2] = ("library_rows", {"viewId": view, "offset": 0, "limit": 100})
    calls = [{"cmd": c, "args": a, "label": c} for c, a in kinds * 50]
    head = [{"cmd": "library_view", "args": {"kind": "tracks"}, "label": "view"}]
    (work / "m2.json").write_text(json.dumps(head + calls), encoding="utf-8")
    reset()
    subprocess.run([str(exe_dir / "probe.exe"), str(work / "m2.json"), str(work / "m2-builtin.json")],
                   env=ENV, check=True, timeout=300, creationflags=NO_WINDOW)
    built = json.loads((work / "m2-builtin.json").read_text(encoding="utf-8"))[1:]
    reset()
    e = Engine()
    e.call("library_view", {"kind": "tracks"})
    mine = []
    for c in calls:
        t = time.perf_counter()
        r = e.call(c["cmd"], c["args"])
        mine.append((time.perf_counter() - t) * 1000)
        assert r["ok"], r
    e.quit()
    for c, _ in kinds:
        b = [x["ms"] for x in built if x["cmd"] == c]
        g = [m for m, x in zip(mine, calls) if x["cmd"] == c]
        print(f"{c}: built-in p95 {p95(b):.2f} ms, pipe p95 {p95(g):.2f} ms")
    print(f"all 200: built-in p95 {p95([x['ms'] for x in built]):.2f} ms, pipe p95 {p95(mine):.2f} ms")


def m5():
    """One Windows media entry, its fields and cover, five buttons. Lives under a minute."""
    import sqlite3
    reset()
    db = data / "mixtape.db"
    con = sqlite3.connect(db)
    ids = [r[0] for r in con.execute("SELECT id FROM tracks ORDER BY title")]
    con.close()
    env = dict(ENV)
    del env["MIXTAPE_ENGINE_NO_SMTC"]
    e = Engine(env)
    print("smtc installed:", e.ask({"t": "smtc"})["value"])
    r = e.call("play", {"source": {"kind": "tracks", "trackIds": ids}, "startIndex": 0})
    assert r["ok"], r
    time.sleep(1.5)
    out = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(here / "smtc.ps1")],
                         check=False, timeout=60, creationflags=NO_WINDOW, capture_output=True)
    print(out.stdout.decode("utf-8", "replace"), out.stderr.decode("utf-8", "replace")[:1500], "exit", out.returncode)
    r = e.ask({"t": "cover", "path": f"/{ids[0]}/300"})
    print("cover over the pipe:", r["status"], r["type"], len(r["body"]), "base64 chars")
    e.quit()


def events():
    """Events and the channel over the pipe for one pass through the queue (12 s, no sound).
    Not M4: that is 30 minutes with a real output."""
    reset()
    e = Engine()
    for name in ("track:changed", "queue:changed", "plays:changed"):
        e.ask({"t": "listen", "event": name})
    view = e.call("library_view", {"kind": "tracks"})["value"]["viewId"]
    rows = e.call("library_rows", {"viewId": view, "offset": 0, "limit": 10})["value"]
    ids = [t["id"] for t in (rows.get("rows") or rows.get("items") or rows.get("tracks"))]
    e.call("player_subscribe", {"channel": "__CHANNEL__:5"})
    e.call("play", {"source": {"kind": "tracks", "trackIds": ids}, "startIndex": 0})
    time.sleep(14)
    e.call("net_status")
    e.quit()
    chan = [m["raw"] for m in e.seen if m["t"] == "channel"]
    idx = [c["index"] for c in chan]
    names = {}
    for m in e.seen:
        if m["t"] == "event":
            names[m["event"]] = names.get(m["event"], 0) + 1
    statuses = [c["message"].get("status") for c in chan]
    print(f"channel messages {len(chan)}, gaps {sum(b != a + 1 for a, b in zip(idx, idx[1:]))}; events {names}")
    print("statuses", sorted(set(statuses)), "host state", sum(m["t"] == "state" for m in e.seen),
          "host track", sum(m["t"] == "track" for m in e.seen))


def m8():
    """The hand-off with a standalone Mixtape (played by this script): the app goes first."""
    import sqlite3
    reset()
    con = sqlite3.connect(data / "mixtape.db")
    ids = [r[0] for r in con.execute("SELECT id FROM tracks ORDER BY title")]
    con.close()
    island, app = PIPE + "-island", PIPE + "-app"
    e = Engine(dict(ENV, MIXTAPE_ENGINE_LINK=f"{island}|{app}"))
    checks = []

    def check(name, ok, seen=None):
        checks.append(ok)
        print("ok  " if ok else "FAIL", name, "" if ok else json.dumps(seen, ensure_ascii=False)[:600])

    class Link:
        def __init__(self):
            for _ in range(100):
                try:
                    self.f = open(island, "r+b", buffering=0)
                    break
                except OSError:
                    time.sleep(0.05)
            self.buf = b""
            self.send({"t": "hello", "proto": 1, "app": "mixtape", "pid": os.getpid(), "version": "0.0.0"})
            self.hello = self.read()

        def send(self, m):
            self.f.write((json.dumps(m) + "\n").encode())

        def read(self):
            while b"\n" not in self.buf:
                chunk = self.f.read(1 << 16)
                if not chunk:
                    raise SystemExit("link closed")
                self.buf += chunk
            line, self.buf = self.buf.split(b"\n", 1)
            return json.loads(line)

    play = {"source": {"kind": "tracks", "trackIds": ids}, "startIndex": 0}
    link = Link()
    check("the engine greets as the island", link.hello.get("app") == "island", link.hello)
    link.send({"t": "claim"})
    r = link.read()
    check("claim with nothing playing: idle", r["t"] == "idle", r)
    r = e.call("play", play)
    check("play is refused while the app has the playback", not r["ok"] and r["value"].get("kind") == "busy", r)
    r = e.call("library_view", {"kind": "tracks"})
    check("the library still answers", r["ok"], r)
    link.f.close()
    time.sleep(0.5)
    r = e.call("play", play)
    check("the app is gone: play works", r["ok"], r)
    time.sleep(1)
    link = Link()
    link.send({"t": "claim"})
    r = link.read()
    check("claim while playing: the state is handed over", r["t"] == "handoff" and r["state"]["playing"]
          and len(r["state"]["queue"].get("items") or r["state"]["queue"].get("entries") or []) == 3, r)
    state = r.get("state")
    link.send({"t": "ack", "ok": True})
    time.sleep(0.5)
    r = e.call("player_toggle")
    check("a button of the engine is refused after the hand-over", not r["ok"], r)
    state["positionMs"] = 1500
    link.send({"t": "bye", "state": state})
    time.sleep(1)
    r = e.call("queue_get")
    check("bye brings the queue back", r["ok"] and all(i in json.dumps(r["value"]) for i in ids), r)
    r = e.call("player_toggle")
    check("the engine may play again", r["ok"], r)
    owners = [m["owner"] for m in e.seen if m["t"] == "owner"]
    check("the client heard every change of owner", owners == ["standalone", "island"] * 2, owners)
    e.quit()
    print(f"{sum(checks)} of {len(checks)}")


def m6():
    """Idle memory: the engine with the session open, and the bare process without it. The island
    drops the session (engine - bare) and gains the engine, so the added memory is the bare one."""
    import ctypes
    from ctypes import wintypes as wt

    class Counters(ctypes.Structure):
        _fields_ = [("cb", wt.DWORD), ("faults", wt.DWORD)] + [(n, ctypes.c_size_t) for n in (
            "peak_ws", "ws", "ppp", "pp", "pnpp", "npp", "pagefile", "peak_pagefile", "private",
            "private_ws", "shared")]

    def mem(proc):
        c = Counters(cb=ctypes.sizeof(Counters))
        ok = ctypes.windll.psapi.GetProcessMemoryInfo(wt.HANDLE(int(proc._handle)), ctypes.byref(c), c.cb)
        assert ok, ctypes.WinError()
        return c.private / 2**20, c.private_ws / 2**20

    secs = int(sys.argv[4]) if len(sys.argv) > 4 else 60
    for run in range(3):
        reset()
        env = dict(ENV)
        del env["MIXTAPE_ENGINE_NO_SMTC"]
        full = Engine(env)
        bare = subprocess.Popen([str(exe_dir / "mixtape-engine.exe"), PIPE + "-bare", "9999"],
                                env=dict(ENV, MIXTAPE_ENGINE_BARE="1"), creationflags=NO_WINDOW)
        STARTED.append(bare)
        time.sleep(secs)
        (fp, fw), (bp, bw) = mem(full.proc), mem(bare)
        print(f"run {run + 1}, {secs} s: engine private {fp:.1f} MB, private ws {fw:.1f}; "
              f"bare private {bp:.1f} MB, private ws {bw:.1f}")
        full.quit()
        bare.kill()


STARTED = []
try:
    {"m1": m1, "m2": m2, "m5": m5, "events": events, "m8": m8, "m6": m6}[what]()
finally:
    for proc in STARTED:  # only what this run started
        if proc.poll() is None:
            proc.kill()
