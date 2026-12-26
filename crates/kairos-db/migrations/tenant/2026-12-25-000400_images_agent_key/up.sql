-- KAIROS-T-0843 (COLLIERY-I-0730, KAIROS-A-0091): the agent key of an
-- upload, for the rate limit of uploads.
--
--   images.agent_key_id   The agent key that sent the image; NULL: a person
--                         with no key (the web app, a login of the CLI).
--                         The limit counts the images of one key, or of
--                         one person with no key, in the last hour.
--   images_uploaded_at_idx  The count reads the images of the last hour,
--                         of one key or of one person with no key.
--
-- No foreign key on agent_key_id: a key that is revoked or deleted must
-- not change the row of an image.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- 1 new column, NULL in each row, and 1 new index, on `images`. The table
-- is new in this release and is not a large table (KAIROS-A-0062).
--
-- Re-runnable: each statement has a guard.
ALTER TABLE images ADD COLUMN IF NOT EXISTS agent_key_id UUID;

CREATE INDEX IF NOT EXISTS images_uploaded_at_idx ON images (uploaded_at);
