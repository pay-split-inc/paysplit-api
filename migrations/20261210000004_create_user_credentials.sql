-- Passwords live apart from users, so reading a user never reads their password.
CREATE TABLE user_credentials (
    user_id       uuid PRIMARY KEY REFERENCES users (id),
    -- Argon2id only: a plain password can't be saved by mistake.
    password_hash text NOT NULL CHECK (password_hash LIKE '$argon2id$%'),
    changed_at    timestamptz NOT NULL DEFAULT now()
);

INSERT INTO user_credentials (user_id, password_hash)
SELECT id, password_hash FROM users;

ALTER TABLE users DROP COLUMN password_hash;
