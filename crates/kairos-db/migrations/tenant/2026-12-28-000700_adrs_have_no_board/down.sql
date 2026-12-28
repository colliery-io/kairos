-- KAIROS-T-0894: each ADR goes back on an ADR board. The boards and the
-- columns that the up migration deleted in its one transaction come back: they
-- have the latest `deleted_at` of the ADR boards. An ADR gets the live ADR
-- board of its owner team, else the oldest ADR board with no team, and the
-- column with the name of its state, else the first column. With no such board
-- it is on no board. The transitions come back in the order of the columns.
-- The grants do not come back.
ALTER TABLE boards DROP CONSTRAINT IF EXISTS boards_no_live_adr_board;

UPDATE board_columns c
   SET deleted_at = NULL
  FROM boards b
 WHERE b.id = c.board_id AND b.board_level = 'adr'
   AND b.deleted_at = (SELECT max(deleted_at) FROM boards WHERE board_level = 'adr')
   AND c.deleted_at = b.deleted_at;
UPDATE boards
   SET deleted_at = NULL
 WHERE board_level = 'adr'
   AND deleted_at = (SELECT max(deleted_at) FROM boards WHERE board_level = 'adr');

INSERT INTO board_transitions (board_id, from_column_id, to_column_id)
SELECT c.board_id, c.id, c.next_id
  FROM (SELECT bc.board_id, bc.id,
               lead(bc.id) OVER (PARTITION BY bc.board_id ORDER BY bc.position) AS next_id
          FROM board_columns bc JOIN boards b ON b.id = bc.board_id
         WHERE b.board_level = 'adr' AND b.deleted_at IS NULL AND bc.deleted_at IS NULL) c
 WHERE c.next_id IS NOT NULL
ON CONFLICT DO NOTHING;

ALTER TABLE adrs
    ADD COLUMN IF NOT EXISTS board_id UUID REFERENCES boards(id),
    ADD COLUMN IF NOT EXISTS column_id UUID REFERENCES board_columns(id);

UPDATE adrs a
   SET board_id = place.board_id, column_id = place.column_id
  FROM (SELECT x.id, b.id AS board_id, c.id AS column_id
          FROM adrs x
          JOIN LATERAL (
                SELECT id FROM boards
                 WHERE board_level = 'adr' AND deleted_at IS NULL
                   AND (team_id = x.team_id OR team_id IS NULL)
                 ORDER BY team_id IS NULL, created_at, id LIMIT 1) b ON true
          JOIN LATERAL (
                SELECT id FROM board_columns
                 WHERE board_id = b.id AND deleted_at IS NULL
                 ORDER BY lower(btrim(name)) <> x.state, position LIMIT 1) c ON true) place
 WHERE place.id = a.id;

ALTER TABLE adrs DROP CONSTRAINT IF EXISTS adrs_check;
ALTER TABLE adrs ADD CONSTRAINT adrs_check
    CHECK ((board_id IS NULL AND column_id IS NULL)
           OR (board_id IS NOT NULL AND column_id IS NOT NULL));

CREATE OR REPLACE VIEW entity_directory AS
    SELECT id, short_code, 'strategy' AS entity_type, title, board_id, deleted_at
    FROM strategies
    UNION ALL
    SELECT id, short_code, 'initiative', title, board_id, deleted_at FROM initiatives
    UNION ALL
    SELECT id, short_code, 'task', title, board_id, deleted_at FROM tasks
    UNION ALL
    SELECT id, short_code, 'document', title, NULL, deleted_at FROM documents
    UNION ALL
    SELECT id, short_code, 'adr', title, board_id, deleted_at FROM adrs;
