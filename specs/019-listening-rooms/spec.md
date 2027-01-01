# Feature Specification: Rooms for listening together

**Feature Branch**: `019-listening-rooms`

**Created**: 2026-12-22 | **Revised**: 2026-12-22, after the owner's decisions

**Status**: Approved for planning. **Starts with a spike** (design.md, stage 1); the rest is built only if the spike passes. Work begins after live streams (014) and the equalizer (018).

**Input**: owner, 2026-12-22: «возможность создавать комнаты для синхронного прослушивания треков». Decisions of the same day, given through a question dialog: build rooms at once, without a «link to this moment» stage first; 1–2 friends; members connect directly (P2P); everyone controls playback by default, the host can keep control; everyone can add tracks.

**Scope across repos**: rules and protocol live in this repo's shared crates and are used by the PC app. The phone side is built in `../mixtape-android` against a core tag. Droplet Island embeds the session crate; it must keep building and shows nothing new.

**Constitution**: principle V says one user and no own servers. There is still no server of ours, but there are several users and a dependency on somebody else's connection service. The amendment text is in design.md, section 9, and waits for the owner's approval.

## What exists today (2026-12-22)

- The PC and the owner's phone are paired and pass the queue and position to each other (spec 010). That link trusts the other side with statistics and files, so it is not used for friends.
- A friend can only be sent a link to a track.
- Every device gets audio for itself: a downloaded file or its own stream from YouTube Music.
- Tracks YouTube refuses are marked, greyed and skipped (spec 017).

## Clarifications

### Session 2026-12-22

Answered by the owner:

- Q: Start with a simple link to the current moment? → A: No, rooms at once.
- Q: With whom? → A: 1–2 friends.
- Q: How are members connected? → A: Directly (P2P). Accepted with it: members see each other's IP address, and public helper servers are not meant for steady load.
- Q: Who controls playback? → A: Everyone, with a switch for the host to keep control. Everyone can add tracks.

Settled with a default, not asked:

- Q: Same-room speakers? → A: Out of scope; friends are in different places.
- Q: The host leaves? → A: The room ends; everybody keeps the queue and goes on alone.
- Q: Does the room wait for a slow member? → A: No, he joins at the right place when ready.
- Q: What if no direct connection is possible? → A: The connection goes through a public helper server, encrypted. The room works the same.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Listen together with a friend (Priority: P1)

The owner plays music and presses «Слушать вместе». A room opens with what is playing now, and he sends the invitation in a messenger. The friend copies it, opens Mixtape and presses «Войти в комнату». He reads that members will see each other's IP address and agrees. The owner lets him in. The friend's player starts the same track at the same place and follows pause, seek and skip.

**Why this priority**: this is the feature.

**Independent Test**: two devices in different networks; create a room on one, enter the invitation on the other, compare positions, then pause, seek and skip on the host.

**Acceptance Scenarios**:

1. **Given** the owner plays a queue, **When** he presses «Слушать вместе» and agrees to the notice on IP addresses, **Then** within 5 seconds an invitation text and a QR code are ready, and the music was not interrupted.
2. **Given** a friend has the invitation, **When** he pastes it, shares it to Mixtape on the phone, or scans the QR code, **Then** he sees «<имя> приглашает слушать вместе» and the notice on IP addresses. **No connection is made before he presses «Войти».**
3. **Given** the friend pressed «Войти», **When** the host presses «Впустить», **Then** the friend's own queue is put aside and the track plays from the host's current place; after 5 seconds of playback the difference is at most 300 ms.
4. **Given** both listen, **When** anybody with the right to control pauses, seeks, skips or picks a track, **Then** it happens for the others within 1 second on a normal connection (plus loading of a track that was not prepared).
5. **Given** a track ends normally, **When** the next begins, **Then** it begins for everybody without a gap.
6. **Given** the host presses play, pause or next, **Then** his own player reacts as fast as outside a room.
7. **Given** the friend has no Mixtape, **When** he opens the link in the invitation, **Then** he gets to the existing public project page, which says what Mixtape is and where to download it.

---

### User Story 2 - A shared queue (Priority: P1)

Everyone in the room can add tracks from search, their library or any track menu. The queue shows who added what.

**Why this priority**: the owner wants it, and without it the room is one person's radio.

**Independent Test**: a guest adds two tracks, «Далее» and «В конец»; both appear in the same order for everybody with his name; the playing track does not restart.

**Acceptance Scenarios**:

1. **Given** a guest finds a track, **When** he adds it, **Then** within 1 second it is in everyone's queue with his name.
2. **Given** a track plays, **When** anybody adds, removes or moves other tracks, **Then** the playing track goes on without a restart or jump.
3. **Given** «Управляют все», **When** a guest pauses, seeks or skips, **Then** it applies to all and everyone sees who did it.
4. **Given** «Управляю только я», **When** a guest uses the player, **Then** he can still add tracks, and pause affects only himself.
5. **Given** two people press «Дальше» for the same track at once, **Then** only one track is skipped.
6. **Given** the host's queue continues by a mix, **When** it runs low, **Then** only the host's app adds tracks.

---

### User Story 3 - Trouble of one member stays his own (Priority: P1)

A friend gets a call, goes into the metro, unplugs his headphones, or cannot open a track. His sound stops, the others hear music as before. When he is back, he is at the common place again.

**Why this priority**: this is where existing products fail and annoy people most.

**Independent Test**: cut a member's network for 20 seconds; the others notice nothing; the member is back in sync without doing anything.

**Acceptance Scenarios**:

1. **Given** a member's phone rings, **When** the system pauses his music, **Then** nobody else is paused; after the call he resumes at the common place.
2. **Given** a guest loses the network, **When** the track is already loaded, **Then** it plays on, he is shown as «переподключается», and he is back by himself if the network returns within 2 minutes. He is not asked to be let in again.
3. **Given** a phone changes from Wi-Fi to mobile data, **Then** the room goes on within 10 seconds.
4. **Given** a track is unavailable to a guest, **When** the room plays it, **Then** he sees «Недоступно у вас: <причина>» with the time to the next track, and joins at the next one. He is not removed and does not skip for others.
5. **Given** a guest falls behind because of loading, **When** the data arrives, **Then** he jumps to the common place once.

---

### User Story 4 - The connection is honest (Priority: P1)

People see how they are connected and what it reveals, in plain words, and get a clear text when it does not work.

**Why this priority**: a consequence of the owner's choice of direct connections. An IP address shown to somebody by surprise is a breach of trust.

**Independent Test**: block direct traffic between two test devices: the room still works and shows «через посредника». Block everything: a clear message within 20 seconds, and normal playback goes on.

**Acceptance Scenarios**:

1. **Given** a person creates a room or joins one, **Then** before any connection he reads: «Участники комнаты соединяются напрямую и увидят IP-адрес друг друга (по нему можно узнать провайдера и примерный город). Служба соединения n0 тоже видит адреса, но не видит, что вы слушаете.» The person can choose not to see it again on this device.
2. **Given** a direct connection is impossible, **When** the helper server works, **Then** the room works the same; the member's details say «Соединение: через посредника» instead of «напрямую». No warning, no action needed.
3. **Given** no connection is possible at all, **When** 20 seconds have passed, **Then** the guest sees «Не удалось соединиться. Проверьте, что комната ещё открыта, или попробуйте другую сеть» and his own playback was not touched.
4. **Given** the connection service is down, **When** somebody presses «Слушать вместе», **Then** he sees «Комнаты сейчас недоступны»; everything else works.

---

### User Story 5 - Different app versions (Priority: P2)

Friends update at different times. Rooms still work, or the app says who must update.

**Independent Test**: a member with the previous version joins a room of the new one, and the reverse.

**Acceptance Scenarios**:

1. **Given** versions that understand each other, **Then** the common features work and the rest is hidden.
2. **Given** versions that do not, **When** a guest joins, **Then** he sees «Обновите Mixtape» or «У хозяина комнаты старая версия», and nothing changes in his player.
3. **Given** an unknown message arrives, **Then** it is ignored and the room goes on.

### Edge Cases

- **Someone else got the invitation**: he can connect and be seen by the host as a request with a name; without «Впустить» he learns nothing about the music. **He can already see the host's IP address**, because the connection comes first. The host's notice says: «Отправляйте приглашение только тем, кому доверяете».
- **Host is away from the screen when a friend asks to join**: a notification with «Впустить» on both apps; the request waits 5 minutes.
- **Joining replaces the queue**: the guest's queue, position, shuffle, repeat and mix are kept aside and offered back on leaving («Вернуть мою очередь»).
- **Already in a room**: a new invitation asks before leaving the current one.
- **Invitation of an ended room**: «Комната закрыта». Every room has a new invitation.
- **Room is full** (4 people): «В комнате нет мест».
- **Damaged or cut invitation text**: «Приглашение повреждено, скопируйте его целиком», no connection.
- **Two actions at once**: one order for everyone, decided by the host's app; an action for a track no longer playing is dropped.
- **Host's local files and private uploads**: the others see title, artist and «Только у хозяина комнаты», and are silent for that track.
- **Different versions of one song**: all play the id the host plays. If the length differs by more than 2 seconds, the member plays on, marked «без точной синхронизации».
- **Live broadcasts**: everyone plays the current moment, marked «без синхронизации»; seeking is off.
- **Crossfade and smart transitions**: off in a room, back to the person's setting afterwards.
- **Volume, equalizer, sleep timer**: always one's own. A guest's timer pauses only him, the host's pauses the room.
- **«Продолжить на телефоне»**: disabled with «Недоступно в комнате».
- **Droplet Island takes over playback**: asks to leave the room first.
- **Phone paused in the background for more than 10 minutes**: the system may cut the connection; he returns on opening the app.
- **Host's PC sleeps or its network is gone for more than 2 minutes**: the room ends; the others' queue and sound go on.
- **Two devices in one home network**: connect directly inside it.
- **VPN on a device**: allowed; the others then see the VPN's address.
- **Wrong device clock**: does not matter, clocks are compared, never trusted.
- **Statistics and scrobbles**: each member's app records what that member heard.
- **Bluetooth headphones**: add up to about 0.4 s for that member; not corrected and not counted in the target.
- **Friends talk by phone at the same time**: on the phone a call pauses music. Rooms do not solve this.

## Requirements *(mandatory)*

### Functional Requirements

**Room and invitation**

- **FR-001**: Users MUST be able to open a room from the player on the PC and the phone; it takes the current queue, track and position without interrupting sound.
- **FR-002**: An invitation MUST be a text with an `https` link to an existing public page, and a QR code of the same. It MUST NOT be a raw `mixtape://` link (owner's rule of 2026-11-25 for shared tracks, applied here). The secret part MUST NOT be sent to that page's server.
- **FR-003**: The app MUST accept an invitation by pasting it (with any text around it), by sharing it to Mixtape on the phone, and by QR code on the phone.
- **FR-004**: No connection may be made before the person has seen the notice on IP addresses and pressed «Войти» or «Слушать вместе».
- **FR-005** (since 024 only when the host turned on «Ask me»; otherwise the invitation is enough): The host MUST admit each new person by one press. An admitted device MUST return to the same room without asking again.
- **FR-006**: The host MUST be able to remove a person; that device cannot return to this room.
- **FR-007**: A room MUST hold up to 4 people including the host.
- **FR-008**: No account MUST be needed; a display name of up to 32 characters is asked once.
- **FR-009**: The invitation MUST stop working when the room ends, and MUST contain at least 128 bits of secret. No address or identity MUST be reused between rooms.

**Playback**

- **FR-010**: Every member MUST get audio for himself. Audio, stream addresses, cookies and account data MUST NOT be sent to anyone.
- **FR-011**: Play, pause, seek, track and queue changes MUST be applied in one common order.
- **FR-012**: A member's position MUST stay within SC-002 without audible speed or pitch changes. Corrections SHOULD happen at track borders; a jump inside a track is allowed above 400 ms, at most once in 10 seconds.
- **FR-013**: The host's own controls MUST NOT wait for other members.
- **FR-014**: Members MUST prepare the next track in advance when it is known.
- **FR-015**: Queue changes MUST NOT restart or move the playing track.
- **FR-016**: Members MUST play the same source id as the host.
- **FR-017**: Crossfade and smart transitions MUST be off in a room and restored afterwards.
- **FR-018**: Pauses made by the system and stalls MUST affect only that member. This includes the host's phone: the room's plan goes on.
- **FR-019**: A member who cannot play a track MUST stay in the room, see why, and join at the next. «Three failures stop playback» MUST NOT apply.

**Rights and queue**

- **FR-020**: Every member MUST be able to add tracks «далее» and «в конец»; each shows who added it.
- **FR-021**: The host MUST be able to choose «Управляют все» (default) or «Управляю только я».
- **FR-022**: In «Управляю только я», a guest's pause MUST be local, and play MUST return him to the common place.
- **FR-023**: Automatic additions (mix, autoplay) MUST come only from the host's app.
- **FR-024**: The room panel MUST show each member's name, state (слушает, загружает, на паузе, нет связи, трек недоступен), kind of connection, and who did the last action.

**Leaving, failures, safety**

- **FR-025**: On leaving, a guest MUST be offered his earlier queue back.
- **FR-026**: After a broken connection a guest MUST return by himself within 2 minutes. When the host is away longer or leaves, the room MUST end for all, keeping their queue and sound.
- **FR-027**: When a direct connection is impossible the room MUST work through a helper server without the user doing anything. The helper MUST NOT be able to read content.
- **FR-028**: Traffic between members MUST be encrypted and the host's identity checked against the invitation.
- **FR-029**: Everything received MUST be checked: sizes, lengths, ids, ranges, rate. Bad data MUST NOT stop playback or the app; repeated bad data closes that connection.
- **FR-030**: Versions MUST be compared on joining; unknown messages ignored; incompatible versions refused with a clear text.
- **FR-031**: While no room is open the feature MUST make no connections and publish nothing.
- **FR-032**: All texts MUST exist in English, Ukrainian and Russian; all actions on the PC MUST work from the keyboard.

### Key Entities

- **Room**: lives while the host is in it; host, members, rights mode, revision number.
- **Member**: identity for this room only, display name, state, kind of connection, app version. Nothing is kept afterwards.
- **Room queue**: tracks (id, source id, title, artists, album, length), who added each, the current one.
- **Common place**: track, position, playing or paused, and the common time it refers to.
- **Invitation**: how to find the host, the secret, the host's name, a checksum, a version.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: From «Слушать вместе» to a ready invitation: under 5 seconds. From being admitted to sound: under 5 seconds in 9 of 10 joins.
- **SC-002**: During an hour with two or three members in different networks, the difference in position to the host is at most 300 ms for 95 % of the playing time, measured where sound is handed to the device.
- **SC-003**: In a 60-minute room with 20 queue changes, the playing track restarts 0 times.
- **SC-004**: After a 20-second network loss or a change of network, a member is back in sync within 10 seconds of the network returning in 9 of 10 cases, without pressing anything.
- **SC-005**: Pause, play and next on the host take at most 10 ms longer than outside a room.
- **SC-006**: A room adds at most 20 MB of memory on the PC and at most 5 MB of traffic an hour for each connection, audio not counted. The 150 MB limit of the constitution still holds.
- **SC-007**: With no room open, start time, memory and network use are the same as in the release before.
- **SC-008**: Connecting succeeds in at least 19 of 20 tries between the networks the owner and his friends really use.

## Assumptions

- Two or three people who trust each other enough to show their IP address.
- Everyone has Mixtape on Windows or Android and can reach YouTube Music.
- The host is the owner or a friend; any app can host.
- Friends talk in a messenger and send the invitation there.
- Both apps come out together, and installers stay publicly downloadable.
- The room ends with the host.
- The public helper servers stay free for hobby use; if not, their address can be changed (design.md, 3.4).

## Out of Scope

- Several speakers sounding as one, manual sound offset, casting.
- Voice, chat, reactions, votes.
- Joining from a browser, iPhone.
- More than 4 people, public rooms, friends list, online status, rooms that outlive the host.
- Hiding IP addresses from members.
- Host transfer. Closing the door or renewing an invitation: opening a new room does the same.
- Sending audio or files between members.
- A web page or server of our own.
- Controls in Droplet Island, Discord «join» button.

## Open questions for the owner

| # | Question | Default |
|---|---|---|
| 1 | Do you approve the change of principle V (design.md, section 9)? | Needed before planning ends |
| 2 | Which friend will help with the spike for about an hour, and in which country and network? | Needed for the spike; without a second real home the result says little |
| 3 | Invitation link to the existing GitHub project page (friend copies the text into Mixtape), or our own small static page with a button that opens the app? | The GitHub page; nothing new to host |
| 4 | Must the host press «Впустить» for each new person? | Yes. It protects against a forwarded invitation |
| 5 | PC and phone together, or the PC first? | Together. «PC first» saves the phone stage for later, but then a friend without Windows cannot join |
