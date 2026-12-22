# Feature Specification: Rooms for listening together

**Feature Branch**: `NNN-listening-rooms` (number is given if the owner decides to build it)

**Created**: 2026-12-22

**Status**: Draft for a decision. Not approved for implementation.

**Input**: owner, 2026-12-22: «возможность создавать комнаты для синхронного прослушивания треков, эту фичу нужно будет только продумать, не реализовывать … проресёрчить инет и написать спеку и подумать как это максимально правильно реализовать, и потом вместе подумаем, будем делать или нет».

**Scope across repos**: rules and protocol live in this repo's shared crates and are used by the PC app. The phone side is built in `../mixtape-android` against a core tag. Droplet Island embeds the session crate; it shows nothing new in the first version. Both apps must ship together to be useful.

**Constitution**: principle V says one user, no own servers, no accounts. A room has several users by nature and may need a small server. This needs the owner's explicit consent and an amendment (see design.md, «Constitution check»). There are still no accounts in this spec.

## What exists today (2026-12-22)

- The PC and the owner's own phone are paired and can pass the whole queue and position to each other («Продолжить на телефоне», spec 010). Exactly one pairing per device, both devices belong to the owner.
- Nothing connects two different people. A friend can only be sent a link to a track.
- Every device gets audio for itself: a downloaded file or its own stream from YouTube Music.
- Tracks YouTube refuses are marked, greyed and skipped (spec 017).

## Clarifications

### Session 2026-12-22

The owner was not asked yet. Each question has a recommended default; the ones that are the owner's to decide are repeated under «Open questions».

- Q: Friends far away, or several speakers in one room? → A: Friends far away. Same-room sound needs about ten times better sync and is out of scope.
- Q: Who controls playback? → A: Everyone in the room by default; the host can switch to «управляю только я», then the others can only add tracks.
- Q: What happens when the host leaves? → A: The room ends; everybody keeps the queue and goes on alone.
- Q: Does the room wait for a slow member? → A: No. The slow member joins at the right place when ready.
- Q: Is audio passed between members? → A: Never.
- Q: Accounts? → A: No. A person types a name once.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Listen together with a friend (Priority: P1)

The owner plays music and presses «Слушать вместе». A room opens with what is playing now, and he sends the link to a friend. The friend, who has Mixtape on a PC or phone, opens the link, sees whose room it is and presses «Войти». His player starts the same track at the same place. When the owner pauses, seeks or skips, the friend's player follows.

**Why this priority**: this is the feature. Without it nothing else makes sense.

**Independent Test**: two devices in different networks; create a room on one, open the link on the other, compare the positions, then pause, seek and skip on the host.

**Acceptance Scenarios**:

1. **Given** the owner plays a queue, **When** he presses «Слушать вместе», **Then** a room exists within 3 seconds, the music is not interrupted, and a link and a QR code are shown.
2. **Given** a friend has the link and Mixtape, **When** he opens it, **Then** he sees the host's name, the number of people and the current track before joining, and his own playback is untouched until he presses «Войти».
3. **Given** the friend joined, **When** his track can be opened, **Then** it plays from the host's current place, and after 5 seconds of playback the difference is at most 300 ms.
4. **Given** both listen, **When** the host pauses, seeks, skips or picks another track, **Then** the friend's player does the same within 1 second on a normal connection (plus loading time for a track that was not prepared).
5. **Given** a track ends normally, **When** the next begins, **Then** it begins for both without a gap.
6. **Given** the host presses play, pause or next, **Then** his own player reacts as fast as outside a room.
7. **Given** the friend has no Mixtape, **When** he opens the link, **Then** he sees what it is and where to get the app.

---

### User Story 2 - A shared queue (Priority: P1)

Everyone in the room can add tracks from search, their library or any track menu. The queue shows who added what.

**Why this priority**: without it a room is one person's radio. It is the most requested thing in similar products.

**Independent Test**: a guest adds two tracks «Далее» and «В конец»; both appear in the same order for everybody with the guest's name; the playing track does not restart.

**Acceptance Scenarios**:

1. **Given** a guest finds a track, **When** he adds it, **Then** within 1 second it is in everyone's queue with his name.
2. **Given** a track plays, **When** anybody adds, removes or moves other tracks, **Then** the playing track goes on without a restart or jump for everyone.
3. **Given** «управляют все», **When** a guest pauses, seeks or skips, **Then** it applies to all and everyone sees who did it.
4. **Given** «управляю только я», **When** a guest looks at the player, **Then** he can add tracks, and pause only affects himself.
5. **Given** two people press «Дальше» for the same track at the same time, **Then** only one track is skipped.
6. **Given** the host's queue continues by a mix, **When** it runs low, **Then** the host's app adds tracks and guests get them; guests' apps add nothing on their own.

---

### User Story 3 - Trouble of one member stays his own (Priority: P1)

A friend gets a phone call, goes into the metro, unplugs his headphones, or cannot open a track. His sound stops, the rest hear music as before. When he is back, he is at the common place again.

**Why this priority**: this is where existing products fail and annoy people most.

**Independent Test**: cut a member's network for 20 seconds; the others notice nothing in the sound; the member is back in sync without doing anything.

**Acceptance Scenarios**:

1. **Given** a guest's phone rings, **When** the system pauses his music, **Then** nobody else is paused; after the call he resumes at the common place.
2. **Given** a guest loses the network, **When** the track is already loaded, **Then** it plays on; the room shows him as «переподключается», and he is back without pressing anything if the network returns within 2 minutes.
3. **Given** a track is unavailable to a guest, **When** the room plays it, **Then** he sees «Недоступно у вас: <причина>» and silence with the time to the next track, and he joins at the next track. His player does not leave the room or skip for others.
4. **Given** a guest falls behind because of loading, **When** the data arrives, **Then** he jumps to the common place once instead of staying behind.

---

### User Story 4 - The room's owner keeps order (Priority: P2)

The host sees who is in the room, switches who controls playback, removes somebody, closes the door for new people, and ends the room.

**Why this priority**: links get forwarded. With two or three friends it is rarely needed, so it can come after the first three.

**Independent Test**: remove a guest; his app leaves the room, the old link does not bring him back.

**Acceptance Scenarios**:

1. **Given** a room, **When** anybody opens the member list, **Then** it shows names, who is the host and each one's state (слушает, загружает, на паузе, нет связи, трек недоступен).
2. **Given** a guest is removed, **Then** he is told so, his app leaves, and that link lets nobody new in until the host makes a new one.
3. **Given** the host ends the room or quits the app, **Then** everyone is told; the queue stays in their players and the current track goes on.
4. **Given** the host's connection breaks, **When** he is back within 2 minutes, **Then** the room goes on; otherwise it ends as in 3.

---

### User Story 5 - Different app versions (Priority: P2)

Friends update at different times. Rooms still work, or the app says plainly who must update.

**Why this priority**: two apps, several people, no common update day.

**Independent Test**: a member with the previous version joins a room of the new one, and the reverse.

**Acceptance Scenarios**:

1. **Given** versions that understand each other, **When** they meet, **Then** the common features work and the rest is hidden.
2. **Given** versions that do not, **When** a guest opens the link, **Then** he sees «Обновите Mixtape» or «У хозяина комнаты старая версия», and nothing changes in his player.
3. **Given** an unknown message arrives, **Then** it is ignored and the room goes on.

### Edge Cases

- **Joining replaces the queue**: the guest's own queue, position, shuffle, repeat and mix are kept aside and offered back on leaving («Вернуть мою очередь»).
- **Already in a room**: opening another link asks before leaving the current one. One room at a time.
- **Link of a room that ended**: «Комната закрыта».
- **Full room**: more than 10 people: «В комнате нет мест».
- **Two actions at once**: one order for everyone, decided in one place; the later one wins; an action for a track that is no longer playing is dropped.
- **Host's local files and private uploads**: the others see title and artist and «Только у хозяина комнаты», and are silent for that track.
- **Different versions of one song** (clip and album audio): all play the id the host plays. If the length differs by more than 2 seconds, the member counts as having another version: he plays, marked «без точной синхронизации».
- **Live broadcasts**: everyone plays the current moment of the broadcast, marked «без синхронизации»; seeking is off.
- **Crossfade and smart transitions**: off while in a room, back to the person's setting afterwards.
- **Volume, sound settings, sleep timer**: always one's own. The timer of a guest pauses only him. The host's timer pauses the room.
- **Repeat and shuffle**: the host's.
- **«Продолжить на телефоне» while in a room**: disabled with «Недоступно в комнате» in the first version.
- **Droplet Island takes over playback**: asks to leave the room first.
- **Track previews and recognition**: a pause of one's own only.
- **Phone paused in the background for more than 10 minutes**: the system may cut the connection; the member is shown as gone and returns on opening the app.
- **PC goes to sleep**: same as a lost connection.
- **Wrong device clock**: does not matter, clocks are compared, never trusted.
- **Listening statistics and scrobbles**: each member's app records what that member really heard.
- **Bluetooth headphones**: add up to about 0.4 s for that member; not corrected, and not counted in the accuracy target.
- **Friends talk by voice at the same time**: on the phone a call takes the sound and pauses music. Rooms do not solve this.
- **The connecting service is down**: normal playback is not affected; «Комнаты сейчас недоступны».

## Requirements *(mandatory)*

### Functional Requirements

**Room**

- **FR-001**: Users MUST be able to open a room from the player on the PC and the phone; it takes the current queue, track and position without interrupting sound.
- **FR-002**: The room MUST be joined by a link or a QR code. The secret in it MUST have at least 128 bits, so guessing is not practical.
- **FR-003**: The link MUST work for a person without the app by showing what it is and where to get it.
- **FR-004**: Joining MUST require confirmation after showing host name, number of members and current track.
- **FR-005**: A room MUST hold up to 10 members including the host.
- **FR-006**: No account or registration MUST be needed; a display name of up to 32 characters is asked once and kept.
- **FR-007**: Rooms MUST be private: no list, no search.

**Playback**

- **FR-008**: Every member MUST get audio for himself. Audio, addresses of audio streams, cookies and account data MUST NOT be sent to anyone.
- **FR-009**: Play, pause, seek, track change and queue changes MUST reach all members and be applied in one common order.
- **FR-010**: A member's position MUST stay within the limits of SC-002 without audible speed or pitch changes. Corrections SHOULD happen at track borders; a jump inside a track is allowed when the difference exceeds 400 ms, at most once in 10 seconds.
- **FR-011**: The host's own controls MUST NOT wait for other members.
- **FR-012**: The next track MUST be prepared by members in advance when it is known.
- **FR-013**: Queue changes MUST NOT restart or move the playing track.
- **FR-014**: Members MUST play the same source id as the host, not their own preferred version.
- **FR-015**: Crossfade and smart transitions MUST be off in a room and restored afterwards.
- **FR-016**: Pauses made by the system (call, headphones unplugged, other app's sound) and stalls MUST affect only that member.
- **FR-017**: A member who cannot play a track MUST stay in the room, see why, and join at the next track. The «three failures stop playback» rule MUST NOT remove him.

**Queue and rights**

- **FR-018**: Every member MUST be able to add tracks «далее» and «в конец»; each shows who added it.
- **FR-019**: The host MUST be able to choose «управляют все» (default) or «управляю только я».
- **FR-020**: In «управляю только я», a guest's pause MUST be local, and play MUST return him to the common place.
- **FR-021**: Automatic additions (mix, autoplay) MUST come only from the host's app.
- **FR-022**: Every shared action MUST show who did it, without a toast per action: a short line in the room panel.

**Leaving, failures, safety**

- **FR-023**: On leaving, a guest MUST be offered his earlier queue back.
- **FR-024**: After a broken connection a member MUST return by himself within 2 minutes; the host too. When the host stays away longer or leaves, the room MUST end for all, keeping their queue and sound.
- **FR-025**: The host MUST be able to remove a member, stop new joins and make a new link.
- **FR-026**: Any service between members MUST NOT be able to read names, tracks or actions, and MUST NOT store them.
- **FR-027**: Members MUST NOT see each other's network address. (If the owner chooses the variant without a server, this changes to: the app MUST say so before joining.)
- **FR-028**: Everything received MUST be checked: sizes, lengths, track ids, ranges, rate. Bad data MUST NOT stop playback or the app.
- **FR-029**: Versions MUST be compared on joining; unknown messages ignored; incompatible versions refused with a clear text.
- **FR-030**: While no room is open the feature MUST make no connections and use no measurable memory or processor time.
- **FR-031**: All texts MUST exist in English, Ukrainian and Russian; all actions on the PC MUST work from the keyboard.

### Key Entities

- **Room**: lives only while the host is in it; host, members, rights mode, open or closed door, revision number.
- **Member**: temporary id for this room, display name, state, app version. Nothing is kept after the room.
- **Room queue**: tracks (id, source id, title, artists, album, length), who added each, the current one.
- **Common place**: track, position, playing or paused, and the common time it refers to. Everybody computes his own position from it.
- **Invitation**: address of the room and its secret.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: From pressing «Слушать вместе» to a link ready to send: under 3 seconds. From «Войти» to sound: under 4 seconds in 9 of 10 joins on a normal connection.
- **SC-002**: During an hour with three members in different networks, the difference in position to the host is at most 300 ms for 95 % of the time while a member is playing, measured at the point where sound is handed to the device.
- **SC-003**: In a 60-minute room with 20 queue changes, the playing track restarts 0 times.
- **SC-004**: After a 20-second network loss, a member is back in sync within 5 seconds of the network returning in 9 of 10 cases, without pressing anything.
- **SC-005**: Pause, play and next on the host take no more than 10 ms longer than outside a room.
- **SC-006**: A room adds at most 10 MB of memory on the PC and less than 1 MB of traffic an hour per member, audio not counted.
- **SC-007**: With no room open, start time, memory and network use are the same as in the release before.
- **SC-008** (decides whether the feature stays): in the first two months the owner has at least 4 sessions of 20 minutes or more with somebody else.

## Assumptions

- 2–5 people who know each other; 10 is a technical limit.
- Everyone has Mixtape on Windows or Android and can reach YouTube Music from their country.
- Both apps are released together and installers stay publicly downloadable.
- Remote listening; nobody hears two members' speakers at once.
- The current track's audio version is decided by the host's app.
- Friends talk in a messenger; the room has no chat.

## Out of Scope

- Several speakers in one room sounding as one, manual sound offset, casting.
- Voice, text chat, reactions, votes.
- Joining from a browser without the app; iPhone.
- Public rooms, room list, profiles, friends list, online status.
- Sending audio or files between members.
- Host transfer and automatic choice of a new host.
- Room controls in Droplet Island, Discord «join» button.
- Rooms that exist without the host or are kept overnight.

## Open questions for the owner

| # | Question | Recommended default |
|---|---|---|
| 1 | Is there somebody who would install Mixtape and listen with you regularly? How many people, in which countries, PC or Android? | Without at least two such people: do not build |
| 2 | Is a small free server under your account acceptable, against principle V? | Yes, one that only forwards encrypted messages; otherwise the variant without a server, where members see each other's IP |
| 3 | Who controls by default? | Everyone, with a switch |
| 4 | Must the PC and phone come out together? | Yes; if cheaper is needed: PC and phone can join, only the PC can host |
| 5 | Is ending the room when the host leaves acceptable? | Yes |
| 6 | Is a public web page for the link acceptable? | Yes, one static page without tracking |
| 7 | Would you first try the simple variant «ссылка на текущий момент» (design.md, stage 0)? | Yes |
