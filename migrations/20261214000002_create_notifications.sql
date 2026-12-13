-- In-app alerts about the user's money, each also emailed once.
CREATE TABLE notifications (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id    uuid NOT NULL REFERENCES users (id),
    kind       text NOT NULL CHECK (kind IN (
        'salary_received', 'salary_split', 'split_run', 'transfer_sent', 'transfer_failed')),
    title      text NOT NULL CHECK (length(title) BETWEEN 1 AND 200),
    -- In the app. May name a wallet or beneficiary.
    body       text NOT NULL CHECK (length(body) BETWEEN 1 AND 1000),
    -- In the email: our words and amounts only, never anything a user typed.
    email_body text NOT NULL CHECK (length(email_body) BETWEEN 1 AND 1000),
    -- Where in the app to see more.
    link       text NOT NULL CHECK (link ~ '^/[a-z0-9/-]*$'),
    read_at    timestamptz,
    emailed_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX notifications_by_user ON notifications (user_id, created_at DESC);

ALTER TABLE notifications ENABLE ROW LEVEL SECURITY;

-- Users read theirs and mark them read. Only the system writes and emails them.
GRANT SELECT, UPDATE (read_at) ON notifications TO paysplit_app;
GRANT SELECT, INSERT, UPDATE (emailed_at) ON notifications TO paysplit_system;

CREATE POLICY own_rows ON notifications TO paysplit_app
    USING (user_id = (SELECT current_app_user()));
CREATE POLICY everyone ON notifications TO paysplit_system USING (true);
