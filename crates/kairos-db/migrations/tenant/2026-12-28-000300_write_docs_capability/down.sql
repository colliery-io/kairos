-- KAIROS-T-0893, down. A scope with `write_docs` gets the two old names: a
-- key that had one of them only gets both. The grants on the boards that
-- the up migration deleted do not come back: nothing says who had them.
UPDATE api_keys
   SET scope_capabilities = ARRAY(
           SELECT name
             FROM (SELECT unnest(scope_capabilities) AS name
                   UNION SELECT 'manage_documents'
                   UNION SELECT 'manage_adrs') AS names
            WHERE name <> 'write_docs'
            ORDER BY name)
 WHERE scope_capabilities && ARRAY['write_docs'];
