-- KAIROS-T-0894: the state goes. The next down migration put each ADR on an
-- ADR board, in the column of its state, before this one runs.
DROP INDEX IF EXISTS adrs_state_idx;
ALTER TABLE adrs DROP COLUMN IF EXISTS superseded_from, DROP COLUMN IF EXISTS state;
