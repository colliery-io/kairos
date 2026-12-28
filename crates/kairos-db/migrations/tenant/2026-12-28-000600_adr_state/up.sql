-- KAIROS-T-0894 (KAIROS-A-0095): an ADR has a state: draft, decided or
-- superseded. Until now the column of its board was the state.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- `adrs` gets two columns, and each ADR, an archived one too, gets a state:
--
-- 1. From the column of its board, by the name in any case: Draft and
--    Discussion give `draft`, Decided gives `decided`, Superseded gives
--    `superseded`. A column with a different name gives `decided` when it is
--    a done column, else `draft`, and a WARNING names the board and the
--    column. An ADR on no board gives `draft`.
-- 2. A draft that has a decision date AND a named decision maker gives
--    `decided`: a person or an agent wrote the decision and did not move the
--    card. A WARNING names each one. A draft with a date and no name stays a
--    draft, and a WARNING names it.
-- 3. An ADR that a decided ADR supersedes gives `superseded`, with a WARNING:
--    the edge says so, and the card was not moved. From now on the edge
--    alone gives that state.
-- 4. An ADR of the column Superseded that no decided ADR supersedes stays
--    `superseded`, and a WARNING names it.
--
-- `superseded_from` is the state before `superseded`, for the way back when
-- the edge goes. It is NULL in each other state. For an ADR of the column
-- Superseded it is `decided`.
--
-- No text, code, version or `updated_at` changes. The board stays until the
-- next migration.
--
-- Locks: ALTER TABLE takes the table for the time of the UPDATEs. `adrs` has
-- some hundreds of rows (KAIROS-A-0062).
--
-- The messages are WARNINGs, not NOTICEs: the migration runner drops both, and
-- Postgres writes a WARNING to its log by default.
--
-- Re-runnable: when the column `state` is there, nothing changes.
DO $$
DECLARE
    row_of RECORD;
    n BIGINT;
BEGIN
    IF EXISTS (
        SELECT 1 FROM information_schema.columns
         WHERE table_schema = current_schema()
           AND table_name = 'adrs' AND column_name = 'state'
    ) THEN
        RETURN;
    END IF;

    ALTER TABLE adrs
        ADD COLUMN state TEXT NOT NULL DEFAULT 'draft'
            CONSTRAINT adrs_state_rule CHECK (state IN ('draft', 'decided', 'superseded')),
        ADD COLUMN superseded_from TEXT
            CONSTRAINT adrs_superseded_from_rule
            CHECK (superseded_from IN ('draft', 'decided')
                   AND state = 'superseded' OR superseded_from IS NULL);

    -- 1. The column.
    FOR row_of IN
        SELECT b.slug, c.name, c.is_done, count(*) AS adrs
          FROM adrs a
          JOIN board_columns c ON c.id = a.column_id
          JOIN boards b ON b.id = a.board_id
         WHERE lower(btrim(c.name)) NOT IN ('draft', 'discussion', 'decided', 'superseded')
         GROUP BY b.slug, c.name, c.is_done
         ORDER BY b.slug, c.name
    LOOP
        RAISE WARNING 'KAIROS-T-0894: the ADR board % has the column "%", which is no default name. Its % ADR(s) get the state %.',
            row_of.slug, row_of.name, row_of.adrs,
            CASE WHEN row_of.is_done THEN 'decided' ELSE 'draft' END;
    END LOOP;
    UPDATE adrs a
       SET state = CASE lower(btrim(c.name))
                       WHEN 'draft' THEN 'draft'
                       WHEN 'discussion' THEN 'draft'
                       WHEN 'decided' THEN 'decided'
                       WHEN 'superseded' THEN 'superseded'
                       ELSE CASE WHEN c.is_done THEN 'decided' ELSE 'draft' END
                   END,
           superseded_from = CASE WHEN lower(btrim(c.name)) = 'superseded' THEN 'decided' END
      FROM board_columns c
     WHERE c.id = a.column_id;

    -- 2. The drafts with a decision.
    FOR row_of IN
        SELECT short_code, decision_date, decision_maker
          FROM adrs
         WHERE state = 'draft' AND decision_date IS NOT NULL
         ORDER BY short_code
    LOOP
        IF btrim(COALESCE(row_of.decision_maker, '')) <> '' THEN
            RAISE WARNING 'KAIROS-T-0894: % is decided now: % decided it on %.',
                row_of.short_code, row_of.decision_maker, row_of.decision_date;
        ELSE
            RAISE WARNING 'KAIROS-T-0894: % stays a draft: it has the decision date % and names no person.',
                row_of.short_code, row_of.decision_date;
        END IF;
    END LOOP;
    UPDATE adrs
       SET state = 'decided'
     WHERE state = 'draft'
       AND decision_date IS NOT NULL
       AND btrim(COALESCE(decision_maker, '')) <> '';

    -- 3. The edges. A source counts when it is live and decided, or was
    -- decided before a third ADR superseded it. The UPDATE reads the states
    -- before it: a target that was a draft does not count as a source, before
    -- and after it (`superseded_from`).
    FOR row_of IN
        SELECT t.short_code, t.state, min(s.short_code) AS source
          FROM adrs t
          JOIN item_relationships r ON r.target_id = t.id AND r.relationship = 'supersedes'
          JOIN adrs s ON s.id = r.source_id
         WHERE t.state <> 'superseded' AND s.state <> 'draft' AND s.deleted_at IS NULL
         GROUP BY t.short_code, t.state
         ORDER BY t.short_code
    LOOP
        RAISE WARNING 'KAIROS-T-0894: % is superseded now, and was %: % supersedes it.',
            row_of.short_code, row_of.state, row_of.source;
    END LOOP;
    UPDATE adrs t
       SET superseded_from = t.state, state = 'superseded'
     WHERE t.state <> 'superseded'
       AND EXISTS (SELECT 1 FROM item_relationships r
                     JOIN adrs s ON s.id = r.source_id
                    WHERE r.target_id = t.id AND r.relationship = 'supersedes'
                      AND s.state <> 'draft' AND s.deleted_at IS NULL);

    -- 4. The superseded ones with no source.
    FOR row_of IN
        SELECT t.short_code
          FROM adrs t
         WHERE t.state = 'superseded'
           AND NOT EXISTS (SELECT 1 FROM item_relationships r
                             JOIN adrs s ON s.id = r.source_id
                            WHERE r.target_id = t.id AND r.relationship = 'supersedes'
                              AND s.state <> 'draft'
                              AND s.superseded_from IS DISTINCT FROM 'draft'
                              AND s.deleted_at IS NULL)
         ORDER BY t.short_code
    LOOP
        RAISE WARNING 'KAIROS-T-0894: % stays superseded: no decided ADR supersedes it.',
            row_of.short_code;
    END LOOP;

    FOR row_of IN SELECT state, count(*) AS adrs FROM adrs GROUP BY state ORDER BY state LOOP
        RAISE WARNING 'KAIROS-T-0894: % ADR(s) in the state %.', row_of.adrs, row_of.state;
    END LOOP;
    SELECT count(*) INTO n FROM adrs WHERE column_id IS NULL;
    IF n > 0 THEN
        RAISE WARNING 'KAIROS-T-0894: % ADR(s) were on no board.', n;
    END IF;
END
$$;

CREATE INDEX IF NOT EXISTS adrs_state_idx ON adrs (state) WHERE deleted_at IS NULL;
