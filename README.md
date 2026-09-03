# FF2K: High-Performance Fanfiction Platform

**FF2K** is a high-performance, SSR-first fanfiction platform and open developer API engine built in **Rust**. It combines compile-time server-rendered HTML templates with dynamic edge caching, strict compliance gating, and background processing.

---

## 1. System Architecture

The system decouples fast relational metadata operations (**PostgreSQL**) from large textual chapter blobs and exports (**S3 / MinIO**), leveraging in-memory queues and caching (**Redis**) alongside Cloudflare Edge CDN routing.

```mermaid
flowchart TD
    Client["Clients (Web Browser / Native iOS & Android / API Apps)"]
    
    subgraph Edge["Cloudflare Edge Network"]
        CF_CDN["Cloudflare CDN (Edge Cache)"]
        CF_Geo["CF-IPCountry & Geo Headers"]
        AgeToken["HMAC Composite Age Key Validations"]
    end

    subgraph BackendCluster["Axum Backend Monolith"]
        AxumRouter["Axum Web & API Router (:3000)"]
        SSR["Web SSR (Askama + HTMX + Alpine.js)"]
        API["REST API v1 (/api/v1/* & OpenAPI)"]
        Extractors["Extractors (Session, ApiAuth, EdgeGeo, AgeGate)"]
    end

    subgraph DataStorage["Primary Storage & Cache"]
        PG[("PostgreSQL 16\n(Strict Relational Metadata)")]
        RedisStore[("Redis\n(Sessions, Queues, Token-Bucket)")]
        S3Storage[("S3 / MinIO Object Storage\n(/chapters/*.html, EPUB/PDF)")]
    end

    subgraph Workers["Background Workers Node"]
        WorkerDaemon["Worker Process (Redis Consumer)"]
        Plagiarism["MinHash / LSH Fingerprinting"]
        Fanout["Notification Fan-Out (Email / Push)"]
        EpubBuilder["EPUB / PDF Exporters"]
    end

    Client --> CF_CDN
    CF_CDN --> AxumRouter
    AxumRouter --> Extractors
    Extractors --> SSR
    Extractors --> API
    
    SSR --> PG
    SSR --> RedisStore
    API --> PG
    API --> RedisStore
    
    AxumRouter --> S3Storage
    AxumRouter -. Push Jobs .-> RedisStore
    RedisStore -. Poll Jobs .-> WorkerDaemon
    
    WorkerDaemon --> Plagiarism
    WorkerDaemon --> Fanout
    WorkerDaemon --> EpubBuilder
    WorkerDaemon --> PG
    WorkerDaemon --> S3Storage
```

---

## 2. Core Architectural Pillars

### 2.1 Metadata vs. Payload Separation
- **Relational Metadata (PostgreSQL):** Users, credentials, series, works, chapter indices, word counts, comments, and tag relationships are strictly relational.
- **Payload Blobs (S3/MinIO):** Chapter bodies are stored and retrieved as sanitized HTML payloads (`/chapters/{work_id}/{chapter_id}.html`).

### 2.2 Dual-Layer Tag Taxonomy
To prevent tag explosion and maintain high-speed query indexing:
- **Global Tags (Curated):** Categories, Flavors, and Warnings.
- **Scoped Tags (Semi-Open):** Characters and Relationships scoped to specific parent **Fandoms**.
- **Transparent Canonical Aliases:** User queries or inputs matching synonyms (e.g. `Ani/Padme`) are automatically resolved to canonical tags (`Anakin Skywalker / Padmé Amidala`).

### 2.3 GDPR-Compliant Cryptographic Ban List
- Permanent actor bans avoid holding Personally Identifiable Information (PII).
- Normalizes email addresses or OAuth Subject Identifiers (Apple / Google `sub`) and computes a peppered hash:
  $$\text{HMAC-SHA256}(\text{identifier}, \text{PEPPER\_SECRET})$$
- When banned, user rows are purged while the hash is stored in `banned_identity_hashes`. Registration attempts silently check against this hash table.

### 2.4 Age-Gating & Edge Caching
- Clean URLs serve age-restricted content through edge-validated HMAC tokens.
- Explicit endpoints attach `Age: 18` and ICRA `PICS-Label` headers, and serve `/age-de.xml` for international compliance.



---

## 3. Workspace Structure

```
ff2k/
├── Cargo.toml                  # Workspace manifest and centralized dependencies
├── .env.example                # Sample environment configuration
├── STATUS.md                   # Live implementation status and phase breakdown
├── migrations/                 # PostgreSQL schema migrations
│   └── 20260831000001_initial_schema.sql
├── crates/
│   ├── shared/                 # Core shared library crate
│   │   └── src/
│   │       ├── config.rs       # Environment and application configuration
│   │       ├── crypto.rs       # Peppered HMAC ban hashing, Argon2id, Age tokens
│   │       ├── db.rs           # PostgreSQL & Redis pool management
│   │       ├── errors.rs       # AppError hierarchy with IntoResponse
│   │       └── models/         # Relational database models and enums
│   ├── backend/                # Axum web server and API monolith
│   │   ├── src/
│   │   │   ├── main.rs         # Server setup, TCP listener, and graceful shutdown
│   │   │   ├── state.rs        # AppState (DB + Redis + Config)
│   │   │   ├── extractors/     # SessionAuth, ApiAuth, EdgeGeo, AgeGateContext
│   │   │   └── routes/
│   │   │       ├── web/        # SSR handlers (Home, Legal, age-de.xml)
│   │   │       └── api/v1/     # REST API (health, works, tags, users) & OpenAPI
│   │   └── templates/          # Askama HTML templates (index, legal, errors)
│   └── worker/                 # Background worker daemon
│       └── src/main.rs         # Redis queue consumer scaffold
```

---

## 4. Local Test Environment & Docker Setup

FF2K includes a containerized development environment via `docker-compose.yml` providing PostgreSQL, Redis, and MinIO S3 object storage.

### 4.1 Running the Infrastructure

To start all local services:
```bash
docker compose up -d
```

| Service | Container Name | Port(s) | Default Credentials | Purpose |
| :--- | :--- | :--- | :--- | :--- |
| **PostgreSQL 16** | `ff2k-postgres` | `5432` | `postgres:postgrespassword` / `ff2k_dev` | Relational Metadata Store |
| **Redis 7** | `ff2k-redis` | `6379` | None | Sessions, Queues, Rate Limiting |
| **MinIO S3** | `ff2k-minio` | `9000` (API), `9001` (Console) | `minioadmin:minioadmin` | HTML Chapter Blobs & Exports |

### 4.2 Applying Database Migrations

Apply the initial schema migrations to the PostgreSQL database:
```bash
docker exec -i ff2k-postgres psql -U postgres -d ff2k_dev < migrations/20260831000001_initial_schema.sql
```

### 4.3 Environment Configuration

Copy `.env.example` to `.env` (it is pre-configured with the default local docker credentials):
```bash
cp .env.example .env
```

### 4.4 Running Tests & Verification

Execute all workspace unit tests and live database integration tests:
```bash
cargo test --workspace
```

### 4.5 Running Application Nodes

- **Launch the Web & API Monolith:**
  ```bash
  cargo run --bin backend
  ```
  - Web UI: `http://localhost:3000/`
  - Interactive Swagger Docs: `http://localhost:3000/api/docs`
  - Health Check: `http://localhost:3000/api/v1/health`
  - MinIO Console: `http://localhost:9001/`

- **Launch the Background Worker Node:**
  ```bash
  cargo run --bin worker
  ```

---

## 5. Web Routes & API Endpoints Overview

### Web SSR Routes (Browser)
| Method | Route | Description | Auth Requirement |
| :--- | :--- | :--- | :--- |
| `GET` | `/` | Home page & recent published works | Public |
| `GET` | `/works` | Browse all published works | Public |
| `GET` | `/works/:slug` | Work summary, structured tags, author's note, and chapter list | Age Gate on adult works |
| `GET` | `/works/:slug/like-button` | Ephemeral signed like button (Proof-of-Reading gate) | Public (10-min HMAC) |
| `POST` | `/works/:slug/like` | Submit story like (Subnet limiting & LocalStorage persistence) | Ephemeral Token or Session |
| `GET` | `/works/:slug/chapters/:seq` | Chapter reader with sanitized HTML | Age Gate on adult works |
| `GET` | `/fandoms` | Browse catalog of fandoms | Public |
| `GET` | `/fandoms/:slug` | Fandom universe overview and story index | Public |
| `GET` / `POST` | `/login` | User login form & session generation | Public |
| `GET` / `POST` | `/register` | User registration form (with Edge Country) | Public |
| `GET` | `/logout` | Clears active session & cookie | Authenticated |
| `GET` / `POST` | `/profile` | User profile, bio, email, password, likes library, and adult toggle | Authenticated |
| `GET` | `/users/:username/likes` | Public curated favorites collection (if enabled) | Public (if `likes_list_public`) |
| `POST` | `/author/become-author` | Promotes reader account to author privileges | Authenticated |
| `GET` | `/author/dashboard` | Author Studio dashboard with stats & works | Author / Admin |
| `GET` | `/legal/privacy` | Privacy Policy (GDPR / Ban List disclosure) | Public |
| `GET` | `/legal/tos` | Terms of Service (Plagiarism / Tags policy) | Public |
| `GET` | `/age-de.xml` | Machine-readable age classification XML | Public |
| `GET` | `/docs` / `/api/docs` | Interactive OpenAPI 3.1 Swagger UI | Public |


### REST API Endpoints (`/api/v1/*`)
| Method | Endpoint | Description | Auth Requirement |
| :--- | :--- | :--- | :--- |
| `GET` | `/api/v1/health` | Service health status | Public |
| `POST` | `/api/v1/auth/register` | Register account (Peppered ban check) | Public |
| `POST` | `/api/v1/auth/login` | Login & generate session token | Public |
| `POST` | `/api/v1/auth/logout` | Invalidate session in Redis | Session Auth |
| `POST` | `/api/v1/auth/orphan` | Orphan account (reassign works to Anonymous) | Session Auth |
| `DELETE` | `/api/v1/auth/account` | Permanent hard delete (cascade) | Session Auth |
| `GET` | `/api/v1/works` | List published works | Filtered for unverified |
| `POST` | `/api/v1/works` | Create a new work | Authenticated |
| `GET` | `/api/v1/works/:id` | Get work metadata | Age Gate on adult works |
| `POST` | `/api/v1/works/:id/like` | Submit authenticated work like (**Anonymous disabled**) | **Bearer Token (`write:likes`)** |
| `POST` | `/api/v1/works/:id/chapters` | Add chapter & upload HTML to MinIO | Author / Owner |
| `GET` | `/api/v1/works/:id/chapters/:seq` | Fetch chapter metadata & S3 HTML body | Age Gate on adult works |
| `GET` | `/api/v1/tags/taxonomy` | List global tags & fandoms | Public |
| `GET` | `/api/v1/tags/fandoms/:id/scoped` | List canonical scoped tags for fandom | Public |
| `GET` | `/api/v1/tokens` | List user Personal Access Tokens (PATs) | Session Auth |
| `POST` | `/api/v1/tokens` | Create Personal Access Token with scopes | Session Auth |
| `DELETE` | `/api/v1/tokens/:id` | Revoke Personal Access Token | Session Auth |
| `GET` / `PATCH` | `/api/v1/users/me` | Get or update profile & preferences | Bearer Token / Session |


---

## 6. Git Flow, Automated SemVer & Commit Standards

FF2K uses **Semantic Versioning 2.0.0**, an automated release pipeline, and strict **Conventional Commits 1.0.0** enforcement across local git hooks and GitHub Actions.

### 6.1 Branching Model (Git Flow)

```mermaid
gitGraph
   commit id: "v0.1.0-alpha.1"
   branch develop
   checkout develop
   commit id: "feat(backend): bookmark api"
   commit id: "fix(worker): epub timeout" tag: "v0.1.0-alpha.2"
   checkout main
   merge develop id: "release: v0.1.0" tag: "v0.1.0"
   checkout develop
   commit id: "feat(shared): crypto helper" tag: "v0.2.0-alpha.1"
```

| Branch | Purpose | Version Scheme | Triggered Automation |
| :--- | :--- | :--- | :--- |
| `main` | Production releases (milestone-ready) | `v0.1.0`, `v0.2.0`, `v1.0.0` | Production deploy + `CHANGELOG.md` + GitHub Release tag |
| `develop` | Integration branch for alpha/pre-prod development | `v0.1.0-alpha.1`, `v0.1.0-alpha.2` | Dev deploy + Pre-release tag (`vX.Y.Z-alpha.N`) |
| `feature/*`, `fix/*` | Short-lived feature & bugfix branches | Inherited from base | CI PR validation & Commitlint |

---

### 6.2 Commit Message Rules (Conventional Commits 1.0.0)

All commit messages must strictly adhere to the Conventional Commits format:

```text
<type>(<optional-scope>)<!>: <description>

[optional body]

[optional footer(s)]
```

#### Allowed Types:
| Type | Purpose | SemVer Impact | Example |
| :--- | :--- | :--- | :--- |
| `feat` | New feature or capability | **MINOR** (`0.1.0` $\to$ `0.2.0`) | `feat(api): add chapter bookmark endpoint` |
| `fix` | Bug fix in code | **PATCH** (`0.1.0` $\to$ `0.1.1`) | `fix(worker): handle epub image decoding errors` |
| `perf` | Performance improvement | **PATCH** (`0.1.0` $\to$ `0.1.1`) | `perf(db): add composite index on work slug` |
| `refactor` | Code change that neither fixes nor adds a feature | None / Patch | `refactor(shared): extract password hashing` |
| `docs` | Documentation only updates | None | `docs: update API setup and contributing guide` |
| `test` | Adding or fixing test suites | None | `test(backend): add integration tests for auth` |
| `style` | Formatting, white-space changes | None | `style: fix rustfmt indentation in router` |
| `build` | Build system or cargo dependency changes | None / Patch | `build(deps): bump tokio from 1.39 to 1.40` |
| `ci` | CI configuration and release scripts | None | `ci: add automated release workflow` |
| `chore` | Maintenance tasks | None | `chore: update .gitignore rules` |
| `revert` | Reverts a previous commit | **PATCH** | `revert: revert PR #42` |

#### Breaking Changes:
- Append `!` immediately before the colon, e.g.:
  ```text
  feat(api)!: replace v1 session token structure with PASETO
  ```
- Or add `BREAKING CHANGE: <explanation>` in the footer:
  ```text
  feat(auth): change token schema

  BREAKING CHANGE: The /api/v1/auth/login endpoint now returns JWT tokens.
  ```
- Breaking changes automatically trigger a **MAJOR** SemVer bump (`0.1.0` $\to$ `1.0.0`).

---

### 6.3 Local Git Hook Setup

Enforce commit standards locally before commits can be created:

```bash
# Run the setup script to enable git hooks
./scripts/setup-hooks.sh
```

This installs `.githooks/commit-msg`, which validates commit messages and prevents invalid commits with helpful formatting tips.

---

### 6.4 Version Bumping & Changelog Preview

You can preview or calculate next versions locally using the helper script:

```bash
# Preview current version and calculated next versions
./scripts/bump-version.sh --preview

# Calculate & apply next dev alpha bump (Cargo.toml + Cargo.lock)
./scripts/bump-version.sh --dev

# Calculate & apply next production SemVer bump (Cargo.toml + Cargo.lock)
./scripts/bump-version.sh --prod
```

