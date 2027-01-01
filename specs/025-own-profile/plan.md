# Plan

`mixtape_library::profile`: one setting `own_profile` `{name?, picture?}`; the picture is a small `data:` URL, so there is no file to lose
or to evict from the covers' cache. Commands `profile_get`, `profile_set` in the PC's session and in the phone. Each interface has a store
`profile` (own, else account's) and a component that edits it; the rooms' store asks it for the name. The name typed for rooms before this
version is the last resort, when there is neither.
