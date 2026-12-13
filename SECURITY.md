# Security Policy

## Supported Versions

Oxium follows Semantic Versioning. Security fixes are released on the active minor release line:

| Version | Supported |
| :--- | :--- |
| `0.1.x` (`main`) | Yes |
| `< 0.1.0` | No |

## Reporting a Vulnerability (Private Disclosure)

**Please do NOT report undisclosed security vulnerabilities through public GitHub Issues, Discussions, or Pull Requests.**

Instead, submit a confidential report directly via **GitHub Private Vulnerability Reporting**:

- **Report privately:** https://github.com/mstieblov/oxium/security/advisories/new

### What to Include

- Affected crate, SDK, or daemon (`oxium-protocol`, `oxium-netmock`, `oxium-adb`, `oxium-ios`, `oxium-py`, `oxium-node`, `oxium-mcp`, or device micro-daemons).
- Minimal reproduction steps, proof-of-concept payload, or malformed wire frame / HTTP payload.
- Impact assessment (e.g., FFI memory unsafety, arbitrary file write, non-loopback proxy exposure, MITM certificate leakage, or CI/CD supply-chain exposure).

### Coordinated Disclosure Timeline

- **Initial acknowledgment:** Target within **48–72 hours**.
- **Triage & remediation plan:** Target within **7 days**.
- **Fix & advisory publication:** Once a patched version is published to crates.io, npm, PyPI, and GitHub Releases, we will publish a coordinated GitHub Security Advisory (GHSA) crediting the reporter (unless anonymity is requested).

## Security Scope & Threat Model

Oxium is a local/CI mobile automation and MITM network-testing engine. The following boundaries are treated as security-critical:

1. **Untrusted Wire & Network Inputs (`oxium-protocol`, `oxium-netmock`):**
   - Malformed `FrameHeader` / `FlatUiNode` frames, oversized payloads exceeding `MAX_FRAME_PAYLOAD_BYTES`, or adversarial HTTP/WebSocket frames must return typed `Result<_, OxiumError>` without panicking, exhausting unbounded memory, or triggering undefined behavior across FFI (`oxium-py`, `oxium-node`).
2. **MITM Root CA & Proxy Isolation (`oxium-netmock`):**
   - Generated MITM Root CA private keys must remain local to the host user's protected cache directory with restrictive filesystem permissions and must never be committed, logged, or bound to non-designated interfaces by default.
3. **Supply-Chain & Credential Hygiene:**
   - All commits and pull requests are scanned for secrets via `.githooks/pre-commit`, `.githooks/pre-push`, `scripts/scan-secrets.py`, and GitHub Secret Scanning Push Protection.
