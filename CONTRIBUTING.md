# Contributing to FF2K

Thank you for your interest in contributing to FF2K! This guide covers local environment setup, our branching strategy, commit standards, testing, and our automated versioning workflows.

---

## 1. Branching Strategy (Git Flow)

We use a modified Git Flow tailored for alpha/pre-production and automated SemVer:

```text
  feature/my-feature   fix/worker-bug
         │                   │
         └─────────┬─────────┘ (PR with Conventional Commits)
                   ▼
  ═════════════ develop ══════════════ (Alpha releases: v0.1.0-alpha.1, v0.1.0-alpha.2)
                   │
                   ▼ (Release PR / Merge to main)
  ══════════════ main ════════════════ (Production releases: v0.1.0, v0.2.0, v1.0.0)
```

- **`main`**: Clean, production-ready branch. Releases trigger full SemVer bumps, `CHANGELOG.md` generation, GitHub Releases, and production deployment.
- **`develop`**: The primary integration branch for active alpha development. **All Pull Requests should target `develop`**.
- **`feature/*` / `fix/*`**: Short-lived topic branches branched off `develop`.

---

## 2. Local Environment Setup

### 2.1 Prerequisites
- **Rust Toolchain**: Stable (1.80+ recommended) — [Install Rust](https://rustup.rs/)
- **Docker & Docker Compose**: For PostgreSQL 16, Redis, and MinIO storage.
- **Git**: Configured with your GPG signing key (optional, but recommended).

### 2.2 Quick Start

1. **Clone the repository and checkout `develop`:**
   ```bash
   git clone git@github.com:michaelsstuff/ff2k.git
   cd ff2k
   git checkout develop
   ```

2. **Activate Git Hooks (Commitlint Enforcement):**
   ```bash
   ./scripts/setup-hooks.sh
   ```
   *This links `.githooks/commit-msg` to ensure all local commits follow Conventional Commits.*

3. **Copy environment configuration:**
   ```bash
   cp .env.example .env
   ```

4. **Start infrastructure services (PostgreSQL, Redis, MinIO):**
   ```bash
   docker-compose up -d
   ```

5. **Run database migrations and seed default data:**
   ```bash
   cargo run --bin seed
   ```

6. **Start the Axum Web Server / REST API:**
   ```bash
   cargo run --bin backend
   # Server listens on http://localhost:3000
   # Swagger UI available at http://localhost:3000/docs
   ```

7. **Start the Background Worker Daemon (in a separate terminal):**
   ```bash
   cargo run --bin worker
   ```

---

## 3. Commit Message Standards (Conventional Commits 1.0.0)

We strictly enforce **Conventional Commits 1.0.0** across all commits and Pull Requests.

### Format:
```text
<type>(<optional-scope>)<!>: <description>

[optional body]

[optional footer(s)]
```

### Allowed Types & SemVer Impact:
| Type | Purpose | SemVer Bump (Production) | Example |
| :--- | :--- | :--- | :--- |
| `feat` | New user-facing feature | **MINOR** (`0.1.0` $\to$ `0.2.0`) | `feat(api): add chapter bookmark endpoint` |
| `fix` | Bug fix | **PATCH** (`0.1.0` $\to$ `0.1.1`) | `fix(worker): handle corrupt epub images` |
| `perf` | Performance improvement | **PATCH** (`0.1.0` $\to$ `0.1.1`) | `perf(db): add index on work_slug` |
| `revert` | Revert previous commit | **PATCH** (`0.1.0` $\to$ `0.1.1`) | `revert: revert PR #42` |
| `refactor` | Code restructuring without feature/fix | None / Patch | `refactor(shared): simplify crypto hashing` |
| `docs` | Documentation changes | None | `docs: add contributing guide` |
| `test` | Adding/updating test suites | None | `test(backend): add auth route tests` |
| `style` | Formatting & whitespace | None | `style: run rustfmt on crates` |
| `build` | Cargo dependencies or build scripts | None / Patch | `build(deps): bump tokio from 1.39 to 1.40` |
| `ci` | CI workflows & release scripts | None | `ci: update release workflow` |
| `chore` | Maintenance and housekeeping | None | `chore: update .gitignore rules` |

### Recommended Scopes:
- `backend`, `worker`, `shared`, `api`, `auth`, `db`, `s3`, `search`, `deps`, `infra`, `release`

### Breaking Changes:
- Append `!` before the colon:
  ```text
  feat(api)!: replace v1 session token structure with PASETO
  ```
- Or include `BREAKING CHANGE: <explanation>` in the commit footer:
  ```text
  feat(auth): migrate user token schema

  BREAKING CHANGE: /api/v1/auth/login now returns PASETO v4 tokens.
  ```
- Breaking changes trigger a **MAJOR** SemVer bump (`0.1.0` $\to$ `1.0.0`).

---

## 4. Testing & Code Quality

Before opening a Pull Request, please ensure all tests pass:

```bash
# Run all workspace unit and integration tests
cargo test --workspace

# Run linter and formatting checks
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
```

---

## 5. Automated Versioning & Releases

- **Alpha Pre-Releases (`develop`)**: Every push or merge to `develop` automatically increments the pre-release version (e.g. `0.1.0-alpha.1` $\to$ `0.1.0-alpha.2`) and tags the commit.
- **Production Releases (`main`)**: Merging `develop` into `main` automatically calculates the next production SemVer version, generates `CHANGELOG.md` via `git-cliff`, tags the release (`vX.Y.Z`), and creates a GitHub Release.
- **Local Version Preview:**
  ```bash
  ./scripts/bump-version.sh --preview
  ```
