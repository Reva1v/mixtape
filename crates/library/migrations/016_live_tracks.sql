-- Live broadcasts (specs/014-live-streams): which tracks YouTube answered as a broadcast on
-- air (an HLS playlist, no file, no length). Only a hint for the UI before a stream opens: the
-- truth is what the resolver answers when it opens. Only ADD (a new table nothing else needs),
-- so the phone (same crates) migrates too and older builds keep opening the library.
--
-- No foreign key to `tracks`: a broadcast seen on a shelf may not be stored yet, and the mark
-- must not vanish with a pruned `remote` stub.
CREATE TABLE live_tracks (
    track_id TEXT PRIMARY KEY,
    -- When the track was last seen live (Unix ms).
    seen_at  INTEGER NOT NULL
);
