# Contributing to Oxium

Thank you for contributing to **Oxium**! To keep the Rust core, native device micro-daemons, and language SDKs deterministic, safe, and zero-overhead, please follow the setup and architecture rules below.

## 1. Mandatory First Step: Enable Security Git Hooks

Immediately after cloning the repository, activate the version-controlled pre-commit and pre-push secret-scanning hooks:

```bash
./scripts/install-hooks.sh
```

This configures `core.hooksPath = .githooks` so API keys, registry tokens, private keys, signing keystores, and `.env` files can never be accidentally committed or pushed.

## 2. Non-Negotiable Architecture Invariants

Before authoring changes, read [`AGENTS.md`](AGENTS.md) in full:

1. **Zero Business Logic in Language Bindings (`oxium-py`, `oxium-node`):**
   - Selector evaluation, UI quiescence (`XXH3`), retry loops, ADB/iOS socket multiplexing, MITM TLS interception, WireMock matching, and causal recording live **100% in Rust** (`oxium-protocol`, `oxium-netmock`, `oxium-core`, `oxium-recorder`).
   - FFI bindings only convert types, release the host runtime lock (e.g., `py.detach`), invoke `oxium-core`, and translate `OxiumError` into idiomatic host exceptions.
2. **Binary Wire Protocol (`oxium-protocol`):**
   - Never introduce XML dumps or WebDriver JSON endpoints on the hot path.
   - Maintain fixed-size little-endian wire structures, compile-time size assertions, and `MAX_FRAME_PAYLOAD_BYTES` bounds.
3. **Atomic Device Actions:**
   - Do not split element lookup and interaction across separate roundtrips; execute atomic selector actions gated on UI/network quiescence.
4. **Hermetic Per-Device Network Isolation (`oxium-netmock`):**
   - Each parallel device worker owns an isolated proxy listener and stub table.
5. **No Panics Across FFI or Wire Frames:**
   - Never call `.unwrap()` or `.expect()` on untrusted wire bytes, network payloads, or FFI inputs. Always return `Result<T, OxiumError>`.

## 3. Running Verification Locally

Run the same checks enforced by CI before opening a Pull Request:

```bash
# 1. Version sync & secret scan
./scripts/check-version.sh
python3 ./scripts/scan-secrets.py --selftest
python3 ./scripts/scan-secrets.py --repo

# 2. Rust unit & integration tests
cargo test -p oxium-protocol -p oxium-netmock -p oxium-adb -p oxium-ios \
           -p oxium-recorder -p oxium-reporter -p oxium-mcp -p oxium-core \
           -p oxium-cli -p oxium-sdk

# 3. Python PyO3 abi3 SDK & pytest E2E suite
uv venv .venv
uv pip install --python .venv/bin/python pytest maturin
VIRTUAL_ENV="$PWD/.venv" .venv/bin/maturin develop --uv
cargo run -p oxium-cli -- run -v

# 4. TypeScript / Node.js napi-rs SDK & Vitest suite
cargo build -p oxium-node
cp target/debug/liboxium_node.so packages/oxium/oxium.node   # .dylib on macOS
npm --prefix packages/oxium install
npm --prefix packages/oxium run typecheck
npm --prefix packages/oxium test
```

## 4. Pull Request & Review Process

- Open Pull Requests against `main` from a feature/fix branch or fork.
- GitHub Actions workflows on external fork PRs require maintainer approval before running.
- Merging into `main` requires:
  1. Passing CI (`Rust Core, PyO3 Wheel & E2E Suite`), secret scanning, `cargo-deny` license/advisory checks, and `CodeQL` analysis.
  2. All review conversations resolved.
  3. Explicit Code Owner (`@mstieblov`) approval and maintainer merge.

## 5. License

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Oxium shall be dual-licensed under [`LICENSE-APACHE`](LICENSE-APACHE) (`Apache-2.0`) and [`LICENSE-MIT`](LICENSE-MIT) (`MIT`), without any additional terms or conditions.
