| case | built-in | engine | same |
|---|---|---|---|
| host_caps | ok ["app_version", "update_check", "update_install"] | ok ["app_version", "update_check", "update_install"] | yes |
| library_view:missing | err "invalid args `kind` for command `library_view`: command library_view  | err "invalid args `kind` for command `library_view`: command library_view  | yes |
| library_view:badtype | err "invalid args `kind` for command `library_view`: unknown variant `bad` | err "invalid args `kind` for command `library_view`: unknown variant `bad` | yes |
| library_view | ok {"count": 3, "viewId": 1} | ok {"count": 3, "viewId": 1} | yes |
| library_rows:missing | err "invalid args `viewId` for command `library_rows`: command library_row | err "invalid args `viewId` for command `library_rows`: command library_row | yes |
| library_rows:badtype | err "invalid args `viewId` for command `library_rows`: invalid type: map,  | err "invalid args `viewId` for command `library_rows`: invalid type: map,  | yes |
| library_rows | ok {"items": [{"album": {"id": "localalb60a4056c639", "title": "Three"},  | ok {"items": [{"album": {"id": "localalb60a4056c639", "title": "Three"},  | yes |
| library_search:missing | err "invalid args `query` for command `library_search`: command library_se | err "invalid args `query` for command `library_search`: command library_se | yes |
| library_search | ok {"albums": [{"albumType": "single", "artists": [{"id": "localart416c70 | ok {"albums": [{"albumType": "single", "artists": [{"id": "localart416c70 | yes |
| track_get:missing | err "invalid args `id` for command `track_get`: command track_get missing  | err "invalid args `id` for command `track_get`: command track_get missing  | yes |
| track_get:badtype | err "invalid args `id` for command `track_get`: invalid type: map, expecte | err "invalid args `id` for command `track_get`: invalid type: map, expecte | yes |
| track_get | ok {"album": {"id": "localalb60a4056c639", "title": "Three"}, "artists":  | ok {"album": {"id": "localalb60a4056c639", "title": "Three"}, "artists":  | yes |
| album_get:missing | err "invalid args `id` for command `album_get`: command album_get missing  | err "invalid args `id` for command `album_get`: command album_get missing  | yes |
| album_get:badtype | err "invalid args `id` for command `album_get`: invalid type: map, expecte | err "invalid args `id` for command `album_get`: invalid type: map, expecte | yes |
| album_get | err {"kind": "notFound", "message": "Album not found"} | err {"kind": "notFound", "message": "Album not found"} | yes |
| artist_get:missing | err "invalid args `id` for command `artist_get`: command artist_get missin | err "invalid args `id` for command `artist_get`: command artist_get missin | yes |
| artist_get:badtype | err "invalid args `id` for command `artist_get`: invalid type: map, expect | err "invalid args `id` for command `artist_get`: invalid type: map, expect | yes |
| artist_get | err {"kind": "notFound", "message": "Artist not found"} | err {"kind": "notFound", "message": "Artist not found"} | yes |
| playlist_get:missing | err "invalid args `id` for command `playlist_get`: command playlist_get mi | err "invalid args `id` for command `playlist_get`: command playlist_get mi | yes |
| playlist_get:badtype | err "invalid args `id` for command `playlist_get`: invalid type: map, expe | err "invalid args `id` for command `playlist_get`: invalid type: map, expe | yes |
| playlist_get | err {"kind": "notFound", "message": "Playlist not found"} | err {"kind": "notFound", "message": "Playlist not found"} | yes |
| playlist_edit:missing | err "invalid args `edit` for command `playlist_edit`: command playlist_edi | err "invalid args `edit` for command `playlist_edit`: command playlist_edi | yes |
| playlist_edit:badtype | err "invalid args `edit` for command `playlist_edit`: missing field `op`" | err "invalid args `edit` for command `playlist_edit`: missing field `op`" | yes |
| playlist_edit | ok "local:1a2c77b523fc37e" | ok "local:1a2c77b77035ee3" | yes |
| catalog_search:missing | err "invalid args `query` for command `catalog_search`: command catalog_se | err "invalid args `query` for command `catalog_search`: command catalog_se | yes |
| catalog_search | err {"kind": "auth", "message": "The YouTube Music catalog is available on | err {"kind": "auth", "message": "The YouTube Music catalog is available on | yes |
| catalog_more:missing | err "invalid args `kind` for command `catalog_more`: command catalog_more  | err "invalid args `kind` for command `catalog_more`: command catalog_more  | yes |
| catalog_more:badtype | err "invalid args `kind` for command `catalog_more`: unknown variant `bad` | err "invalid args `kind` for command `catalog_more`: unknown variant `bad` | yes |
| catalog_more | err {"kind": "auth", "message": "The YouTube Music catalog is available on | err {"kind": "auth", "message": "The YouTube Music catalog is available on | yes |
| catalog_suggest:missing | err "invalid args `query` for command `catalog_suggest`: command catalog_s | err "invalid args `query` for command `catalog_suggest`: command catalog_s | yes |
| catalog_suggest | ok [] | ok [] | yes |
| recognize_start:missing | err "invalid args `source` for command `recognize_start`: command recogniz | err "invalid args `source` for command `recognize_start`: command recogniz | yes |
| recognize_start:badtype | err "invalid args `source` for command `recognize_start`: unknown variant  | err "invalid args `source` for command `recognize_start`: unknown variant  | yes |
| recognize_cancel | ok null | ok null | yes |
| recognize_level | ok 0.0 | ok 0.0 | yes |
| artist_catalog:missing | err "invalid args `id` for command `artist_catalog`: command artist_catalo | err "invalid args `id` for command `artist_catalog`: command artist_catalo | yes |
| artist_catalog:badtype | err "invalid args `id` for command `artist_catalog`: invalid type: map, ex | err "invalid args `id` for command `artist_catalog`: invalid type: map, ex | yes |
| artist_catalog | err {"kind": "auth", "message": "The YouTube Music catalog is available on | err {"kind": "auth", "message": "The YouTube Music catalog is available on | yes |
| artist_songs:missing | err "invalid args `id` for command `artist_songs`: command artist_songs mi | err "invalid args `id` for command `artist_songs`: command artist_songs mi | yes |
| artist_songs:badtype | err "invalid args `id` for command `artist_songs`: invalid type: map, expe | err "invalid args `id` for command `artist_songs`: invalid type: map, expe | yes |
| artist_songs | err {"kind": "auth", "message": "The YouTube Music catalog is available on | err {"kind": "auth", "message": "The YouTube Music catalog is available on | yes |
| catalog_download:missing | err "invalid args `kind` for command `catalog_download`: command catalog_d | err "invalid args `kind` for command `catalog_download`: command catalog_d | yes |
| catalog_download:badtype | err "invalid args `kind` for command `catalog_download`: unknown variant ` | err "invalid args `kind` for command `catalog_download`: unknown variant ` | yes |
| catalog_download | err {"kind": "auth", "message": "The YouTube Music catalog is available on | err {"kind": "auth", "message": "The YouTube Music catalog is available on | yes |
| track_set_audio_version:missing | err "invalid args `id` for command `track_set_audio_version`: command trac | err "invalid args `id` for command `track_set_audio_version`: command trac | yes |
| track_set_audio_version:badtype | err "invalid args `id` for command `track_set_audio_version`: invalid type | err "invalid args `id` for command `track_set_audio_version`: invalid type | yes |
| track_set_audio_version | err "invalid args `version` for command `track_set_audio_version`: invalid | err "invalid args `version` for command `track_set_audio_version`: invalid | yes |
| audio_versions | ok [] | ok [] | yes |
| library_remove:missing | err "invalid args `id` for command `library_remove`: command library_remov | err "invalid args `id` for command `library_remove`: command library_remov | yes |
| library_remove:badtype | err "invalid args `id` for command `library_remove`: invalid type: map, ex | err "invalid args `id` for command `library_remove`: invalid type: map, ex | yes |
| library_remove | err {"kind": "storage", "message": "Library error: track local60a4056c639  | err {"kind": "storage", "message": "Library error: track local60a4056c639  | yes |
| library_restore:missing | err "invalid args `id` for command `library_restore`: command library_rest | err "invalid args `id` for command `library_restore`: command library_rest | yes |
| library_restore:badtype | err "invalid args `id` for command `library_restore`: invalid type: map, e | err "invalid args `id` for command `library_restore`: invalid type: map, e | yes |
| library_restore | ok false | ok false | yes |
| track_set_liked:missing | err "invalid args `id` for command `track_set_liked`: command track_set_li | err "invalid args `id` for command `track_set_liked`: command track_set_li | yes |
| track_set_liked:badtype | err "invalid args `id` for command `track_set_liked`: invalid type: map, e | err "invalid args `id` for command `track_set_liked`: invalid type: map, e | yes |
| track_set_liked | ok null | ok null | yes |
| track_download:missing | err "invalid args `id` for command `track_download`: command track_downloa | err "invalid args `id` for command `track_download`: command track_downloa | yes |
| track_download:badtype | err "invalid args `id` for command `track_download`: invalid type: map, ex | err "invalid args `id` for command `track_download`: invalid type: map, ex | yes |
| track_download | ok null | ok null | yes |
| mix_start:missing | err "invalid args `trackId` for command `mix_start`: command mix_start mis | err "invalid args `trackId` for command `mix_start`: command mix_start mis | yes |
| mix_start:badtype | err "invalid args `trackId` for command `mix_start`: invalid type: map, ex | err "invalid args `trackId` for command `mix_start`: invalid type: map, ex | yes |
| mix_start | err {"kind": "auth", "message": "Mixes are made by YouTube Music, connect  | err {"kind": "auth", "message": "Mixes are made by YouTube Music, connect  | yes |
| mix_start_seeds:missing | err "invalid args `trackIds` for command `mix_start_seeds`: command mix_st | err "invalid args `trackIds` for command `mix_start_seeds`: command mix_st | yes |
| mix_start_seeds:badtype | err "invalid args `trackIds` for command `mix_start_seeds`: invalid type:  | err "invalid args `trackIds` for command `mix_start_seeds`: invalid type:  | yes |
| mix_start_seeds | ok {"failed": 0, "localOnly": true, "outcome": "seedsOnly", "reason": "lo | ok {"failed": 0, "localOnly": true, "outcome": "seedsOnly", "reason": "lo | yes |
| mix_select_chip:missing | err "invalid args `chipId` for command `mix_select_chip`: command mix_sele | err "invalid args `chipId` for command `mix_select_chip`: command mix_sele | yes |
| mix_select_chip | err {"kind": "auth", "message": "Mixes are made by YouTube Music, connect  | err {"kind": "auth", "message": "Mixes are made by YouTube Music, connect  | yes |
| mix_continue_local | ok null | ok null | yes |
| home_get | ok {"added": [{"albumType": "single", "artists": [{"id": "localart47616d6 | ok {"added": [{"albumType": "single", "artists": [{"id": "localart47616d6 | yes |
| home_shelves | ok [] | ok [] | yes |
| mix_start_playlist:missing | err "invalid args `playlistId` for command `mix_start_playlist`: command m | err "invalid args `playlistId` for command `mix_start_playlist`: command m | yes |
| mix_start_playlist | err {"kind": "auth", "message": "Mixes are made by YouTube Music, connect  | err {"kind": "auth", "message": "Mixes are made by YouTube Music, connect  | yes |
| player_subscribe:missing | err "invalid args `channel` for command `player_subscribe`: command player | err "invalid args `channel` for command `player_subscribe`: command player | yes |
| player_subscribe | ok null | ok null | yes |
| play:missing | err "invalid args `source` for command `play`: command play missing requir | err "invalid args `source` for command `play`: command play missing requir | yes |
| play:badtype | err "invalid args `source` for command `play`: missing field `kind`" | err "invalid args `source` for command `play`: missing field `kind`" | yes |
| play | ok null | ok null | yes |
| player_toggle | ok null | ok null | yes |
| player_next | ok null | ok null | yes |
| player_prev | ok null | ok null | yes |
| player_seek:missing | err "invalid args `positionMs` for command `player_seek`: command player_s | err "invalid args `positionMs` for command `player_seek`: command player_s | yes |
| player_seek:badtype | err "invalid args `positionMs` for command `player_seek`: invalid type: ma | err "invalid args `positionMs` for command `player_seek`: invalid type: ma | yes |
| player_seek | ok null | ok null | yes |
| player_set_volume:missing | err "invalid args `volume` for command `player_set_volume`: command player | err "invalid args `volume` for command `player_set_volume`: command player | yes |
| player_set_volume:badtype | err "invalid args `volume` for command `player_set_volume`: invalid type:  | err "invalid args `volume` for command `player_set_volume`: invalid type:  | yes |
| player_set_volume | ok null | ok null | yes |
| player_set_repeat:missing | err "invalid args `repeat` for command `player_set_repeat`: command player | err "invalid args `repeat` for command `player_set_repeat`: command player | yes |
| player_set_repeat:badtype | err "invalid args `repeat` for command `player_set_repeat`: unknown varian | err "invalid args `repeat` for command `player_set_repeat`: unknown varian | yes |
| player_set_repeat | ok null | ok null | yes |
| player_set_shuffle:missing | err "invalid args `on` for command `player_set_shuffle`: command player_se | err "invalid args `on` for command `player_set_shuffle`: command player_se | yes |
| player_set_shuffle:badtype | err "invalid args `on` for command `player_set_shuffle`: invalid type: map | err "invalid args `on` for command `player_set_shuffle`: invalid type: map | yes |
| player_set_shuffle | ok null | ok null | yes |
| player_sleep_set:missing | err "invalid args `request` for command `player_sleep_set`: command player | err "invalid args `request` for command `player_sleep_set`: command player | yes |
| player_sleep_set:badtype | err "invalid args `request` for command `player_sleep_set`: missing field  | err "invalid args `request` for command `player_sleep_set`: missing field  | yes |
| player_sleep_set | ok {"deadlineMs": 1798644877706, "fadeStartMs": 1798644847706, "fading":  | ok {"deadlineMs": 1798644887134, "fadeStartMs": 1798644857134, "fading":  | yes |
| player_sleep_cancel | ok null | ok null | yes |
| queue_get | ok {"chips": null, "context": {"kind": "search"}, "current": 0, "items":  | ok {"chips": null, "context": {"kind": "search"}, "current": 0, "items":  | yes |
| queue_add:missing | err "invalid args `trackIds` for command `queue_add`: command queue_add mi | err "invalid args `trackIds` for command `queue_add`: command queue_add mi | yes |
| queue_add:badtype | err "invalid args `trackIds` for command `queue_add`: invalid type: map, e | err "invalid args `trackIds` for command `queue_add`: invalid type: map, e | yes |
| queue_add | ok null | ok null | yes |
| queue_remove:missing | err "invalid args `uid` for command `queue_remove`: command queue_remove m | err "invalid args `uid` for command `queue_remove`: command queue_remove m | yes |
| queue_remove:badtype | err "invalid args `uid` for command `queue_remove`: invalid type: map, exp | err "invalid args `uid` for command `queue_remove`: invalid type: map, exp | yes |
| queue_remove | ok null | ok null | yes |
| queue_move:missing | err "invalid args `uid` for command `queue_move`: command queue_move missi | err "invalid args `uid` for command `queue_move`: command queue_move missi | yes |
| queue_move:badtype | err "invalid args `uid` for command `queue_move`: invalid type: map, expec | err "invalid args `uid` for command `queue_move`: invalid type: map, expec | yes |
| queue_move | ok null | ok null | yes |
| queue_clear | ok null | ok null | yes |
| queue_jump:missing | err "invalid args `uid` for command `queue_jump`: command queue_jump missi | err "invalid args `uid` for command `queue_jump`: command queue_jump missi | yes |
| queue_jump:badtype | err "invalid args `uid` for command `queue_jump`: invalid type: map, expec | err "invalid args `uid` for command `queue_jump`: invalid type: map, expec | yes |
| queue_jump | ok null | ok null | yes |
| lyrics_get:missing | err "invalid args `trackId` for command `lyrics_get`: command lyrics_get m | err "invalid args `trackId` for command `lyrics_get`: command lyrics_get m | yes |
| lyrics_get:badtype | err "invalid args `trackId` for command `lyrics_get`: invalid type: map, e | err "invalid args `trackId` for command `lyrics_get`: invalid type: map, e | yes |
| lyrics_get | err {"kind": "network", "message": "Couldn't load the lyrics: network erro | err {"kind": "network", "message": "Couldn't load the lyrics: network erro | yes |
| stats_get:missing | err "invalid args `period` for command `stats_get`: command stats_get miss | err "invalid args `period` for command `stats_get`: command stats_get miss | yes |
| stats_get:badtype | err "invalid args `period` for command `stats_get`: unknown variant `bad`, | err "invalid args `period` for command `stats_get`: unknown variant `bad`, | yes |
| stats_get | ok {"artists": 0, "byDevice": [], "byHour": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0 | ok {"artists": 0, "byDevice": [], "byHour": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0 | yes |
| peer_status | ok {"firewall": "unknown", "lastExchange": null, "listening": false, "pai | ok {"firewall": "unknown", "lastExchange": null, "listening": false, "pai | yes |
| peer_pair_cancel | ok {"firewall": "unknown", "lastExchange": null, "listening": false, "pai | ok {"firewall": "unknown", "lastExchange": null, "listening": false, "pai | yes |
| peer_unpair | ok {"firewall": "unknown", "lastExchange": null, "listening": false, "pai | ok {"firewall": "unknown", "lastExchange": null, "listening": false, "pai | yes |
| carry_status | ok {"paired": false, "peerName": null, "peerOutdated": false, "reachable" | ok {"paired": false, "peerName": null, "peerOutdated": false, "reachable" | yes |
| carry_send | err {"kind": "invalid", "message": "No phone is paired"} | err {"kind": "invalid", "message": "No phone is paired"} | yes |
| carry_hint | ok null | ok null | yes |
| carry_accept_hint:missing | err "invalid args `stamp` for command `carry_accept_hint`: command carry_a | err "invalid args `stamp` for command `carry_accept_hint`: command carry_a | yes |
| carry_accept_hint:badtype | err "invalid args `stamp` for command `carry_accept_hint`: invalid type: m | err "invalid args `stamp` for command `carry_accept_hint`: invalid type: m | yes |
| carry_accept_hint | err {"kind": "invalid", "message": "That is no longer playing on the other | err {"kind": "invalid", "message": "That is no longer playing on the other | yes |
| carry_dismiss_hint:missing | err "invalid args `stamp` for command `carry_dismiss_hint`: command carry_ | err "invalid args `stamp` for command `carry_dismiss_hint`: command carry_ | yes |
| carry_dismiss_hint:badtype | err "invalid args `stamp` for command `carry_dismiss_hint`: invalid type:  | err "invalid args `stamp` for command `carry_dismiss_hint`: invalid type:  | yes |
| carry_dismiss_hint | ok null | ok null | yes |
| recent_searches | ok [] | ok [] | yes |
| recent_add:missing | err "invalid args `item` for command `recent_add`: command recent_add miss | err "invalid args `item` for command `recent_add`: command recent_add miss | yes |
| recent_add:badtype | err "invalid args `item` for command `recent_add`: missing field `kind`" | err "invalid args `item` for command `recent_add`: missing field `kind`" | yes |
| recent_add | ok [{"kind": "query", "text": "hello"}] | ok [{"kind": "query", "text": "hello"}] | yes |
| recent_remove:missing | err "invalid args `item` for command `recent_remove`: command recent_remov | err "invalid args `item` for command `recent_remove`: command recent_remov | yes |
| recent_remove:badtype | err "invalid args `item` for command `recent_remove`: missing field `kind` | err "invalid args `item` for command `recent_remove`: missing field `kind` | yes |
| recent_remove | ok [] | ok [] | yes |
| recent_clear | ok [] | ok [] | yes |
| recent_import:missing | err "invalid args `items` for command `recent_import`: command recent_impo | err "invalid args `items` for command `recent_import`: command recent_impo | yes |
| recent_import:badtype | err "invalid args `items` for command `recent_import`: invalid type: map,  | err "invalid args `items` for command `recent_import`: invalid type: map,  | yes |
| recent_import | ok [] | ok [] | yes |
| dev_import_folder:missing | err "Command dev_import_folder not found" | err "Command dev_import_folder not found" | yes |
| dev_import_folder | err "Command dev_import_folder not found" | err "Command dev_import_folder not found" | yes |
| prefs_get | ok {"autoUpdate": true, "autoplay": true, "bar": {}, "closeToTray": true, | ok {"autoUpdate": true, "autoplay": true, "bar": {}, "closeToTray": true, | yes |
| prefs_set:missing | err "invalid args `prefs` for command `prefs_set`: command prefs_set missi | err "invalid args `prefs` for command `prefs_set`: command prefs_set missi | yes |
| prefs_set:badtype | ok null | ok null | yes |
| prefs_set | ok null | ok null | yes |
| stream_links_status | ok {"directPaused": false, "last": null, "mode": "auto"} | ok {"directPaused": false, "last": null, "mode": "auto"} | yes |
| storage_get | ok {"autosavePlays": 3, "cacheBytes": 0, "cacheLimit": 5368709120, "dataD | ok {"autosavePlays": 3, "cacheBytes": 0, "cacheLimit": 5368709120, "dataD | yes |
| storage_set_cache_limit:missing | err "invalid args `bytes` for command `storage_set_cache_limit`: command s | err "invalid args `bytes` for command `storage_set_cache_limit`: command s | yes |
| storage_set_cache_limit:badtype | err "invalid args `bytes` for command `storage_set_cache_limit`: invalid t | err "invalid args `bytes` for command `storage_set_cache_limit`: invalid t | yes |
| storage_set_cache_limit | ok {"autosavePlays": 3, "cacheBytes": 0, "cacheLimit": 536870912, "dataDi | ok {"autosavePlays": 3, "cacheBytes": 0, "cacheLimit": 536870912, "dataDi | yes |
| storage_set_autosave | ok {"autosavePlays": null, "cacheBytes": 0, "cacheLimit": 536870912, "dat | ok {"autosavePlays": null, "cacheBytes": 0, "cacheLimit": 536870912, "dat | yes |
| cache_clear | ok {"autosavePlays": null, "cacheBytes": 0, "cacheLimit": 536870912, "dat | ok {"autosavePlays": null, "cacheBytes": 0, "cacheLimit": 536870912, "dat | yes |
| net_status | ok true | ok true | yes |
| integrations_status | ok {"discordAvailable": false, "lastfmAvailable": false, "lastfmPending": | ok {"discordAvailable": false, "lastfmAvailable": false, "lastfmPending": | yes |
| lastfm_connect | err {"kind": "internal", "message": "not ready"} | err {"kind": "internal", "message": "not ready"} | yes |
| lastfm_confirm | err {"kind": "auth", "message": "Last.fm ещё не подтвердил доступ: нажмите | err {"kind": "auth", "message": "Last.fm ещё не подтвердил доступ: нажмите | yes |
| lastfm_disconnect | ok {"discordAvailable": false, "lastfmAvailable": false, "lastfmPending": | ok {"discordAvailable": false, "lastfmAvailable": false, "lastfmPending": | yes |
| account_status | ok {"avatar": null, "connected": false, "lastSyncAt": null, "name": null} | ok {"avatar": null, "connected": false, "lastSyncAt": null, "name": null} | yes |
| account_connect_cookies:missing | err "invalid args `cookiesTxt` for command `account_connect_cookies`: comm | err "invalid args `cookiesTxt` for command `account_connect_cookies`: comm | yes |
| account_connect_cookies | err {"kind": "youTube", "message": "в файле нет cookies входа YouTube (SAP | err {"kind": "youTube", "message": "в файле нет cookies входа YouTube (SAP | yes |
| account_disconnect | ok null | ok null | yes |
| sync_preview | err {"kind": "auth", "message": "Сначала подключите аккаунт YouTube Music" | err {"kind": "auth", "message": "Сначала подключите аккаунт YouTube Music" | yes |
| sync_start:missing | err "invalid args `liked` for command `sync_start`: command sync_start mis | err "invalid args `liked` for command `sync_start`: command sync_start mis | yes |
| sync_start:badtype | err "invalid args `liked` for command `sync_start`: invalid type: map, exp | err "invalid args `liked` for command `sync_start`: invalid type: map, exp | yes |
| sync_start | err {"kind": "auth", "message": "Сначала подключите аккаунт YouTube Music" | err {"kind": "auth", "message": "Сначала подключите аккаунт YouTube Music" | yes |
| import_url:missing | err "invalid args `url` for command `import_url`: command import_url missi | err "invalid args `url` for command `import_url`: command import_url missi | yes |
| import_url | err {"kind": "auth", "message": "Сначала подключите аккаунт YouTube Music" | err {"kind": "auth", "message": "Сначала подключите аккаунт YouTube Music" | yes |
| link_parse:missing | err "invalid args `text` for command `link_parse`: command link_parse miss | err "invalid args `text` for command `link_parse`: command link_parse miss | yes |
| link_parse | ok {"id": "abcdefghijk", "kind": "track"} | ok {"id": "abcdefghijk", "kind": "track"} | yes |
| link_track:missing | err "invalid args `id` for command `link_track`: command link_track missin | err "invalid args `id` for command `link_track`: command link_track missin | yes |
| link_track:badtype | err "invalid args `id` for command `link_track`: invalid type: map, expect | err "invalid args `id` for command `link_track`: invalid type: map, expect | yes |
| link_track | ok {"album": {"id": "localalb60a4056c639", "title": "Three"}, "artists":  | ok {"album": {"id": "localalb60a4056c639", "title": "Three"}, "artists":  | yes |
| link_share_url:missing | err "invalid args `kind` for command `link_share_url`: command link_share_ | err "invalid args `kind` for command `link_share_url`: command link_share_ | yes |
| link_share_url:badtype | err "invalid args `kind` for command `link_share_url`: unknown variant `ba | err "invalid args `kind` for command `link_share_url`: unknown variant `ba | yes |
| link_share_url | ok "https://music.youtube.com/watch?v=abcdefghijk" | ok "https://music.youtube.com/watch?v=abcdefghijk" | yes |
| spotify_import:missing | err "invalid args `source` for command `spotify_import`: command spotify_i | err "invalid args `source` for command `spotify_import`: command spotify_i | yes |
| spotify_import:badtype | err "invalid args `source` for command `spotify_import`: missing field `ki | err "invalid args `source` for command `spotify_import`: missing field `ki | yes |
| spotify_import | err {"kind": "auth", "message": "Каталог YouTube Music доступен после подк | err {"kind": "auth", "message": "Каталог YouTube Music доступен после подк | yes |
| spotify_cancel | ok null | ok null | yes |
| spotify_download:missing | err "invalid args `id` for command `spotify_download`: command spotify_dow | err "invalid args `id` for command `spotify_download`: command spotify_dow | yes |
| spotify_download:badtype | err "invalid args `id` for command `spotify_download`: invalid type: map,  | err "invalid args `id` for command `spotify_download`: invalid type: map,  | yes |
| spotify_download | ok 0 | ok 0 | yes |
| downloads_pause | ok null | ok null | yes |
| downloads_resume | ok null | ok null | yes |
| download_retry:missing | err "invalid args `jobId` for command `download_retry`: command download_r | err "invalid args `jobId` for command `download_retry`: command download_r | yes |
| download_retry:badtype | err "invalid args `jobId` for command `download_retry`: data did not match | err "invalid args `jobId` for command `download_retry`: data did not match | yes |
| download_retry | ok null | ok null | yes |
| downloads_failed | ok [] | ok [] | yes |
| downloads_subscribe:missing | err "invalid args `channel` for command `downloads_subscribe`: command dow | err "invalid args `channel` for command `downloads_subscribe`: command dow | yes |
| downloads_subscribe | ok null | ok null | yes |
| discover_status | ok {"finds": 0, "guest": true, "online": true, "roundSize": 15} | ok {"finds": 0, "guest": true, "online": true, "roundSize": 15} | yes |
| discover_start:missing | err "invalid args `size` for command `discover_start`: command discover_st | err "invalid args `size` for command `discover_start`: command discover_st | yes |
| discover_start:badtype | err "invalid args `size` for command `discover_start`: invalid type: map,  | err "invalid args `size` for command `discover_start`: invalid type: map,  | yes |
| discover_start | err {"emptyHistory": false, "kind": "offline", "message": "нет соединения  | err {"emptyHistory": false, "kind": "offline", "message": "нет соединения  | yes |
| discover_play:missing | err "invalid args `roundId` for command `discover_play`: command discover_ | err "invalid args `roundId` for command `discover_play`: command discover_ | yes |
| discover_play | ok null | ok null | yes |
| discover_replay | ok null | ok null | yes |
| discover_full | ok null | ok null | yes |
| discover_judge:missing | err "invalid args `roundId` for command `discover_judge`: command discover | err "invalid args `roundId` for command `discover_judge`: command discover | yes |
| discover_judge | ok {"done": false, "finds": 0, "judged": 0, "total": 0} | ok {"done": false, "finds": 0, "judged": 0, "total": 0} | yes |
| discover_undo:missing | err "invalid args `roundId` for command `discover_undo`: command discover_ | err "invalid args `roundId` for command `discover_undo`: command discover_ | yes |
| discover_undo | ok null | ok null | yes |
| discover_end:missing | err "invalid args `roundId` for command `discover_end`: command discover_e | err "invalid args `roundId` for command `discover_end`: command discover_e | yes |
| discover_end | err {"kind": "notFound", "message": "Раунд завершён"} | err {"kind": "notFound", "message": "Раунд завершён"} | yes |
| discover_close | ok null | ok null | yes |
| discover_play_finds:missing | err "invalid args `roundId` for command `discover_play_finds`: command dis | err "invalid args `roundId` for command `discover_play_finds`: command dis | yes |
| discover_play_finds | err {"kind": "notFound", "message": "Раунд завершён"} | err {"kind": "notFound", "message": "Раунд завершён"} | yes |
| discover_mix_finds:missing | err "invalid args `roundId` for command `discover_mix_finds`: command disc | err "invalid args `roundId` for command `discover_mix_finds`: command disc | yes |
| discover_mix_finds | err {"kind": "notFound", "message": "Раунд завершён"} | err {"kind": "notFound", "message": "Раунд завершён"} | yes |
| eq_get | ok {"builtin": [{"bands": [{"gainDb": 0.0, "hz": 80.0, "kind": "lowShelf" | ok {"builtin": [{"bands": [{"gainDb": 0.0, "hz": 80.0, "kind": "lowShelf" | yes |
| eq_apply:missing | err "invalid args `settings` for command `eq_apply`: command eq_apply miss | err "invalid args `settings` for command `eq_apply`: command eq_apply miss | yes |
| eq_apply:badtype | err "invalid args `settings` for command `eq_apply`: missing field `versio | err "invalid args `settings` for command `eq_apply`: missing field `versio | yes |
| eq_apply | err "invalid args `settings` for command `eq_apply`: missing field `versio | err "invalid args `settings` for command `eq_apply`: missing field `versio | yes |
| eq_save:missing | err "invalid args `settings` for command `eq_save`: command eq_save missin | err "invalid args `settings` for command `eq_save`: command eq_save missin | yes |
| eq_save:badtype | err "invalid args `settings` for command `eq_save`: missing field `version | err "invalid args `settings` for command `eq_save`: missing field `version | yes |
| eq_save | err "invalid args `settings` for command `eq_save`: missing field `version | err "invalid args `settings` for command `eq_save`: missing field `version | yes |
| eq_compare:missing | err "invalid args `on` for command `eq_compare`: command eq_compare missin | err "invalid args `on` for command `eq_compare`: command eq_compare missin | yes |
| eq_compare:badtype | err "invalid args `on` for command `eq_compare`: invalid type: map, expect | err "invalid args `on` for command `eq_compare`: invalid type: map, expect | yes |
| eq_compare | ok null | ok null | yes |
| eq_spectrum:missing | err "invalid args `channel` for command `eq_spectrum`: command eq_spectrum | err "invalid args `channel` for command `eq_spectrum`: command eq_spectrum | yes |
| eq_spectrum | ok null | ok null | yes |
| eq_spectrum_stop | ok null | ok null | yes |
| eq_text_parse:missing | err "invalid args `text` for command `eq_text_parse`: command eq_text_pars | err "invalid args `text` for command `eq_text_parse`: command eq_text_pars | yes |
| eq_text_parse | ok {"bands": [{"gainDb": 2.0, "hz": 100.0, "kind": "peak", "on": true, "q | ok {"bands": [{"gainDb": 2.0, "hz": 100.0, "kind": "peak", "on": true, "q | yes |
| eq_text_format:missing | err "invalid args `bands` for command `eq_text_format`: command eq_text_fo | err "invalid args `bands` for command `eq_text_format`: command eq_text_fo | yes |
| eq_text_format:badtype | err "invalid args `bands` for command `eq_text_format`: invalid type: map, | err "invalid args `bands` for command `eq_text_format`: invalid type: map, | yes |
| eq_text_format | ok "Preamp: 0.00 dB\n" | ok "Preamp: 0.00 dB\n" | yes |
| eq_credit_open:missing | err "invalid args `what` for command `eq_credit_open`: command eq_credit_o | err "invalid args `what` for command `eq_credit_open`: command eq_credit_o | yes |
| eq_credit_open:badtype | err "invalid args `what` for command `eq_credit_open`: unknown variant `ba | err "invalid args `what` for command `eq_credit_open`: unknown variant `ba | yes |
| headphones_search:missing | err "invalid args `query` for command `headphones_search`: command headpho | err "invalid args `query` for command `headphones_search`: command headpho | yes |
| headphones_search | ok [{"form": "in_ear", "id": "beats::x", "name": "X", "profiles": 1, "ven | ok [{"form": "in_ear", "id": "beats::x", "name": "X", "profiles": 1, "ven | yes |
| headphones_profiles:missing | err "invalid args `modelId` for command `headphones_profiles`: command hea | err "invalid args `modelId` for command `headphones_profiles`: command hea | yes |
| headphones_profiles | ok [] | ok [] | yes |
| track_related:missing | err "invalid args `id` for command `track_related`: command track_related  | err "invalid args `id` for command `track_related`: command track_related  | yes |
| track_related:badtype | err "invalid args `id` for command `track_related`: invalid type: map, exp | err "invalid args `id` for command `track_related`: invalid type: map, exp | yes |
| track_related | ok {"artists": [], "playlists": [], "similar": [], "versions": []} | ok {"artists": [], "playlists": [], "similar": [], "versions": []} | yes |
| open_url:missing | err "invalid args `url` for command `open_url`: command open_url missing r | err "invalid args `url` for command `open_url`: command open_url missing r | yes |
| no_such_command | err "Command plugin:mixtape\|no_such_command not allowed by ACL" | err "Command no_such_command not found" | yes |

Not run for real: recognize_start (records the microphone), recognize_settings (opens Windows settings), peer_pair_start (opens a listening socket (firewall prompt)), peer_firewall_add (asks for UAC), open_data_dir (opens Explorer), account_connect_webview (opens a sign-in window), extension_open_folder (opens Explorer), eq_credit_open (opens a browser), open_url (opens a browser)
