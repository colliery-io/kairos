-- KAIROS-T-0893 (COLLIERY-I-0739, KAIROS-A-0094): a document and an ADR
-- belong to a team or to the organization, not to a board.
--
--   documents.team_id   The owner team; NULL: the organization.
--   adrs.team_id        The same for an ADR.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- 2 new columns. A document or an ADR on a delivery board or on an ADR
-- board gets the team of that board, archived items too. On a strategy
-- board, on an initiative board, on a board with no team, and with no
-- board, it belongs to the organization: those boards are about work. No
-- code, no text, no version and no `updated_at` changes.
--
-- The columns `board_id` stay in this migration.
--
-- The foreign keys are added NOT VALID, so the ALTER does not read the rows
-- under its lock. The next migration validates them (KAIROS-A-0062).
--
-- Re-runnable: each statement has a guard. The fill runs only when it adds
-- the column, so a second run does not take back a later change of owner.
DO $$
DECLARE
    item_table text;
BEGIN
    FOREACH item_table IN ARRAY ARRAY['documents', 'adrs'] LOOP
        IF NOT EXISTS (
            SELECT 1 FROM information_schema.columns
             WHERE table_schema = current_schema()
               AND table_name = item_table
               AND column_name = 'team_id'
        ) THEN
            EXECUTE format('ALTER TABLE %I ADD COLUMN team_id UUID', item_table);
            EXECUTE format(
                'UPDATE %I AS item SET team_id = board.team_id
                   FROM boards AS board
                  WHERE board.id = item.board_id
                    AND board.board_level IN (''delivery'', ''adr'')
                    AND board.team_id IS NOT NULL',
                item_table);
            EXECUTE format(
                'ALTER TABLE %I ADD CONSTRAINT %I
                   FOREIGN KEY (team_id) REFERENCES teams(id) NOT VALID',
                item_table, item_table || '_team_id_fkey');
        END IF;
    END LOOP;
END
$$;

CREATE INDEX IF NOT EXISTS documents_team_id_idx ON documents (team_id);
CREATE INDEX IF NOT EXISTS adrs_team_id_idx ON adrs (team_id);
