## Summary

<!-- Briefly describe what changed and why. -->

## Related Issue

<!-- Link any related issue, e.g. Closes #123 -->

## Checklist

- [ ] Ran `./scripts/install-hooks.sh` locally and verified `python3 ./scripts/scan-secrets.py --repo` passes with `0` findings.
- [ ] Verified architecture invariants in [`AGENTS.md`](../AGENTS.md) (no business logic in `oxium-py`/`oxium-node`, no `.unwrap()`/`.expect()` on untrusted wire/FFI inputs, bounded wire allocations).
- [ ] Passed Rust workspace tests (`cargo test`), Python E2E specs (`pytest` / `oxium run`), and TypeScript SDK checks (`npm --prefix packages/oxium test`).
- [ ] Confirmed any new dependencies use permissive licenses allowed by [`deny.toml`](../deny.toml) (`Apache-2.0 OR MIT` compatible).
