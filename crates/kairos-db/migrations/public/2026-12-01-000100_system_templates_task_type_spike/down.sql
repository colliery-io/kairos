-- KAIROS-T-0796: the task type 'spike' goes from the system templates. The
-- ADD fails while a system template has the type: delete it first. The down
-- of `system_research_templates` keeps the spike template.
ALTER TABLE public.system_templates DROP CONSTRAINT IF EXISTS system_templates_task_type_check;
ALTER TABLE public.system_templates ADD CONSTRAINT system_templates_task_type_check
    CHECK ((item_type = 'task') = (task_type IS NOT NULL)
           AND (task_type IS NULL OR task_type IN ('task', 'bug', 'tech_debt', 'support')));
