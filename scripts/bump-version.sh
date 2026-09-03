#!/usr/bin/env bash
# ==============================================================================
# FF2K Automated SemVer Bumping Script
# ==============================================================================
# Usage:
#   ./scripts/bump-version.sh --preview          # Show current & next calculated version
#   ./scripts/bump-version.sh --dev              # Bump pre-release alpha version (e.g. 0.1.0-alpha.1 -> 0.1.0-alpha.2)
#   ./scripts/bump-version.sh --prod             # Bump production SemVer version based on Conventional Commits
#   ./scripts/bump-version.sh --set 0.2.0        # Explicitly set version
# ==============================================================================

set -e

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO_TOML="$REPO_ROOT/Cargo.toml"

# Extract current workspace version from Cargo.toml
get_current_version() {
    grep -E '^[[:space:]]*version[[:space:]]*=' "$CARGO_TOML" | head -n 1 | sed -E 's/.*version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/'
}

# Update version in root Cargo.toml and synchronize Cargo.lock
set_cargo_version() {
    local new_ver="$1"
    echo "Updating Cargo.toml version to $new_ver..." >&2
    
    if command -v python3 >/dev/null 2>&1; then
        python3 -c "import re, sys; p=sys.argv[1]; v=sys.argv[2]; c=open(p).read(); c=re.sub(r'(?m)^(\s*version\s*=\s*\")[^\"]+(\")', r'\g<1>' + v + r'\2', c, count=1); open(p, 'w').write(c)" "$CARGO_TOML" "$new_ver"
    elif command -v perl >/dev/null 2>&1; then
        perl -i -pe 'BEGIN{$done=0} if(!$done && s/^(\s*version\s*=\s*")[^"]+(")/${1}'"$new_ver"'${2}/){$done=1}' "$CARGO_TOML"
    else
        sed -i -E "1,/^[[:space:]]*version[[:space:]]*=/ s/^([[:space:]]*version[[:space:]]*=[[:space:]]*\")[^\"]+(\")/\1$new_ver\2/" "$CARGO_TOML"
    fi
    
    # Sync Cargo.lock
    (cd "$REPO_ROOT" && cargo check --quiet 2>/dev/null || true)
}

# Parse SemVer into components
# e.g., 0.1.0-alpha.2 -> MAJOR=0, MINOR=1, PATCH=0, PRERELEASE_TYPE=alpha, PRERELEASE_NUM=2
CURRENT_VERSION=$(get_current_version)

if [[ "$CURRENT_VERSION" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)(-([a-zA-Z]+)\.([0-9]+))?$ ]]; then
    MAJOR="${BASH_REMATCH[1]}"
    MINOR="${BASH_REMATCH[2]}"
    PATCH="${BASH_REMATCH[3]}"
    PRERELEASE_TYPE="${BASH_REMATCH[5]}"
    PRERELEASE_NUM="${BASH_REMATCH[6]}"
else
    echo "Error: Unable to parse current version '$CURRENT_VERSION' as SemVer." >&2
    exit 1
fi

# Find last production tag (vX.Y.Z without pre-release)
get_last_prod_tag() {
    git -C "$REPO_ROOT" tag -l --sort=-v:refname "v[0-9]*.[0-9]*.[0-9]*" | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | head -n 1 || true
}

# Determine bump type (major, minor, patch) from commits since last prod tag
calculate_bump_type() {
    local last_tag
    last_tag=$(get_last_prod_tag)
    local rev_range
    if [ -n "$last_tag" ]; then
        rev_range="$last_tag..HEAD"
    else
        rev_range="HEAD"
    fi

    local commits
    commits=$(git -C "$REPO_ROOT" log "$rev_range" --format="%s%n%b" 2>/dev/null || true)

    if echo "$commits" | grep -qE "(^feat(\([a-zA-Z0-9_-]+\))?!:|^fix(\([a-zA-Z0-9_-]+\))?!:|^[a-zA-Z0-9_-]+(\([a-zA-Z0-9_-]+\))?!:|BREAKING[ -]CHANGE:)"; then
        echo "major"
    elif echo "$commits" | grep -qE "^feat(\([a-zA-Z0-9_-]+\))?:"; then
        echo "minor"
    else
        echo "patch"
    fi
}

calculate_next_prod_version() {
    local bump
    bump=$(calculate_bump_type)
    
    # If currently on a pre-release like 0.1.0-alpha.1, the base target is 0.1.0
    if [ -n "$PRERELEASE_TYPE" ]; then
        echo "$MAJOR.$MINOR.$PATCH"
        return
    fi

    local n_major=$MAJOR
    local n_minor=$MINOR
    local n_patch=$PATCH

    case "$bump" in
        major)
            n_major=$((MAJOR + 1))
            n_minor=0
            n_patch=0
            ;;
        minor)
            n_minor=$((MINOR + 1))
            n_patch=0
            ;;
        patch)
            n_patch=$((PATCH + 1))
            ;;
    esac

    echo "$n_major.$n_minor.$n_patch"
}

calculate_next_dev_version() {
    if [ -n "$PRERELEASE_TYPE" ]; then
        local next_num=$((PRERELEASE_NUM + 1))
        echo "$MAJOR.$MINOR.$PATCH-$PRERELEASE_TYPE.$next_num"
    else
        # If currently on a released version e.g. 0.1.0, start next alpha
        local bump
        bump=$(calculate_bump_type)
        local n_major=$MAJOR
        local n_minor=$MINOR
        local n_patch=$PATCH

        case "$bump" in
            major)
                n_major=$((MAJOR + 1))
                n_minor=0
                n_patch=0
                ;;
            minor)
                n_minor=$((MINOR + 1))
                n_patch=0
                ;;
            patch)
                n_patch=$((PATCH + 1))
                ;;
        esac
        echo "$n_major.$n_minor.$n_patch-alpha.1"
    fi
}

MODE="${1:---preview}"

case "$MODE" in
    --preview)
        echo "Current Version : $CURRENT_VERSION"
        echo "Detected Bump   : $(calculate_bump_type)"
        echo "Next Dev Target : $(calculate_next_dev_version)"
        echo "Next Prod Target: $(calculate_next_prod_version)"
        ;;
    --dev)
        NEXT_DEV=$(calculate_next_dev_version)
        set_cargo_version "$NEXT_DEV"
        if [ -n "$GITHUB_OUTPUT" ]; then
            echo "version=$NEXT_DEV" >> "$GITHUB_OUTPUT"
        fi
        echo "$NEXT_DEV"
        ;;
    --prod)
        NEXT_PROD=$(calculate_next_prod_version)
        set_cargo_version "$NEXT_PROD"
        if [ -n "$GITHUB_OUTPUT" ]; then
            echo "version=$NEXT_PROD" >> "$GITHUB_OUTPUT"
        fi
        echo "$NEXT_PROD"
        ;;
    --set)
        TARGET="$2"
        if [ -z "$TARGET" ]; then
            echo "Error: --set requires a version argument (e.g. ./scripts/bump-version.sh --set 0.1.0)" >&2
            exit 1
        fi
        set_cargo_version "$TARGET"
        echo "$TARGET"
        ;;
    *)
        echo "Unknown option: $MODE" >&2
        echo "Usage: $0 [--preview | --dev | --prod | --set <version>]" >&2
        exit 1
        ;;
esac
