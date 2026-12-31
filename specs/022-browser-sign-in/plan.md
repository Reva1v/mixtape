# Implementation Plan: Sign in through the normal browser

**Spec**: [spec.md](spec.md) | **Research**: [research.md](research.md) | **Constitution**: 2.1.0

**Check**: IV (YouTube behind one boundary) decides the shape: the kind of sign-in is known only to `mixtape-yt` and the
two `account.rs`; everything else calls the same functions. V: no server, no new dependency. No violations.

## `crates/yt`

- `google.rs`: `GoogleApp { id, secret }`; `SignIn::new(app, redirect, hl)` (the page's address, PKCE proof, `state`),
  `SignIn::answer(query)` → `Answer::{Code, Refused, Failed}`; `exchange`, `refresh`.
  `GoogleSession { refresh, access, expires_at }`, `Debug` without the values, `to_sealed`/`from_sealed` (text with the
  first line `mixtape-google-1`, so a cookie jar is never taken for it).
- `innertube.rs`: `Credentials::{Cookies, Google}` in place of `cookies`; `set_google`, `google`, `is_google`;
  `is_authenticated` is true for both; `cookies()` is `None` for Google, so `WEB_REMIX` goes out as a guest.
  `call_tv(endpoint, body)`: the TV client, Bearer; refreshes the token 5 min before its end, one refresh at a time;
  `invalid_grant` → `Auth`; a 401 refreshes once and repeats. `rotate` does nothing for Google.
- `tv.rs`: pure readers of `tileRenderer` (song, album, playlist, artist mix, shelf) and of continuations.
- `queue.rs`: `queue_tracks(ids)` by `music/get_queue`, at most 100 ids a request, order kept; a row the queue does not
  know keeps what the tile said.
- `api.rs`, `home.rs`, `radio.rs`, `library_edit.rs`, `playlist_edit.rs`: where the account is needed, a Google session
  goes the TV way. `home` → `FEtopics_music`; `browse_signed_in("VLLM")` used as «is it alive» becomes `check_session`.

## `crates/session` (PC) and `src-tauri/src/account.rs` (phone)

- `account_connect_browser` (the island lets commands named `account_connect…` bring a window forward) → `{ url, expiresAt }` and opens the browser; one attempt at a time, a second call
  returns the same one. The answer comes to `http://127.0.0.1:<free port>`, open only while an attempt waits (10 min). The core waits by itself and emits `account:browser` (`refused`, `expired`, `failed`) or the
  present `account:changed`. `account_connect_cancel`.
- `connect_google` shares name, picture, saving and `apply` with `connect`; the present sign-in is replaced only after
  the new one answered. `restore` and `reload_from_disk` read both kinds.
- `AccountStatus.kind`: `browser` | `window`. A build without the key has no `browser_sign_in` cap and shows the
  present way alone.
- yt-dlp and the resolver get no cookies with a Google session.
- Phone: opens the browser by the plugin's existing link opener; the answer comes back to the app as the link
  `app.mixtape:/oauth2redirect`, with a key of the «Android» type, which has no secret.

## `ui` (both apps)

Sign-in dialog: main button, then the waiting state with a copy of the address and «Отмена»;
the second way as a quiet row with its difference. Expired: one button that starts the way last used.
New commands go into the island's list (skill `island-fit`).

## Older versions

An older Mixtape or island engine finding a Google session in `account.bin` says «unreadable» and stays signed out; it
does not write the file. The island needs its package rebuilt with this version.

## How it is checked

Unit tests on made-up fixtures (never the owner's data) and a local HTTP server for the token exchange; `examples/google_probe.rs`
by hand on the owner's account: counts of SC-002 against the library. Then the window, the island and the emulator.
