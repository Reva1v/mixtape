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
- [ ] S02 `crates/room`: invitation code, messages with limits, tests and property tests
- [ ] S03 `crates/room`: clock filter, plan, correction rules on virtual time, tests
- [ ] S04 `crates/room-link`: host, guest, framing, path state; tests with two endpoints on one machine, no relay
- [ ] S05 `tools/room-probe`: series of tries, pings, JSON log, report with A and B
- [ ] S06 Live on one PC through n0's relay: direct, relay only (`clear_ip_transports`), another relay address in the code
- [ ] S07 Cost, first half of G: crates added, program size, clean build time, licences
- [ ] S08 The probe for Android (`aarch64-linux-android`), release with `panic = "abort"`
- [ ] S09 **owner** Probe: home ↔ own phone on mobile data (A, B)
- [ ] S10 **owner** Names a friend; probe home ↔ friend's home and phone, 3 times of day (A, B)
- [ ] S11 Decision after A and B: go on, or show the owner the alternatives
- [ ] S12 Player follows a plan with sound at zero, positions logged (D)
- [ ] S13 Phone test build: `network_change()`, JVM context, DNS server (E, F)
- [ ] S14 **owner** Phone 2–3 h: locked, switching networks, clock over USB (C, E, F, G)
- [ ] S15 Results table here, proposal go / stop
