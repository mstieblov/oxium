---
title: Package Registries & Trusted Publishing
description: How to claim and publish Oxium across crates.io, npm (npmjs.com), PyPI, and GitHub Container Registry (GHCR) using GitHub OIDC Trusted Publishing or local CLI tokens.
---

# Package Registries & Trusted Publishing

Oxium is structured for automated, zero-secret **GitHub Actions OIDC Trusted Publishing** (via [`.github/workflows/publish-registries.yml`](../.github/workflows/publish-registries.yml)) as well as local CLI publishing (via [`./scripts/publish-registries.sh`](../scripts/publish-registries.sh)).

## Registry Package Names

| Ecosystem | Package(s) | Install Command |
| :--- | :--- | :--- |
| **Rust (`crates.io`)** | [`oxium-cli`](https://crates.io/crates/oxium-cli) (`oxium` binary), [`oxium-sdk`](https://crates.io/crates/oxium-sdk), [`oxium-core`](https://crates.io/crates/oxium-core), [`oxium-protocol`](https://crates.io/crates/oxium-protocol), [`oxium-netmock`](https://crates.io/crates/oxium-netmock), [`oxium-adb`](https://crates.io/crates/oxium-adb), [`oxium-ios`](https://crates.io/crates/oxium-ios), [`oxium-recorder`](https://crates.io/crates/oxium-recorder), [`oxium-reporter`](https://crates.io/crates/oxium-reporter), [`oxium-mcp`](https://crates.io/crates/oxium-mcp) | `cargo install oxium-cli` / `cargo add oxium-sdk` |
| **TypeScript / Node.js (`npmjs.com`)** | [`oxium`](https://www.npmjs.com/package/oxium) + 8 per-platform `optionalDependencies` (`oxium-linux-x64-gnu`, `oxium-linux-arm64-gnu`, `oxium-linux-x64-musl`, `oxium-linux-arm64-musl`, `oxium-darwin-arm64`, `oxium-darwin-x64`, `@oxium-rs/win32-x64-msvc`, `@oxium-rs/win32-arm64-msvc`) | `npm install -D oxium vitest` |
| **Python (`pypi.org`)** | `oxium` | `pip install oxium` / `uv add --dev oxium` |
| **Docker (`ghcr.io`)** | [`ghcr.io/mstieblov/oxium`](https://github.com/mstieblov/oxium/pkgs/container/oxium) (`linux/amd64`, `linux/arm64` Alpine CLI) | `docker pull ghcr.io/mstieblov/oxium:latest` |

*(Note: Bare `crates.io/crates/oxium` was pre-occupied on `crates.io` by an unrelated crate; `oxium-cli` installs the `oxium` executable binary and `oxium-sdk` provides the umbrella Rust library crate.)*

---

## Option A: GitHub Actions OIDC / Automated Publishing (Recommended)

1. **`crates.io` (All 10 `oxium-*` Crates Live):**
   - All 10 `oxium-*` crates are published and claimed on `crates.io` in topological dependency order (`oxium-protocol` -> `oxium-adb` -> `oxium-ios` -> `oxium-netmock` -> `oxium-recorder` -> `oxium-reporter` -> `oxium-core` -> `oxium-mcp` -> `oxium-cli` -> `oxium-sdk`).
   - Enable **Trusted Publishing** on each crate (`Settings -> Trusted Publishing -> GitHub`, Repository: `mstieblov/oxium`, Workflow: `publish-registries.yml`) or keep `CARGO_REGISTRY_TOKEN` (`publish-update` scope) in GitHub Actions secrets.
   - Both `publish-registries.yml` and `./scripts/publish-registries.sh` query `https://crates.io/api/v1/crates/<crate>/<version>` before uploading, making multi-crate releases idempotent and automatically resilient to `429 Too Many Requests` rate-limit windows.
2. **`npmjs.com` (`oxium` + `oxium-<triple>` platform packages):**
   - Prebuilt `napi-rs` addons are published as 8 per-platform `optionalDependencies` (`oxium-linux-x64-gnu`, `oxium-linux-arm64-gnu`, `oxium-linux-x64-musl`, `oxium-linux-arm64-musl`, `oxium-darwin-arm64`, `oxium-darwin-x64`, `@oxium-rs/win32-x64-msvc`, `@oxium-rs/win32-arm64-msvc`) before publishing `oxium` itself.
   - For the **initial** publish of any new `oxium-<triple>` package, set GitHub Secret `NPM_TOKEN` (Automation/Granular Access Token with publish rights) because npmjs.org OIDC Trusted Publishing can only be enabled after a package already exists.
   - Once published, enable Trusted Publishing on each package for `mstieblov/oxium` workflow `publish-registries.yml` and remove `NPM_TOKEN` (`publish-registries.yml` only exports `NODE_AUTH_TOKEN` when `NPM_TOKEN` is non-empty).
3. **`pypi.org` (`oxium`):**
   - Log in at **https://pypi.org/manage/account/publishing/** -> **Add a new pending publisher**:
     - PyPI Project Name: `oxium`
     - Owner: `mstieblov`
     - Repository: `oxium`
     - Workflow name: `publish-registries.yml`
   - No API token is needed — PyPI mints OIDC credentials even for the initial `v0.1.0` publish!
4. **GitHub Container Registry (`ghcr.io/mstieblov/oxium`):**
   - Built automatically by the `publish-docker` job in [`.github/workflows/release.yml`](../.github/workflows/release.yml) on **version tag pushes (`v*.*.*`)**—not `publish-registries.yml`. It reuses the prebuilt static `musl` Linux CLI binaries (`x86_64` and `aarch64`) with [`Dockerfile`](../Dockerfile).
   - Publishes a minimal multi-arch Alpine image (`linux/amd64`, `linux/arm64`) tagged with `<version>`, `<major>.<minor>`, and `latest` (non-prerelease tags only) using `GITHUB_TOKEN` (`packages: write`) with BuildKit OCI provenance and SBOM attestations enabled.
   - **One-time setup after the first push:** GitHub creates new GHCR packages as **private** by default even for public repos. Open **Package settings → Change visibility → Public** so unauthenticated `docker pull` works. *(Automated GHCR publishing starts with the first release tag pushed after `v0.11.0`.)*
5. **Trigger Publish:**
   - **crates.io, npm & PyPI:** Go to **GitHub Actions → Publish Registries (crates.io, npm, PyPI) → Run workflow** (or push a version tag `git tag v0.11.1 && git push origin v0.11.1`).
   - **GHCR Docker image:** Triggered only by pushing a version tag (`v*.*.*`) via [`.github/workflows/release.yml`](../.github/workflows/release.yml).
   - Prebuilt targets cover **Linux `x86_64`/`arm64` (`gnu` + `musl`)**, **macOS `arm64`/`x86_64`**, and **Windows `x86_64`/`arm64`** across CLI releases, PyPI wheels (`manylinux`, `musllinux`, macOS, Windows), and npm `.node` addons.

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
