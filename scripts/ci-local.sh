#!/usr/bin/env bash
# ==============================================================================
# Local CI Mirror Script (mirrors .github/workflows/ci.yml)
# ==============================================================================
# Runs the exact checks enforced by GitHub Actions locally, including:
#   1. Security & License Audit (cargo audit, cargo deny)
#   2. Lint & Format (cargo fmt, cargo clippy --locked, sqlx prepare)
#   3. Fast Unit Tests (lib + bins)
#   4. Live Rust Integration Tests (crates/*/tests/* against Postgres/Redis/MinIO)
#   5. Fresh Local Binary Playwright E2E (rebuilds debug binaries, seeds DB,
#      starts an isolated backend on port 3099 so it never collides with Docker
#      port 3000 or tests stale Docker images!)
#
# Usage:
#   ./scripts/ci-local.sh                  # Full CI mirror (Chromium E2E)
#   ./scripts/ci-local.sh --all-browsers   # Full CI mirror (Chromium + Firefox + WebKit)
#   ./scripts/ci-local.sh --push-mode      # Integration + fresh-binary E2E (used by pre-push)
#   ./scripts/ci-local.sh --skip-audit     # Skip cargo audit / deny advisories (offline)
#   ./scripts/ci-local.sh --skip-e2e       # Skip Playwright E2E
# ==============================================================================

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
BOLD='\033[1m'
NC='\033[0m'

PUSH_MODE=0
ALL_BROWSERS="${FULL_E2E:-0}"
SKIP_AUDIT="${SKIP_AUDIT:-0}"
SKIP_E2E=0
E2E_PORT="${FF2K_E2E_PORT:-3099}"

for arg in "$@"; do
    case "$arg" in
        --push-mode)    PUSH_MODE=1 ;;
        --all-browsers) ALL_BROWSERS=1 ;;
        --skip-audit)   SKIP_AUDIT=1 ;;
        --skip-e2e)     SKIP_E2E=1 ;;
        -h|--help)
            sed -n '2,22p' "$0"
            exit 0
            ;;
        *)
            echo -e "${RED}Unknown option: $arg${NC}"
            exit 2
            ;;
    esac
done

# Load local .env if present (without overriding explicit env vars)
if [ -f "$REPO_ROOT/.env" ]; then
    set -a
    # shellcheck disable=SC1091
    source "$REPO_ROOT/.env"
    set +a
fi

export DATABASE_URL="${DATABASE_URL:-postgres://postgres:postgrespassword@localhost:5432/ff2k_dev}"
export REDIS_URL="${REDIS_URL:-redis://127.0.0.1:6379}"
export S3_ENDPOINT="${S3_ENDPOINT:-http://127.0.0.1:9000}"
export S3_EXTERNAL_ENDPOINT="${S3_EXTERNAL_ENDPOINT:-http://127.0.0.1:9000}"
export AWS_ACCESS_KEY_ID="${AWS_ACCESS_KEY_ID:-minioadmin}"
export AWS_SECRET_ACCESS_KEY="${AWS_SECRET_ACCESS_KEY:-minioadmin}"

BACKEND_PID=""
WORKER_PID=""
BACKEND_LOG="/tmp/ff2k-ci-local-backend.log"
WORKER_LOG="/tmp/ff2k-ci-local-worker.log"

cleanup() {
    local exit_code=$?
    if [ -n "$BACKEND_PID" ] && kill -0 "$BACKEND_PID" 2>/dev/null; then
        kill "$BACKEND_PID" 2>/dev/null || true
        wait "$BACKEND_PID" 2>/dev/null || true
    fi
    if [ -n "$WORKER_PID" ] && kill -0 "$WORKER_PID" 2>/dev/null; then
        kill "$WORKER_PID" 2>/dev/null || true
        wait "$WORKER_PID" 2>/dev/null || true
    fi
    if [ "$exit_code" -ne 0 ] && [ -f "$BACKEND_LOG" ]; then
        echo -e "\n${YELLOW}=== Recent Local CI Backend Log ($BACKEND_LOG) ===${NC}"
        tail -n 40 "$BACKEND_LOG" || true
    fi
    exit "$exit_code"
}
trap cleanup EXIT

check_tcp() {
    local host="$1"
    local port="$2"
    local label="$3"
    if ! (echo >/dev/tcp/"$host"/"$port") 2>/dev/null; then
        echo -e "${RED}${BOLD}❌ Required local service '${label}' is not reachable at ${host}:${port}.${NC}"
        echo -e "${YELLOW}Start local dependencies with:${NC}"
        echo -e "  ${BOLD}docker compose up -d postgres redis minio${NC}"
        exit 1
    fi
}

if [ "$PUSH_MODE" -eq 0 ]; then
    echo -e "${BLUE}${BOLD}[1/5] Lint & Format Checks...${NC}"
    cargo fmt --all -- --check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    if find . -name "sqlx-data.json" | grep -q .; then
        cargo sqlx prepare --check --workspace
    fi

    if [ "$SKIP_AUDIT" = "1" ]; then
        echo -e "${YELLOW}[2/5] Skipping Security Audit (SKIP_AUDIT=1)...${NC}"
    else
        echo -e "${BLUE}${BOLD}[2/5] Security & License Audit...${NC}"
        cargo audit
        cargo deny check advisories
        cargo deny check bans licenses sources
    fi

    echo -e "${BLUE}${BOLD}[3/5] Fast Unit Tests...${NC}"
    cargo test --locked --workspace --lib --bins
else
    echo -e "${BLUE}${BOLD}[push-mode] Running integration & fresh-binary E2E checks...${NC}"
fi

echo -e "${BLUE}${BOLD}[4/5] Checking Local Services & Running Rust Integration Tests...${NC}"
check_tcp 127.0.0.1 "${POSTGRES_PORT:-5432}" "PostgreSQL"
check_tcp 127.0.0.1 "${REDIS_PORT:-6379}" "Redis"
check_tcp 127.0.0.1 9000 "MinIO"

# Flush local Redis cache so cached sitemaps/sessions never cause cross-test flake
if command -v redis-cli >/dev/null 2>&1; then
    redis-cli -p "${REDIS_PORT:-6379}" FLUSHDB >/dev/null 2>&1 || true
elif command -v docker >/dev/null 2>&1; then
    docker compose exec -T redis redis-cli FLUSHDB >/dev/null 2>&1 || true
fi

if command -v cargo-nextest >/dev/null 2>&1; then
    cargo nextest run --locked --workspace -E 'kind(test)'
else
    cargo test --locked --workspace --tests -- --test-threads=1
fi

if [ "$SKIP_E2E" -eq 1 ]; then
    echo -e "${YELLOW}[5/5] Skipping Playwright E2E (--skip-e2e).${NC}"
    echo -e "${GREEN}${BOLD}✅ Local CI checks passed!${NC}"
    exit 0
fi

echo -e "${BLUE}${BOLD}[5/5] Building Fresh Binaries, Seeding & Running Full Playwright E2E (port ${E2E_PORT})...${NC}"
cargo build --locked --workspace --bins

./target/debug/seed

SERVER_PORT="$E2E_PORT" BASE_URL="http://127.0.0.1:${E2E_PORT}" \
    ./target/debug/backend >"$BACKEND_LOG" 2>&1 &
BACKEND_PID=$!

./target/debug/worker >"$WORKER_LOG" 2>&1 &
WORKER_PID=$!

BACKEND_READY=0
for _ in $(seq 1 30); do
    if curl -fs -o /dev/null "http://127.0.0.1:${E2E_PORT}/"; then
        BACKEND_READY=1
        break
    fi
    sleep 1
done

if [ "$BACKEND_READY" -ne 1 ]; then
    echo -e "${RED}${BOLD}❌ Temporary local backend failed to start on port ${E2E_PORT}.${NC}"
    exit 1
fi

if [ "$ALL_BROWSERS" = "1" ]; then
    echo -e "${BOLD}Running Playwright across ALL browsers (chromium, firefox, webkit)...${NC}"
    PLAYWRIGHT_BASE_URL="http://127.0.0.1:${E2E_PORT}" npx playwright test --reporter=list
else
    echo -e "${BOLD}Running Playwright across Chromium (use --all-browsers or FULL_E2E=1 for Firefox + WebKit)...${NC}"
    PLAYWRIGHT_BASE_URL="http://127.0.0.1:${E2E_PORT}" npx playwright test --project=chromium --reporter=list
fi

echo -e "\n${GREEN}${BOLD}✅ All Local CI checks passed! Safe to push to GitHub.${NC}"
