-- KAIROS-T-0797, down. The values of the two definitions on tasks and
-- initiatives are lost (item_metadata, template_metadata, the scopes and the
-- options go with ON DELETE CASCADE).
DELETE FROM metadata_definitions
WHERE slug IN ('timebox_end', 'initiative_kind')
  AND is_system_default;
