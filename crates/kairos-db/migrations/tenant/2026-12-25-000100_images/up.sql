-- KAIROS-T-0822 (COLLIERY-I-0730, KAIROS-A-0091): the images that the
-- content of an item shows.
--
--   images        One row for each uploaded image: its type (found from the
--                 bytes), its size, the name for the alt text, who sent it
--                 and when, and the backend that holds its bytes.
--                 `last_used_at` is the time that the image left the content
--                 of an item; NULL: no content has named it yet.
--   image_bytes   The bytes of an image of the backend `postgres`. A table
--                 of its own, so that a read of `images` reads no bytes.
--
-- No foreign key on uploaded_by: users are in the public schema.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- 2 new tables, empty. No row is changed. No large table is touched
-- (KAIROS-A-0062).
--
-- Re-runnable: each statement has a guard.
CREATE TABLE IF NOT EXISTS images (
    id            UUID PRIMARY KEY,
    content_type  TEXT NOT NULL
                  CHECK (content_type IN ('image/png', 'image/jpeg', 'image/gif', 'image/webp')),
    size_bytes    INTEGER NOT NULL CHECK (size_bytes > 0),
    name          TEXT NOT NULL,
    uploaded_by   UUID NOT NULL,
    uploaded_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at  TIMESTAMPTZ,
    backend       TEXT NOT NULL CHECK (backend IN ('postgres', 'object_store'))
);

CREATE TABLE IF NOT EXISTS image_bytes (
    image_id  UUID PRIMARY KEY REFERENCES images (id) ON DELETE CASCADE,
    bytes     BYTEA NOT NULL
);
