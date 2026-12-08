# Performance checks

Run `cargo bench --locked --bench storage -- --quick` to time a contact request rejected from an existing saturated limiter bucket and a 50-row SQLite keyset page at ID 50,000 in a table of 100,000 messages. The database is in memory. This isolates query and decoding cost from disk, HTTP, and authentication.

Run `scripts/load-test.sh http://127.0.0.1:3000/readyz` with oha against an isolated instance you started for the test. Capture request rate, p50, p95 and p99 latency, status counts, CPU and memory, storage type, and concurrency. The script checks readiness, including a SQLite query. It does not measure admin hashing, message writes, proxy or TLS overhead unless the test setup explicitly includes them.

On an x86-64 Intel Core i5-1334U with Rust 1.100.1, Criterion quick mode reported 132 ns for a saturated limiter bucket and 41.6 µs for a 50-row cursor page from the middle of the in-memory 100,000-row table. These are microbenchmarks. Concurrent HTTP throughput and disk latency need a separate load run.

The optional harness runs the same load script against the real router on an ephemeral loopback port:

```sh
cargo test --locked --test network readiness_load_baseline -- --ignored --nocapture
```

Using [oha 1.16.0](https://github.com/hatoo/oha/releases/tag/v1.16.0), 16 concurrent clients and a 15-second run, the debug test server returned 12,809 HTTP 200 responses at about 855 requests/second. Latency was 18.0 ms p50, 35.0 ms p95, and 47.0 ms p99. The tool canceled 15 in-flight requests at its time limit. This was a shared workstation run with concurrent builds, two Tokio worker threads, and an in-memory SQLite database. It is a local smoke baseline and does not estimate production capacity.
