-- KAIROS-T-0843, down. Kairos no longer knows which agent key sent an
-- image.
DROP INDEX IF EXISTS images_uploaded_at_idx;
ALTER TABLE images DROP COLUMN IF EXISTS agent_key_id;
