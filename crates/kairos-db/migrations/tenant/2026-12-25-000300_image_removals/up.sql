-- KAIROS-T-0824 (COLLIERY-I-0730, KAIROS-A-0091 rules 6 and 8): the bytes
-- of removed images that a backend other than Postgres still holds.
--
--   image_removals   One row for each image whose row is gone and whose
--                    bytes are in another backend (the object store). The
--                    sweep and the purge write the row in the transaction
--                    that deletes the image. The pass `image-sweep` deletes
--                    the bytes in the backend, and then the row here. So a
--                    server that stops between the two, or a backend that
--                    fails, loses no record: the next run tries again.
--
-- An image of the backend `postgres` makes no row: its bytes go with its
-- row (image_bytes, ON DELETE CASCADE).
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- 1 new table, empty. No row is changed. No large table is touched
-- (KAIROS-A-0062).
--
-- Re-runnable: the statement has a guard.
CREATE TABLE IF NOT EXISTS image_removals (
    image_id    UUID PRIMARY KEY,
    backend     TEXT NOT NULL,
    removed_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
