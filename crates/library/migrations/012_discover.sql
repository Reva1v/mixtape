-- «Поиск новых интересов» (specs/012-discovery-game): what the owner decided about a
-- suggested song. Only ADD, so the phone (same crates) migrates too.
--
-- No foreign key to `tracks`: a verdict must outlive a pruned `remote` stub, because it is
-- what keeps the song out of later rounds. The song's names are kept here for the same
-- reason: a clip of a judged song is matched by title and artist, not only by id.
CREATE TABLE discover_verdicts (
    track_id    TEXT PRIMARY KEY,
    verdict     TEXT NOT NULL CHECK (verdict IN ('find', 'skip')),
    -- When it was decided (Unix ms, by the clock of the deciding device); the newer wins on sync.
    at          INTEGER NOT NULL,
    device      TEXT NOT NULL,
    title       TEXT NOT NULL,
    artist      TEXT NOT NULL,
    duration_ms INTEGER NOT NULL,
    -- A per-table change counter that only grows (see `discover_store::next_seq`): «what is
    -- new for a peer» is `seq > cursor`.
    seq         INTEGER NOT NULL
);
CREATE INDEX discover_verdicts_seq ON discover_verdicts(seq);
