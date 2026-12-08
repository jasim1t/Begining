# Threat model

Assets include contact names, emails, messages, the live SQLite database and backups, the admin credential, and service availability. The public internet crosses the TLS proxy boundary. The proxy reaches the Rust service on a private network, and the service owns the database. Browsers are untrusted, including requests carrying a validly formatted header.

| Threat | Control and residual risk |
| --- | --- |
| Spam and overload | Body and field limits, per-IP sliding windows, global concurrency bounds and timeouts. Distributed activity can still exhaust capacity. |
| Admin guessing | Salted Argon2id with library verification, one hash worker, and exponential per-IP cooldown. A leaked bearer token still grants admin access. Rotate it and keep it out of logs and source. |
| XSS | DOM text rendering, same-origin policy with a pinned script hash, and restrictive framing and resource policies. Review additions under PUBLIC_DIR as executable same-origin content. |
| SQL injection | Parameterized SQL and typed input. Embedded migration SQL is trusted source. |
| Proxy spoofing | Trust forwarded addresses only on a private listener reached through a proxy that overwrites X-Forwarded-For. |
| PII retention | Opt-in timed deletion, restricted database permissions and separate backup retention. Logical deletion does not erase old snapshots or immediately overwrite physical storage. Archive legacy data securely after import. |

Metrics require the admin credential. Scope access to operators. The single process keeps counters and limits in memory, and restarts reset them.
