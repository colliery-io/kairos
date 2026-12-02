-- KAIROS-T-0797 (COLLIERY-I-0702, KAIROS-A-0089): the metadata of research
-- work is system metadata.
--
--   timebox_end      date  The end of the timebox of a spike or of a
--                          research initiative. Tasks and initiatives.
--   initiative_kind  enum  `research` marks a research initiative.
--                          Initiatives.
--
-- A new tenant gets the same rows from public.system_metadata_definitions
-- at provisioning (kairos-db tenant.rs). That copy runs after this
-- migration and skips a slug that is there.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- 2 rows in metadata_definitions, 3 in metadata_definition_scopes and 1 in
-- metadata_enum_options. A definition of the tenant with the same slug
-- stays as it is, and gets no scope and no option from this migration. No
-- other row is changed.
--
-- Re-runnable: each insert has ON CONFLICT DO NOTHING.
INSERT INTO metadata_definitions (name, slug, field_type, is_system_default) VALUES
    ('Timebox end', 'timebox_end', 'date', true),
    ('Initiative kind', 'initiative_kind', 'enum', true)
ON CONFLICT (slug) DO NOTHING;

INSERT INTO metadata_definition_scopes (metadata_definition_id, entity_type)
SELECT d.id, s.entity_type
FROM (VALUES
    ('timebox_end', 'task'),
    ('timebox_end', 'initiative'),
    ('initiative_kind', 'initiative')
) AS s(slug, entity_type)
JOIN metadata_definitions d ON d.slug = s.slug
WHERE d.is_system_default
ON CONFLICT DO NOTHING;

INSERT INTO metadata_enum_options (metadata_definition_id, value, position)
SELECT d.id, 'research', 0
FROM metadata_definitions d
WHERE d.slug = 'initiative_kind'
  AND d.is_system_default
ON CONFLICT (metadata_definition_id, value) DO NOTHING;
