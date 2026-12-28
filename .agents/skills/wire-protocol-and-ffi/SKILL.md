---
name: wire-protocol-and-ffi
description: >-
  Low-level systems rules for Oxium's binary wire protocol (FrameHeader, FlatUiNode arena)
  and zero-overhead PyO3/N-API/JVM FFI boundaries. Activate whenever editing crates/oxium-protocol,
  crates/oxium-py, crates/oxium-node, crates/oxium-jvm, or binary serialization between Rust and
  device micro-daemons.
---

# Oxium Wire Protocol & FFI Engineering Skill

## 1. Binary Frame & Arena Layout Rules (`oxium-protocol`)

1. **Explicit Endianness & Fixed Sizes:**
   - Wire integers are **Little-Endian** (`to_le_bytes()` / `from_le_bytes()`). Never cast raw `[u8]` pointers directly across architectures without endian validation or explicit byte packing, as Android/iOS targets (`aarch64`) and CI hosts (`x86_64`/`aarch64`) must remain bit-exact and alignment-safe (no unaligned reference UB).
   - Keep compile-time size assertions unchanged when adding new opcodes or action variants:
     - `FrameHeader::WIRE_SIZE == 16`
     - `FlatUiNode::WIRE_SIZE == 48`
2. **Untrusted Input Guards:**
   - Reject frames where `magic != OXIUM_MAGIC (0x4F58)` ("OX"), unknown `version`, or `payload_len > MAX_FRAME_PAYLOAD_BYTES (16 * 1024 * 1024)`.
   - Validate all `FlatUiNode` indices (`parent_idx`, `first_child_idx`, `next_sibling_idx`) and `StringPool` IDs before traversal to prevent out-of-bounds panics or cyclic tree infinite loops (enforce max depth / visited count `<= nodes.len()`).
   - Keep new RPC opcodes explicitly numbered (`0x0021..=0x002F`: `GlobalAction`, `ClearCache`, `FindFocus`, `SetServiceConfig`, `WaitForIdle`, `SetRotation`, `FrameStats`, `ExecuteAndWaitEvent`, `ListDisplays`, `GetRotation`, `GetAppState`, `SetAppearance`, `ResetPermission`, `SetClipboard`, `GetClipboard`, plus unsolicited `EventAccessibility = 0x0103`) and deny `.unwrap()` / `.expect()` on wire bytes.
3. **String Deduplication:**
   - Store class names, package names, `test_id`, `label`, and `text` in the snapshot's interned `StringPool`. `u32::MAX` (`NONE_IDX`) represents an absent/empty optional string or absent tree link.

## 2. Zero Business Logic Across All FFI Bindings

- **Python (`oxium-py`):**
  - Run every blocking call into `oxium-core` or `oxium-netmock` inside `py.detach(|| ...)` to release the GIL and avoid deadlocks.
  - Keep `features = ["extension-module", "abi3-py310"]` for portable single-wheel builds across Python 3.10+.
- **Node.js / TypeScript (`oxium-node`):**
  - Ship per-platform native `.node` addons via `optionalDependencies` (Windows packages stay scoped under `@oxium-rs/win32-*` to avoid npm spam filters).
  - Keep `isMusl()` detection defensive (`process.report.getReport()` inside `try/catch` + `/etc/alpine-release` fallback).
- **JVM / Kotlin (`oxium-jvm`, `packages/oxium-jvm`, `packages/oxium-kotlin`):**
  - Keep JNI wrappers thin, panic-free, and strictly scoped to type conversion + `OxiumError` mapping. Published on Maven Central as `io.github.mstieblov:oxium` and `io.github.mstieblov:oxium-kotlin`.
- **Actionable Diagnostics on Failure (All SDKs & Daemons):**
  - Timeout and assertion errors must include: selector expression, elapsed milliseconds, match classification (`matched 0 nodes (not found)`, `matched 1 node, timed out waiting for quiescence/actionable state`, or `matched N nodes (ambiguous)`), candidate near-matches from the last `UiArenaSnapshot`, and active in-flight network requests if any.
  - When a `TestId` selector times out with `0` matches while visible app labels/IDs are present, append the Jetpack Compose hint suggesting `semantics { testTagsAsResourceId = true }`.
