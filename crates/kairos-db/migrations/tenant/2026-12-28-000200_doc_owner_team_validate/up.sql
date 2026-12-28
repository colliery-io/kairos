-- KAIROS-T-0893: validate the foreign keys of the migration before this one
-- (KAIROS-A-0062). It changes no data, and it can run again.
ALTER TABLE documents VALIDATE CONSTRAINT documents_team_id_fkey;
ALTER TABLE adrs VALIDATE CONSTRAINT adrs_team_id_fkey;
