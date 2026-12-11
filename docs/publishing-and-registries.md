---
title: Package Registries & Trusted Publishing
description: How to claim and publish Oxium across crates.io, npm (npmjs.com), and PyPI using GitHub OIDC Trusted Publishing or local CLI tokens.
---

# Package Registries & Trusted Publishing

Oxium is structured for automated, zero-secret **GitHub Actions OIDC Trusted Publishing** (via [`.github/workflows/publish-registries.yml`](../.github/workflows/publish-registries.yml)) as well as local CLI publishing (via [`./scripts/publish-registries.sh`](../scripts/publish-registries.sh)).

## Registry Package Names

| Ecosystem | Package(s) | Install Command |
| :--- | :--- | :--- |
| **Rust (`crates.io`)** | `oxium-cli` (`oxium` binary), `oxium-sdk`, `oxium-core`, `oxium-protocol`, `oxium-netmock`, `oxium-adb`, `oxium-ios`, `oxium-recorder`, `oxium-reporter`, `oxium-mcp` | `cargo install oxium-cli` / `cargo add oxium-sdk` |
| **TypeScript / Node.js (`npmjs.com`)** | `oxium` | `npm install -D oxium vitest` |
| **Python (`pypi.org`)** | `oxium` | `pip install oxium` / `uv add --dev oxium` |

*(Note: Bare `crates.io/crates/oxium` was pre-occupied on `crates.io` by an unrelated crate; `oxium-cli` installs the `oxium` executable binary and `oxium-sdk` provides the umbrella Rust library crate.)*

---

## Option A: GitHub Actions OIDC / Automated Publishing (Recommended)

1. **`crates.io` (GitHub Linked Account):**
   - For the **very first publish** of a brand-new crate name on `crates.io`, generate an API token at **https://crates.io/settings/tokens** (scope: `publish-new` + `publish-update`) and add it as a GitHub Repository Secret named `CARGO_REGISTRY_TOKEN` in `https://github.com/mstieblov/oxium/settings/secrets/actions` (or run `cargo login <TOKEN> && ./scripts/publish-registries.sh` locally once).
   - Once the 10 `oxium-*` crates exist on `crates.io`, enable **Trusted Publishing** on each crate (`Settings -> Trusted Publishing -> GitHub`, Repository: `mstieblov/oxium`, Workflow: `publish-registries.yml`) and remove `CARGO_REGISTRY_TOKEN` — future releases authenticate via short-lived OIDC tokens automatically!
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
