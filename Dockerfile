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

ARG BUILD_FEATURES=""

# Build release binaries for backend monolith, seeder, background worker, and admin backend
RUN if [ -n "$BUILD_FEATURES" ]; then \
        cargo build --release --bin backend --bin seed --bin worker --bin admin-backend --features "$BUILD_FEATURES"; \
    else \
        cargo build --release --bin backend --bin seed --bin worker --bin admin-backend; \
    fi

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
COPY --from=builder /app/target/release/seed /usr/local/bin/seed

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

# ==============================================================================
# Admin Backend Runtime Stage
# ==============================================================================
FROM debian:bookworm-slim AS admin-backend

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    libssl3 \
    curl \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /app/target/release/admin-backend /usr/local/bin/admin-backend

EXPOSE 8081

HEALTHCHECK --interval=5s --timeout=5s --retries=5 --start-period=5s \
    CMD curl -f http://localhost:8081/healthz || exit 1

CMD ["admin-backend"]

