# Design: rooms for listening together

Date: 2026-12-22. Companion of spec.md and research.md. A proposal; nothing was built or measured.

## 1. Recommendation

**Do not start with rooms. Start with stage 0, a link to the current moment, and build rooms only if it gets used.**

If rooms are built: the host's app decides everything, a small relay forwards encrypted messages, guests jump to the right place instead of changing speed, and the room ends with the host. PC and phone share all logic in Rust.

| | Stage 0: link to the moment | Stage 1: room v1 |
|---|---|---|
| What a friend gets | Joins the same queue at the same second, once | Follows pause, seek, skip; adds tracks |
| Later pause or skip by the host | Not passed on; send a new link | Passed on |
| Server | None | Small relay |
| Constitution | No change | Amendment of principle V |
| Size (section 11) | About 10–12 tasks | About 75–95 tasks |

## 2. Stage 0: link to the moment

The link carries track ids, position and the wall-clock time at which that position was true. `mixtape://play?ids=…&at=<ms>` already exists (`crates/sync/src/mixtape_link.rs`, at most 500 ids); a new optional `t=<unix ms>` is added.

- The receiver computes `position = at + (now − t)`, walks over the lengths of the following tracks if needed, and starts there. Older apps ignore `t` and start at `at` (their parser reads only the parameters it knows).
- Accuracy depends on both system clocks, usually well under a second but not guaranteed. Start delay is added on top.
- It is only correct if the sender does not pause. The card says «Играет сейчас у <имя>, 1:32».
- Track lengths are needed to walk over tracks; either limit the link to the current track plus a few, or add lengths.
- The owner decided on 2026-11-25 that `mixtape://` links are never shared, because friends without the app cannot open them. So this also needs a web page that opens the app (static, the data after `#`), or pasting into the search box. Whether the search box accepts a `mixtape://` link today was not checked.

This is not a room. Its value is learning whether friends install the app and join at all.

## 3. Architecture of rooms

```
Host app                         Relay                      Guest app
Player → RoomHost  ──encrypted──▶ forwards by room ──▶  RoomGuest → Player
   ▲        ▲                    (cannot read)               │
   │        └────────── requests: add, pause, skip ◀─────────┘
   └── the only source of truth: queue, position, order
```

- **Star, host in the middle.** Guests send *requests*; the host's app checks rights, applies them to its own player and publishes the result. One order for everyone without consensus algorithms.
- **The relay knows nothing** about tracks or playback, so our logic stays in Rust, tested once, and the transport can be swapped (relay, iroh, LAN) without touching it.
- **The host's player is not slowed.** It acts first and informs the others afterwards.

## 4. Synchronisation

### 4.1 Common time

- Common time = the host's monotonic clock, in ms since the room opened. Wall clocks are never used.
- A guest measures the offset with four timestamps through the relay: 3 samples 1 s apart on joining, then one every 30 s. Keep 8, use the one with the smallest delay. Drop samples with a round trip over 2 s.
- After a network change or a device wake-up, forget everything and measure again. Android note: use a clock that counts sleep time; Rust's `Instant` must be checked for this.

### 4.2 The plan

```
Plan { rev, item, source_id, anchor_pos_ms, anchor_at, playing }
position(t) = anchor_pos_ms + (t − anchor_at)   while playing
```

The host publishes a plan on every change and every 10 s with its measured position, so slow drift or a stall of the host is followed. `rev` only grows; older plans are dropped.

### 4.3 What a guest does

1. **New item**: load the source at `position(now) + expected start delay`. The expected delay is a running average of this device's own starts, first for local and streamed tracks separately.
2. **1 s after sound started**: compare. Difference above 250 ms: one seek.
3. **During the track**: check once a second, median of 5 values. Above 400 ms: seek, at most once in 10 s. Below: remember.
4. **At a natural track border**: if the remembered difference is above 80 ms, start the next track that much later or further in. Otherwise leave gapless alone.
5. **After a stall**: seek to `position(now)`, only if those bytes are loaded or can be loaded; otherwise aim a little ahead.

If corrections fail 3 times in a row, widen the limit for that member and show «без точной синхронизации» instead of jumping forever. Metrolist's stutter reports are a warning here.

No speed changes: drift is only tens of milliseconds a track (research 3.3), and our resampler has a fixed ratio.

### 4.4 Numbers we expect

Error = clock offset (up to half the round trip, usually much less) + position measuring (about one device buffer) + what is left after correction. 50–150 ms is plausible; 300 ms is the promise. **This is an estimate**; the spike in stage 1a must confirm it.

Output delay behind our engine (wired tens of ms, Bluetooth about 250–370 ms) stays uncorrected in v1. `cpal` offers a timestamp we can use later.

### 4.5 Races

| Race | Rule |
|---|---|
| Two «Дальше» at once | Request names the item it wants to leave; if it is no longer current, drop it |
| Seek of an old track | Same check on item id |
| Guest drags the slider while a plan arrives | The local gesture wins until released, then the request is sent |
| Guest acts, answer is late | The guest's screen shows the action as pending; the sound changes only with the plan |
| Plan arrives before the queue | Plan carries `queue_rev`; unknown → ask for a full state |
| Host reconnects | New `epoch`; guests drop everything from before and take the full state |

## 5. Messages (sketch)

Same style as `peer/wire.rs`: JSON with tag `t`, `#[serde(other)] Unknown`, a revision in the greeting. Not added to the peer protocol itself: that is a trusted link between two devices of one owner, with stats and file transfer. **Sharing it with friends would be a security mistake.**

| Message | From | Content |
|---|---|---|
| `hello` | both | room protocol revision, app version, name |
| `state` | host → one / all | epoch, rev, full queue, plan, members, rights mode |
| `plan` | host → all | section 4.2 |
| `queue` | host → all | queue_rev, changes: insert, remove, move, with item ids |
| `next` | host → all | what to prepare |
| `members` | host → all | names, states |
| `ask` | guest → host | request id; add, remove, move, play, pause, seek, skip, jump; item it refers to |
| `answer` | host → guest | request id; done or refused with a reason |
| `status` | guest → host | listening, loading, paused, unavailable + reason, difference in ms |
| `ping` / `pong` | guest ↔ host | timestamps |
| `bye` | both | left, removed, room ended |

Limits: 64 KB a frame, at most 100 upcoming tracks sent (more as they come up), text fields 300 characters, ids checked by `TrackId::is_valid`, 5 requests a second per guest. Covers are loaded by each client from the track id, never from an address in a message.

## 6. States

```
Host:   none → opening → open ⇄ reconnecting(≤ 2 min) → ended
Guest:  none → checking link → asking user → joining → following
        following ⇄ loading | own pause | unavailable track | reconnecting(≤ 2 min)
        any → ended (left, removed, host gone) → offer own queue back
```

A guest's sound state is separate from his room membership. That is the main rule against «one stalls, all stall».

## 7. Relay

A per-room object that accepts WebSocket connections and forwards frames; about 200–300 lines [estimate]. Recommended host: Cloudflare Workers with Durable Objects, free plan.

- **Create**: the host sends a random room id and a hash of a host token. **Join**: room id only. The relay stamps every frame with a sender number, so a guest cannot pretend to be the host to the others.
- **Encryption**: the key is in the link after `#` and never reaches the relay. ChaCha20-Poly1305 as in the peer link, but with a separate key per sender and connection (HKDF of the room key and a random value) and a counter. One shared key with counters from several senders would repeat nonces.
- **What it sees**: IP addresses, times, sizes. It writes no logs of its own and stores nothing except the room's expiry time.
- **Limits**: 10 connections a room, 20 frames/s each, 64 KB, 10 new rooms a minute per address, room closed 2 minutes after the host is gone and after 24 hours at most.
- **Abuse**: the address is visible in a public repository, so strangers could use it. The limits, the free plan's hard stop (operations fail, no bill) and a kill switch contain that. Worst case: rooms do not work that day.
- **The same Worker serves the invitation page** (`https://…/r/<id>#<key>`), which opens the app or explains where to get it. This answers the owner's rule about shared links.
- **Address** is a setting with a default, so another relay can be used without a new release.

If a friend is in a country where Cloudflare is throttled, use the same code of messages over another transport: a VPS (about €6 a month) or iroh.

## 8. Where it goes in our code

| Place | Change |
|---|---|
| **new `crates/room`** | Messages, checks, host logic, guest logic, clock filter, correction rules. No sockets, no audio, no Tauri: time and events come in, commands go out |
| `crates/audio` | More frequent, timestamped position (frames + instant from the callback). No start-at-time, no speed control in v1 |
| `crates/player` | A «guided» mode: load item at position, own mix/autoplay off, crossfade off, failure does not skip, queue replaced without reloading the current item. Reuses `snapshot` / `restore_snapshot` for «Вернуть мою очередь». **The riskiest part**: `player.rs` is 3 400 lines with skip, sleep timer, preview, autoplay and unplayable rules, all of which must respect the mode |
| `crates/sync` | WebSocket client; parsing of the invitation link beside `mixtape_link.rs` |
| `crates/session` | `commands/room.rs`, events to the interface at most 10 a second |
| `ui/` | Button, room panel, join dialog, names in the queue, member states |
| `mixtape-android` | `src-tauri/src/room.rs`, bottom sheet, links and QR (scanner exists for pairing), system pause marked as «own», connection kept while the playback service runs |
| Droplet Island | Embeds `mixtape-session` by path, so it must still compile after new events and types. No interface. Taking over playback while a room is open must be refused or confirmed in the hand-off protocol |

Interplay to design with care: system pause vs. user pause on the phone (`AudioFocus.kt` already marks transient ones, but permanent loss and unplugging look like a normal pause today), 014 live broadcasts, 017 marks, «Продолжить на телефоне».

## 9. Testing without sound

1. **`crates/room` with virtual time**: a host and three guests as plain state machines and a simulated network with delay, jitter, loss, asymmetry, reordering across reconnects, clocks running ±100 ppm. Checks: all queues equal at the end, difference under 300 ms, no more than the allowed seeks. Random sequences of actions with a fixed seed.
2. **Player**: fake provider and engine events, as in `player_unplayable_tests.rs`.
3. **Engine**: the existing fake output (`Output::fake`) gives position and timestamps without a device.
4. **Transport**: `tokio::io::duplex` and a local fake relay. Tests never use the internet.
5. **Relay**: the provider's local runner in its own test job, separate from `cargo test`.
6. **Live, once, with the owner's consent**: PC and phone on mobile data, muted, one hour; both write their positions in common time to a log, a script compares them for SC-002.

Mutation checks for the correction rules, rights and nonce handling.

## 10. Constitution check

| Principle | Result |
|---|---|
| I Performance | OK if nothing starts without a room; host never waits. Joining and cold tracks may take longer than 150 ms, as streams do today |
| II Interface | Room behind one button; needs loading, empty, error and lost-connection states |
| III Local-first | OK: a room is a network feature; losing it never stops local playback |
| IV YouTube in one module | OK, only ids are used |
| **V Simplicity** | **Conflict.** «Один пользователь», «нет своих серверов». Also a new crate and dependency |
| VI Clean-room | OK. Metrolist is GPL-3.0: ideas and numbers only, no code or schema |

Proposed amendment, only if the owner says yes (by the Governance rules a redefinition of a principle is MAJOR, so 2.0.0):

> V. … Исключение: комнаты для совместного прослушивания. Допускается один сервер-посредник, который только пересылает зашифрованные сообщения, ничего не хранит, не требует аккаунтов и бесплатен. Без него всё остальное приложение MUST работать полностью.

The iroh variant avoids our own server but still depends on somebody's relays, and still breaks «один пользователь».

## 11. Stages, effort, cost

Size in tasks of our usual kind. Basis: spec 010 (continue on the other device) had 58 tasks, and its five main Rust files are about 6 500 lines with tests. A room is larger: several members, rights, reconnects, a player mode, a relay. These are estimates, not measurements.

| Stage | Content | Tasks | Stop if |
|---|---|---|---|
| 0 | Link to the moment + web page | 10–12 | Nobody uses it in a month |
| 1a | Spike: clock and correction rules in `crates/room`, PC and phone over the existing home link, positions logged | 10–12 | Difference over 300 ms, or stutter that cannot be removed |
| 1b | Player mode, host and guest logic | 20–25 | |
| 1c | Relay, encryption, invitations, reconnects | 15–20 | |
| 1d | PC interface | 12–15 | |
| 1e | Phone | 18–23 | |
| **1 in total** | Stories 1–3 and version check | **75–95** | |
| 2 | Story 4 in full, handover from the island | 10–15 | |
| 3 | Not planned: same-room sync (timestamps, start at a time, fine speed control, manual offset, calibration) | a separate feature | |

**Cheaper cut of stage 1**: only the PC can host, only the host controls, guests listen and add. Saves perhaps a fifth; the player mode, relay and reconnects remain.

**Money**: 0 a month on the free plan, about 28 room-hours a day even without sleeping objects. $5 a month if ever exceeded. VPS: about €6 a month before VAT plus maintenance. A domain is optional.

**Running cost that is not money**: an account to keep, a service to redeploy when the provider changes something, support for friends («у меня не заходит»), and a protocol that must stay compatible between versions of other people.

## 12. Rejected

| Alternative | Why |
|---|---|
| Relay that owns the room state (like Metrolist) | Survives the host leaving, but logic lives twice, the server reads what people listen to, about 9 300 lines there |
| Using Metrolist's public server | Not ours, may block or alter other clients |
| iroh first | About 73 new crates, needs newer Rust, shows IP addresses, public relays for «development and hobby use» without guarantees. Good second choice, and the first if no server is allowed |
| WebRTC, MQTT, Matrix, libp2p | See research section 4 |
| Friends in the owner's Tailscale | Every friend installs and signs in to another app, and gets into the owner's network |
| Adding friends to the peer protocol | It trusts the other side with stats and files |
| Speed changes for sync | Not needed for remote listening; new audio code; possible pitch effects |
| Waiting until everyone has loaded | Slowest member rules; Metrolist needs 25–30 s timeouts for it |
| Streaming the host's audio | Redistribution, bandwidth, delay |
| Automatic new host | Two hosts at once, lost queue, different rights; ending is simple and Spotify does the same |

## 13. Risks

| Risk | Weight | Answer |
|---|---|---|
| Nobody to listen with | High, likely | Stage 0 first; question 1 |
| New bugs in normal playback from the player mode | High | Separate mode, all existing tests, SC-007 |
| Constant jumps on bad networks | Medium | Limits and backing off (4.3) |
| Cloudflare not reachable for a friend | Unknown | Ask countries first; exchangeable transport |
| YouTube blocks a client type, both apps stop for everyone | Existing | Rooms make it visible to friends too |
| Phone in the background | Medium | Works while playing; long pauses lose the connection, say so |
| Terms of YouTube | Unchanged for private rooms | No public rooms, no audio relayed |

## 14. Why not build it

1. Mixtape is made for one person. The feature is worth nothing until others install an unofficial player from GitHub and keep it updated. A friend on an iPhone or with only Spotify is out.
2. It is probably larger than any feature so far measured in tasks, and touches the most fragile part, the player.
3. It breaks the principle that kept the project simple, and brings a service that must be looked after.
4. Friends usually want to talk. On a phone a call pauses the music, so the room competes with the conversation.
5. The same evening is possible today with a shared link and «три, два, один», or with an existing service.
6. An equalizer or better recognition is used every day by the one certain user.

**For building it**: no official counterpart in YouTube Music was found, transport costs nothing, much is reusable (snapshots, prefetch, unavailable tracks, encryption, revisions), and remote sync is technically modest.

**Verdict**: worthwhile only with two or more real people. Stage 0 finds that out cheaply.
