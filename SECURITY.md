# Security Policy

## Supported Versions

Security fixes are backported to the latest minor release line of Cadastrum once released.

## Reporting a Vulnerability

Please **do not** open public GitHub issues for security vulnerabilities (especially credential leakage, SQL/LDAP injection, SSRF in source connectors, or snapshot tampering).

Instead, report vulnerabilities privately to **security@convexio.de** with:

- Affected Cadastrum version and configuration (with secrets redacted)
- Steps to reproduce or a minimal failing test case
- Expected vs. actual security behavior

We acknowledge reports within 48 hours and aim to release coordinated fixes promptly.

## Security Design Principles

- **Read-only source credentials:** Connectors require read-only access to upstream systems and never store raw credentials in snapshots or enrichment outputs.
- **Fail-closed blast-radius guards:** Truncated, unreachable, or anomalous connector runs leave the active snapshot untouched.
- **Memory-safe & minimal runtime:** Built in Rust with `rustls` (zero OpenSSL), running in non-root (`65532:65532`) distroless containers.
