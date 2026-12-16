-- «Play counts on songs» (specs/015-play-counts): the number YouTube Music prints under a
-- song («12 млн прослушиваний»). Only ADD, so older builds and the phone (same crates) keep
-- opening the library; they never read the columns.
--
-- Nullable on purpose: NULL means YouTube never gave a count for this track, which is not the
-- same as a count of 0. A read that carries no count never overwrites a stored one.
ALTER TABLE tracks ADD COLUMN yt_plays    INTEGER; -- YouTube's count, NULL = never given
ALTER TABLE tracks ADD COLUMN yt_plays_at INTEGER; -- when it was read (Unix ms)
