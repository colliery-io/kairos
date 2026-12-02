-- KAIROS-T-0796 (COLLIERY-I-0702, KAIROS-A-0089): a system template can have
-- the task type 'spike'.
--
-- WHAT THIS DOES TO THE DATA
--
-- No row is changed. The CHECK of the task types on public.system_templates
-- accepts 'spike'. The table is small: the CHECK is validated at once.
--
-- Re-runnable.
ALTER TABLE public.system_templates DROP CONSTRAINT IF EXISTS system_templates_task_type_check;
ALTER TABLE public.system_templates ADD CONSTRAINT system_templates_task_type_check
    CHECK ((item_type = 'task') = (task_type IS NOT NULL)
           AND (task_type IS NULL
                OR task_type IN ('task', 'bug', 'tech_debt', 'support', 'spike')));
