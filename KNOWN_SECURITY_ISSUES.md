# Known Security Advisories & Dependencies

This document provides architectural transparency regarding security advisories and unmaintained dependency warnings currently tracked in the **FF2K** repository.

These advisories stem from upstream or transitive dependencies (specifically `typst`, disabled optional drivers in `sqlx`, `askama_derive`, `aws-smithy-*`, and `chrono`) that cannot be patched directly without upstream releases or major breaking migrations.

To ensure CI pipeline predictability while preventing new vulnerabilities, these specific advisories are tracked in `.cargo/audit.toml` and `deny.toml`.

---

## 1. Vulnerability Advisories

### 1.1 `quick-xml` (via Typst)
- **Crate:** `quick-xml` v0.38.4
- **Advisories:**
  - **[RUSTSEC-2026-0194](https://rustsec.org/advisories/RUSTSEC-2026-0194)**: Quadratic run time when checking a start tag for duplicate attribute names (Severity: 7.5 High).
  - **[RUSTSEC-2026-0195](https://rustsec.org/advisories/RUSTSEC-2026-0195)**: Unbounded namespace-declaration allocation in `NsReader` enables memory-exhaustion denial of service (Severity: 7.5 High).
- **Dependency Chain:**
  ```text
  export-engine -> typst-as-lib (0.16.0) -> typst (0.15.1) -> typst-library -> hayagriva (0.10.1) -> citationberg (0.7.0) -> quick-xml (0.38.4)
  ```
- **Remediation Status:** Requires `quick-xml` >= 0.41.0. `typst` 0.15.1 and `citationberg` 0.7.0 are currently on the latest available releases. An upstream bump in `citationberg` / `typst` is required.
- **Risk Assessment:** Typst compilation in FF2K runs in isolated export workers (`export-engine`) processing user stories into EPUB/PDF formats without parsing external untrusted XML directly.

### 1.2 `rsa` & `libsqlite3-sys` (Locked in `Cargo.lock` by Disabled SQLx Optional Drivers)
- **Crates & Advisories:**
  - `rsa` v0.9.10 — **[RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071)**: Marvin Attack: potential key recovery through timing sidechannels (Severity: 5.9 Medium).
  - `libsqlite3-sys` v0.30.1 — **[RUSTSEC-2026-0459](https://rustsec.org/advisories/RUSTSEC-2026-0459)**: C SQLite CVE-2026-119375 (Severity: 6.8 Medium).
- **Dependency Chain:**
  ```text
  Cargo.lock -> sqlx (0.8.6) -> sqlx-mysql (optional dep, disabled) -> rsa (0.9.10)
  Cargo.lock -> sqlx (0.8.6) -> sqlx-sqlite (optional dep, disabled) -> libsqlite3-sys (0.30.1)
  ```
- **Remediation Status:** Cargo resolves optional dependency metadata into `Cargo.lock` even when features are disabled (`cargo deny` does not flag either crate because it evaluates the active feature graph). FF2K exclusively enables `sqlx` with `default-features = false` and `postgres`; neither `sqlx-mysql` nor `sqlx-sqlite` is compiled or linked into any binary.
- **Risk Assessment:** Zero runtime risk as neither crate is part of the compiled artifacts.

---

## 2. Unmaintained Crate Warnings

The following upstream / transitive dependencies are flagged as unmaintained in the RustSec advisory database (no active CVEs):

| Crate | Version | Advisory ID | Parent / Consumer | Status / Alternative |
| :--- | :--- | :--- | :--- | :--- |
| `basic-toml` | `0.1.10` | RUSTSEC-2026-0374 | `askama_derive` `0.12.5` (proc-macro) | Compile-time template config parser only; resolved when upgrading `askama` |
| `bincode` | `1.3.3` | RUSTSEC-2025-0141 | `typst` -> `syntect` | Stable v1 serde deserializer |
| `chrono` | `0.4.46` | RUSTSEC-2026-0543 | Core datetime (`sqlx`, models) | Evaluating long-term migration to `jiff` / `time` |
| `paste` | `1.0.15` | RUSTSEC-2024-0436 | `typst` -> `hayagriva` | Feature-complete macro utility |
| `pin-utils` | `0.1.1` | RUSTSEC-2026-0441 | `aws-smithy-*` (`aws-sdk-s3`) | Awaiting upstream AWS SDK replacement with `core::pin::pin!` |
| `rustybuzz` | `0.20.1` | RUSTSEC-2026-0206 | `typst` text shaping | Upstream Typst migrating to `harfrust` |
| `ttf-parser` | `0.25.1` | RUSTSEC-2026-0192 | `typst` font processing | Upstream Typst migrating to `skrifa` |
| `unsafe-libyaml` | `0.2.11` | RUSTSEC-2024-0449 | `typst` -> `hayagriva` -> `serde_yaml` | Transitive YAML parser in bibliography engine |
| `yaml-rust` | `0.4.5` | RUSTSEC-2024-0320 | `typst` -> `syntect` | Transitive YAML syntax parser |

---

## 3. Recently Resolved Advisories

- **`jsonwebtoken` v9.3.1 (CVE-2026-25537 / GHSA-h395-gr6q-cpjc):** Upgraded `jsonwebtoken` to `10.4.0` (`features = ["aws_lc_rs"]`, reusing `aws-lc-rs`) and removed the unused `jsonwebtoken` dependency from `crates/backend/Cargo.toml`.
- **`zip` v2.4.2 (yanked / 6 CVEs including RUSTSEC-2026-0367, 0368, 0369, 0429, 0545, 0548) & `zip` v9.0.4 (RUSTSEC-2026-0548):** Upgraded `utoipa-swagger-ui` to `10.0.2` (`vendored`, served via direct Axum 0.7 adapter) and updated `zip` to `9.9.0`, eliminating `zip` 2.x entirely.
- **`proc-macro-error2` v2.0.1 (RUSTSEC-2026-0173):** Upgraded `validator` to `0.21.0` (`validator_derive` `0.20.1` uses `proc-macro-error3`).
- **`crypto-bigint` v0.5.5 (RUSTSEC-2026-0387):** Removed unused `sigv4a` feature from `aws-sdk-s3` (standard S3/MinIO uses SigV4).
- **Direct & transitive security patches:** Updated `ammonia` (`4.2.6`, fixing RUSTSEC-2026-0373 & 0533), `serde_json` (`1.0.157`, fixing RUSTSEC-2026-0649, 0650 & 0659), `url` (`2.5.9`, fixing RUSTSEC-2026-0592), `rustls-webpki` (`0.103.17`, fixing RUSTSEC-2026-0382), `ctutils` (`0.4.9`, fixing RUSTSEC-2026-0385), `rustix` (`1.1.6`, fixing RUSTSEC-2026-0486), and `tokio` (`1.54.2`, fixing RUSTSEC-2026-0386).

---

## 4. Maintenance Policy

1. **Mandatory Audits in CI:** Both `cargo audit` and `cargo deny check advisories` run as required CI checks on every PR and branch push.
2. **Review on Upstream Bumps:** When upgrading `typst-as-lib`, `askama`, `sqlx`, or `aws-sdk-s3`, audit configurations must be reviewed and resolved advisories removed from `.cargo/audit.toml` and `deny.toml`.
