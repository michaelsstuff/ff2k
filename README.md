# FF2K: High-Performance Fanfiction Platform

**FF2K** is a high-performance, SSR-first fanfiction platform and open developer API engine built in **Rust**. It combines compile-time server-rendered HTML templates with dynamic edge caching, strict compliance gating, and background processing.

---

## 1. System Architecture

The system decouples fast relational metadata operations (**PostgreSQL**) from large textual chapter blobs and exports (**S3 / MinIO**), leveraging in-memory queues and caching (**Redis**) alongside Cloudflare Edge CDN routing.

```mermaid
flowchart TD
    Client["Clients (Web Browser / Native iOS & Android / API Apps)"]
    Staff["Staff (Moderators / Admins)"]
    Helpdesk["External Helpdesk (Zammad / FreeScout)"]

    subgraph Edge["Cloudflare Edge Network"]
        CF_CDN["Cloudflare CDN (Edge Cache)"]
        CF_Access["Cloudflare Access (Zero Trust JWT)"]
        CF_Geo["CF-IPCountry & Geo Headers"]
        AgeToken["HMAC Composite Age Key Validations"]
    end

    subgraph BackendCluster["Axum Backend Monolith (:3000)"]
        AxumRouter["Axum Web & API Router"]
        SSR["Web SSR (Askama + HTMX + Alpine.js)"]
        API["REST API v1 (/api/v1/* & OpenAPI)"]
        Extractors["Extractors (Session, ApiAuth, EdgeGeo, AgeGate)"]
    end

    subgraph AdminCluster["Isolated Admin Service (:8081)"]
        AdminRouter["Axum Admin UI & HMAC Webhooks"]
    end

    subgraph DataStorage["Primary Storage & Cache"]
        PG[("PostgreSQL 16\n(Relational Metadata & Audit Logs)")]
        RedisStore[("Redis 7\n(Sessions, Queues, Buffers, Rate Limits)")]
        S3Storage[("S3 / MinIO Object Storage\n(/chapters/*.html, EPUB/PDF)")]
    end

    subgraph Workers["Background Workers Node"]
        WorkerDaemon["Worker Process (Redis Consumer)"]
        Plagiarism["MinHash / LSH Fingerprinting"]
        HelpdeskSync["Helpdesk Ticket Dispatch & Trust Enrichment"]
        Fanout["Notification Fan-Out & Batch Flushers"]
        ExportEngine["export-engine (EPUB / Typst PDF)"]
    end

    Client --> CF_CDN
    CF_CDN --> AxumRouter
    AxumRouter --> Extractors
    Extractors --> SSR
    Extractors --> API

    Staff --> CF_Access
    CF_Access --> AdminRouter
    Helpdesk -. HMAC Webhooks .-> AdminRouter

    SSR --> PG
    SSR --> RedisStore
    API --> PG
    API --> RedisStore
    AdminRouter --> PG
    AdminRouter --> RedisStore

    AxumRouter --> S3Storage
    AxumRouter -. Push Jobs .-> RedisStore
    RedisStore -. Poll Jobs .-> WorkerDaemon

    WorkerDaemon --> Plagiarism
    WorkerDaemon --> HelpdeskSync
    WorkerDaemon --> Fanout
    WorkerDaemon --> ExportEngine
    HelpdeskSync -. Ticket API .-> Helpdesk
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
- Business rules, database queries (`sqlx`), Redis caching/buffering, and MinIO storage interactions are encapsulated in reusable, decoupled domain services under `crates/backend/src/services/` (transport & backend orchestration) and `crates/shared/src/services/` (`export_service` and `moderation_service` shared across backend, admin-backend, and worker nodes).

### 2.6 Hybrid Helpdesk Moderation & Zero-Trust Admin
- **Isolated Admin Microservice (`crates/admin-backend` on `:8081`):** Guarded by Cloudflare Access Zero Trust JWT assertions (`Cf-Access-Jwt-Assertion`), same-origin CSRF checks, and hardened response headers (`no-store`, strict CSP, `X-Frame-Options: DENY`).
- **External Helpdesk Triage (Zammad / FreeScout):** User complaints submitted via web or API (with optional Cloudflare Turnstile verification and plagiarism source linking) are enriched asynchronously by the worker with content snapshots, MinHash/LSH plagiarism similarity checks, and reporter trust/abuse history before creating external helpdesk tickets.
- **HMAC Webhooks & Immutable Audit Logs:** Moderators resolve tickets or execute `ban` / `ban_and_nuke` actions from the helpdesk via HMAC-SHA256 signed webhooks (`X-Helpdesk-Signature`), with every privileged action recorded in `moderation_audit_logs`.

---

## 3. Workspace Structure

```text
ff2k/
├── Cargo.toml                  # Workspace manifest and centralized dependencies
├── .env.example                # Sample environment configuration
├── KNOWN_SECURITY_ISSUES.md    # Tracked upstream security advisories & policy
├── migrations/                 # 14 PostgreSQL schema migrations (000001..000014)
├── tests/                      # Playwright end-to-end browser test suite
├── crates/
│   ├── shared/                 # Core shared library crate
│   │   └── src/
│   │       ├── config.rs       # Environment and application configuration
│   │       ├── content.rs      # HTML sanitization (ammonia) & word counts
│   │       ├── crypto.rs       # Peppered HMAC bans, Argon2id, Age/Engagement/Webhook HMAC
│   │       ├── db.rs           # PostgreSQL & Redis pool management
│   │       ├── errors.rs       # AppError hierarchy with IntoResponse
│   │       ├── fingerprint.rs  # MinHash / LSH similarity analysis
│   │       ├── models/         # Relational database models, DTOs, and enums
│   │       ├── queue.rs        # Redis background job dispatching
│   │       ├── services/       # Cross-crate shared domain services
│   │       │   ├── export_service.rs     # EPUB/PDF status, quota & S3 presigned downloads
│   │       │   └── moderation_service.rs # Audit logs, bans/unbans, JIT staff & trust scores
│   │       └── storage.rs      # S3/MinIO dual-client blob storage abstraction
│   ├── export-engine/          # Standalone EPUB (zip) & PDF (Typst) rendering engine
│   ├── backend/                # Axum web server and API monolith (:3000)
│   │   ├── src/
│   │   │   ├── main.rs         # Server setup, TCP listener, and graceful shutdown
│   │   │   ├── state.rs        # AppState (DB + Redis + S3/MinIO + Config)
│   │   │   ├── bin/seed.rs     # Local development database seeder
│   │   │   ├── extractors/     # SessionAuth, ApiAuth, EdgeGeo, AgeGateContext
│   │   │   ├── routes/
│   │   │   │   ├── web/        # SSR handlers (Home, Works, Fandoms, Studio, Profile, Legal, SEO, .well-known, age-de.xml)
│   │   │   │   └── api/v1/     # REST API (auth, health, works, progress, reports, tags, tokens, users) & OpenAPI
│   │   │   └── services/       # Decoupled domain services & business logic
│   │   │       ├── auth_service.rs             # Registration, login, identity ban checks
│   │   │       ├── engagement_service.rs       # Unified likes/views engagement tokens
│   │   │       ├── hibp_service.rs             # HaveIBeenPwned k-anonymity password check
│   │   │       ├── likes_service.rs            # Authenticated & guest reading-proof story likes
│   │   │       ├── reading_progress_service.rs # Chapter progress, reading shelf & stats
│   │   │       ├── report_service.rs           # User complaint validation, snapshots & Turnstile
│   │   │       ├── sitemap_service.rs          # Dynamic XML sitemaps with Redis caching
│   │   │       ├── tag_service.rs              # Taxonomy, fandoms & canonical aliasing
│   │   │       ├── token_service.rs            # Scoped Personal Access Tokens (PATs)
│   │   │       ├── user_service.rs             # Profiles, identities & author metrics
│   │   │       ├── views_service.rs            # Privacy-preserving Redis-buffered story views
│   │   │       ├── well_known_service.rs       # RFC security.txt, PGP, OIDC/JWKS, app links
│   │   │       └── work_service.rs             # Dynamic query builder, chapter CRUD, publishing
│   │   └── templates/          # Askama HTML templates
│   ├── admin-backend/          # Isolated Admin & Moderation service (:8081, Cloudflare Access)
│   │   ├── src/
│   │   │   ├── auth/           # Cloudflare Access JWT validation & compile-gated Dev Mode
│   │   │   ├── routes/         # SSR handlers (Overview, Audit logs, Users, HMAC Webhooks, Health)
│   │   │   └── main.rs         # Standalone HTTP service (:8081)
│   │   └── templates/          # Askama admin control templates
│   ├── worker/                 # Background worker daemon
│   │   └── src/
│   │       ├── handlers/       # Queue handlers (export, helpdesk, likes, views, notifications, abandonment, plagiarism, scoring)
│   │       └── main.rs         # Redis queue consumer daemon
│   └── workspace-hack/         # Workspace feature unification crate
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
| `POST` | `/works/:slug/view` | Record story view (Redis-buffered, privacy-preserving) | Engagement Token or Session |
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
| `POST` | `/reports` | Submit content/user complaint to hybrid helpdesk pipeline (optional Turnstile) | Authenticated |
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
| `GET` | `/robots.txt`, `/sitemap*.xml` | Crawler directives and Redis-cached XML sitemaps | Public |
| `GET` | `/.well-known/*` | Discovery & security endpoints (`security.txt`, `pgp-key.txt`, `openid-configuration`, `jwks.json`, `webfinger`, app links) | Public |
| `GET` | `/docs` / `/api/docs` | Interactive OpenAPI 3.1 Swagger UI | Public |

### Admin & Moderation Backend Endpoints (`:8081`)
UI routes are guarded by Cloudflare Access Zero Trust JWT assertions (`Cf-Access-Jwt-Assertion`) and same-origin CSRF middleware; helpdesk macro webhooks are authenticated via HMAC-SHA256 payload signatures (`X-Helpdesk-Signature` / `X-Webhook-Signature`).

| Method | Endpoint | Description | Auth Requirement |
| :--- | :--- | :--- | :--- |
| `GET` | `/` | Moderation overview, platform metrics & recent audit log | Staff (Moderator / Admin) |
| `GET` | `/audit-logs` | Paginated immutable moderation audit log | Staff (Moderator / Admin) |
| `GET` | `/users` | Paginated user management, identity inspection & reporter trust/abuse scores | Staff (Moderator / Admin) |
| `POST` | `/users/:id/role` | Promote/demote user role | Admin |
| `POST` | `/users/:id/ban` | Ban (`ban` or `ban_and_nuke`) user and cryptographically hash identity | Staff (Moderator / Admin) |
| `POST` | `/users/:id/unban` | Unban user and restore active account status | Staff (Moderator / Admin) |
| `POST` | `/api/admin/webhooks/resolve-report` | Helpdesk macro webhook to dismiss or quarantine reported content | HMAC-SHA256 Webhook Signature |
| `POST` | `/api/admin/webhooks/ban-user` | Helpdesk macro webhook to ban or ban-and-nuke a user | HMAC-SHA256 Webhook Signature |
| `GET` | `/healthz` | Live PostgreSQL & Redis microservice health check | Public |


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
| `POST` | `/api/v1/works/:id/view` | Record story view (Redis buffered) | Public / Engagement Token |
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
| `POST` | `/api/v1/users/preferences/theme` | Update persisted UI theme preference | Bearer Token / Session |
| `GET` | `/api/v1/users/:username/reading-list` | Fetch public reading shelf for user | Public (if `reading_list_public`) |
| `POST` | `/api/v1/reports` | Submit content/user report and queue external helpdesk ticket | Bearer Token / Session |
| `GET` | `/api/v1/reports/me` | List moderation reports submitted by current user | Bearer Token / Session |



