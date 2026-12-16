# FF2K: High-Performance Fanfiction Platform

**FF2K** is a high-performance, SSR-first fanfiction platform and open developer API engine built in **Rust**. It combines compile-time server-rendered HTML templates with dynamic edge caching, tuned PostgreSQL search, a hybrid explainable recommendation engine, strict age-gating compliance, and asynchronous background processing.

---

## 1. System Architecture

The system decouples fast relational metadata, search, and vector indexing (**PostgreSQL 16 + `pgvector`**) from large textual chapter blobs and exports (**S3 / MinIO**), leveraging in-memory queues and caching (**Redis 7**), a self-hosted CPU embedding sidecar (**Hugging Face TEI**), and Cloudflare Edge CDN routing.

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
        Extractors["Extractors (Session, ApiAuth, EdgeGeo, AgeGate)"]
        SSR["Web SSR (Askama + HTMX + Alpine.js)"]
        API["REST API v1 (/api/v1/* & OpenAPI 3.1)"]
        Services["Domain Services (Search, Recommendations, Works, Progress, Likes, Auth)"]
    end

    subgraph AdminCluster["Isolated Admin Service (:8081)"]
        AdminRouter["Axum Admin UI, Shadow PMI Diagnostics & HMAC Webhooks"]
    end

    subgraph DataStorage["Primary Storage, Search & Vectors"]
        PG[("PostgreSQL 16 + pgvector\n(Metadata, GIN/trgm Search Index,\nHNSW 384d Vectors, Anonymous Tallies, Shadow PMI)")]
        RedisStore[("Redis 7\n(Sessions, Job Queues, Progress/View Buffers, Rate Limits)")]
        S3Storage[("S3 / MinIO Object Storage\n(/chapters/*.html, EPUB/PDF)")]
    end

    subgraph Workers["Background Worker & Local Inference"]
        WorkerDaemon["Worker Daemon (Redis Consumer + Periodic Schedulers)"]
        TasteAnalyzer["Taste Analyzer (Pure-Rust Stylometry +\nStratified Multi-Chunk Embeddings)"]
        ShadowPMI["Phase 3 Shadow PMI & Readiness Gate Evaluator"]
        Plagiarism["MinHash / LSH Fingerprinting"]
        HelpdeskSync["Helpdesk Ticket Dispatch & Trust Enrichment"]
        Fanout["Notification Fan-Out, Bayesian Scoring & Flushers"]
        ExportEngine["export-engine (EPUB / Typst PDF)"]
        EmbedSidecar["Local Embedding Sidecar (TEI CPU)\nintfloat/multilingual-e5-small (No External APIs)"]
    end

    Client --> CF_CDN
    CF_CDN --> AxumRouter
    AxumRouter --> Extractors
    Extractors --> SSR
    Extractors --> API
    SSR --> Services
    API --> Services

    Staff --> CF_Access
    CF_Access --> AdminRouter
    Helpdesk -. HMAC Webhooks .-> AdminRouter

    Services --> PG
    Services --> RedisStore
    Services --> S3Storage
    AdminRouter --> PG
    AdminRouter --> RedisStore

    Services -. Push Jobs .-> RedisStore
    AdminRouter -. Push Jobs .-> RedisStore
    RedisStore -. Poll Jobs .-> WorkerDaemon

    WorkerDaemon --> TasteAnalyzer
    WorkerDaemon --> ShadowPMI
    WorkerDaemon --> Plagiarism
    WorkerDaemon --> HelpdeskSync
    WorkerDaemon --> Fanout
    WorkerDaemon --> ExportEngine

    TasteAnalyzer --> EmbedSidecar
    HelpdeskSync -. Ticket API .-> Helpdesk
    WorkerDaemon --> PG
    WorkerDaemon --> S3Storage
```

---

## 2. Core Architectural Pillars

### 2.1 Metadata vs. Payload Separation
- **Relational Metadata & Vector Indexes (PostgreSQL 16 + `pgvector`):** Users, credentials, series, works, chapter indices, word counts, comments, tag relationships, denormalized search documents, stylometry/taste profiles, and 384-dim semantic HNSW vectors live in PostgreSQL.
- **Payload Blobs (S3/MinIO):** Chapter bodies are stored and retrieved as sanitized HTML payloads (`/chapters/{work_id}/{chapter_id}.html`). Compiled EPUB and PDF exports are stored in S3 and served via short-lived presigned URLs.

### 2.2 Dual-Layer Tag Taxonomy
To prevent tag explosion and maintain high-speed query indexing:
- **Global Tags (Curated):** Categories, Flavors, and Warnings.
- **Scoped Tags (Semi-Open):** Characters and Relationships scoped strictly to specific parent **Fandoms**.
- **Transparent Canonical Aliases:** User queries or inputs matching synonyms (e.g. `Ani/Padme`) automatically resolve to canonical tags (`Anakin Skywalker / Padmé Amidala`).

### 2.3 Tuned PostgreSQL Search Engine (`/search`)
- **Denormalized Search Index (`work_search_documents`):** Maintains GIN-indexed `UUID[]` arrays for fandoms, global tags, and scoped tags alongside weighted `tsvector` documents (`title` A, `tags/authors` B, `summary` C) and `pg_trgm` / `unaccent` fuzzy matching via a decoupled `SearchBackend` trait.
- **Simple-to-Complex Query Builder:** Supports collapsible sidebar filters, `Include` / `Exclude` chips with per-group `Match ALL` / `Match ANY` toggles, explicit scoped-tag matching (characters stay separate from background ships), and `🎯 Best Match` relevance sorting.
- **Editorial Home Discovery (`/`):** Dedicated discovery feed with `Date Updated`, `Highest Rated`, `Most Popular`, `Most Read`, and a logged-in **`✨ For You`** tab.

### 2.4 Hybrid, Explainable, Privacy-First Recommendation Engine
Built to capture **mood, prose feel, pacing, and narrative intent** rather than brittle tag overlap or naive *"others also liked"* lists:
- **Fandom-First + Crossover Pivots:** `"More Like This"` defaults to `Same Fandom`, with one-click HTMX pivots to `With Crossovers` and `Crossovers Only`—never random unrelated fandoms.
- **Weighted Hybrid Scoring & Explainability:** Blends local `pgvector` HNSW cosine similarity (`30%`, using stratified multi-chunk mean pooling across up to 12 excerpts so even 1M-word epics are bounded O(1)), curated Mood/Pacing/Focus (`25%`), pure-Rust prose stylometry (`20%`: dialogue ratio, sentence cadence, MATTR, POV, valence, tension), IDF-weighted tag overlap (`15%`), and quality/length compatibility (`10%`). Every card explains *why* it was picked.
- **Zero Generative AI & Radical Transparency (`/about/recommendations`):** Self-hosted open-weight `intfloat/multilingual-e5-small` runs strictly inside the private Docker network (zero external APIs, zero LLMs), documented in plain language at `/about/recommendations`.
- **Cryptographically Anonymous Unique Vibe Voting:** Optional reader mood impressions enforce 1 unique vote per reader per story via `work_vibe_receipts(work_id, HMAC-SHA256 nullifier)` with **no `user_id`, no `vibe_key`, and no timestamp**, while aggregated counts live in `work_vibe_tallies`.
- **Multi-Cluster `"For You"` & Stale Reading Split (14 days):** Keeps distinct fandom/mood pockets in separate shelves; hides recently active reads (`< 14 days`) while gently surfacing forgotten paused stories (`>= 14 days`) with a `"Pick Up Where You Left Off"` cue.
- **Phase 3 Self-Gating Shadow PMI:** Scoped co-completion PMI runs continuously in **Shadow Mode** (`0.0` live weight) with statistical readiness thresholds (`>= 100` eligible readers, `>= 200` qualified edges, `>= 15%` catalog coverage), per-edge Bayesian shrinkage, and a side-by-side **Live vs. Shadow Top-5 Inspector** in `admin-backend` (`:8081/recommendations`).

### 2.5 GDPR-Compliant Cryptographic Ban List
- Permanent actor bans avoid holding Personally Identifiable Information (PII).
- Normalizes email addresses or OAuth Subject Identifiers (Apple / Google `sub`) and computes a peppered hash:
  $$\text{HMAC-SHA256}(\text{identifier}, \text{PEPPER\_SECRET})$$
- When banned, user rows are purged while the hash is stored in `banned_identity_hashes`. Registration attempts silently check against this hash table.

### 2.6 Age-Gating Interstitial & Global Filter Metadata
- Clean URLs serve age-restricted content through edge-validated HMAC tokens and session verification (`AgeGateContext`).
- **Age-Gate Interstitial (`HTTP 403`):** Unverified guests and under-18 readers visiting `Mature` or `Explicit` stories see a dedicated interstitial displaying full story metadata, tags, and summary while locking chapter links and offline downloads.
- **Per-Page Filter Metadata:** Emits `<meta name="rating">` and HTTP `Rating` headers strictly per work (`RTA-5042-1996-1400-1577-RTA` for `Explicit`, `mature` for `Mature`, none for `General`/`Teen`).

### 2.7 Shared Service-Oriented Architecture
- Both SSR Web (`routes/web/`) and REST API (`routes/api/v1/`) act as thin transport adapters—never executing raw SQL, Redis, or S3 calls directly.
- Business rules and storage logic live in reusable domain services under `crates/backend/src/services/` and `crates/shared/src/services/` (`export_service` and `moderation_service`).

### 2.8 Hybrid Helpdesk Moderation & Zero-Trust Admin
- **Isolated Admin Microservice (`crates/admin-backend` on `:8081`):** Guarded by Cloudflare Access Zero Trust JWT assertions (`Cf-Access-Jwt-Assertion`), same-origin CSRF checks, and hardened response headers (`no-store`, strict CSP, `X-Frame-Options: DENY`).
- **External Helpdesk Triage (Zammad / FreeScout):** User complaints submitted via web or API (with optional Cloudflare Turnstile verification and plagiarism source linking) are enriched asynchronously by the worker with content snapshots, MinHash/LSH plagiarism similarity checks, and reporter trust/abuse history before creating external helpdesk tickets.
- **HMAC Webhooks & Immutable Audit Logs:** Moderators resolve tickets or execute `ban` / `ban_and_nuke` actions via HMAC-SHA256 signed webhooks (`X-Helpdesk-Signature`), with every privileged action recorded in `moderation_audit_logs`.

---

## 3. Workspace Structure

```text
ff2k/
├── Cargo.toml                  # Workspace manifest and centralized dependencies
├── docker-compose.yml          # Local stack (pgvector/pg16, Redis, MinIO, TEI embeddings, services)
├── .env.example                # Sample environment configuration
├── KNOWN_SECURITY_ISSUES.md    # Tracked upstream security advisories & policy
├── migrations/                 # 16 PostgreSQL schema migrations (000001..000016)
├── tests/                      # Playwright end-to-end browser test suite
├── crates/
│   ├── shared/                 # Core shared library crate
│   │   └── src/
│   │       ├── config.rs       # Environment, Turnstile, Helpdesk & Embedding configuration
│   │       ├── content.rs      # HTML sanitization (ammonia) & word counts
│   │       ├── crypto.rs       # Peppered HMAC bans, Argon2id, Age/Engagement/Webhook HMAC, Anonymous Vibe Nullifiers
│   │       ├── db.rs           # PostgreSQL & Redis pool management
│   │       ├── errors.rs       # AppError hierarchy with IntoResponse
│   │       ├── fingerprint.rs  # MinHash / LSH similarity analysis
│   │       ├── models/         # Relational models, DTOs, recommendation & search types
│   │       ├── queue.rs        # Redis background job dispatching
│   │       ├── services/       # Cross-crate shared domain services
│   │       │   ├── export_service.rs     # EPUB/PDF status, quota & S3 presigned downloads
│   │       │   └── moderation_service.rs # Audit logs, bans/unbans, JIT staff & trust scores
│   │       ├── storage.rs      # S3/MinIO dual-client blob storage abstraction
│   │       └── stylometry.rs   # Pure-Rust prose stylometry & stratified multi-chunk sampler
│   ├── export-engine/          # Standalone EPUB (zip) & PDF (Typst) rendering engine
│   ├── backend/                # Axum web server and API monolith (:3000)
│   │   ├── src/
│   │   │   ├── main.rs         # Server setup, TCP listener, and graceful shutdown
│   │   │   ├── state.rs        # AppState (DB + Redis + S3/MinIO + Config)
│   │   │   ├── bin/seed.rs     # Local development database seeder (works, crossovers, taste profiles)
│   │   │   ├── extractors/     # SessionAuth, ApiAuth, EdgeGeo, AgeGateContext
│   │   │   ├── routes/
│   │   │   │   ├── web/        # SSR handlers (Home, Search, Works, Recommendations, Fandoms, Studio, Profile, Legal, SEO, .well-known)
│   │   │   │   └── api/v1/     # REST API (auth, health, works, recommendations, progress, reports, tags, tokens, users) & OpenAPI 3.1
│   │   │   └── services/       # Decoupled domain services & business logic
│   │   │       ├── auth_service.rs             # Registration, login, identity ban checks
│   │   │       ├── engagement_service.rs       # Unified likes/views engagement tokens
│   │   │       ├── hibp_service.rs             # HaveIBeenPwned k-anonymity password check
│   │   │       ├── likes_service.rs            # Authenticated & guest reading-proof story likes
│   │   │       ├── reading_progress_service.rs # Chapter progress, reading shelf & stats
│   │   │       ├── recommendation_service.rs   # Hybrid ranker, For You clusters, stale split, anonymous voting
│   │   │       ├── report_service.rs           # User complaint validation, snapshots & Turnstile
│   │   │       ├── search_service.rs           # SearchBackend trait & Tuned PostgreSQL GIN/tsvector/trgm engine
│   │   │       ├── sitemap_service.rs          # Dynamic XML sitemaps with Redis caching
│   │   │       ├── tag_service.rs              # Taxonomy, fandoms, autocomplete & canonical aliasing
│   │   │       ├── token_service.rs            # Scoped Personal Access Tokens (PATs)
│   │   │       ├── user_service.rs             # Profiles, identities & author metrics
│   │   │       ├── views_service.rs            # Privacy-preserving Redis-buffered story views
│   │   │       ├── well_known_service.rs       # RFC security.txt, PGP, OIDC/JWKS, app links
│   │   │       └── work_service.rs             # Work & chapter CRUD, batch hydration, publishing
│   │   └── templates/          # Askama HTML templates
│   ├── admin-backend/          # Isolated Admin & Moderation service (:8081, Cloudflare Access)
│   │   ├── src/
│   │   │   ├── auth/           # Cloudflare Access JWT validation & compile-gated Dev Mode
│   │   │   ├── routes/         # SSR handlers (Overview, Reports, Audit logs, Users, Recommendations Diagnostics, Webhooks, Health)
│   │   │   └── main.rs         # Standalone HTTP service (:8081)
│   │   └── templates/          # Askama admin control templates
│   ├── worker/                 # Background worker daemon
│   │   └── src/
│   │       ├── handlers/       # Queue handlers (export, helpdesk, likes, views, notifications, abandonment, plagiarism, recommendations, scoring)
│   │       └── main.rs         # Redis queue consumer & periodic schedulers
│   └── workspace-hack/         # Workspace feature unification crate
```

---

## 4. Contributing & Development Setup

Please refer to [**CONTRIBUTING.md**](CONTRIBUTING.md) for full development guidelines:
- 🛠️ Local environment setup (Docker Compose with `pgvector/pgvector:pg16`, Redis, MinIO, and local TEI embeddings sidecar)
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
| `GET` | `/` | Editorial discovery feed (`Date Updated`, `Highest Rated`, `Most Popular`, `Most Read`, and `✨ For You` when logged in) | Public (`for_you` requires session) |
| `GET` | `/search` | Primary browse & search with sidebar filters, Include/Exclude Query Builder, and `Best Match` relevance sorting | Public |
| `GET` | `/works/:slug` | Work summary, structured tags, anonymous vibe box, chapter list, and `"More Like This"` recommendations | Age-Gate Interstitial (`403`) on adult works |
| `GET` | `/works/:slug/recommendations` | HTMX partial for `"More Like This"` (`Same Fandom`, `With Crossovers`, `Crossovers Only`) | Age Gate on adult works |
| `POST` | `/works/:slug/vibe-vote` | Submit optional, cryptographically anonymous mood/pacing impression | Authenticated |
| `POST` | `/recommendations/:work_id/dismiss` | Dismiss a recommended or stale-reminder work (`"Not for me"`) | Authenticated |
| `GET` | `/about/recommendations` | Public transparency explainer for recommendation signals, weights, local embeddings, and live Phase 3 PMI status | Public |
| `GET` | `/works/:slug/like-button` | Ephemeral signed like button (Proof-of-Reading gate) | Public (10-min HMAC) |
| `POST` | `/works/:slug/like` | Submit story like (Subnet limiting & LocalStorage persistence) | Ephemeral Token or Session |
| `POST` | `/works/:slug/view` | Record story view (Redis-buffered, privacy-preserving) | Engagement Token or Session |
| `GET` | `/works/:slug/chapters/:seq` | Chapter reader with sanitized HTML | Age-Gate Interstitial (`403`) on adult works |
| `GET` | `/works/:slug/export/epub` | HTTP 307 redirect to 10-min S3 presigned URL (or queues worker) | Public / Rate-limited |
| `GET` | `/works/:slug/export/pdf` | HTTP 307 redirect to 10-min S3 presigned URL (or queues worker) | Public / Rate-limited |
| `POST` | `/works/:slug/export/:format/generate` | Trigger EPUB/PDF compile worker job | Authenticated |
| `GET` | `/works/:slug/export-status` | HTMX endpoint for polling export compilation status | Public |
| `GET` | `/fandoms` | Browse catalog of fandoms | Public |
| `GET` | `/fandoms/:slug` | Fandom universe overview and story index | Public |
| `GET` / `POST` | `/login` | User login form & session generation | Public |
| `GET` / `POST` | `/register` | User registration form (with Edge Country) | Public |
| `GET` | `/logout` | Clears active session & cookie | Authenticated |
| `GET` / `POST` | `/profile` | User profile, bio, reading shelf (with stale-reading reminders), likes library, and preferences | Authenticated |
| `GET` | `/users/:username/likes` | Public curated favorites collection (if enabled) | Public (if `likes_list_public`) |
| `GET` | `/users/:username/reading-list` | Public reading shelf & progress list (if enabled) | Public (if `reading_list_public`) |
| `POST` | `/profile/clear-reading-history` | Clears user's entire reading history | Authenticated |
| `POST` | `/reports` | Submit content/user complaint to hybrid helpdesk pipeline (optional Turnstile) | Authenticated |
| `POST` | `/author/become-author` | Promotes reader account to author privileges | Authenticated |
| `GET` | `/author/dashboard` | Author Studio dashboard with stats & works | Author / Admin |
| `GET` / `POST` | `/author/works/new` | Create draft work (including optional Mood, Pacing & Focus) | Author / Admin |
| `GET` / `POST` | `/author/works/:id/edit` | Edit story metadata, tags, mood/pacing, and rating | Author / Owner |
| `POST` | `/author/works/:id/delete` | Delete story | Author / Owner |
| `GET` | `/author/works/:id/chapters` | Author Studio chapter list | Author / Owner |
| `GET` / `POST` | `/author/works/:id/chapters/new` | Add new chapter & upload payload | Author / Owner |
| `GET` / `POST` | `/author/works/:id/chapters/:seq/edit` | Edit chapter title & content | Author / Owner |
| `POST` | `/author/works/:id/chapters/:seq/delete` | Delete chapter | Author / Owner |
| `GET` | `/legal/privacy` | Privacy Policy (GDPR / Ban List disclosure) | Public |
| `GET` | `/legal/tos` | Terms of Service (Plagiarism / Tags policy) | Public |
| `GET` | `/robots.txt`, `/sitemap*.xml` | Crawler directives and Redis-cached XML sitemaps | Public |
| `GET` | `/.well-known/*` | Discovery & security endpoints (`security.txt`, `pgp-key.txt`, `openid-configuration`, `jwks.json`, `webfinger`, app links) | Public |
| `GET` | `/docs` / `/api/docs` | Interactive OpenAPI 3.1 Swagger UI | Public |

### Admin & Moderation Backend Endpoints (`:8081`)
UI routes are guarded by Cloudflare Access Zero Trust JWT assertions (`Cf-Access-Jwt-Assertion`) and same-origin CSRF middleware; helpdesk macro webhooks are authenticated via HMAC-SHA256 payload signatures (`X-Helpdesk-Signature` / `X-Webhook-Signature`).

| Method | Endpoint | Description | Auth Requirement |
| :--- | :--- | :--- | :--- |
| `GET` | `/` | Moderation overview, platform metrics & recent audit log | Staff (Moderator / Admin) |
| `GET` | `/reports` | Reports triage queue with plagiarism similarity & trust scores | Staff (Moderator / Admin) |
| `POST` | `/reports/:id/dismiss` | Dismiss a reported complaint and log audit entry | Staff (Moderator / Admin) |
| `POST` | `/reports/:id/quarantine` | Quarantine reported work and log audit entry | Staff (Moderator / Admin) |
| `GET` | `/audit-logs` | Paginated immutable moderation audit log | Staff (Moderator / Admin) |
| `GET` | `/users` | Paginated user management, identity inspection & reporter trust/abuse scores | Staff (Moderator / Admin) |
| `POST` | `/users/:id/role` | Promote/demote user role | Admin |
| `POST` | `/users/:id/ban` | Ban (`ban` or `ban_and_nuke`) user and cryptographically hash identity | Staff (Moderator / Admin) |
| `POST` | `/users/:id/unban` | Unban user and restore active account status | Staff (Moderator / Admin) |
| `GET` | `/recommendations` | Recommendation engine diagnostics: semantic coverage, Phase 3 readiness bars & Live vs. Shadow PMI Top-5 inspector | Staff (Moderator / Admin) |
| `POST` | `/recommendations/gate-mode` | Switch Phase 3 PMI gate mode (`shadow` / `auto` / `disabled`) | Staff (Moderator / Admin) |
| `POST` | `/recommendations/recompute-pmi` | Enqueue immediate `ComputeRecommendationPmi` worker batch job | Staff (Moderator / Admin) |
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
| `GET` | `/api/v1/works` | List / search published works | Filtered for unverified |
| `POST` | `/api/v1/works` | Create a new work | Authenticated |
| `GET` | `/api/v1/works/:id` | Get work metadata | Age Gate on adult works |
| `GET` | `/api/v1/works/:id/recommendations` | Explainable `"More Like This"` recommendations (`mode`, `limit`) | Age Gate filtered |
| `GET` | `/api/v1/works/:id/vibe` | Public work mood/pacing profile & aggregated anonymous reader tallies | Public |
| `POST` | `/api/v1/works/:id/vibe-vote` | Submit optional, cryptographically anonymous reader mood/pacing impression | Bearer Token / Session |
| `POST` | `/api/v1/recommendations/:id/dismiss` | Dismiss a recommended work (`"Not for me"`) | Bearer Token / Session |
| `GET` | `/api/v1/recommendations/for-you` | Personalized multi-cluster `"For You"` taste shelves & stale reminders | Bearer Token / Session |
| `GET` | `/api/v1/recommendations/status` | Public live status of embedding coverage & Phase 3 PMI gate | Public |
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
| `GET` | `/api/v1/tags/search` | Live autocomplete search across fandoms, global tags, and scoped tags | Public |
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
