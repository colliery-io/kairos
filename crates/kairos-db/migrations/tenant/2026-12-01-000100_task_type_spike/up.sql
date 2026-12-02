-- KAIROS-T-0796 (COLLIERY-I-0702, KAIROS-A-0089): the task type 'spike', a
-- research question with a timebox. A spike behaves as a task in each rule
-- of the server: no rule reads the type.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- No row is changed. The CHECK of the task types on tasks, templates and
-- dispatch_rules accepts 'spike'. None of the three is a large table
-- (KAIROS-A-0062), so each new CHECK is validated at once.
--
-- Re-runnable.
ALTER TABLE tasks DROP CONSTRAINT IF EXISTS tasks_task_type_check;
ALTER TABLE tasks
    ADD CONSTRAINT tasks_task_type_check
        CHECK (task_type IN ('task', 'bug', 'tech_debt', 'support', 'spike'));

ALTER TABLE templates DROP CONSTRAINT IF EXISTS templates_task_type_check;
ALTER TABLE templates ADD CONSTRAINT templates_task_type_check
    CHECK ((item_type = 'task') = (task_type IS NOT NULL)
           AND (task_type IS NULL
                OR task_type IN ('task', 'bug', 'tech_debt', 'support', 'spike')));

ALTER TABLE dispatch_rules DROP CONSTRAINT IF EXISTS dispatch_rules_task_type_check;
ALTER TABLE dispatch_rules
    ADD CONSTRAINT dispatch_rules_task_type_check
        CHECK (task_type IN ('task', 'bug', 'tech_debt', 'support', 'spike'));
