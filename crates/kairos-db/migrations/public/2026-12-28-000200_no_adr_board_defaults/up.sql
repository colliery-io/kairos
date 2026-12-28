-- KAIROS-T-0894 (KAIROS-A-0095): no ADR board can be made, so the default
-- columns of one go. One row at most. Re-runnable.
DELETE FROM public.system_board_defaults WHERE board_level = 'adr';
