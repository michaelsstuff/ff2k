# Known Security Advisories & Dependencies

This document provides architectural transparency regarding security advisories and unmaintained dependency warnings currently tracked in the **FF2K** repository.

These advisories stem from deep transitive dependencies of third-party libraries (specifically `typst` and AWS SDK crates) that cannot be updated directly or patched without breaking changes until newer upstream releases become available.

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

### 1.2 `h2` (via AWS SDK)
- **Crate:** `h2` v0.3.27
- **Advisory:**
  - **[RUSTSEC-2026-0258](https://rustsec.org/advisories/RUSTSEC-2026-0258)**: Unbounded empty DATA frames.
- **Dependency Chain:**
  ```text
  backend / worker / shared -> aws-sdk-s3 (1.x) -> aws-smithy-runtime -> aws-smithy-http-client -> hyper (0.14.32) -> h2 (0.3.27)
  ```
- **Remediation Status:** Solution requires `h2` >= 0.4.16. `hyper` 0.14 is pinned to `h2` 0.3.x. The AWS SDK for Rust legacy HTTP client runtime relies on `hyper` 0.14.
- **Risk Assessment:** `h2` is only used for outbound HTTP/2 client connections to AWS / MinIO S3 object storage endpoints, not for receiving inbound client traffic.

### 1.3 `rustls-webpki` (via AWS SDK / Hyper-Rustls)
- **Crate:** `rustls-webpki` v0.101.7
- **Advisories:**
  - **[RUSTSEC-2026-0099](https://rustsec.org/advisories/RUSTSEC-2026-0099)**: Name constraints were accepted for certificates asserting a wildcard name.
  - **[RUSTSEC-2026-0104](https://rustsec.org/advisories/RUSTSEC-2026-0104)**: Reachable panic in certificate revocation list parsing.
  - **[RUSTSEC-2026-0098](https://rustsec.org/advisories/RUSTSEC-2026-0098)**: Name constraints for URI names were incorrectly accepted.
- **Dependency Chain:**
  ```text
  backend / worker / shared -> aws-sdk-s3 -> aws-smithy-http-client -> hyper-rustls (0.24.2) -> rustls (0.21.12) -> rustls-webpki (0.101.7)
  ```
- **Remediation Status:** Solution requires `rustls-webpki` >= 0.103.12. `rustls` 0.21 is pinned to `rustls-webpki` 0.101.x.
- **Risk Assessment:** Used strictly for outbound TLS connections to configured S3 endpoints. In local dev and self-hosted deployments, connections typically target internal MinIO instances.

### 1.4 `rsa` (Locked in Cargo.lock by SQLx Optional Drivers)
- **Crate:** `rsa` v0.9.10
- **Advisory:**
  - **[RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071)**: Marvin Attack: potential key recovery through timing sidechannels (Severity: 5.9 Medium).
- **Dependency Chain:**
  ```text
  Cargo.lock -> sqlx -> sqlx-mysql (optional dep) -> rsa (0.9.10)
  ```
- **Remediation Status:** No upstream fix is available for `rsa` 0.9.10. While `sqlx` includes `sqlx-mysql` in its lockfile registry metadata, FF2K exclusively connects to PostgreSQL via `sqlx-postgres`. `sqlx-mysql` is neither compiled nor linked into the binary targets.
- **Risk Assessment:** Zero runtime risk as the crate is not part of the compiled artifacts.

---

## 2. Unmaintained Crate Warnings

The following transitive dependencies are flagged as unmaintained in the advisory database:

| Crate | Version | Advisory ID | Parent / Consumer | Status / Alternative |
| :--- | :--- | :--- | :--- | :--- |
| `bincode` | `1.3.3` | RUSTSEC-2025-0141 | Deep transitive dependency | Stable v1 serde deserializer, no active CVE |
| `paste` | `1.0.15` | RUSTSEC-2024-0436 | Macro utility | Feature-complete macro utility |
| `proc-macro-error2` | `2.0.1` | RUSTSEC-2026-0173 | Derive macro diagnostics | Stable macro error reporter |
| `rustybuzz` | `0.20.1` | RUSTSEC-2026-0206 | `typst` text shaping | Upstream Typst will migrate to `harfrust` |
| `ttf-parser` | `0.25.1` | RUSTSEC-2026-0192 | `typst` font processing | Upstream Typst will migrate to `skrifa` |
| `yaml-rust` | `0.4.5` | RUSTSEC-2024-0320 | `typst` -> `syntect` | Transitive YAML syntax parser |

---

## 3. Maintenance Policy

1. **Mandatory Audits in CI:** Both `cargo audit` and `cargo deny check advisories` run as required CI checks on every PR and branch push.
2. **Review on Upstream Bumps:** When upgrading `typst-as-lib` or `aws-sdk-s3`, audit configurations must be reviewed and resolved advisories removed from `.cargo/audit.toml` and `deny.toml`.
