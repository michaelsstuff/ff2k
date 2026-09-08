# ==============================================================================
# Builder Stage
# ==============================================================================
FROM rust:1-slim-bookworm AS builder

WORKDIR /app

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    libssl-dev \
    ca-certificates \
    curl \
    && rm -rf /var/lib/apt/lists/*

# Copy workspace manifests, sources, and migrations
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY migrations ./migrations

# Build release binaries for backend monolith and background worker
RUN cargo build --release --bin backend --bin worker

# ==============================================================================
# Backend Runtime Stage
# ==============================================================================
FROM debian:bookworm-slim AS backend

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    libssl3 \
    curl \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /app/target/release/backend /usr/local/bin/backend

EXPOSE 3000

HEALTHCHECK --interval=5s --timeout=5s --retries=5 --start-period=5s \
    CMD curl -f http://localhost:3000/api/v1/health || exit 1

CMD ["backend"]

# ==============================================================================
# Worker Runtime Stage
# ==============================================================================
FROM debian:bookworm-slim AS worker

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    libssl3 \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /app/target/release/worker /usr/local/bin/worker

CMD ["worker"]

