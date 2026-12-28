-- KAIROS-T-0893 (KAIROS-A-0094): the organization owns its dictionary, and
-- no board does. The line "use when" of the default template `dictionary`
-- says so.
--
-- WHAT THIS DOES TO THE DATA
--
-- One row at most, going forward only: the row `dictionary` of
-- public.system_templates, the source of the templates of a new tenant,
-- gets the new line when it has the line of 0.26.0. A changed line stays.
--
-- Re-runnable.
UPDATE public.system_templates
SET use_when = E'Use when you define a term of the organization. The organization has one dictionary, and the organization owns it.',
    updated_at = now()
WHERE slug = 'dictionary'
  AND use_when = E'Use when you define a term of the organization. The organization has one dictionary, on the board strategy.';
