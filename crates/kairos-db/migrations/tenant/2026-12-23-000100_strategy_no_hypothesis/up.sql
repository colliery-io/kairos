-- KAIROS-T-0819 (COLLIERY-I-0726, KAIROS-A-0090): a strategy has no
-- hypothesis.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- Each strategy with a hypothesis that is not empty gets 1 note with the
-- text: the next note of the item, from the author "Kairos". The note is
-- the place that keeps the text. An archived strategy gets it too. Then the
-- column strategies.hypothesis is dropped. No content and no version
-- changes. strategies is small.
--
-- Re-runnable: the guard is the column. A second run finds no column, and
-- changes nothing.
DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_schema = current_schema()
          AND table_name = 'strategies'
          AND column_name = 'hypothesis'
    ) THEN
        INSERT INTO item_notes (item_id, seq, author_name, text)
        SELECT s.id,
               COALESCE((SELECT max(n.seq) FROM item_notes n WHERE n.item_id = s.id), 0) + 1,
               'Kairos',
               E'Hypothesis\n\n' || btrim(s.hypothesis)
                   || E'\n\nKairos moved this text here from the hypothesis field of the strategy. A strategy has no hypothesis field (KAIROS-A-0090).'
        FROM strategies s
        WHERE s.hypothesis IS NOT NULL AND btrim(s.hypothesis) <> '';
        ALTER TABLE strategies DROP COLUMN hypothesis;
    END IF;
END $$;
