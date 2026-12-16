#!/usr/bin/env bash
# ==============================================================================
# Setup Git Hooks for FF2K Repository
# ==============================================================================

set -e

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

echo "🔧 Configuring Git to use .githooks directory..."
git -C "$REPO_ROOT" config core.hooksPath .githooks

echo "🔑 Ensuring hook scripts are executable..."
chmod +x "$REPO_ROOT/.githooks/"* "$REPO_ROOT/scripts/ci-local.sh"

echo "✅ Git hooks successfully configured! Active hooks: pre-commit (fmt/clippy/audit/unit), commit-msg (Conventional Commits), pre-push (integration + Playwright E2E)."
