-- Reminders (GitHub issue 455): tell a person, or each member of a team, to
-- check an item at a set time.
--
--   reminders   One row for each reminder. It is OPEN until `closed_at` is
--               set. `fired_at` says that the notification of `due_at` was
--               sent; a snooze clears it. With no `to_user_id` and no
--               `to_team_id`, the person is found when the reminder fires:
--               the holder of the claim, else the creator of the item.
--
-- No foreign key to users: users are in the public schema.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- 1 new table, empty. The CHECK of the kind of the 2 notification tables
-- accepts one more value; no row is changed. notifications is a large table,
-- so its CHECK is added NOT VALID and the next migration validates it
-- (KAIROS-A-0062).
--
-- Re-runnable: each statement has a guard.
CREATE TABLE IF NOT EXISTS reminders (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    item_id      UUID NOT NULL,
    created_by   UUID NOT NULL,
    agent_key_id UUID REFERENCES api_keys(id) ON DELETE SET NULL,
    to_user_id   UUID,
    to_team_id   UUID REFERENCES teams(id) ON DELETE CASCADE,
    text         TEXT NOT NULL,
    due_at       TIMESTAMPTZ NOT NULL,
    fired_at     TIMESTAMPTZ,
    closed_at    TIMESTAMPTZ,
    closed_as    TEXT CHECK (closed_as IN ('done', 'cancelled')),
    closed_by    UUID,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (to_user_id IS NULL OR to_team_id IS NULL),
    CHECK ((closed_at IS NULL) = (closed_as IS NULL))
);
CREATE INDEX IF NOT EXISTS reminders_item_open ON reminders (item_id) WHERE closed_at IS NULL;
CREATE INDEX IF NOT EXISTS reminders_due ON reminders (due_at)
    WHERE closed_at IS NULL AND fired_at IS NULL;
CREATE INDEX IF NOT EXISTS reminders_key_created ON reminders (agent_key_id, created_at);
CREATE INDEX IF NOT EXISTS reminders_creator_created ON reminders (created_by, created_at);

ALTER TABLE notifications DROP CONSTRAINT IF EXISTS notifications_kind_check;
ALTER TABLE notifications ADD CONSTRAINT notifications_kind_check CHECK (kind IN
    ('hand_off', 'blocker_cleared', 'cancelled', 'mention', 'p0_bug', 'delivery_failing',
     'agent_key_revoked', 'blocked_again', 'blocker_cancelled', 'claim_dropped',
     'claim_stale', 'key_expiring', 'proposal_decided',
     'notice', 'watch', 'moved_back', 'reminder')) NOT VALID;
ALTER TABLE notification_settings DROP CONSTRAINT IF EXISTS notification_settings_kind_check;
ALTER TABLE notification_settings ADD CONSTRAINT notification_settings_kind_check CHECK (kind IN
    ('hand_off', 'blocker_cleared', 'cancelled', 'mention', 'p0_bug', 'delivery_failing',
     'agent_key_revoked', 'blocked_again', 'blocker_cancelled', 'claim_dropped',
     'claim_stale', 'key_expiring', 'proposal_decided',
     'notice', 'watch', 'moved_back', 'reminder'));
