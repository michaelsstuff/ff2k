Here is the updated Master Technical Specification. I have added a new subsection for the **Cryptographic Ban List** (explaining how to handle Apple/Google identifiers) and integrated the mandatory **Legal Policies** into the compliance section.

---

# Master Technical Specification & Implementation Prompt: High-Performance Fanfiction Platform

**Target Audience:** AI Coding Agent / Rust Engineering Team
**Project Type:** High-performance, SSR-first fanfiction platform with native mobile APIs and an open developer ecosystem.

---

## 1. Core Technology Stack

* **Web Server & API Engine:** Rust + `tokio` + `axum` + `tower`
* **Web Frontend (SSR):** `askama` (compile-time HTML templates) + `htmx` (dynamic fragments) + `alpine.js` (lightweight client state)
* **Mobile Clients:** Native iOS (SwiftUI) & Android (Jetpack Compose)
* **Primary Database:** PostgreSQL (via `sqlx` async) - *Strictly relational models, no raw text blobs.*
* **In-Memory Store:** Redis (Sessions, Rate-Limiting, Job Queues, Guest Metrics)
* **Blob Storage:** S3-Compatible / MinIO (Chapter HTML blobs, EPUB/PDF exports, WebP Cover Art)
* **Edge & Security:** Cloudflare (Edge CDN caching, Turnstile anti-bot, IP Geo-headers, Edge Workers for auth)

---

## 2. Infrastructure & System Topology

The architecture separates metadata (PostgreSQL) from large textual payloads (S3 blobs). Read operations bypass the origin database via Edge Caching, using composite cache keys to safely serve age-restricted content on clean URLs.

* **Axum Node (Monolith):** Handles SSR web routes, JSON REST API, and native Developer API management.
* **Rust Background Worker Node:** Consumes Redis queues for EPUB/PDF compilation, image resizing (WebP conversion), automated plagiarism fingerprinting, and fan-out notifications (Emails, APNs, FCM).
* **Search Engine:** External dedicated full-text search instance (Tantivy or Meilisearch) synced asynchronously.

---

## 3. Data Models & Roles

### 3.1 User & Role Hierarchy

* **Roles:** `reader` (default), `author` (publishes works), `moderator` (handles reports), `admin`.
* **Identities:** Decoupled identity tracking supporting Email/Password, Sign in with Apple, and Sign in with Google.
* **Account Deletion:** Users may strictly Hard Delete (cascade) or Orphan (pseudonymize to a system `Anonymous` account).

### 3.2 Content & Collaboration Model

* **Series:** Ordered containers capable of hosting single-author or multi-author works.
* **Works:** Contains metadata, summary, rating, structured tags, and cover image. *(Note: Conversational tags are banned. Authors must use a dedicated "Author's Note" rich-text field.)*
* **Chapters:** S3 storage pointers (`/chapters/{work_id}/{chapter_id}.html`), word counts, and sequence order.
* **Collaboration State Machine:** Invitations (`pending` -> `accepted` / `rejected`) govern co-authorship and multi-author series inclusion.

---

## 4. Tag Taxonomy & Indexing Engine

To prevent "tag explosion" and ensure highly performant search filtering, the platform utilizes a strictly typed, dual-layer tagging architecture.

* **Global Tags (Locked/Curated):** Categories (Genres), Flavors (Tropes/Tones), Warnings.
* **Scoped Tags (Semi-Open):** Characters and Relations. These are strictly tied as children to a parent **Fandom** (Admin-approved root tags).
* **Alias System:** Authors typing an alias (e.g., "Ani/Padme") are silently mapped to canonical tags ("Anakin Skywalker / Padmé Amidala") by the backend to ensure a perfectly normalized database.

---

## 5. Security, Age-Gating, Compliance & Legal

### 5.1 Legal & Policy Requirements

To operate legally and enforce moderation, the platform requires explicitly defined policies linked during registration:

* **Privacy Policy:** Must detail GDPR data minimization, the usage of edge CDN geolocation, token lifetimes, and how Apple/Google OAuth data is handled.
* **Usage Policy / Terms of Service (ToS):** Must explicitly define plagiarism boundaries, ban automated scraping/spam, and outline community conduct. This serves as the legal bedrock for issuing account bans, content takedowns, and rejecting false DMCA claims.

### 5.2 Registration, Regional Logic & App Store Rules

* **Edge Geo-Detection:** Cloudflare injects `CF-IPCountry`. Axum pre-selects the country on the `/register` dropdown.
* **EU eIDAS 2.0 Readiness:** Optional OID4VP endpoint allows EU users to cryptographically prove age via the EUDI wallet.
* **App Store Rules (Web-Toggle Pattern):** The native API hides Explicit works by default. Users receive an in-app prompt to manage adult preferences via the web.

### 5.3 Age-Gated Content & Edge Caching

* **Clean URL Edge Caching:** Adult content is served from the CDN edge via Composite Cache Keys combining the clean URL and an edge-validated HMAC age-token header.
* **Machine-Readable Tags:** Serve `/age-de.xml` in the root. Explicit routes return `Age: 18` and `PICS-Label` HTTP headers.

---

## 6. Developer API Platform (Axum Native)

* **Endpoints:** Mounted under `/api/v1/*` (JSON REST) with open CORS.
* **Authentication:** Personal Access Tokens (PATs) and standard OAuth2 for third-party apps.
* **Strict Compliance Pass-Through:** Third-party API clients are bound to the granting user's age-verified status. Unverified tokens querying explicit works return `403 AGE_VERIFICATION_REQUIRED`.
* **Rate Limiting:** Redis token-bucket middleware (Tiered for Anonymous vs. Authenticated).
* **Documentation:** Compile-time OpenAPI 3.1 specifications via `utoipa`.

---

## 7. Subsystems & Background Workflows

### 7.1 Fraud, Plagiarism & Moderation Pipeline

* **Text Fingerprinting:** Background workers generate MinHash/LSH signatures on publish. >90% similarity halts publication; 40-80% alerts the moderation queue.
* **Dispute Tools:** Moderator diff-viewers, exact upload timestamps, and a penalty ladder (Strike -> Demotion -> Ban).

### 7.2 Cryptographic Ban List (GDPR Compliant)

To permanently ban bad actors without permanently storing their Personally Identifiable Information (PII), the system uses a **Peppered HMAC Ban List**:

* **Email/Password Users:** Hash the normalized email address using a secret server-side pepper (`HMAC_SHA256(email, PEPPER)`).
* **Apple & Google OAuth Users:** Both Apple and Google provide a stable, unique Subject Identifier (`sub`) for the user that remains constant even if they change their email or use Apple's "Hide My Email" relay. Hash this identifier: `HMAC_SHA256(provider_sub_id, PEPPER)`.
* *Workflow:* When a user is banned, their hashed identifier is added to the ban list and their raw account data is deleted. If they attempt to re-register via Email, Google, or Apple, the system hashes the incoming identity, finds a match on the ban list, and silently rejects the registration.

### 7.3 Notifications & Messaging

* **Subscriptions:** Granular following of Works, Series, or Authors.
* **Async Mailbox:** Threaded, asynchronous direct messages.
* **Delivery Fan-Out:** Axum pushes events to Redis; workers deduplicate subscribers and dispatch to APNs (iOS), FCM (Android), Email, and in-app feeds.

### 7.4 Authoring & Storage

* **Editor:** WYSIWYG emitting HTML, sanitized strictly via `ammonia`.
* **Asset Storage:** HTML chapters saved to S3. EPUB/PDF generated via async background workers.

---

## 8. AI Implementation Instructions

**To the AI Developer:** You are tasked with implementing the backend for this system. Proceed systematically according to the following phases. Do not implement everything at once. Await confirmation after completing each phase.

**Phase 1: Project Scaffolding & Database Schema**

1. Initialize the Rust project with Cargo. Configure workspaces (`backend`, `worker`, `shared`).
2. Write the complete PostgreSQL schema migrations. Ensure tags are split into global fixed entities and scoped Fandom/Character/Relation entities with self-referencing alias structures. Cover Users, Tokens, Series, Works, Chapters, Comments, PMs, Subscriptions, and the Cryptographic Ban List.
3. Configure the PostgreSQL connection pool and environment loading.

**Phase 2: Core Domain & Axum Routing**

1. Set up the `axum` Router structure separating Web (SSR via `askama`) and API (`/api/v1/`).
2. Implement custom extractors for Sessions, Developer API Bearer Tokens, and Edge CDN Country headers.
3. Implement the Error handling enum (`AppError`).

**Phase 3: Auth, Access Control & Developer API**

1. Implement registration (DOB validation, Ban List checking), login, and password reset.
2. Build the `AgeGate` middleware to intercept requests to explicit works.
3. Implement API token scope validation middleware for the Developer API.
4. Scaffold the `utoipa` OpenAPI documentation block.

**Phase 4: Content Mutators, Tagging & S3 Integration**

1. Implement the Work and Chapter creation handlers, applying the Tag Taxonomy rules (enforcing limits on Categories/Flavors, resolving Character aliases to Canonical IDs).
2. Implement `ammonia` HTML sanitization and word count calculation.
3. Write the S3 client wrapper for uploading/fetching HTML blobs.
4. Implement the async job dispatcher pushing tasks to the Redis queue.

**Phase 5: Background Workers**

1. Scaffold the worker loop consuming Redis queues.
2. Implement the Plagiarism fingerprinting stub.
3. Implement the Notification fan-out query logic (resolving subscribers to email/push payloads).