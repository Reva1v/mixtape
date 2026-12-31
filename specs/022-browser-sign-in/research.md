# Research: what the browser sign-in gives (measured 2026-12-30/31 on the owner's account, reading only)

**Changed 2026-12-31**: the first build used the sign-in for TVs, which makes the person confirm a code. The owner asked why.
The ordinary one (a «Desktop app» key, PKCE, the browser comes back to `127.0.0.1`) gives a token the TV client takes just
as well (`VLLM`, `FEmusic_liked_playlists`, `FEtopics_music`: 200), 11 s from the click to the token and no code. The
measurements below were made with the first key and hold for the token of either.

Google's warning «приложение не проверено» stays until Google verifies the app; the sign-in's way does not matter for it.

The device sign-in (`https://oauth2.googleapis.com/device/code`, client type «TVs and Limited Input devices», scope
`https://www.googleapis.com/auth/youtube`) gives an access token (1 h) and a refresh token. InnerTube takes it from one
client only: `TVHTML5` on `www.youtube.com` with `Authorization: Bearer`. `WEB_REMIX`, `ANDROID_MUSIC`, `IOS_MUSIC`: 400.

| Question | Answer |
|---|---|
| Liked songs `VLLM` | all of them: 295 rows, 20 pages of 15 by `nextContinuationData`; the library has 294 from the present sign-in |
| Playlists, albums, artists | `FEmusic_liked_playlists`, `FEmusic_liked_albums`, `FEmusic_library_corpus_artists`: `gridRenderer` of `tileRenderer` |
| A row (`tileRenderer`) | id `contentId`, type `contentType` (`…_VIDEO`, `…_PLAYLIST`, `…_CHANNEL`), title, artist line, length, `musicVideoType`; **no** album, **no** artist link |
| Album and artists of rows | `music/get_queue` with `videoIds`, as `WEB_REMIX` **without an account**: 93 of 93 rows in 0.22 s, the row is `playlistPanelVideoRenderer`, which `radio::queue_item` reads already |
| Id of a followed artist | the tile has only the artist's mix `RDEM…`; `get_queue` with that `playlistId`, no account, gives rows whose byline has the name and `UC…`: 6 of 6 |
| Id of an album | the tile's `contentId` is `OLAK5uy_…`, its long-press menu has the `MPREb_…` |
| Id of a playlist | `browseId` `VL…` of `onSelectCommand` or of the menu; `contentId` is a video of it, not an id |
| Playlist rows | have `setVideoId`, next pages as for likes |
| Personal shelves | `FEtopics_music`: «Listen again», «Recently played», «Mixed for you», «Your Music Video Lineup»; titles in `avatarLockupRenderer` |
| Name and picture | `account/accounts_list` (`accountItem`); `account/account_menu` is 400 |
| Like | `like/like` 200 (tried on a liked song); refused pages: `FEmusic_home`, `FEmusic_history`, `MPREb_…`, moods |
| Playlist changes | **not tried**: it writes to the owner's account, asked first. `isEditable` and `setVideoId` are there |

**Decisions**
- Rows from the TV, details from `get_queue`. Rejected: YouTube Data API for lists (one daily quota for all users);
  a request per song.
- Catalogue, radio, search: `WEB_REMIX` with no account, as the app does already for guests. Rejected: TV answers for
  them (poorer rows, another parser for each page).
- Google does not replace the refresh token on refresh, so the window and the island may each hold it.
- The key is baked into the build as the Last.fm key is. Google does not count the secret of an installed app as
  secret; it is still kept out of the repository.
- «Выйти» does not call Google's `revoke`: a grant belongs to the person and the app, so it could sign the phone out
  together with the PC (not measured, avoided).
- `https://www.google.com/device?user_code=…` opens with the code filled in (2026-12-31); Google's answer has no such link.
- Mixes made for the account (`RDTMAK…`) are empty for a guest `next`; the TV's page of the list has the songs. A saved
  endless mix (`RDRE…`) is 400 on the TV: told as missing.
- Loudness of a track: the web client tells it to a signed-in person only, `TVHTML5` not at all; `ANDROID_VR` tells it to
  a guest (4 of 4 tracks), as `trackAbsoluteLoudnessLkfs` or, for some, only `perceptualLoudnessDb`, equal where both came.
- Playlist changes, tried on a list made for it and deleted after (2026-12-31, the owner's yes): the TV adds, removes and
  renames; `playlist/create` and `playlist/delete` there are 400 «Precondition check failed», the YouTube Data API does both
  (50 units of the 10 000 a day each, shared by everybody).
