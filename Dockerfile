FROM rust:1.89-bookworm AS chef
WORKDIR /app
RUN cargo install --locked cargo-chef --version 0.1.73

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
COPY benches ./benches
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
COPY benches ./benches
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --no-create-home appuser \
    && install -d -o appuser -g appuser /data
WORKDIR /app
COPY --from=builder /app/target/release/hello_rust /usr/local/bin/hello_rust
COPY public ./public
ENV DATABASE_PATH=/data/messages.db BIND_ADDR=0.0.0.0:3000
EXPOSE 3000
VOLUME ["/data"]
USER appuser
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl --fail --silent --show-error "${HEALTHCHECK_URL:-http://127.0.0.1:3000/readyz}" || exit 1
CMD ["hello_rust"]
