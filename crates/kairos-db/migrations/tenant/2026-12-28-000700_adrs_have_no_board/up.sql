-- KAIROS-T-0894 (KAIROS-A-0095): an ADR has no board, and the ADR boards go.
-- The migration `adr_state` gave each ADR its state from its column, and
-- `doc_owner_team` gave it its owner team from its board.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- 1. `adrs.board_id` and `adrs.column_id` go. The view `entity_directory`
--    gives no board for an ADR.
-- 2. Each live ADR board is deleted as the server deletes a board: the row
--    stays with `deleted_at`, and so do its columns. So an old link finds the
--    team of the board, and an old activity entry stays readable. An entry of
--    a move has the names of the columns in its text.
-- 3. The transitions and the grants of the ADR boards are deleted. No grant
--    on such a board gave a right to write an ADR since `write_docs`. A
--    WARNING names each grant: a person with `approve_proposals` there decides
--    the edge proposals of the ADRs of the team no more. The delivery board of
--    the team has that right now, as for a document.
-- 4. A WARNING names each dispatch target of an ADR board, which stays and
--    sends nothing, and each agent key whose scope names an ADR board. Such a
--    key writes no ADR now. It gets no other board: that would give it more.
-- 5. A CHECK stops a live board with the level `adr`.
--
-- What is lost: which ADR board an ADR was on. The text of each version, the
-- activity and the edges do not change.
--
-- The messages are WARNINGs, not NOTICEs: the migration runner drops both, and
-- Postgres writes a WARNING to its log by default.
--
-- Re-runnable.
DO $$
DECLARE
    gone RECORD;
BEGIN
    FOR gone IN
        SELECT b.slug, c.user_id, c.capability
          FROM board_member_capabilities c JOIN boards b ON b.id = c.board_id
         WHERE b.board_level = 'adr'
         UNION ALL
        SELECT b.slug, g.user_id, 'manage_structure'
          FROM structure_grants g JOIN boards b ON b.id = g.board_id
         WHERE b.board_level = 'adr'
         ORDER BY 1, 2, 3
    LOOP
        RAISE WARNING 'KAIROS-T-0894: deleted the grant % on the ADR board % of the user %.',
            gone.capability, gone.slug, gone.user_id;
    END LOOP;
    FOR gone IN
        SELECT b.slug, w.name
          FROM webhook_targets w JOIN boards b ON b.id = w.board_id
         WHERE b.board_level = 'adr' AND b.deleted_at IS NULL
         ORDER BY b.slug, w.name
    LOOP
        RAISE WARNING 'KAIROS-T-0894: the dispatch target "%" of the ADR board % sends nothing now.',
            gone.name, gone.slug;
    END LOOP;
    FOR gone IN
        SELECT k.name, k.user_id, string_agg(b.slug, ', ' ORDER BY b.slug) AS slugs
          FROM api_keys k JOIN boards b ON b.id = ANY(k.scope_boards)
         WHERE b.board_level = 'adr' AND b.deleted_at IS NULL
         GROUP BY k.id, k.name, k.user_id
         ORDER BY k.name
    LOOP
        RAISE WARNING 'KAIROS-T-0894: the agent key "%" of the user % is limited to the ADR board(s) %. It writes no ADR now. Make a new key.',
            gone.name, gone.user_id, gone.slugs;
    END LOOP;
    FOR gone IN
        SELECT b.slug, COALESCE(t.slug, 'the organization') AS owner
          FROM boards b LEFT JOIN teams t ON t.id = b.team_id
         WHERE b.board_level = 'adr' AND b.deleted_at IS NULL
         ORDER BY b.slug
    LOOP
        RAISE WARNING 'KAIROS-T-0894: deleted the ADR board % (owner: %).', gone.slug, gone.owner;
    END LOOP;
END
$$;

DELETE FROM board_member_capabilities
 WHERE board_id IN (SELECT id FROM boards WHERE board_level = 'adr');
DELETE FROM structure_grants
 WHERE board_id IN (SELECT id FROM boards WHERE board_level = 'adr');
DELETE FROM board_transitions
 WHERE board_id IN (SELECT id FROM boards WHERE board_level = 'adr');
UPDATE board_columns
   SET deleted_at = now()
 WHERE deleted_at IS NULL
   AND board_id IN (SELECT id FROM boards WHERE board_level = 'adr' AND deleted_at IS NULL);
UPDATE boards
   SET deleted_at = now(), updated_at = now()
 WHERE board_level = 'adr' AND deleted_at IS NULL;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conname = 'boards_no_live_adr_board' AND conrelid = 'boards'::regclass
    ) THEN
        ALTER TABLE boards
            ADD CONSTRAINT boards_no_live_adr_board
            CHECK (board_level <> 'adr' OR deleted_at IS NOT NULL);
    END IF;
END
$$;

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
    SELECT id, short_code, 'adr', title, NULL, deleted_at FROM adrs;

ALTER TABLE adrs DROP COLUMN IF EXISTS board_id, DROP COLUMN IF EXISTS column_id;
