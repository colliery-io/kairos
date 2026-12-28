-- KAIROS-T-0893 (KAIROS-A-0094): the organization owns its dictionary, and
-- no board does. The line "use when" of the default template `dictionary`
-- says so: the server and the plugin give that line to each agent.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- One template at most, going forward only: a system template `dictionary`
-- with the line of 0.26.0 gets the new line. A changed line stays. No item
-- changes, and the content of the template does not change.
--
-- Re-runnable.
UPDATE templates
SET use_when = E'Use when you define a term of the organization. The organization has one dictionary, and the organization owns it.',
    updated_at = now()
WHERE slug = 'dictionary' AND is_system_default
  AND use_when = E'Use when you define a term of the organization. The organization has one dictionary, on the board strategy.';
