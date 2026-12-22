-- «Tracks YouTube will not play» (specs/017-unplayable-tracks): which tracks YouTube refuses
-- for good (copyright, removed, private, region, age, members, Premium), why, and when this
-- device last saw it. Per device, never synced: the PC (yt-dlp, signed in) may play what the
-- phone's signed-out clients cannot, and the other way round.
--
-- Only a CREATE, so older builds and the phone keep opening the library; they never read the
-- table. A row expires after seven days (checked on read, `library::unplayable`) and goes
-- with its track.
CREATE TABLE track_unplayable (
    track_id   TEXT PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    kind       TEXT NOT NULL,    -- UnplayableKind::as_str
    reason     TEXT NOT NULL,    -- YouTube's own text, at most 300 characters
    checked_at INTEGER NOT NULL  -- Unix ms
);
