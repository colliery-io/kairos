-- KAIROS-T-0893, down. Each document gets a board again: a live delivery
-- board of its owner team, else a different board of that team. A document
-- of the organization gets the board `strategy`, else a live strategy
-- board. A document with none of these gets the oldest board. The board
-- that a document had before the up migration is not known.
--
-- In a tenant that has documents and no board, SET NOT NULL refuses, and
-- nothing changes.
ALTER TABLE documents ADD COLUMN IF NOT EXISTS board_id UUID REFERENCES boards(id);

UPDATE documents AS d
   SET board_id = (
        SELECT b.id
          FROM boards b
         ORDER BY (b.team_id IS NOT DISTINCT FROM d.team_id AND d.team_id IS NOT NULL
                   AND b.board_level = 'delivery' AND b.deleted_at IS NULL) DESC,
                  (b.team_id IS NOT DISTINCT FROM d.team_id AND d.team_id IS NOT NULL) DESC,
                  (d.team_id IS NULL AND b.slug = 'strategy' AND b.deleted_at IS NULL) DESC,
                  (d.team_id IS NULL AND b.board_level = 'strategy'
                   AND b.deleted_at IS NULL) DESC,
                  b.created_at, b.id
         LIMIT 1)
 WHERE d.board_id IS NULL;

CREATE INDEX IF NOT EXISTS idx_documents_board ON documents (board_id);
ALTER TABLE documents ALTER COLUMN board_id SET NOT NULL;
