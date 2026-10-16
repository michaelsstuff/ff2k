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
- Clean URLs serve age-restricted content through edge-validated HMAC tokens and session verification (`AgeGateContext`).
- Serves machine-readable `/age-de.xml` for international and German youth media compliance (JMStV / FSM).

### 2.5 Shared Service-Oriented Architecture
- Both SSR Web (`routes/web/`) and REST API (`routes/api/v1/`) act as lightweight transport layers.
- Business rules, database queries (`sqlx`), Redis caching/buffering, and MinIO storage interactions are encapsulated in reusable, decoupled domain services under `crates/backend/src/services/` (transport & backend orchestration) and `crates/shared/src/services/` (`export_service` shared across backend and worker nodes).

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
│   │       ├── export.rs       # EPUB & PDF rendering engines
│   │       ├── fingerprint.rs  # MinHash / LSH similarity analysis
│   │       ├── models/         # Relational database models and enums
│   │       ├── queue.rs        # Redis background job dispatching
│   │       ├── services/       # Cross-crate shared domain services
│   │       │   └── export_service.rs # EPUB/PDF status, quota & S3 presigned downloads
│   │       └── storage.rs      # S3/MinIO dual-client blob storage abstraction
│   ├── backend/                # Axum web server and API monolith
│   │   ├── src/
│   │   │   ├── main.rs         # Server setup, TCP listener, and graceful shutdown
│   │   │   ├── state.rs        # AppState (DB + Redis + S3/MinIO + Config)
│   │   │   ├── extractors/     # SessionAuth, ApiAuth, EdgeGeo, AgeGateContext
│   │   │   ├── routes/
│   │   │   │   ├── web/        # SSR handlers (Home, Works, Fandoms, Studio, Profile, Legal, age-de.xml)
│   │   │   │   └── api/v1/     # REST API (health, works, exports, progress, tags, users) & OpenAPI
│   │   │   └── services/       # Decoupled domain services & business logic
│   │   │       ├── auth_service.rs             # Registration, login, identity ban checks
│   │   │       ├── likes_service.rs            # Authenticated & guest reading-proof story likes
│   │   │       ├── reading_progress_service.rs # Chapter progress, reading shelf & stats
│   │   │       ├── tag_service.rs              # Taxonomy, fandoms & canonical aliasing
│   │   │       ├── token_service.rs            # Scoped Personal Access Tokens (PATs)
│   │   │       ├── user_service.rs             # Profiles, identities & author metrics
│   │   │       └── work_service.rs             # Dynamic query builder, chapter CRUD, publishing
│   │   └── templates/          # Askama HTML templates (index, legal, errors)
│   ├── admin-backend/          # Isolated Admin & Moderation service (Cloudflare Access Zero Trust)
│   │   ├── src/
│   │   │   ├── auth/           # Cloudflare Access JWT validation & Dev Mode bypass
│   │   │   ├── routes/         # SSR handlers (Overview, Reports queue, User management, Health)
│   │   │   └── main.rs         # Standalone HTTP service (:8081)
│   │   └── templates/          # Askama admin control templates
│   └── worker/                 # Background worker daemon
│       └── src/
│           ├── handlers/       # Queue handlers (export, abandonment, plagiarism, scoring)
│           └── main.rs         # Redis queue consumer daemon
```

---

## 4. Contributing & Development Setup

Please refer to [**CONTRIBUTING.md**](CONTRIBUTING.md) for full development guidelines:
- 🛠️ Local environment setup (Docker Compose, PostgreSQL, Redis, MinIO)
- 🌿 Branching model (**Git Flow** for Alpha / Pre-Prod)
- 📝 **Conventional Commits 1.0.0** standards & hook enforcement (`./scripts/setup-hooks.sh`)
- 🧪 Running test suites and linters
- 🚀 Automated SemVer pre-releases and production release pipelines

---

## 5. Security & Vulnerability Reporting

If you discover a security vulnerability in FF2K, please review our [**Security Policy (SECURITY.md)**](SECURITY.md).
Confidential reports should be sent to:
📧 **security@ff2k.net** (PGP encrypted).

---

## 6. Web Routes & API Endpoints Overview

### Web SSR Routes (Browser)
| Method | Route | Description | Auth Requirement |
| :--- | :--- | :--- | :--- |
| `GET` | `/` | Home page & recent published works | Public |
| `GET` | `/works` | Browse all published works with filter & search | Public |
| `GET` | `/works/:slug` | Work summary, structured tags, author's note, and chapter list | Age Gate on adult works |
| `GET` | `/works/:slug/like-button` | Ephemeral signed like button (Proof-of-Reading gate) | Public (10-min HMAC) |
| `POST` | `/works/:slug/like` | Submit story like (Subnet limiting & LocalStorage persistence) | Ephemeral Token or Session |
| `GET` | `/works/:slug/chapters/:seq` | Chapter reader with sanitized HTML | Age Gate on adult works |
| `GET` | `/works/:slug/export/epub` | HTTP 307 redirect to 10-min S3 presigned URL (or queues worker) | Public / Rate-limited |
| `GET` | `/works/:slug/export/pdf` | HTTP 307 redirect to 10-min S3 presigned URL (or queues worker) | Public / Rate-limited |
| `POST` | `/works/:slug/export/:format/generate` | Trigger EPUB/PDF compile worker job | Authenticated |
| `GET` | `/works/:slug/export-status` | HTMX endpoint for polling export compilation status | Public |
| `GET` | `/fandoms` | Browse catalog of fandoms | Public |
| `GET` | `/fandoms/:slug` | Fandom universe overview and story index | Public |
| `GET` / `POST` | `/login` | User login form & session generation | Public |
| `GET` / `POST` | `/register` | User registration form (with Edge Country) | Public |
| `GET` | `/logout` | Clears active session & cookie | Authenticated |
| `GET` / `POST` | `/profile` | User profile, bio, email, password, reading shelf, likes library, and preferences | Authenticated |
| `GET` | `/users/:username/likes` | Public curated favorites collection (if enabled) | Public (if `likes_list_public`) |
| `GET` | `/users/:username/reading-list` | Public reading shelf & progress list (if enabled) | Public (if `reading_list_public`) |
| `POST` | `/profile/clear-reading-history` | Clears user's entire reading history | Authenticated |
| `POST` | `/author/become-author` | Promotes reader account to author privileges | Authenticated |
| `GET` | `/author/dashboard` | Author Studio dashboard with stats & works | Author / Admin |
| `GET` / `POST` | `/author/works/new` | Create draft work | Author / Admin |
| `GET` / `POST` | `/author/works/:id/edit` | Edit story metadata, tags, and rating | Author / Owner |
| `POST` | `/author/works/:id/delete` | Delete story | Author / Owner |
| `GET` | `/author/works/:id/chapters` | Author Studio chapter list | Author / Owner |
| `GET` / `POST` | `/author/works/:id/chapters/new` | Add new chapter & upload payload | Author / Owner |
| `GET` / `POST` | `/author/works/:id/chapters/:seq/edit` | Edit chapter title & content | Author / Owner |
| `POST` | `/author/works/:id/chapters/:seq/delete` | Delete chapter | Author / Owner |
| `GET` | `/legal/privacy` | Privacy Policy (GDPR / Ban List disclosure) | Public |
| `GET` | `/legal/tos` | Terms of Service (Plagiarism / Tags policy) | Public |
| `GET` | `/age-de.xml` | Machine-readable age classification XML | Public |
| `GET` | `/docs` / `/api/docs` | Interactive OpenAPI 3.1 Swagger UI | Public |

### Admin & Moderation Backend Endpoints (`:8081`)
Guarded by Cloudflare Access Zero Trust JWT assertions (`Cf-Access-Jwt-Assertion`).

| Method | Endpoint | Description | Auth Requirement |
| :--- | :--- | :--- | :--- |
| `GET` | `/` | Moderation overview & queue telemetry | Staff (Moderator / Admin) |
| `GET` | `/reports` | Content infringement reports queue | Staff (Moderator / Admin) |
| `POST` | `/reports/:id/resolve` | Resolve or dismiss report | Staff (Moderator / Admin) |
| `GET` | `/users` | User management & identity inspection | Staff (Moderator / Admin) |
| `POST` | `/users/:id/role` | Promote/demote user role | Admin |
| `POST` | `/users/:id/ban` | Ban user and cryptographically hash identity | Staff (Moderator / Admin) |
| `GET` | `/healthz` | Microservice health check | Public |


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
| `GET` | `/api/v1/works/:id/export/status` | Check EPUB & PDF compilation status | Public |
| `POST` | `/api/v1/works/:id/export/:format` | Queue EPUB or PDF compilation background job | Authenticated (Rate-limited) |
| `GET` | `/api/v1/works/:id/export/epub` | Get 10-min S3 presigned EPUB download URL (or 202 queued) | Public |
| `GET` | `/api/v1/works/:id/export/pdf` | Get 10-min S3 presigned PDF download URL (or 202 queued) | Public |
| `GET` / `DELETE` | `/api/v1/works/:id/progress` | Get or delete reading progress & time estimates for work | Authenticated |
| `PUT` | `/api/v1/works/:id/chapters/:seq/progress` | Update chapter reading progress (Redis buffered) | Authenticated |
| `GET` | `/api/v1/tags/taxonomy` | List global tags & fandoms | Public |
| `GET` | `/api/v1/tags/fandoms/:id/scoped` | List canonical scoped tags for fandom | Public |
| `GET` | `/api/v1/tokens` | List user Personal Access Tokens (PATs) | Session Auth |
| `POST` | `/api/v1/tokens` | Create Personal Access Token with scopes | Session Auth |
| `DELETE` | `/api/v1/tokens/:id` | Revoke Personal Access Token | Session Auth |
| `GET` / `PATCH` | `/api/v1/users/me` | Get or update profile & preferences | Bearer Token / Session |
| `GET` / `DELETE` | `/api/v1/users/me/reading-history` | Fetch categorized reading shelf or clear history | Bearer Token / Session |
| `GET` | `/api/v1/users/:username/reading-list` | Fetch public reading shelf for user | Public (if `reading_list_public`) |



