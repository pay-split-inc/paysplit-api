push message:
    git add .
    git commit -m "{{message}}" -m "Co-authored-by:Ositadinma Divine <akindivine587@gmail.com>"
    git push origin staging

# Start Postgres and Redis, then run the API and restart it on every save.
dev:
    docker compose up -d --wait
    docker compose exec -T db psql -qU paysplit -d paysplit < docker/local_logins.sql
    bacon server

# Run every test.
test:
    docker compose up -d --wait
    cargo test --workspace

# Format check and lints.
check:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets

sqlx-prepare:
    cargo sqlx prepare --workspace --check