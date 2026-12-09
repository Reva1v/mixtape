-- Audio instead of clips, and «Remove from library» (specs/008-library-polish).
-- Only ADD COLUMN and CREATE TABLE, so the phone (same crates) migrates too.

-- What YouTube Music says the video is: 'audio' (a song, ATV) or 'video' (a clip); NULL unknown.
ALTER TABLE tracks ADD COLUMN video_kind TEXT CHECK (video_kind IN ('audio', 'video'));
-- The audio version used instead of this clip (a catalog row of its own, `remote`).
ALTER TABLE tracks ADD COLUMN audio_id TEXT REFERENCES tracks(id) ON DELETE SET NULL;
-- 'auto': play audio_id when known; 'clip': the user chose the clip.
ALTER TABLE tracks ADD COLUMN audio_pref TEXT NOT NULL DEFAULT 'auto' CHECK (audio_pref IN ('auto', 'clip'));
-- When the audio check last ran to an answer (found or not found), Unix ms.
ALTER TABLE tracks ADD COLUMN audio_checked_at INTEGER;
-- The video id the file was taken from; NULL means the track's own id.
ALTER TABLE media_files ADD COLUMN source_id TEXT;
-- «Remove from library» tombstones; trash_path/media are set only during the undo window.
CREATE TABLE removed_tracks (
    track_id   TEXT PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    removed_at INTEGER NOT NULL,
    trash_path TEXT,   -- relative to the data root, under trash/
    media      TEXT    -- JSON of the media_files row, for undo
);
