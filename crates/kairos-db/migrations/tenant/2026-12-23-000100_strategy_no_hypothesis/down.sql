-- KAIROS-T-0819, down. The column comes back empty. Each note that the up
-- migration wrote stays: a down migration cannot tell it from a note of a
-- person.
ALTER TABLE strategies ADD COLUMN IF NOT EXISTS hypothesis TEXT;
