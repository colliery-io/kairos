-- KAIROS-T-0893 (KAIROS-A-0094): the right to write a document or an ADR
-- comes from its owner, a team or the organization. No board gives it, so
-- the board capabilities `manage_documents` and `manage_adrs` go. In the
-- scope of an agent key, `write_docs` takes the place of the two.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- 1. The scope of each agent key that has one of the two names, or both,
--    gets `write_docs` in place of them. Each other name stays, and the
--    list of boards stays. A key with none of the two gets nothing. A key
--    with no scope (NULL) keeps no limit. Only the exact names count: a
--    scope holds no glob (the server refuses one, and one in the row gives
--    no right), so a glob here gives no right to write either.
-- 2. Each grant of one of the two on a board is deleted. This takes a right
--    away from a person who is not a member of the owner team. A WARNING
--    names each deleted grant (the slug of the board, the id of the user,
--    the capability), and a last one gives the count: the operator has the
--    list, and can add each person to a team.
--
--    On a strategy or an initiative board, any grant makes a person a member
--    of the board for the claim and the hand-off of its items
--    (`abac::is_board_member`). So a person whose ONLY grants on such a
--    board were of the two cannot own an item of the board after this. The
--    WARNING of the grant says so. This migration gives no other grant in its
--    place: an operator grants `member` to a person who must stay.
--
--    A glob (`*`, `manage_*`) stays for the work of the
--    board, and it gives no right on a document or an ADR now.
--
-- The messages are WARNINGs, not NOTICEs: the migration runner drops both, and
-- Postgres writes a WARNING to its log by default.
--
-- Re-runnable: the second run finds no name and no grant.
UPDATE api_keys
   SET scope_capabilities = ARRAY(
           SELECT DISTINCT CASE
                      WHEN name IN ('manage_documents', 'manage_adrs') THEN 'write_docs'
                      ELSE name
                  END AS capability
             FROM unnest(scope_capabilities) AS name
            ORDER BY capability)
 WHERE scope_capabilities && ARRAY['manage_documents', 'manage_adrs'];

DO $$
DECLARE
    gone RECORD;
    removed BIGINT := 0;
BEGIN
    FOR gone IN
        SELECT b.slug, c.user_id, c.capability,
               b.board_level IN ('strategy', 'initiative') AND NOT EXISTS (
                   SELECT 1 FROM board_member_capabilities other
                    WHERE other.board_id = c.board_id
                      AND other.user_id = c.user_id
                      AND other.capability NOT IN ('manage_documents', 'manage_adrs')
               ) AS no_member_now,
               b.board_level
          FROM board_member_capabilities c
          JOIN boards b ON b.id = c.board_id
         WHERE c.capability IN ('manage_documents', 'manage_adrs')
         ORDER BY b.slug, c.user_id, c.capability
    LOOP
        removed := removed + 1;
        RAISE WARNING 'KAIROS-T-0893: deleted the grant % on the board % of the user %.%',
            gone.capability, gone.slug, gone.user_id,
            CASE WHEN gone.no_member_now
                 THEN format(' ONLY GRANT: this user has no other grant on this %s board, and '
                             'cannot own its items now.', gone.board_level)
                 ELSE '' END;
    END LOOP;
    DELETE FROM board_member_capabilities
     WHERE capability IN ('manage_documents', 'manage_adrs');
    RAISE WARNING
        'KAIROS-T-0893: deleted % board grant(s) of manage_documents and manage_adrs', removed;
END
$$;
