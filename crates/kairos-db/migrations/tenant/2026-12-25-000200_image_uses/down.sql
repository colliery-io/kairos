-- KAIROS-T-0823, down. Kairos no longer knows which images are in use.
DROP TRIGGER IF EXISTS adrs_image_uses_delete ON adrs;
DROP TRIGGER IF EXISTS adrs_image_uses_update ON adrs;
DROP TRIGGER IF EXISTS adrs_image_uses_insert ON adrs;
DROP TRIGGER IF EXISTS documents_image_uses_delete ON documents;
DROP TRIGGER IF EXISTS documents_image_uses_update ON documents;
DROP TRIGGER IF EXISTS documents_image_uses_insert ON documents;
DROP TRIGGER IF EXISTS tasks_image_uses_delete ON tasks;
DROP TRIGGER IF EXISTS tasks_image_uses_update ON tasks;
DROP TRIGGER IF EXISTS tasks_image_uses_insert ON tasks;
DROP FUNCTION IF EXISTS image_uses_write();
DROP TABLE IF EXISTS image_uses;
