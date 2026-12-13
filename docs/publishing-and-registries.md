---
title: Package Registries & Trusted Publishing
description: How to claim and publish Oxium across crates.io, npm (npmjs.com), and PyPI using GitHub OIDC Trusted Publishing or local CLI tokens.
---

# Package Registries & Trusted Publishing

Oxium is structured for automated, zero-secret **GitHub Actions OIDC Trusted Publishing** (via [`.github/workflows/publish-registries.yml`](../.github/workflows/publish-registries.yml)) as well as local CLI publishing (via [`./scripts/publish-registries.sh`](../scripts/publish-registries.sh)).

## Registry Package Names

| Ecosystem | Package(s) | Install Command |
| :--- | :--- | :--- |
| **Rust (`crates.io`)** | [`oxium-cli`](https://crates.io/crates/oxium-cli) (`oxium` binary), [`oxium-sdk`](https://crates.io/crates/oxium-sdk), [`oxium-core`](https://crates.io/crates/oxium-core), [`oxium-protocol`](https://crates.io/crates/oxium-protocol), [`oxium-netmock`](https://crates.io/crates/oxium-netmock), [`oxium-adb`](https://crates.io/crates/oxium-adb), [`oxium-ios`](https://crates.io/crates/oxium-ios), [`oxium-recorder`](https://crates.io/crates/oxium-recorder), [`oxium-reporter`](https://crates.io/crates/oxium-reporter), [`oxium-mcp`](https://crates.io/crates/oxium-mcp) | `cargo install oxium-cli` / `cargo add oxium-sdk` |
| **TypeScript / Node.js (`npmjs.com`)** | [`oxium`](https://www.npmjs.com/package/oxium) | `npm install -D oxium vitest` |
| **Python (`pypi.org`)** | `oxium` | `pip install oxium` / `uv add --dev oxium` |

*(Note: Bare `crates.io/crates/oxium` was pre-occupied on `crates.io` by an unrelated crate; `oxium-cli` installs the `oxium` executable binary and `oxium-sdk` provides the umbrella Rust library crate.)*

---

## Option A: GitHub Actions OIDC / Automated Publishing (Recommended)

1. **`crates.io` (All 10 `oxium-*` Crates Live):**
   - All 10 `oxium-*` crates are published and claimed on `crates.io` in topological dependency order (`oxium-protocol` -> `oxium-adb` -> `oxium-ios` -> `oxium-netmock` -> `oxium-recorder` -> `oxium-reporter` -> `oxium-core` -> `oxium-mcp` -> `oxium-cli` -> `oxium-sdk`).
   - Enable **Trusted Publishing** on each crate (`Settings -> Trusted Publishing -> GitHub`, Repository: `mstieblov/oxium`, Workflow: `publish-registries.yml`) or keep `CARGO_REGISTRY_TOKEN` (`publish-update` scope) in GitHub Actions secrets.
   - Both `publish-registries.yml` and `./scripts/publish-registries.sh` query `https://crates.io/api/v1/crates/<crate>/<version>` before uploading, making multi-crate releases idempotent and automatically resilient to `429 Too Many Requests` rate-limit windows.
2. **`npmjs.com` (`oxium`):**
   - Log in at **https://www.npmjs.com**, create an Automation Access Token (or Granular Access Token with publish rights), and add it as GitHub Secret `NPM_TOKEN` (or run `cd packages/oxium && npm login && npm publish --access public` once, then configure npm Trusted Publisher for `mstieblov/oxium` workflow `publish-registries.yml`).
3. **`pypi.org` (`oxium`):**
   - Log in at **https://pypi.org/manage/account/publishing/** -> **Add a new pending publisher**:
     - PyPI Project Name: `oxium`
     - Owner: `mstieblov`
     - Repository: `oxium`
     - Workflow name: `publish-registries.yml`
   - No API token is needed — PyPI mints OIDC credentials even for the initial `v0.1.0` publish!
4. **Trigger Publish:**
   - Go to **GitHub Actions -> Publish Registries (crates.io, npm, PyPI) -> Run workflow** (or push a version tag `git tag v0.1.0 && git push origin v0.1.0`).

---

## Option B: Local One-Command Publish

```bash
# 1. Validate all 10 Rust crate tarballs, npm tarball, and Python sdist locally
./scripts/publish-registries.sh --dry-run

# 2. Authenticate once locally & publish live
cargo login
npm login
./scripts/publish-registries.sh
```
