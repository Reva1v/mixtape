# Design: rooms for listening together, over P2P

Date: 2026-12-22, revised after the owner's decisions of the same day. Companion of spec.md and research.md.
Nothing was built or measured. Marks: **[V]** primary source or our code, **[S]** secondary, **[I]** our inference or arithmetic, **[?]** not checked. Numbers in brackets like [R31] point to the sources of research.md; [P1] and so on are at the end of this file.

## 1. Recommendation

**iroh, with its public relays, and the host's app in the middle.** Start with a spike on real networks; build the rest only if it passes.

- Direct connection where possible, encrypted relay fallback otherwise, with no server of ours and no second round of copying codes.
- The host's app decides everything. Guests connect only to the host.
- Guests get to the common place by jumping, not by speed changes.
- The room, its identity and its invitation end with the host.

The price: about 70 new crates, a dependency on one company's free service without guarantees, and Android details that only a real test can settle.

## 2. P2P options compared

New crates = packages in the dependency tree that are not in our lock files yet, resolved with cargo on 2026-12-22, PC / phone [V]. No option was compiled. All licences below can be combined with our GPL-3.0-or-later [I]; the whole tree still needs the usual `cargo about` check.

| | **iroh 1.7.0** | **WebRTC data channels** | **libp2p 0.57.1** | **Tailscale only** |
|---|---|---|---|---|
| Finding each other | Key in the invitation, plus lookup at `dns.iroh.link` | Two-way exchange of descriptions: host → guest **and** guest → host | Needs bootstrap or relay nodes; no default ones for apps like ours [I] | Address in the invitation |
| Direct success | "Roughly 9 out of 10" by its own docs [R26] | No current large figure; 2015–2016 about 78–80 % without a relay [R32] | 70 % ± 7.1 %, conditional [R31] | "over 90 %" as an estimate [R33] |
| When hole punching fails | Traffic goes through a relay automatically; relay use starts first and moves to direct [V, P1] | **Fails.** Needs a TURN server, ours or paid | Relay needed; the default limits in go-libp2p are 2 minutes and 128 KB per direction [V, P6], too little for a room | Its own relays, always |
| After a network change | Built in; on Android the app must call `network_change()` [V, P2] | New exchange needed if the old path is dead; by hand without a server | Reconnect through a relay | Built in |
| Who runs helpers | n0, inc.: "development and hobby use only", no SLA, rate-limited, only the latest release officially supported [V, P1] | Public STUN servers of others | Nobody for us | Tailscale; an account for everyone |
| Members see IP | Yes. Guests see only the host's, the host sees all | Yes | Yes | Inside the network the Tailscale address; whether the real one is visible was not checked [?] |
| New crates | **73 / 76**, minimal features 64 / 66 | `webrtc` 0.21.5: 54 / 62. `str0m` 0.26.0: 20 / 20. `datachannel` 0.16.1: 5 / 5 plus a C++ library | 77 / 81 | **0** |
| Android | Listed as supported (aarch64, armv7) [V, P1]; see 3.5 | `webrtc`, `str0m`: no Android statement checked [?]; `datachannel` needs a C++ build | [?] | Separate app; takes the phone's only VPN slot [I] |
| Licence | MIT or Apache-2.0 | MIT/Apache-2.0; `str0m` the same; `datachannel` and libdatachannel MPL-2.0 | MIT | Friends install the app |
| Upkeep | 21 releases in 2026, last 2026-12-10; 1.x keeps the wire format by promise [V, P3] | `webrtc` 32 releases in 2026, `str0m` 17, `datachannel` 1 | 2 releases in 2026 | None in our code |
| Size | 3.6 | Not found [?] | Not found [?] | 0 |

### Why not the others

- **WebRTC without a server.** The invitation would carry the host's network addresses, the friend's app would produce an answer, and he would have to send it back by messenger while the host waits with an open port. Once per friend, and again after a lost connection. Without TURN, about one pair in five may never connect. Third-party networks used as a signalling channel would only replace n0 by something less suitable. `str0m` has the fewest crates in pure Rust, but it does no network work itself: finding addresses, STUN and all sockets would be ours.
- **libp2p.** Same class of dependencies as iroh, but we would have to run or find the relays.
- **Tailscale.** Technically the simplest, zero code for connecting. But each friend creates an account and installs a second app; sharing one machine needs the recipient to be an admin of his own network [V, P5]. Fine for development, wrong for friends.

### Rejected alternative: a relay of our own

A small forwarding service (for example Cloudflare Durable Objects, free plan, about 28 room-hours a day by our arithmetic, 6 new crates). It hides IP addresses, uses only outgoing port 443 and could serve an invitation page. The owner chose P2P without a server.
**We return to it if** the spike's connection test fails for the friends' real networks, n0 closes or restricts the public relays, iroh cannot live in our Android build, or hiding IP addresses becomes important. Messages, host logic, sync and interface stay the same: only `RoomLink` (section 6) gets another implementation, plus encryption of our own between members.

## 3. iroh for our case

### 3.1 Facts

- 1.0 is out; "an iroh v1 endpoint will be able to communicate with another iroh v1 endpoint"; wire changes only with a major version [V, P3]. Public relays serve 1.0 "until End of Life" [V, P3], yet the relay page reserves the right to drop older versions at any time [V, P1]. So **iroh must be updated with our releases**, and very old app versions may stop connecting.
- Traffic is encrypted end to end. n0 sees addresses, times and amounts, not content [V, P1].
- Our load is tiny: a few messages a minute. An idle connection costs more: one user measured about 5 200 packets sent and 5 000 received and 1.4 MB sent in an hour with two peers, because a 5-second keep-alive cannot be lengthened [V, P4 #4651]. Acceptable while music streams, not when idle; therefore the endpoint exists only while a room is open.
- Self-hosting is possible: one binary, about 4–5 MB packed, needs a public address and a DNS name [V, P1].
- Hiding addresses: the docs list a relay-only mode as "upcoming" but also show `clear_ip_transports()` as "relay connections only" [V, P1]. This corrects our first research. It would hide members from each other but put all traffic on the public relays. Not planned; check in the spike that it works, as a reserve.

### 3.2 Countries with throttling

- n0's EU relay and its lookup service are in Hetzner's address range (checked by DNS and RIPE on 2026-12-22) [V]. Hetzner is among the hosts reported in 2025 as affected by the Russian cut after about 16 KB per connection [S, R36]. A relayed room could then break again and again.
- Russia also filters QUIC by server name [S, P7], and unidentified UDP traffic was reported as largely blocked in summer 2025 [S]. iroh uses QUIC over UDP. Whether its connections pass is **[?]**.
- Same doubts apply to the other P2P options. No design on paper settles this; the friend's real network in the spike does.

### 3.3 If hole punching fails

The room runs over the relay, with a longer round trip. A guest sees «через посредника» in the member's details and nothing else. Because the clock error is at most half the round trip, sync stays within the target for round trips up to a few hundred ms [I]. If the relay fails too, joining ends with a clear message after 20 seconds.

### 3.4 Another relay later

iroh connects to its own relays and to the relay the other side has chosen [V, P1]. The invitation carries the host's relay address, so changing it on the host's side should be enough. This is to be confirmed in the spike. Default: n0's relays; a hidden setting takes another address.

### 3.5 Android and our build

- **`panic = "abort"`.** Both our release profiles use it [V]. iroh's docs warn: without a JVM context its DNS setup relies on catching a panic, and with `abort` the app dies [V, P2]. Our phone app already has `ndk_context` filled in before setup and uses it for TLS (`tls.rs`) [V], so it should work, but it must be tested in a **release** build.
- On older versions reading DNS settings failed on iroh's own threads and fell back to Google's DNS (#4502, closed) [V, P4]. Check which DNS server is really used.
- Open reports on mobile data: a direct path that validates but then carries nothing, chosen again each minute (#4644); the direct path dying during bulk upload (#4647). Both were seen with large transfers; our messages are small [V, P4].
- A host that crashed and returns with the same key on another relay may be unreachable while the old connection looks alive (#4600, open) [V, P4]. Our rejoin must close the old connection first.
- Background: iroh recommends a foreground service [V, P1]. Ours runs while music plays. After about 10 minutes of pause it may stop; then the member is away until he opens the app.
- `NetworkWatch.kt` already reports network changes to Rust; it must call `network_change()`.

### 3.6 Size and build

- Rust 1.91 is required, our workspace declares 1.89; the installed compiler is 1.99.1, so only the declaration changes [V].
- iroh's own library for Windows is about 10 MB packed, its relay program 4.5 MB packed [V]. Our addition should be in that range or below [I]. For comparison: our program is 26 MB, the installer 62 MB, the APK 24 MB.
- About 70 more crates lengthen clean builds and grow `target/`; mind the 20 GB budget.
- Feature set: without `portmapper` first. It asks the router to open a port, which raises direct success but changes somebody's router. Try both in the spike.

## 4. An invitation from end to end

The owner's rule, found in two places of `specs/004-open-shared-links/spec.md`:

- Story 4: «The link is always the YouTube Music one, never a `mixtape://` link (owner, 2026-11-25).»
- Assumptions: «A `mixtape://` link is never what gets shared: friends without Mixtape couldn't open it (owner, 2026-11-25).»

It was given for sharing tracks. Its reason (a friend without the app gets nothing) holds for rooms too, so we keep it.

**The text that is copied or shared:**

```
Послушаем вместе в Mixtape?
https://github.com/Reva1v/mixtape#room=<код>
Скопируй это сообщение и нажми в Mixtape «Войти в комнату».
```

**In the code** (base64url): format version, the host's public key (32 bytes, new for each room), secret (16 bytes), checksum (4 bytes). That is 71 characters; with the relay's address and the host's name about 110–170 [I]. Too long to type, fine to paste or scan. It contains **no IP address**.

1. **Host** presses «Слушать вместе» → notice → the app makes a new key, connects to a relay, and publishes key and relay (not the IP [V, P1]) at `dns.iroh.link`. The invitation is ready.
2. He sends the text in a messenger.
3. **Friend without Mixtape** taps the link: the project page on GitHub explains and offers the download. It exists already; it needs a short paragraph on rooms and a link to the phone app, which it does not mention today.
4. **Friend with Mixtape**:
   - PC: copies the message, presses «Войти в комнату»; the field takes the clipboard if it holds an invitation. Pasting into search works too.
   - Phone: shares the message to Mixtape (the app already receives shared text), or pastes, or scans the QR code.
   - `mixtape://room#…` may be understood by the apps, but is never offered for sharing.
5. The app checks version and checksum locally, shows the host's name from the code (marked as unverified by its nature) and the notice. Nothing is sent yet.
6. «Войти»: iroh finds the host through the relay and tries a direct path in parallel. The host's key is checked against the invitation by the encryption itself.
7. The guest sends the secret and his name. Wrong secret: closed. Right: the host sees «<имя> хочет войти», presses «Впустить», and the guest gets the full state.

The part after `#` is not sent to GitHub's server by a browser; scripts on that page could read it in theory. The messenger sees the whole text. Admission by the host covers both.

A static page of our own (for example GitHub Pages) would add a button that opens the app in one tap. Not needed for a start; it is open question 3.

## 5. Security

| Threat | Answer |
|---|---|
| Invitation forwarded or leaked | The host admits each new device; a stranger learns no tracks and no names of guests. **He does learn the host's IP address**, since connecting comes first. The code dies with the room |
| Guessing | 256-bit key plus 128-bit secret |
| Someone pretends to be the host | Impossible without the host's private key, which never leaves his device and lives as long as the room |
| Someone pretends to be another guest | Guests talk only to the host; he names the sender by the connection's key, not by the message |
| Reading on the way | QUIC with TLS 1.3, keys checked on both sides; relays only forward. No encryption of our own is needed |
| Removed guest returns | His key is refused for this room. With a new key he must be admitted again |
| Flood by someone with the code | At most 4 waiting connections and one new handshake a second; 10 seconds to send the first message; 3 wrong secrets from one key close it |
| Malformed messages | Below |
| Traces | A new key for every room and every guest; nothing stored after the room except, for 10 minutes, what is needed to return after a crash |

**Messages from others are hostile input.** Rules:

- One two-way stream per connection, frames up to 64 KB, length checked before memory is taken; other streams refused.
- Strict types, no recursion; numbers checked for range (position within the track, times within 24 hours, no NaN), lists limited (100 upcoming tracks a message, 500 in the queue).
- Track ids by `TrackId::is_valid`; texts cut to 300 characters, control and direction characters removed, shown as text and never as HTML.
- No addresses are accepted from messages: covers come from the track id.
- 5 requests a second per guest, bursts of 10. Above it: dropped, then disconnected.
- An error in one connection never reaches the player. With `panic = "abort"` any panic ends the app, so the parser must have no `unwrap`, no unchecked indexing, and must pass a fuzz test and property tests.
- A guest's requests are checked for rights by the host, not only hidden in the interface.
- Guests accept only what the plan allows: play a YouTube id, move, change the room queue. Nothing in the protocol can reach files, settings, downloads, likes or the library.

What stays: a friend you admitted can play silly tracks and knows your IP address.

## 6. Architecture

```
Host app                                              Guest app
Player → RoomHost ◀── RoomLink (iroh, direct or relay) ──▶ RoomGuest → Player
            ▲  one source of truth: queue, position, order      │
            └──────────── requests: add, pause, skip ───────────┘
```

| Place | Change |
|---|---|
| **new `crates/room`** | Messages and their checks, host logic, guest logic, clock filter, correction rules, the invitation code. No sockets, no audio, no Tauri |
| **new `crates/room-link`** | The `RoomLink` trait's iroh implementation. Separate, so that tests of the logic do not build iroh |
| `crates/audio` | More frequent, timestamped position. No start-at-time, no speed control |
| `crates/player` | A «guided» mode: load an item at a position; own mix, autoplay and crossfade off; a failure does not skip; the queue is replaced without reloading the current item. `snapshot` / `restore_snapshot` serve «Вернуть мою очередь». **The riskiest part**: `player.rs` is 3 400 lines with skip, sleep timer, preview, autoplay and unplayable rules |
| `crates/session` | `commands/room.rs`, events at most 10 a second |
| `ui/` | Button, notice, room panel, join field, names in the queue |
| `mixtape-android` | `src-tauri/src/room.rs`, bottom sheet, shared text and QR, system pause marked as «own», `network_change()` |
| Droplet Island | Embeds `mixtape-session` by path: must build with iroh too, or the room must be a cargo feature that is off there (**recommended**). Taking over playback in a room is refused |

### Messages (sketch)

JSON with a tag `t` and an ignored `Unknown`, a revision in the greeting, as in `peer/wire.rs`. The peer protocol itself is not reused: it trusts the other side with statistics and files.

| Message | From | Content |
|---|---|---|
| `hello` | guest | protocol revision, app version, name, secret |
| `wait` / `refused` | host | waiting for admission; or full, wrong version, wrong secret, removed |
| `state` | host | epoch, revision, queue, plan, members, rights |
| `plan` | host | item, source id, position, common time, playing |
| `queue` | host | revision and changes by item id |
| `ask` / `answer` | guest / host | add, remove, move, play, pause, seek, skip; the item it refers to; result |
| `status` | guest | listening, loading, paused, unavailable, difference in ms |
| `ping` / `pong` | both | timestamps |
| `bye` | both | left, removed, ended |

### States

```
Host:   none → notice → opening → open ⇄ offline(≤ 2 min) → ended
Guest:  none → code checked → notice → connecting(≤ 20 s) → waiting for admission(≤ 5 min) → following
        following ⇄ loading | own pause | unavailable track | reconnecting(≤ 2 min) → ended → own queue back
```

A guest's sound and his membership are separate states. That is the main rule against «one stalls, all stall».

## 7. Synchronisation

- **Common time**: the host's monotonic clock since the room opened. A guest measures the difference with four timestamps: 3 samples a second apart, then one every 10 s (also the sign that the link lives, see the silence rule in plan-phone.md); keeps 24, uses the one with the smallest delay. Measured anew after a network change or a move between relay and direct path. On Android the clock must also count sleep; Rust's `Instant` has to be checked for that.
- **Plan**: `position(t) = anchor_pos + (t − anchor_at)`. Sent on every change and every 10 s with the host's measured position. Old revisions are dropped.
- **System pause on the host's phone**: the plan goes on, the host follows it like a guest and jumps back in.
- **Guest**: loads at `position(now) + his usual start delay`; checks after 1 s, one jump if off by more than 250 ms; then once a second, median of 5, jump above 400 ms at most every 10 s; smaller differences above 80 ms are fixed at the next track border. After three failed corrections he is marked «без точной синхронизации» instead of jumping on.
- **Why no speed changes**: sound cards drift apart by tens of milliseconds a track (research 3.3), and our resampler has a fixed ratio.
- **Expected**: 50–150 ms [I]; the promise is 300 ms.
- **Races**: every request names the item it means; if that is no longer current, it is dropped. A plan that refers to an unknown queue revision makes the guest ask for the full state. After the host returns, a new epoch cancels everything before it.

## 8. Stages

### Stage 1: the spike

A throwaway branch, no interface beyond a test screen. **Release builds** on both sides.

**Built**: `crates/room` with clock and correction rules, `room-link` on iroh, a small Windows test program and a phone test build. They connect by an invitation, exchange pings and plans, let the existing player follow with sound at zero, and write a log.

| # | Measured | How | Pass | Stop |
|---|---|---|---|---|
| A | Connecting | 20 tries for each pair, spread over 3 times of day: host's home ↔ own phone on mobile data; host's home ↔ friend's home; host's home ↔ friend's phone on mobile data | ≥ 19 of 20 within 10 s for each pair | < 16 of 20 for a pair with a friend |
| B | Direct or relayed | Share per pair, round trip of both, once with and once without `portmapper` | At least one pair with a friend is direct | None is direct: **the owner decides**, since every room would lean on n0's relays |
| C | Clock | Phone on mobile data, connected to the PC by USB for reference: offset by iroh against offset over USB | Error ≤ 100 ms in 95 % of samples | > 250 ms |
| D | Following | 60 minutes, one natural track change after another plus 10 seeks and 10 skips, positions of both logged in common time | ≤ 300 ms for 95 % of the time; after the first 5 s of a track at most one jump in 5 minutes | > 500 ms, or jumps that cannot be removed |
| E | Staying connected | 60 minutes, phone locked, playing; 10 × Wi-Fi ↔ mobile data; 10 × 20 s without network | No unrecovered break; back within 10 s in 9 of 10 | Back in < 7 of 10 |
| F | Android | Release build with `panic = "abort"`, start without network, change of network, which DNS server is asked | No crash, system DNS used | A crash we cannot avoid |
| G | Cost | Size of program and APK, clean build time, memory with a room, mobile data an hour, battery over an hour with and without a room | ≤ +10 MB each, ≤ +25 % build time, ≤ +20 MB memory, ≤ 5 MB an hour, ≤ 2 percentage points of battery | More than twice any of these: the owner decides |

Results between pass and stop are shown to the owner with a proposal. A stop in A, C, D, E or F ends the P2P way; the next step is the rejected relay or no rooms. The percentages with 20 tries are rough: 19 of 20 does not prove 95 %.

**What the owner must do himself** (agents cannot):

1. Name a friend in another home, with his country, provider and device, and ask him for about an hour, at best on two different days. Tell him that both sides see each other's IP address and that the test program is unsigned, so Windows will warn.
2. Give his own phone for about 2–3 hours in total: mobile data on, one hour locked, one hour of switching networks. About 100 MB of mobile data for the streams.
3. Allow agents to run a player on the PC with the sound at zero, while he is away from it.
4. Approve the test builds being given to the friend, and the amendment below before stage 2.
5. Read the results and say go or stop.

### After the spike

| Stage | Content | Tasks |
|---|---|---|
| 1 | Spike | 14–18 |
| 2 | Room logic and the player's guided mode, tested with a simulated network | 20–25 |
| 3 | Real link: admission, return after a break, limits, invitation code, version check, README paragraph | 12–16 |
| 4 | PC interface, texts in three languages | 11–14 |
| 5 | Phone | 17–22 |
| 6 | Live check with a friend, both releases, island check | 5–6 |
| **Total** | | **79–101** |

An estimate, based on spec 010 with 58 tasks. Stages 4 and 5 can run at the same time after 3. «PC first» moves stage 5 behind a first release.

**Money**: nothing. If the public relays ever stop being enough: n0's Pro plan from $19 a month [R28], or a rented server (from about €6 a month before VAT, [R25]) with the free relay program.

### Testing without sound and network

1. `crates/room` with virtual time: a host and up to three guests, a simulated network with delay, jitter, loss, unequal directions, breaks, clocks off by ±100 ppm; random actions with a fixed seed. At the end all queues are equal, the difference is under 300 ms and the number of jumps is limited.
2. Property and fuzz tests for messages and the invitation code.
3. Player tests with a fake provider, as in `player_unplayable_tests.rs`; the engine with `Output::fake`.
4. `room-link`: two endpoints on one machine without relays and lookup. Tests never use the internet.
5. Mutation checks for rights, admission and correction rules.

## 9. Constitution

| Principle | Result |
|---|---|
| I Performance | Nothing runs without a room; the host never waits |
| II Interface | One button; loading, waiting, error and lost-connection states needed |
| III Local-first | A lost room never stops local playback |
| IV YouTube in one module | Only ids are used |
| **V Simplicity** | **Conflict**: several people; a large new dependency; somebody else's service |
| VI Clean-room | Metrolist is GPL-3.0; ideas and numbers only, no code or schema |

**Amendment for approval.** Added to the end of principle V, version 1.0.0 → **2.0.0** (it redefines «один пользователь», which Governance counts as MAJOR):

> **Исключение: комнаты (019).** Для совместного прослушивания приложение MAY соединять владельца с несколькими людьми, которых он пригласил сам. При этом:
> - своих серверов и аккаунтов по-прежнему нет; участники соединяются напрямую, а чужая служба соединения (сейчас n0/iroh) используется только чтобы найти друг друга и, если напрямую нельзя, передавать зашифрованные сообщения;
> - до соединения приложение MUST прямо сказать, что участники увидят IP-адрес друг друга;
> - между участниками MUST NOT передаваться аудио, файлы, cookies, библиотека и статистика;
> - без открытой комнаты эта часть MUST NOT ничего запускать и ни с чем соединяться; если служба недоступна, всё остальное приложение MUST работать полностью;
> - публичных комнат и списков комнат нет.
>
> Причина новой зависимости: без неё пришлось бы держать свой сервер или заставлять друзей обмениваться кодами в обе стороны.

## 10. Risks

| Risk | Weight | Answer |
|---|---|---|
| A friend's network or country blocks UDP or the relays | Unknown, decisive | Spike A with the real friend |
| n0 changes or ends the public relays | Medium over years | Relay address can be changed; own relay program exists; relay design as reserve |
| New bugs in normal playback from the guided mode | High | Separate mode, all existing tests, SC-007 |
| iroh trouble on Android | Medium | Spike E and F; feature can be switched off by a cargo feature |
| Constant jumps on bad networks | Medium | Limits and backing off (section 7) |
| Old app versions stop connecting | Medium | Update iroh with releases; clear text |
| Friends do not use it | Real | The owner accepted it; the spike already needs a friend |
| Terms of YouTube | Unchanged for private rooms | No public rooms, no audio sent |

## Sources added in this revision

- P1. iroh docs, https://docs.iroh.computer/llms-full.txt (security, public relays, enterprise networks, Android), https://docs.iroh.computer/iroh-services/relays/public
- P2. https://docs.rs/iroh/1.7.0/iroh/endpoint/struct.Endpoint.html
- P3. https://iroh.computer/blog/v1
- P4. https://github.com/n0-computer/iroh/issues: 4502, 4600, 4644, 4647, 4651
- P5. https://tailscale.com/kb/1084/sharing
- P6. https://github.com/libp2p/go-libp2p/blob/master/p2p/protocol/circuitv2/relay/resources.go
- P7. https://www.petsymposium.org/foci/2026/foci-2026-0010.php (abstract); the UDP report of 2025 comes from a search summary only
- Versions, licences and release counts: crates.io and the GitHub API, 2026-12-22. File sizes: releases of n0-computer/iroh 1.7.0 and iroh-ffi 2.0.0.
