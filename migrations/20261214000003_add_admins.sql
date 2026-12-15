-- Administrators are users with `role = 'admin'` (the column has existed since the first
-- auth migration). Nobody can become one through the API: the app's login can't change
-- the column, and no endpoint does.

-- What administrators do is recorded with everything else, with the admin as the actor.
ALTER TABLE auth_events DROP CONSTRAINT auth_events_event_type_check;
ALTER TABLE auth_events ADD CONSTRAINT auth_events_event_type_check CHECK (event_type IN (
    'registration_started', 'verification_sent', 'email_verified',
    'login_success', 'login_failure', 'lockout',
    'session_created', 'session_revoked', 'logout', 'logout_all',
    'refresh_reuse_detected',
    'password_changed', 'password_reset_requested', 'password_reset_completed',
    'user_status_changed',
    'admin_viewed_user', 'admin_test_payment'));
