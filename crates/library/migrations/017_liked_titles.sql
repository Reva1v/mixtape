-- Liked titles (found by specs/015-play-counts T028): every row read by `repo::tracks_by_ids`
-- asks whether a liked twin of the track exists, and without this index the answer walked over
-- all liked tracks for each row: 20 000 rows with 1 800 likes took about two minutes, with it 0.13 s.
--
-- Only an index: older builds and the phone keep opening the library.
CREATE INDEX tracks_liked_title ON tracks(title COLLATE NOCASE) WHERE liked = 1;
