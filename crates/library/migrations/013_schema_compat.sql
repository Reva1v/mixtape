-- The oldest schema version an app must know to work on this database (`db::SCHEMA_FLOORS`).
-- An app that finds a newer schema than it knows reads this to decide: open as it is
-- (it knows at least `min_known`) or refuse (`Error::TooNew`). One row; `open_writer` keeps it
-- equal to the floor of the newest migration. Only ADD, so the phone (same crates) migrates too.
CREATE TABLE schema_compat (
    min_known INTEGER NOT NULL
);
-- This migration's own floor, so a crash between the migration and `open_writer` leaves the
-- row in place. Must equal the last entry of `SCHEMA_FLOORS` (a test checks).
INSERT INTO schema_compat(min_known) VALUES (13);
