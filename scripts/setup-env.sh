#!/usr/bin/env bash
# ==============================================================================
# FF2K Local Environment Setup Script
# Installs required CLI tools for local development and pre-commit hooks.
# ==============================================================================

set -e

# Terminal colors
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BOLD='\033[1m'
NC='\033[0m' # No Color

echo -e "${BOLD}Checking for cargo...${NC}"
if ! command -v cargo &> /dev/null; then
    echo -e "${RED}cargo could not be found. Please install Rust first: https://rustup.rs/${NC}"
    exit 1
fi

echo -e "${BOLD}Checking for cargo-binstall...${NC}"
if ! cargo binstall -V &> /dev/null; then
    echo -e "${YELLOW}cargo-binstall not found. Installing cargo-binstall to speed up tool installation...${NC}"
    cargo install cargo-binstall
else
    echo -e "${GREEN}cargo-binstall is already installed.${NC}"
fi

echo -e "${BOLD}Installing required CLI tools (sqlx-cli, cargo-audit, cargo-deny)...${NC}"
cargo binstall -y sqlx-cli cargo-audit cargo-deny

echo -e "${GREEN}✅ All required development tools have been installed successfully!${NC}"
