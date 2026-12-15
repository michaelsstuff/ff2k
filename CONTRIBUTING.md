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
   *This links the `.githooks` directory to ensure local commits follow Conventional Commits and pass all checks.*

3. **Install Required CLI Tools:**
   ```bash
   ./scripts/setup-env.sh
   ```
   *This installs cargo-binstall, sqlx-cli, cargo-audit, and cargo-deny which are required by the pre-commit hooks.*

4. **Copy environment configuration:**
   ```bash
   cp .env.example .env
   ```

5. **Start all services with a single command (Full Stack in Docker):**
   ```bash
   docker compose up --build
   ```
   *This starts PostgreSQL, Redis, MinIO, the Axum Backend monolith (with auto-migrations on port 3000), the isolated Admin & Moderation service (on port 8081), and the Background Worker daemon.*

   *Alternatively, if developing locally with Cargo:*
   ```bash
   # 1. Start infrastructure services only
   docker compose up -d postgres redis minio

   # 2. (Optional) Run test seed data
   cargo run --bin seed

   # 3. Start Backend server (:3000)
   cargo run --bin backend

   # 4. Start Worker daemon (in a separate terminal)
   cargo run --bin worker

   # 5. Start Admin & Moderation backend (:8081, in a separate terminal)
   cargo run --bin admin-backend
   ```

### 2.3 Test Accounts & Seed Credentials

When developing or testing locally, you can populate or reset the database with comprehensive mock data (including realistic community users, multi-chapter works across fandoms, tags, reading history, and bookmarks):

```bash
cargo run --bin seed
```

> **Note**: All seeded test accounts share the universal local development password: **`Password123!`**. This data is strictly for local development and testing.

#### Quick-Access QA Accounts:
| Username | Role | Email | 18+ Age Verified | Purpose & Capabilities |
| :--- | :--- | :--- | :--- | :--- |
| **`admin1`** | **Admin** | `admin1@example.com` | **Yes (18+)** | System administration, Admin Center (`:8081`), Author Studio. |
| **`mod1`** | **Moderator** | `mod1@example.com` | **Yes (18+)** | Content moderation, Admin Center user management & audit logs (`:8081`), Author Studio. |
| **`author1`** | **Author** | `author1@example.com` | **Yes (18+)** | Author Studio (`/author/dashboard`), multi-chapter publishing, drafts. |
| **`reader1`** | **Reader** | `reader1@example.com` | **Yes (18+)** | Adult reader (full access to Mature & Explicit content), reading shelf, favorites. |
| **`reader2`** | **Reader** | `reader2@example.com` | **No (<18)** | Teen reader (General/Teen works only; 18+ adult content locked by age gate). |

#### Community Dataset Accounts:
The seed dataset also includes realistic internet accounts:
- **Staff**: `cyber_warden` (Admin), `starlight_mod` (Moderator), `astral_watcher` (Moderator)
- **Authors**: `cosmic_scribe`, `velvet_chronicles`, `shadow_weaver`, `pixel_quill`, `quantum_spark`, `midnight_ink`
- **Readers**: `nebula_drifter`, `caffeine_and_fics`, `paper_lanterns`, `crypto_reader`, `velvet_skies`, `silent_archivist` (18+ verified) alongside `aurora_voyager`, `retro_glitch`, `lunar_echo`, `solar_flare99` (under-18 accounts).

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
- `backend`, `admin`, `moderation`, `worker`, `shared`, `api`, `auth`, `services`, `export`, `tags`, `progress`, `db`, `s3`, `search`, `deps`, `infra`, `release`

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

## 4. Architectural Conventions: Controller-Service Decoupling

When contributing features or fixes to `crates/backend`, adhere to our decoupled architecture:

### 4.1 Thin Controllers
- **SSR Web Handlers (`routes/web/`)** and **REST API Handlers (`routes/api/v1/`)** are strictly transport adapters.
- Controllers are responsible for:
  - Extracting session or bearer tokens (`SessionAuth`, `ApiAuth`, `AgeGateContext`).
  - Parsing path parameters, query strings, and form/JSON payloads.
  - Calling domain services.
  - Rendering Askama HTML templates (Web) or returning JSON responses (API).
- **Controllers must never execute raw SQL queries (`sqlx::query!`, `sqlx::query_as!`) or manipulate Redis/S3 directly.**

### 4.2 Reusable Domain Services
- All database queries, Redis caching/buffering, S3 interactions, validation, and business rules belong in the domain service layer:
  - **`crates/shared/src/services/` (Shared across backend, admin-backend & worker)**:
    - `export_service`: EPUB & PDF download checks, daily quotas, S3 presigned URL generation, and worker job dispatching.
    - `moderation_service`: Immutable audit logs, user role updates, `ban` / `ban_and_nuke` / `unban` lifecycles, JIT staff provisioning, and reporter trust/abuse scoring.
  - **`crates/backend/src/services/` (Backend domain orchestration)**:
    - `auth_service`: User registration, credential checks, peppered ban lists.
    - `engagement_service`: Ephemeral engagement tokens unifying likes and views.
    - `hibp_service`: HaveIBeenPwned k-anonymity password breach verification.
    - `likes_service`: Story likes (both authenticated users and guest reading-proof tokens).
    - `reading_progress_service`: Reading progress tracking, chapter completion, reading list management.
    - `report_service`: Content/user complaint validation, Turnstile verification, plagiarism source resolution, and helpdesk job dispatch.
    - `sitemap_service`: Dynamic XML sitemap index and sub-sitemap generation with Redis caching.
    - `tag_service`: Global tags, fandom taxonomies, canonical alias resolution.
    - `token_service`: Personal Access Token (PAT) generation, hashing, and revocation.
    - `user_service`: User profile updates, role elevation, author statistics.
    - `views_service`: Privacy-preserving, Redis-buffered story view tracking.
    - `well_known_service`: RFC `security.txt`, PGP key, OIDC/JWKS, WebFinger, and mobile app links.
    - `work_service`: Work search/filtering, chapter CRUD, publishing lifecycle.
- Return `Result<T, AppError>` from service methods so errors propagate cleanly to Axum handlers.

---

## 5. Testing & Code Quality

Before opening a Pull Request, please ensure all tests pass:

```bash
# Run all workspace unit and integration tests
cargo test --workspace

# Run linter and formatting checks
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# Run Playwright E2E tests (requires running backend, worker, and seeded DB)
npx playwright test
```

---

## 6. Automated Versioning & Releases

- **Alpha Builds (`develop`)**: Every push to `develop` automatically runs the CI test, lint, security audit, and Playwright E2E suites (container image publishing to `ghcr.io` is currently paused via workflow flag until production deployment is enabled).
- **Production Releases (`main`)**: Automated via **`release-plz`**:
  - Merging `develop` into `main` triggers `release-plz` to open or update a dedicated **Release PR**.
  - The Release PR automatically determines SemVer bumps from Conventional Commits, updates `Cargo.toml`, and generates `CHANGELOG.md`.
  - Merging the Release PR automatically creates git tags (`vX.Y.Z`) and publishes the GitHub Release.
