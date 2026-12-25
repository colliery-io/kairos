-- KAIROS-T-0823 (COLLIERY-I-0730, KAIROS-A-0091 rule 7): which images the
-- current content of an item names.
--
--   image_uses   One row for each image that the current main content of a
--                task, a document or an ADR names: `/images/<id>` in the
--                text. An image with a row is in use. A use in a note, or
--                only in an old version, makes no row.
--
-- Triggers write the rows, in the transaction of the write, so that no
-- write path of content can miss them (the REST API, MCP, a rollback, an
-- import):
--   AFTER INSERT              the images of the first content.
--   AFTER UPDATE OF content   only when the content changes. A transition
--                             or an archive does not write: an archived
--                             item keeps its images in use.
--   AFTER DELETE              a purge removes the rows of the item, and
--                             its images get the time of last use.
-- An image that leaves the content of an item gets `images.last_used_at`,
-- also when another item still names it: the time counts only when the
-- image has no row here.
--
-- The function writes to the tables of the schema of the item table
-- (TG_TABLE_SCHEMA), not of the search_path, as item_search_write does
-- (2026-10-17-001500).
--
-- No foreign key on item_id: an item is in one of 3 tables. The delete
-- trigger removes the rows of an item that is purged.
--
-- The foreign key on image_id is ON DELETE RESTRICT: the database refuses
-- the delete of an image that is in use. The insert of a use reads the
-- image FOR KEY SHARE, so a write of content that names an image waits for
-- a delete of that image and then finds no image, and does not fail.
--
-- The id in the text has the form with hyphens only (8-4-4-4-12). The read
-- route takes that form only, so each URL that shows an image makes a row.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- 1 new table, empty: no image exists before this release, so there is
-- nothing to fill. 1 function, 9 triggers on tasks, documents and adrs.
-- CREATE TRIGGER takes SHARE ROW EXCLUSIVE on each of the 3 tables, and
-- DROP TRIGGER IF EXISTS takes ACCESS EXCLUSIVE, until the end of the
-- migration. Each statement is short, and none of the 3 is a large table
-- (KAIROS-A-0062).
--
-- Re-runnable: each statement has a guard.
CREATE TABLE IF NOT EXISTS image_uses (
    item_id   UUID NOT NULL,
    image_id  UUID NOT NULL REFERENCES images (id) ON DELETE RESTRICT,
    PRIMARY KEY (item_id, image_id)
);

CREATE INDEX IF NOT EXISTS image_uses_image_idx ON image_uses (image_id);

CREATE OR REPLACE FUNCTION image_uses_write() RETURNS trigger AS $$
DECLARE
    ids uuid[];
BEGIN
    IF TG_OP = 'DELETE' THEN
        EXECUTE format(
            'WITH dropped AS (DELETE FROM %1$I.image_uses '
            || 'WHERE item_id = $1 RETURNING image_id) '
            || 'UPDATE %1$I.images SET last_used_at = now() '
            || 'WHERE id IN (SELECT image_id FROM dropped)',
            TG_TABLE_SCHEMA
        ) USING OLD.id;
        RETURN NULL;
    END IF;
    -- Most content names no image: one text search, and no statement.
    IF position('/images/' in coalesce(NEW.content, '')) = 0
       AND (TG_OP = 'INSERT' OR position('/images/' in coalesce(OLD.content, '')) = 0) THEN
        RETURN NULL;
    END IF;
    SELECT coalesce(array_agg(DISTINCT m[1]::uuid), '{}'::uuid[]) INTO ids
      FROM regexp_matches(
               coalesce(NEW.content, ''),
               '/images/([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})',
               'g') AS m;
    IF TG_OP = 'UPDATE' THEN
        EXECUTE format(
            'WITH dropped AS (DELETE FROM %1$I.image_uses '
            || 'WHERE item_id = $1 AND NOT (image_id = ANY($2)) RETURNING image_id) '
            || 'UPDATE %1$I.images SET last_used_at = now() '
            || 'WHERE id IN (SELECT image_id FROM dropped)',
            TG_TABLE_SCHEMA
        ) USING NEW.id, ids;
    END IF;
    IF cardinality(ids) > 0 THEN
        -- FOR KEY SHARE: wait for a delete of the image that is not
        -- committed yet. An image that the delete removed is then not in
        -- the result, and the foreign key cannot fail.
        EXECUTE format(
            'INSERT INTO %1$I.image_uses (item_id, image_id) '
            || 'SELECT $1, i.id FROM %1$I.images i WHERE i.id = ANY($2) '
            || 'ORDER BY i.id FOR KEY SHARE OF i '
            || 'ON CONFLICT DO NOTHING',
            TG_TABLE_SCHEMA
        ) USING NEW.id, ids;
    END IF;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS tasks_image_uses_insert ON tasks;
CREATE TRIGGER tasks_image_uses_insert AFTER INSERT ON tasks
    FOR EACH ROW EXECUTE FUNCTION image_uses_write();
DROP TRIGGER IF EXISTS tasks_image_uses_update ON tasks;
CREATE TRIGGER tasks_image_uses_update AFTER UPDATE OF content ON tasks
    FOR EACH ROW WHEN (OLD.content IS DISTINCT FROM NEW.content)
    EXECUTE FUNCTION image_uses_write();
DROP TRIGGER IF EXISTS tasks_image_uses_delete ON tasks;
CREATE TRIGGER tasks_image_uses_delete AFTER DELETE ON tasks
    FOR EACH ROW EXECUTE FUNCTION image_uses_write();

DROP TRIGGER IF EXISTS documents_image_uses_insert ON documents;
CREATE TRIGGER documents_image_uses_insert AFTER INSERT ON documents
    FOR EACH ROW EXECUTE FUNCTION image_uses_write();
DROP TRIGGER IF EXISTS documents_image_uses_update ON documents;
CREATE TRIGGER documents_image_uses_update AFTER UPDATE OF content ON documents
    FOR EACH ROW WHEN (OLD.content IS DISTINCT FROM NEW.content)
    EXECUTE FUNCTION image_uses_write();
DROP TRIGGER IF EXISTS documents_image_uses_delete ON documents;
CREATE TRIGGER documents_image_uses_delete AFTER DELETE ON documents
    FOR EACH ROW EXECUTE FUNCTION image_uses_write();

DROP TRIGGER IF EXISTS adrs_image_uses_insert ON adrs;
CREATE TRIGGER adrs_image_uses_insert AFTER INSERT ON adrs
    FOR EACH ROW EXECUTE FUNCTION image_uses_write();
DROP TRIGGER IF EXISTS adrs_image_uses_update ON adrs;
CREATE TRIGGER adrs_image_uses_update AFTER UPDATE OF content ON adrs
    FOR EACH ROW WHEN (OLD.content IS DISTINCT FROM NEW.content)
    EXECUTE FUNCTION image_uses_write();
DROP TRIGGER IF EXISTS adrs_image_uses_delete ON adrs;
CREATE TRIGGER adrs_image_uses_delete AFTER DELETE ON adrs
    FOR EACH ROW EXECUTE FUNCTION image_uses_write();
