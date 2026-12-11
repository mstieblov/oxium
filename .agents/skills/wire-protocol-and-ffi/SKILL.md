---
name: wire-protocol-and-ffi
description: >-
  Low-level systems rules for Oxium's binary wire protocol (FrameHeader, FlatUiNode arena)
  and zero-overhead PyO3/C-ABI FFI boundaries. Activate whenever editing crates/oxium-protocol,
  crates/oxium-py, or binary serialization between Rust and device micro-daemons.
---

# Oxium Wire Protocol & FFI Engineering Skill

## 1. Binary Frame & Arena Layout Rules (`oxium-protocol`)

1. **Explicit Endianness & Fixed Sizes:**
   - Wire integers are **Little-Endian** (`to_le_bytes()` / `from_le_bytes()`). Never cast raw `[u8]` pointers directly across architectures without endian validation or explicit byte packing, as Android/iOS targets (`aarch64`) and CI hosts (`x86_64`/`aarch64`) must remain bit-exact and alignment-safe (no unaligned reference UB).
   - Keep compile-time size assertions:
     - `FrameHeader::WIRE_SIZE == 16`
     - `FlatUiNode::WIRE_SIZE == 48`
2. **Untrusted Input Guards:**
   - Reject frames where `magic != OXIUM_MAGIC (0x4F58)` ("OX"), unknown `version`, or `payload_len > MAX_FRAME_PAYLOAD_BYTES (16 * 1024 * 1024)`.
   - Validate all `FlatUiNode` indices (`parent_idx`, `first_child_idx`, `next_sibling_idx`) and `StringPool` IDs before traversal to prevent out-of-bounds panics or cyclic tree infinite loops (enforce max depth / visited count `<= nodes.len()`).
3. **String Deduplication:**
   - Store class names, package names, `test_id`, `label`, and `text` in the snapshot's interned `StringPool`. `u32::MAX` (`NONE_IDX`) represents an absent/empty optional string or absent tree link.

## 2. PyO3 Synchronous FFI over Async Tokio (`oxium-py`)

1. **Always Release the Python GIL Before Blocking on Tokio:**
   - Every blocking call into `oxium-core` or `oxium-netmock` MUST run inside `py.detach(|| ...)` so background Python threads, logging, or multi-threaded test harnesses never deadlock.
2. **abi3 Wheel Portability:**
   - Keep `features = ["extension-module", "abi3-py310"]` enabled so a single compiled wheel runs across Python 3.10 through 3.14+ without needing system `libpython` headers at build time.
3. **Actionable Diagnostics on Failure:**
   - Timeout and assertion errors raised into Python must include: selector expression, elapsed milliseconds, candidate near-matches from the last `UiArenaSnapshot`, and active in-flight network requests if any.
