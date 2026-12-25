# Spike: can rooms work over P2P?

Approved by the owner 2026-12-25. Branch `019-spike`, worktree `.claude/worktrees/019-spike`. Never merged as is: what
passes is taken over by the plan of stage 2. Measures, pass and stop limits: [design.md](design.md), section 8.

## Rules

- Tests never use the internet, sound or windows. Live runs are started by hand and only between the owner's own devices
  until the owner has named a friend and agreed to give him the program.
- Nothing personal in the program, the invitation or the log: no names, no computer name. IP addresses are not written to the log,
  only `direct` / `relay`.
- The decisive question comes first: A and B need no player and no phone app. C–G are built only if A and B do not stop.

## Parts

- `crates/room` — pure: messages and their limits, invitation code, clock filter, plan and correction rules. No sockets, no
  iroh, no tokio, no audio.
- `crates/room-link` — iroh endpoint for host and guest, one framed two-way stream, path state (direct or relay, round trip).
- `tools/room-probe` — command line program: `host`, `join <code>`, `report <log>`; writes JSON lines.

## Tasks

- [X] S01 Constitution amendment (V on the PC, VII on the phone)
- [X] S02 `crates/room`: invitation code, messages with limits, tests and property tests
- [X] S03 `crates/room`: clock filter, plan, correction rules on virtual time, tests
- [X] S04 `crates/room-link`: host, guest, framing, path state; tests with two endpoints on one machine, no relay
- [X] S05 `tools/room-probe`: series of tries, pings, JSON log, report with A and B
- [X] S06 Live on one PC through n0's relay: direct, relay only (`clear_ip_transports`)
- [ ] S06a Another relay address in the code (needs a relay that is not n0's)
- [ ] S07 Cost, first half of G: crates added, program size, clean build time, licences
- [X] S08 The probe for Android (`aarch64-linux-android`) builds; with unwinding, since a command line program has no JVM
  context. `panic = "abort"` is checked in the phone's test build (S13)
- [ ] S09 **owner** Probe: home ↔ own phone on mobile data (A, B)
- [ ] S10 **owner** Names a friend; probe home ↔ friend's home and phone, 3 times of day (A, B)
- [ ] S11 Decision after A and B: go on, or show the owner the alternatives
- [ ] S12 Player follows a plan with sound at zero, positions logged (D)
- [ ] S13 Phone test build: `network_change()`, JVM context, DNS server (E, F)
- [ ] S14 **owner** Phone 2–3 h: locked, switching networks, clock over USB (C, E, F, G)
- [ ] S15 Results table here, proposal go / stop

## Results so far (2026-12-25)

One PC, both sides, through n0's service, 4 tries each. This shows that the program and the relays work, not that two networks meet.

| Mode | Joined within 10 s | Time to join (median) | Round trip (median) |
|---|---|---|---|
| Direct allowed | 4 of 4, all direct | 862 ms | under 1 ms |
| Relay only, both sides | 4 of 4 | 306 ms | 72 ms |
| Relay only, guest | 4 of 4 | 951 ms | 233 ms |

- Relay-only mode works in 1.7.0 (the open point of design.md 3.1).
- Room logic in a simulation of 60 minutes on three bad networks, 4 seeds each: within 300 ms for 98.9-99.6 % of the time, no late jumps.
- 115 packages more in `Cargo.lock` (all platforms, without `portmapper`; design.md expected 73-76 for one platform).
- The probe is 9.1 MB for Windows and 11.8 MB for arm64, the whole program. What Mixtape itself grows by is not measured yet.
- Release build of the probe from nothing: 247 s with 4 jobs on a busy machine, so only an upper bound.

## Where we stopped (2026-12-25), how to go on

Next is S09, with the owner: phone on a cable with USB debugging, Wi-Fi, Tailscale and VPN off.

1. Programs: `target/release/room-probe.exe` and `target/aarch64-linux-android/probe/room-probe` in this worktree. If they were
   cleaned: `cargo build --release -p room-probe`; for the phone `--profile probe --target aarch64-linux-android` with
   `mixtape-android/scripts/android-env.ps1` loaded and the NDK's `aarch64-linux-android29-clang.cmd` as linker, `CC` and `AR`.
2. PC: `room-probe host`, take the `mx-...` line. Stop it by PID afterwards: `timeout` in Git Bash does not end it.
3. Phone: `adb push` to `/data/local/tmp`, `chmod +x`, there `./room-probe join <code> --pair home-phone --tries 7`; pull
   `room-probe.jsonl`; delete both files from the phone. Not known yet: whether DNS works without a JVM context.
4. Three times of day, at least 20 tries together, then `room-probe report <log>`; the same once with `--portmap`.

Update, same day: the owner cannot connect the phone for now, so S10 goes first (it is also two real networks).
The friend: Ukraine, Windows, provider "Maximum" by the owner's words, not checked. The owner believes P2P between the
two homes already works; the probe measures it, relay rounds included.

The friend's program is a separate build: static CRT (the normal one needs `VCRUNTIME140.dll`) and no paths of this
machine inside (the normal one names the Windows account):
`RUSTFLAGS='-Ctarget-feature=+crt-static --remap-path-prefix=<user folder>=home --remap-path-prefix=D:\Projects=src'
cargo build --release -p room-probe --target x86_64-pc-windows-msvc --target-dir target/friend-build`.
Tailscale and VPN off on both sides, or the path measured is theirs.
Ready: `target/friend/room-probe.zip` (program and a Russian note), checked on one PC. The owner opens the same program with
`1`, the friend with `2`; 7 tries take about 3 minutes; three times of day.
