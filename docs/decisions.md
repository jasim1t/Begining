# Decisions

## Phase 1 — testable boundaries without a framework

Problem: HTTP handlers currently own business rules and concrete SQLite calls, so storage behavior cannot be substituted or tested independently.

Use HTTP handlers → MessageService → synchronous MessageRepository. Services offload repositories with spawn_blocking. A synchronous trait is object-safe and avoids async-trait, boxed futures, or an executor dependency in the domain. Private-field newtypes ensure only validated contact values enter normal inserts; legacy import deliberately preserves historical data.

Keep one SQLite connection behind a recoverable mutex. A portfolio is a low-write single-process service; SQLite serializes writes anyway. A pool adds connection initialization, contention, resource management and dependencies before there is evidence of a bottleneck. Bounded HTTP concurrency and blocking tasks protect the executor. Revisit with the 100k-row benchmark and production latency. An in-memory repository supports fast service tests; SQLite integration tests remain mandatory.

Use numbered embedded SQL files plus transactional PRAGMA user_version, instead of a migration framework. Schema and version commit together. Version zero adopts the existing table without deleting or importing twice; a future schema version is rejected. The first migration checks expected columns before recording adoption.

Configuration is parsed through one environment lookup and reports errors together. Tests inject values rather than mutate process environment (unsafe in Rust 2024). Real path checks catch a missing public directory or database parent before binding.

## Phase 2 — bounded operations and useful telemetry

Problem: failures cannot be correlated, overload can accumulate work, and liveness cannot distinguish a broken database.

Use validated/propagated request IDs and request spans with matched route patterns; no names, emails, tokens, query strings or message bodies are logged. Non-request spans use `system` or `background`. JSON logs include the current span and parents. Error envelopes gain an additive request_id field; the JS reader displays the reference.

A small in-process Prometheus renderer covers a fixed, bounded set of route/status labels. It includes cumulative latency histogram buckets and storage/rate-limit counters without introducing a metrics runtime. /metrics uses the existing admin authentication. /api/health remains compatible; /healthz is liveness and /readyz executes a storage query.

Global Tower concurrency limiting sheds overload with 503; a Tower HTTP timeout returns correlated JSON 504. Security headers also wrap these early errors. Synchronous SQLite work already dispatched cannot be cancelled, so a timed-out write can still finish; clients must not automatically retry a contact submission. Counters for writes increment inside the blocking task, including late completion. Shutdown stops acceptance, drains requests for a configured deadline, then bounds Tokio runtime shutdown too.

Retention is opt-in (`RETENTION_DAYS=0` by default), runs hourly without catch-up bursts, deletes strictly before the cutoff, and uses the service's injectable clock. A timestamp index makes purging proportional to expired rows. Avoid a persistent job scheduler for one periodic task in a single process.

## Phase 3 — offline token resistance and bounded verification

Problem. A leaked fast token digest is cheap to guess and expensive authentication must have an explicit resource budget.

Store a salted Argon2id PHC value, generate it using OS randomness, and validate supported cost parameters at startup. A single blocking worker bounds hash memory. Per-IP cooldown starts after five failures, escalates up to 15 minutes, and resets on a successful verification or 15 minutes of inactivity. Cooldown applies before hashing even for a correct token. Metrics and inbox share this policy.

Retain the pinned CSP hash. A nonce would add dynamic HTML rewriting and per-response header/body coordination to an otherwise static file service. The existing regression test detects drift. Add permissions and cross-origin response headers. The frontend uses the same origin, so omit CORS. Skip SMTP because durable retries and a second channel for contact PII add operational work without an established notification requirement.

## Phase 4 — regression checks at the boundaries

Problem. Refactors to string parsing, pagination, and socket handling need regression evidence beyond individual examples.

Property tests cover validated values and traverse both repository implementations by cursor. The network integration test binds an ephemeral loopback port. Standalone fuzz targets exercise the contact decoder and the transactional legacy line reader without putting libFuzzer in the server build. Criterion measures a saturated limiter bucket and a cursor page from the middle of 100,000 rows. The load script is reserved for an isolated deployment with the same limits as production.

Version numbers for all application dependencies are recorded in Cargo.lock. The update check is a dry run. Keep CI and release checks separate so a tag can produce a static artifact without publishing to an external registry.

## Phase 5 — repeatable deployment and database recovery

Problem. Deployments need an explicit proxy trust boundary, and copying a live SQLite file would miss committed WAL data.

Use a cargo-chef dependency stage and a small Debian runtime with an unprivileged user. Compose mounts the app root read-only and keeps SQLite on a writable volume. Only Caddy publishes ports. Caddy overwrites client forwarding information before proxying to the private backend network.

Use SQLite's online backup API. Create a private temporary file on the destination filesystem and publish with an atomic, non-overwriting hard link after the snapshot completes. Validate recovery by opening the snapshot taken while a WAL writer is active. A migration marker records legacy import disposition so retention cannot resurrect deleted rows.

Generate OpenAPI from handler annotations and shared request/response types. Tests check route and authentication metadata against the live router. Serve JSON directly without shipping an interactive docs UI or relaxing CSP.
