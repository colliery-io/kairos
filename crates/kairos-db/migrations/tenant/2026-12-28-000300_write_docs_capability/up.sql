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
-- 2. Each grant of one of the two on a board is deleted, and a NOTICE says
--    how many. This takes a right away from a person who is not a member
--    of the owner team. A glob (`*`, `manage_*`) stays for the work of the
--    board, and it gives no right on a document or an ADR now.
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
    removed BIGINT;
BEGIN
    DELETE FROM board_member_capabilities
     WHERE capability IN ('manage_documents', 'manage_adrs');
    GET DIAGNOSTICS removed = ROW_COUNT;
    RAISE NOTICE
        'KAIROS-T-0893: deleted % board grant(s) of manage_documents and manage_adrs', removed;
END
$$;
