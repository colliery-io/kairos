-- KAIROS-T-0796: the task type 'spike' goes. The ADD fails while a task, a
-- template or a dispatch rule has the type: change those rows first. The
-- down of `research_templates` keeps the spike template, so delete that
-- template before this down.
ALTER TABLE dispatch_rules DROP CONSTRAINT IF EXISTS dispatch_rules_task_type_check;
ALTER TABLE dispatch_rules
    ADD CONSTRAINT dispatch_rules_task_type_check
        CHECK (task_type IN ('task', 'bug', 'tech_debt', 'support'));

ALTER TABLE templates DROP CONSTRAINT IF EXISTS templates_task_type_check;
ALTER TABLE templates ADD CONSTRAINT templates_task_type_check
    CHECK ((item_type = 'task') = (task_type IS NOT NULL)
           AND (task_type IS NULL OR task_type IN ('task', 'bug', 'tech_debt', 'support')));

ALTER TABLE tasks DROP CONSTRAINT IF EXISTS tasks_task_type_check;
ALTER TABLE tasks
    ADD CONSTRAINT tasks_task_type_check
        CHECK (task_type IN ('task', 'bug', 'tech_debt', 'support'));
