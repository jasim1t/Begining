# Rust portfolio

A portfolio and private contact inbox built with Rust 2024, axum, SQLite, and vanilla HTML/CSS/JavaScript. The server serves the frontend directly from `public/`.

```mermaid
flowchart LR
    Browser --> Proxy["Caddy in production"]
    Proxy --> HTTP["Axum routes and middleware"]
    HTTP --> Service["MessageService"]
    Service --> Repository["MessageRepository"]
    Repository --> SQLite["SQLite WAL"]
    Repository --> Memory["Memory repository in tests"]
    Retention["Periodic retention"] --> Service
```

## Run locally

Install Rust 1.89 or newer. From the project directory, generate a long random admin token or enter one you already have. The hashing command reads the original token from standard input and prints its salted Argon2id hash.

```bash
read -rsp 'Admin token: ' portfolio_admin_token
printf '\n'
ADMIN_TOKEN_HASH="$(printf '%s\n' "$portfolio_admin_token" | cargo run --quiet --locked -- hash-admin-token)"
export ADMIN_TOKEN_HASH
unset portfolio_admin_token
cargo run --locked
```

Visit http://localhost:3000/ and http://localhost:3000/admin.html. Enter the original token in the inbox. The browser sends it in the `x-admin-token` header and stores it in session storage only when you select **Remember for this session**. If you previously used `ADMIN_TOKEN`, generate a hash of that token and switch the server environment to `ADMIN_TOKEN_HASH`. Keep the original token and the hash out of source control.

## Configuration

The binary reads the environment. For shell use, export variables or have your service manager inject them. Compose also accepts a local `.env` file. Put single quotes around an Argon2id PHC value in that file so its dollar signs are literal. See [.env.example](.env.example).

| Variable | Default | Behavior |
| --- | --- | --- |
| `ADMIN_TOKEN_HASH` | Required | Argon2id PHC value from `hash-admin-token` |
| `DATABASE_PATH` | `messages.db` | SQLite file with an existing writable parent directory |
| `PUBLIC_DIR` | `public` | Public frontend assets, resolved from the working directory |
| `BIND_ADDR` | `0.0.0.0:3000` | Socket address, including IPv6 literals such as `[::1]:3000` |
| `TRUSTED_PROXY` | `false` | Trust the first forwarded IP only when enabled |
| `LOG_FORMAT` | `text` | `text` or `json` |
| `RUST_LOG` | `info` | Tracing filter |
| `REQUEST_TIMEOUT_SECS` | `15` | HTTP request deadline, 1–300 seconds |
| `SHUTDOWN_TIMEOUT_SECS` | `30` | Maximum HTTP drain duration, 1–300 seconds |
| `MAX_IN_FLIGHT` | `32` | Global HTTP concurrency limit, 1–1024 |
| `RETENTION_DAYS` | `0` | Hourly deletion of messages older than this threshold, 0–36,500 days. Zero disables deletion. |
| `HEALTHCHECK_URL` | `http://127.0.0.1:3000/readyz` | Standalone container probe URL |
| `SITE_ADDRESS` | `:80` | Compose proxy address. Set to your public DNS hostname for Caddy-managed TLS. |

Enable proxy trust only when every request reaches the app through a proxy that overwrites `X-Forwarded-For`. Keep the application port private. The Compose proxy uses its immediate peer as the source IP. A CDN in front of Caddy requires separate trusted upstream configuration before enabling forwarded client IPs.

## Endpoints and operations

- `GET /healthz` and the original `GET /api/health` report process liveness. `GET /readyz` also queries the messages table.
- `GET /api/docs.json` returns the OpenAPI document. `GET /metrics` exposes Prometheus counters and latency histograms and requires the admin token.
- `POST /api/contact` accepts JSON with `name`, `email`, and `message`. Limits are 16 KiB per request, 100 Unicode scalar values for a trimmed name, 254 for a plausible email, and 2,000 for a trimmed message.
- `GET /api/messages` returns `{items, next_cursor}`. Supply `before_id=next_cursor` for the next page. Page sizes default to 50 and clamp to 1–200. PATCH and DELETE use `/api/messages/{id}`. Inbox routes require the admin token.

Errors include a `request_id` and responses include `x-request-id`. Use the ID to find method, route pattern, status, and latency in request logs. Contact requests allow five attempts per 60-second window per IP. Admin cooldown starts after five failed attempts, then grows on continued failures. Wait for the indicated `Retry-After` after a 429. A 504 can arrive after SQLite work has started, so check the result before retrying a write.

Numbered migrations run inside a transaction on startup. On the first startup that records the legacy import decision, an empty database can import `messages.jsonl` from the working directory. Blank lines are skipped and errors roll back the import. Archive the legacy file after verification. The import marker prevents a subsequent restart from bringing back deleted records.

## Test and deploy

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
node --check public/script.js
```

The suite uses isolated database fixtures and one ephemeral loopback server. CI also runs cargo-deny, cargo-audit, a Docker build, and an 85% minimum for Rust line coverage. The release workflow produces a static x86-64 musl binary artifact. Run targeted mutation checks with `cargo mutants -f src/domain.rs -f src/rate_limit.rs --cargo-test-arg=--lib --cargo-test-arg=--test --cargo-test-arg=properties`. With nightly and cargo-fuzz installed, run `cargo +nightly fuzz run contact_json -- -max_total_time=30` and the equivalent command for `legacy_import`.

With `ADMIN_TOKEN_HASH` exported and Docker Compose installed, run `docker compose up --build -d`. For production, also set `SITE_ADDRESS` to a DNS name pointing at the proxy. Caddy publishes HTTP and HTTPS, and the application uses a private network, an unprivileged user, a read-only root, and a writable database volume. Check service status with `docker compose ps` and readiness with `curl --fail http://localhost/readyz` for local Compose.

## Backup and restore

```sh
DATABASE_PATH=messages.db cargo run --quiet --locked -- backup messages-backup.db
```

The command uses SQLite's online backup API and refuses to replace an existing destination. It needs a writable destination directory on a filesystem that supports hard links. Protect backups like the original database. Under Compose, a command such as `docker compose exec app hello_rust backup /data/messages-backup.db` creates a snapshot on the data volume for export to private storage.

To restore, stop the service and retain the original database and its matching WAL/SHM files together. Copy the snapshot into a new directory and start with `DATABASE_PATH` pointing to that copy. This keeps the snapshot and the previous database available for recovery and prevents stale sidecars from being reused. Check `/readyz` and confirm that the inbox contains the expected records before resuming traffic.

## Rust concepts and next steps

| Phase | Rust concepts |
| --- | --- |
| Architecture | Private-field newtypes, `TryFrom`, trait objects, ownership across blocking tasks, transactional migrations |
| Operations | Shared state, task-local request context, Tower middleware, async shutdown and injectable clocks |
| Security | Salted Argon2id, constant-time verification, semaphore permits owned by blocking work, per-IP state |
| Quality | Property tests, isolated socket tests, fuzz harnesses and statistical benchmarks |
| Delivery | Embedded SQL, schema derives, RAII database handles, and feature flags |

Next, collect a latency and resource baseline through the production proxy and rehearse a restore from off-host storage. Revisit a connection pool or shared rate limits after traffic warrants them. See [decisions](docs/decisions.md), [threat model](docs/threat-model.md), and [performance](docs/performance.md).
