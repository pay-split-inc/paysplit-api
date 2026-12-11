#!/usr/bin/env bash
# Give the API's two database logins a password on a hosted Postgres. Run it once,
# before the first deploy. Running it again replaces both passwords.
set -euo pipefail

read -rsp 'Public database URL (hidden as you paste): ' owner_url
echo

PGURL=$owner_url
APP_PASSWORD=$(openssl rand -hex 32)
SYSTEM_PASSWORD=$(openssl rand -hex 32)
export PGURL APP_PASSWORD SYSTEM_PASSWORD

# The passwords travel as environment variables, so they never show in a process list.
docker run --rm -i --network "${NETWORK:-bridge}" \
    --env PGURL --env APP_PASSWORD --env SYSTEM_PASSWORD postgres:18-alpine \
    sh -c 'psql -qX -v ON_ERROR_STOP=1 "$PGURL"' <<'SQL'
\getenv app_password APP_PASSWORD
\getenv system_password SYSTEM_PASSWORD
BEGIN;
SELECT format('CREATE ROLE %I', name)
FROM unnest(ARRAY['paysplit_app', 'paysplit_system']) AS name
WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = name) \gexec
ALTER ROLE paysplit_app LOGIN PASSWORD :'app_password';
ALTER ROLE paysplit_system LOGIN PASSWORD :'system_password';
COMMIT;
SQL

cat <<DONE
Done. Keep these in Bitwarden, then add them to the API's settings:

APP_PASSWORD=$APP_PASSWORD
SYSTEM_PASSWORD=$SYSTEM_PASSWORD
DONE
