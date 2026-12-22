# Research: rooms for listening to tracks together

Date: 2026-12-22. Purpose: let the owner decide whether to build the feature at all.

> **Later the same day the owner decided**: build rooms, over direct P2P, without our own server. The verdicts in section 4 are from before that decision; the detailed P2P comparison is in design.md, section 2.

Marks: **[V]** read in a primary source (official docs, source code, our code). **[S]** secondary source or a search summary only. **[I]** our inference or arithmetic. **[?]** not verified. Web pages were mostly read through an extraction tool, so check a number on its page before relying on it in a contract or a bill.

## 1. What decides the design

1. Only ids and playback state need to travel. Every client already gets its own audio, so the network part is tiny. The hard part is player behaviour, not bandwidth. [I]
2. For friends in different places a difference of 100–300 ms cannot be heard by either of them (each hears only their own copy). For speakers in one room it can. These are two different products. [I]
3. People complain about sync being broken (songs restarting, different songs playing), about reconnecting, and about only the host having control. We found one request for finer sync in Metrolist (#3294) and a general "members hear a delay" one (#2564). [V]
4. Automatic pauses (phone call, headphones unplugged, lost network) must stay local to the member, or one phone call stops the music for everybody. [I, from our AudioFocus code and Apple's "suspension" idea]
5. We found no official YouTube Music feature of this kind; only third-party extensions (ListenTogether for Firefox, YTM Jam for Chrome). Absence is not proven. [S]

## 2. Existing products

| Product | Who controls | Queue | Host leaves | Sync / transport | What fails |
|---|---|---|---|---|---|
| Spotify Jam | Everyone by default; host can turn off «Let others change what's playing», guests then only add [V1] | Shared; guests add | Jam ends for everyone [V1] | Closed. Remote listening needs Premium [V1]. Up to 32 people at launch [S2] | Tracks restart for guests when somebody adds to the queue or reconnects [V3]; members hear different songs, which Spotify staff attribute to regional availability [V4] |
| Apple SharePlay | Everybody; the system propagates play, pause, seek [V5] | App's own | [?] | Coordinator over the group session; content comes from each app. A stall or audio interruption becomes a local **suspension** that does not affect the others; the app chooses which reasons make the group wait [V5, V6] | — |
| Discord Listen Along | The friend you follow | None | [?] | Spotify Premium; not while voice chatting; silence while a free friend hears ads [V7] | Not possible together with voice chat |
| Syncplay | Everyone, or operators in "managed rooms" [V8] | Shared playlist | Room lives on the server | Server relays state; thresholds below [V9] | Files of different length are only warned about |
| Watch2Gether | Owner / moderator / member; by default all can play and add [S10] | Shared | Room persists | Central server [S10] | — |
| Jellyfin SyncPlay | Group members | Shared | [?] | Server schedules commands at a time "When"; group waits for buffering members [V11] | Code comment: "SpeedToSync sounds bad on songs"; trouble on Android Chrome [V12] |
| Metrolist Listen Together | **Host only**; guests suggest, host approves (auto-approve option); host can transfer the role [V13, V14] | Host's, up to 1 000 tracks | After 30 s the member with the lowest round trip takes over; the old host gets the room back within 15 min [V15] | WebSocket + protobuf, central server [V15] | See 2.1 |
| AmpMe | Host | Host's | [?] | Same-room phones as one speaker | Store reviews about subscription price and glitches [S16] |
| Snapcast | Server | — | — | Server streams audio, clients play at a server time; "typically the deviation is below 0.2 ms" [V17] | Needs audio streaming and exact output timing |
| AirPlay 2 / Sonos | — | — | — | Clock sync by a PTP-based protocol, buffer of about 0.5 s (AirPlay 2) to 2–2.25 s (classic) as seen by Shairport Sync [V18]. No measured inter-room figures found [?] | — |

### 2.1 Metrolist in detail (closest to us: a YouTube Music client)

Read at commits `287f35b` (app, 2026-12-22) and `570aa97` (server, 2026-12-07); both GPL-3.0. Ideas only, no code may be copied into Mixtape without taking on GPL terms.

- Server: Rust, about 9 300 lines in `src/`. Limits worth noting: 100 members per room, 10 000 rooms, 60 messages/s per client, 32 connections and 10 room creations per minute per source, 8-character codes, 15 min reconnect grace. [V15]
- Clock: NTP-like samples from ping; samples with a round trip over 2 s or 500 ms worse than the best are dropped; offset smoothed. Ping every 2 s at first, then every 15 s. [V13]
- Drift: below 50 ms nothing; 50–750 ms playback speed change of at most ±1.5 %; above 750 ms, or paused, or no clock: seek. [V13]
- Track change: everyone prepares paused, reports ready, then plays; barrier 25 s, ready timeout 30 s. [V13]
- The server owns a `revision`; stale actions are rejected; a hash of track and queue detects disagreement and triggers a full resend. [V15]
- Guests must play the host's exact track, not their own preferred audio version. [V14]
- The client's room code is about 13 000 lines including tests and generated-style codecs, much of it about reconnects and races. That is the honest price signal. [V]
- **Their public server is not an option for us**: its policy can block other clients, replace the queue title with an ad or insert a track; the sample policy already names two clones. [V15]

Issues ([V19], titles and comments read): endless reconnecting (#5402, #4855), stutter every 20–30 s (#2683), song restarts when a queue item is removed (#5415), guest and co-host controls asked repeatedly and refused (#2703, #5521), guests adding songs (#3011), offset setting for sync (#3294, refused), joining by link (#2569).

### 2.2 What we take from this

- Everyone can add. Controls for everyone is the default in Spotify and Watch2Gether; host-only control is Metrolist's most repeated complaint. Make it a switch.
- Never reload the playing track because the queue changed.
- Members leave and return on their own; a member's stall does not stop the room.
- Host leaving: ending the room is acceptable (Spotify does it). Failover is where much of the complexity sits.

## 3. Synchronisation

### 3.1 Numbers from others

| Source | Ignore below | Speed change | Seek above |
|---|---|---|---|
| Syncplay [V9] | 1.5 s | 0.95× until 0.1 s | rewind 4 s, fast-forward 5 s |
| Jellyfin web [V12] | 60 ms | yes, for up to 3 s of difference | 400 ms |
| Metrolist [V13] | 50 ms | ±1.5 % up to 750 ms | 750 ms |
| Snapcast [V17] | 0.1 ms | up to ±0.05 % (drops or repeats single samples) | large errors |

### 3.2 Clock offset

- Four timestamps: `offset = ((T2−T1)+(T3−T4))/2`, `delay = (T4−T1)−(T3−T2)`; keep the last 8 samples and trust the one with the smallest delay (RFC 5905) [V20]. The error is at most half the round trip, reached only when one direction takes all the delay. [I]
- Jellyfin takes 3 quick samples 1 s apart, then one a minute, and tracks 8. [V12]
- A monotonic clock per device plus a measured offset avoids wrong wall clocks. [I]

### 3.3 Drift between sound cards

RFC 5905 assumes a clock frequency tolerance of 15 ppm [V20]; sound card crystals can be worse, 100 ppm is a pessimistic assumption [?]. At 100 ppm the difference is 24 ms after a 4-minute track and 360 ms after an hour; at 15 ppm 54 ms an hour. [I]

**Consequence: remote rooms do not need speed changes at all.** Correcting at track borders, plus one seek after a stall, is enough. [I]

If speed changes are ever used: ±1.5 % is 26 cents of pitch, ±0.5 % is 8.6 cents, ±0.05 % is 0.9 cents [I]. Tempo differences are noticed at roughly 5–10 % [S21]; we found no good source for the pitch side.

### 3.4 Same-room speakers

- Two copies fuse into one sound below the echo threshold: about 50 ms for speech, up to about 100 ms for music, depending on the material [S22]. Colouration appears earlier. A practical target is under 20–30 ms. [I]
- Bluetooth breaks this: average 308 ms (SBC), 316 (aptX), 324 (LDAC), 369 (AAC) over four Android phones in a 2021 article, phone-dependent [V23]. A wired output is far lower. So a per-device offset would be required.

### 3.5 What our engine can do today [V, code]

- Position is counted from frames taken by the device callback (`Timeline::position`), reported about once a second. The device's own delay after that is not included.
- The output buffer is 300 ms (`RING_MS`). `seek` flushes and refills; the flush uses a short fade.
- `cpal` 0.18.2 passes a playback timestamp to the callback on WASAPI and AAudio, including stream latency; our callback ignores it. Whether it includes Bluetooth delay on phones is **[?]**.
- No scheduled start ("play at time T") and no speed control: the resampler has a fixed ratio.
- Crossfade and smart transitions change when the next track begins, and depend on each device's settings and analysis. In a room they must be off, otherwise members drift apart by seconds.
- `AudioMap` may play another video's audio for a track (clip → audio version), per device. The room must carry the id really played.
- Prefetch resolves 5 tracks ahead and caches 1, so natural transitions are smooth for members too.
- On the phone, a transient audio focus loss pauses and later resumes (`AudioFocus.kt`): a call pauses the music.

## 4. Transport

What we need: 2–10 members, small messages, a few a minute, works on home and mobile networks, members install nothing but Mixtape.

| Option | Reach | Members see each other's IP | Money | New crates in our lock [V, resolved with cargo, not built] | Verdict |
|---|---|---|---|---|---|
| Existing peer link (LAN / Tailscale) | Only own network; friends need Tailscale. Free plan: 6 users [V24] | Yes | 0 | 0 | Good for testing, not for friends |
| Relay, serverless with per-room object (Cloudflare Durable Objects) | Outgoing port 443, works on most networks. **Throttled in Russia** (below) | No | 0 on the free plan | WebSocket client: 6 | Recommended before the owner's decision; now the reserve |
| Relay on a VPS | Same, address of our choice | No | Hetzner CX23 from €5.99, CAX11 from €6.49 a month before VAT, both shown as unavailable on 2026-12-22 [V25] | 6 | Works, but a machine to patch |
| iroh (P2P with public relays) | Direct in "roughly 9 out of 10" by its own FAQ [V26], relay otherwise | **Yes**; the docs list a relay-only mode as upcoming, yet also show a setting for "relay connections only" (design.md 3.1) [V26] | 0 on public relays: "development and hobby use only", no SLA [V27]; Pro $19/month [V28] | 73 on the PC, 76 on the phone; needs Rust 1.91, our workspace declares 1.89 | **Chosen way** after the owner's decision |
| WebRTC data channels | Needs signalling anyway, plus TURN for part of the users | Yes | Signalling + TURN | Not measured | Worst of both: a server and P2P |
| libp2p | Needs own relays / bootstrap | Yes | — | Not measured | Too large for this |
| MQTT cloud broker | Good | No | HiveMQ free: 100 connections, 10 GB/month [S29]; EMQX free: 1 M session minutes, 1 GB [S29] | small client | One credential inside a public app: anyone can read and flood all topics. Rejected |
| Matrix | Good | No | Needs accounts; default 0.2 messages/s, burst 10 on Synapse [S30] | large SDK | Accounts and rate limits. Rejected |

**NAT numbers.** libp2p study: 70 % ± 7.1 % of hole punches succeed, 4.4 M attempts, 85 000+ networks, and the figure is conditional on earlier steps [V31]. WebRTC statistics of 2015–2016: about 20–22 % of calls need TURN; no recent large public figure found [S32]. Tailscale estimates over 90 % with basic techniques [V33]. So P2P without any relay loses 10–30 % of pairs.

**Cloudflare limits** (Durable Objects, free plan) [V34, V35]: 100 000 requests/day, 13 000 GB-s/day, 5 GB storage; incoming WebSocket messages count 20:1, outgoing are free; no traffic charge. When a limit is reached operations fail, there is no bill. Paid: from $5/month.
Arithmetic [I]: 5 members make about 1 400 incoming messages an hour = about 70 billed requests. An object kept awake uses 0.125 GB × 3 600 s = 450 GB-s an hour. The free plan then holds about **28 room-hours a day** even if nothing ever sleeps. Far above need.

**Russia** [V36, 2025]: since 2025-06-09 Russian providers cut connections to Cloudflare after about 16 KB; Cloudflare said it cannot fix it lawfully, and other foreign hosts (Hetzner, DigitalOcean, OVH) also appeared affected. Status in December 2026 was not found **[?]**. If a friend lives there, a Cloudflare relay may not work without a VPN; YouTube itself is also a question there.

**Android** [V37, V38]: Doze suspends network and ignores wake locks when the phone lies still with the screen off. Playback runs in a foreground service, which our app already has, with a Wi-Fi lock. Media3 takes the service out of the foreground after 10 minutes of pause. So a playing member stays connected, a room paused for long loses its phones and they must rejoin. Our own link already lives by this 10-minute rule. Push wake-ups would need Google's messaging service; not worth it.

## 5. Tracks

| Case | What happens | Handling |
|---|---|---|
| Blocked by region, age, Premium, removed | Spotify members then hear different songs | The member is silent for this track, sees why, and joins at the next. Existing marks of 017 apply |
| Clip vs. audio version, different cuts | Different length and offset | Send the really played id and its length; differing more than 2 s: treat as another version |
| Host's own uploads and local files | Nobody else can open them | Shown as «только у хозяина»; members are silent |
| Live broadcasts | No common position | Each plays the live edge, marked «без синхронизации» |
| Ads, skip-silence | Our clients have neither | — |

Audio never passes between members. The «file from the paired PC» path of 017 stays between the owner's own devices.

## 6. Legal, facts only (not advice)

- YouTube terms allow use for "personal, non-commercial use" and give as an example that you may not "publicly screen videos or stream music from the Service"; they also forbid automated access without permission and circumventing the service [V39].
- Mixtape already uses YouTube without the official player; rooms do not change that. In our design no audio is redistributed: each member fetches the track, as today. [I]
- What would change the picture: public rooms or a room list, a commercial offer, relaying audio, or a public service used by strangers. All are out of scope. Whether a small private room counts as "public" depends on the country; we did not research case law. **[?]**
- A relay operator handles IP addresses of friends, even if it stores nothing. With Cloudflare, its logs are outside our control.

## 7. Security

- Guessing: Metrolist's 8 characters from 34 symbols are about 1.8 × 10¹² codes, protected by rate limits [I]. A link with a 128-bit secret cannot be guessed, but cannot be typed: share by link or QR.
- The secret in the part of the link after `#` is not sent to a web server by browsers. A relay that never sees it can only forward encrypted messages.
- Anyone who has the link can join and pass it on. Remedies: remove a member, close the door, new link.
- Members see: chosen name, tracks, join and leave. With a relay not the IP; with P2P the IP too.
- All text from others is untrusted: length limits, plain text only, ids checked, no remote picture addresses.
- Versions: PC and phone update separately. Our peer protocol already has the pattern: announced revision, lower of both used, unknown messages ignored.

## 8. Not checked

- Nothing was built or measured: start delay of a cold stream on both apps, real sync error, battery cost, iroh or a WebSocket client inside our Android build.
- Cloudflare access from specific countries today; which countries the owner's friends live in.
- Discord's own help page answered 403; the Spotify page was used instead.
- How many friends would really use it. No research can answer that, and it matters most.

## Sources

1. https://support.spotify.com/us/article/jam/
2. https://techcrunch.com/2023/09/26/spotify-launches-jam-a-real-time-collaborative-playlist-controlled-by-up-to-32-people
3. https://community.spotify.com/t5/Social-Random/Remote-jam-sessions-bug-restarts-song-for-everyone/td-p/5647575
4. https://community.spotify.com/t5/Other-Podcasts-Partners-etc/Remote-Jam-not-in-sync/td-p/7027327
5. https://developer.apple.com/documentation/avfoundation/supporting-coordinated-media-playback
6. https://developer.apple.com/documentation/avfoundation/avplaybackcoordinator
7. https://support.spotify.com/mx-en/article/discord-and-spotify/
8. https://syncplay.pl/guide/client/
9. https://raw.githubusercontent.com/Syncplay/syncplay/master/syncplay/constants.py
10. https://community.w2g.tv/t/room-moderation-user-list-and-more/25670 , https://community.w2g.tv/t/how-to-use-watch2gether/736
11. https://github.com/jellyfin/jellyfin/blob/master/Emby.Server.Implementations/SyncPlay/Group.cs , https://github.com/jellyfin/jellyfin/blob/master/MediaBrowser.Controller/SyncPlay/GroupStates/WaitingGroupState.cs
12. https://github.com/jellyfin/jellyfin-web/blob/master/src/plugins/syncPlay/core/PlaybackCore.js , https://github.com/jellyfin/jellyfin-web/blob/master/src/plugins/syncPlay/core/timeSync/TimeSync.js
13. https://github.com/MetrolistGroup/Metrolist (shared/src/commonMain/kotlin/com/metrolist/shared/listentogether/)
14. https://github.com/MetrolistGroup/Metrolist/blob/main/docs/listen-together.md
15. https://github.com/MetrolistGroup/metroserver (README.md, src/config.rs, src/playback.rs, ua_policy.example.json)
16. https://apps.apple.com/us/app/ampme-speaker-volume-booster/id986905979 , https://justuseapp.com/en/app/986905979/ampme-speaker-volume-booster/reviews
17. https://github.com/badaix/snapcast (README.md, client/stream.cpp)
18. https://github.com/mikebrady/shairport-sync/blob/master/README.md
19. https://github.com/MetrolistGroup/Metrolist/issues (numbers in the text)
20. https://www.rfc-editor.org/rfc/rfc5905.txt
21. https://journals.sagepub.com/doi/10.1177/03057356221126203 , https://link.springer.com/content/pdf/10.3758/BF03205262.pdf (search summary)
22. https://en.wikipedia.org/wiki/Precedence_effect , https://www.cmu.edu/dietrich/psychology/shinn/publications/pdfs/2001/2001jasa_litovsky.pdf (search summary)
23. https://soundguys.com/android-bluetooth-latency-22732
24. https://tailscale.com/pricing
25. https://www.hetzner.com/cloud/cost-optimized
26. https://docs.iroh.computer/about/faq , https://docs.iroh.computer/llms-full.txt
27. https://docs.iroh.computer/iroh-services/relays/public
28. https://iroh.computer/pricing
29. https://www.hivemq.com/pricing/self-service , https://docs.emqx.com/en/cloud/latest/price/pricing.html (search summary)
30. https://apis.io/rate-limits/synapse/synapse-rate-limits/ (search summary)
31. https://arxiv.org/html/2510.27500v1
32. https://webrtchacks.com/usage-stats/ , https://dialogue-io.github.io/2015/12/18/one-year-webrtc-quality (search summary)
33. https://tailscale.com/blog/how-nat-traversal-works
34. https://developers.cloudflare.com/durable-objects/platform/pricing/
35. https://developers.cloudflare.com/workers/platform/pricing/ , https://developers.cloudflare.com/durable-objects/best-practices/websockets/
36. https://blog.cloudflare.com/russian-internet-users-are-unable-to-access-the-open-internet/ (search summary), https://en.zona.media/article/2025/06/27/cloud_confirmed
37. https://developer.android.com/training/monitoring-device-state/doze-standby
38. https://developer.android.com/media/media3/session/background-playback
39. https://www.youtube.com/t/terms
