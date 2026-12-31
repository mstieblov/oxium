---
title: "48 Bytes per UI Node: Replacing XML Dumps with the FlatUiNode Arena"
description: "How oxium eliminates XML/JSON round-trips on the hot path using a cache-dense, 48-byte #[repr(C)] node record, an interned StringPool, strict wire validation, and linear-scan UI algorithms."
date: 2026-12-31
author: "Mykhailo Stieblov"
tags: ["Rust", "Architecture", "Wire Protocol", "Mobile Testing"]
readTime: "8 min read"
---

If you have ever written end-to-end tests for Android or iOS with Appium, Maestro, or Detox, you already know the biggest bottleneck: **reading the UI hierarchy**.

A typical modern mobile screen contains dozens to hundreds of nodes (`AccessibilityNodeInfo` on Android, `XCUIElement` on iOS). In traditional frameworks, every single query repeats the same expensive loop:

1. Recursively traverse an object graph on the device.
2. Serialize the entire tree into a giant **XML** dump or **W3C WebDriver JSON** payload (repeating class names like `android.widget.TextView` and stringified bounds like `"[0,124][1080,256]"` over and over).
3. Ship that text over HTTP or gRPC to the host.
4. Parse it back into a graph of heap-allocated objects just to find one button by `testId` or text.

And that happens on every step, every retry, and every screen-settling check.

When designing [**oxium**](https://github.com/mstieblov/oxium) — a deterministic mobile UI and network automation engine written in Rust (with bindings for Python, TypeScript, Java, and Kotlin) — we removed XML and JSON from the hot path entirely. Instead, both the on-device daemons and the Rust host speak a single binary format: **a flat UI arena with a fixed 48-byte record per node, `FlatUiNode`**.

This post walks through the memory layout, string interning, wire framing, untrusted-input validation, the algorithms built directly on top of the flat array, and real emulator benchmarks.

## Why Pointer-Based Trees Lose to a Flat Arena

A classic tree like `Node { children: Vec<Node>, text: String, ... }` has three structural problems:

1. **Memory fragmentation and cache misses.** Every node and every string is a separate heap allocation. Tree traversal jumps across random addresses.
2. **Serialization overhead.** Recursive walks plus string formatting and XML/JSON parsing burn tens to hundreds of milliseconds per snapshot.
3. **String duplication.** On a screen with 50 list cards, `android.widget.TextView` or `com.example.shop` gets copied dozens of times.

The idea behind **`FlatUiNode`** is straightforward and familiar from game engines and systems programming:

- Every node lives **contiguously in a single `Vec<FlatUiNode>`**.
- Instead of pointers (`Box`, `Arc`, references), tree links are **32-bit array indices** using a *left-child, right-sibling* layout.
- Every string lives in an **interned `StringPool`** (one contiguous UTF-8 byte buffer plus a monotonic `end_offsets` table).
- Absent links and empty optional strings use the sentinel `NONE_IDX = u32::MAX`.

The result: zero heap pointers, zero recursion, zero implicit padding, and full UI snapshots delivered over a persistent socket in **2–8 ms**.

## Anatomy of `FlatUiNode`: Exactly 48 Bytes

In [`crates/oxium-protocol/src/arena.rs`](https://github.com/mstieblov/oxium/blob/main/crates/oxium-protocol/src/arena.rs), the node record is declared `#[repr(C)]` and locked with a compile-time size assertion:

```rust
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FlatUiNode {
    pub parent_idx: u32,       // 0..4
    pub first_child_idx: u32,  // 4..8
    pub next_sibling_idx: u32, // 8..12
    pub flags: u32,            // 12..16
    pub role: u16,             // 16..18
    pub window_layer: u8,      // 18
    pub opacity_q8: u8,        // 19
    pub bounds: RectI16,       // 20..28 (x, y, w, h as i16)
    pub test_id_str: u32,      // 28..32
    pub label_str: u32,        // 32..36
    pub text_str: u32,         // 36..40
    pub placeholder_str: u32,  // 40..44
    pub native_class_str: u32, // 44..48
}

const _: () = assert!(core::mem::size_of::<FlatUiNode>() == 48);
```

### Byte-by-Byte Layout

| Offset | Size | Field | Purpose |
| :--- | ---: | :--- | :--- |
| `0..4` | 4 B | `parent_idx` | Parent node index (`u32::MAX` for root) |
| `4..8` | 4 B | `first_child_idx` | First child index |
| `8..12` | 4 B | `next_sibling_idx` | Next sibling index (singly linked child list) |
| `12..16` | 4 B | `flags` | Node state bitmask (10 flags) |
| `16..18` | 2 B | `role` | Cross-platform role (`UiRole`: `Button`, `TextInput`, `Dialog`, …) |
| `18` | 1 B | `window_layer` | Window layer: `App (0)`, `Modal (1)`, `SystemAlert (2)`, `Keyboard (3)` |
| `19` | 1 B | `opacity_q8` | Quantized opacity `0..255` |
| `20..28` | 8 B | `bounds` | `RectI16 { x, y, w, h }` in screen coordinates |
| `28..32` | 4 B | `test_id_str` | `StringPool` ID (`resource-id`, Compose `testTag`, iOS `accessibilityIdentifier`) |
| `32..36` | 4 B | `label_str` | `StringPool` ID (`contentDescription` / accessibility label) |
| `36..40` | 4 B | `text_str` | `StringPool` ID (visible text) |
| `40..44` | 4 B | `placeholder_str` | `StringPool` ID (hint / placeholder) |
| `44..48` | 4 B | `native_class_str` | `StringPool` ID (original native component class) |

A few deliberate engineering choices here:

- **No `transmute` or raw `[u8]` → `&FlatUiNode` casts.** Across Android/iOS (`aarch64`) and CI hosts (`x86_64`/`aarch64`), every field is explicitly packed and unpacked in **Little-Endian** via `to_le_bytes()` / `from_le_bytes()`. That eliminates unaligned-reference UB and guarantees bit-exact cross-architecture portability.
- **Bitmask `flags: u32`** packs the hot boolean states into one word: `VISIBLE`, `ENABLED`, `CLICKABLE`, `SCROLLABLE`, `FOCUSED`, `CHECKED`, `EDITABLE`, `MERGED_SEMANTICS`, `BUSY_LOADING`, and `WEB_CONTENT`.
- **`RectI16` (8 bytes instead of 16 or 32).** The `i16` range (`-32768..32767`) comfortably fits physical pixel coordinates for phones, tablets, and TVs. Geometry helpers like `contains()` and `area()` widen to `i32` to prevent overflow.
- **`opacity_q8: u8`.** Checking visibility reduces to one cheap expression: `(flags & VISIBLE) != 0 && opacity_q8 > 0 && bounds.area() > 0`.

For a screen with 200 nodes, the entire node array is **9.6 KB** — small enough to stay hot inside **L1 CPU cache**.

## Interned `StringPool`

Strings travel alongside the arena, completely decoupled from the fixed-size node records:

```rust
pub struct StringPool {
    end_offsets: Vec<u32>,
    bytes: Vec<u8>,
    intern_map: HashMap<String, u32>,
}
```

How interning works:

1. Empty strings return `NONE_IDX` (`u32::MAX`) immediately.
2. Non-empty strings are checked against `intern_map`; duplicates reuse the existing `u32` ID.
3. New strings are appended directly to the contiguous `bytes` buffer, and their ending byte offset is pushed to `end_offsets`.
4. Lookup by ID is **O(1)** and zero-allocation: `start = if id == 0 { 0 } else { end_offsets[id - 1] }`, `end = end_offsets[id]`.

Repeated class names like `android.widget.TextView`, package names, or shared labels are stored **once** per snapshot.

## On the Wire: `OX` + `OXUI` + LZ4

A complete `UiArenaSnapshot` is encoded in the **`OXUI`** binary layout:

```text
[ 32B Header ]
  0..4   magic: "OXUI"
  4..12  captured_mono_ms: u64 (LE)
  12..14 screen_width: u16 (LE)
  14..16 screen_height: u16 (LE)
  16..20 active_package_str: u32 (LE)
  20..24 node_count: u32 (LE)
  24..28 str_count: u32 (LE)
  28..32 str_byte_len: u32 (LE)

[ Payload ]
  node_count * 48 B   -> FlatUiNode[]
  str_count  *  4 B   -> end_offsets: u32[]
  str_byte_len  B     -> contiguous UTF-8 bytes
```

It is wrapped in oxium's multiplexed **`OX`** frame format with a fixed **16-byte `FrameHeader`**:

- `magic: 0x4F58` (`"OX"`), `version: 1`, `flags`, `request_id: u32`, `opcode: u16`, `reserved: u16`, `payload_len: u32`.
- Payloads `>= 512` bytes are automatically compressed with **LZ4** (`FLAG_LZ4_COMPRESSED`).
- A hard `MAX_FRAME_PAYLOAD_BYTES = 16 MiB` limit guards against decompression bombs.
- `request_id == 0` with `FLAG_STREAM_EVENT` multiplexes unsolicited device telemetry (touch captures for the recorder, crashes, accessibility events) over the **same socket** as RPC requests.

```text
Android app_process (Kotlin ByteBuffer LE) ──┐
                                             ├── OXUI + LZ4 ──> Rust oxium-protocol ──> oxium-core ──> Python / TS / Java / Kotlin
iOS XCTest Daemon   (Swift Data LE)        ──┘                  (validate + XXH3)       (selectors)    (zero-logic FFI)
```

Both the Android daemon (`UID 2000` via `app_process`) and the iOS daemon (Swift inside `OxiumRunner.xctest`) write the **exact same 48-byte `OXUI` records**. The Rust core doesn't care which mobile OS produced the snapshot.

## Strict Wire Validation: Zero Panics Across FFI

Everything coming off the socket is treated as untrusted input. `UiArenaSnapshot::from_wire_bytes` enforces a full validation pipeline before exposing the arena to the rest of the engine:

1. Checks the `"OXUI"` magic and 32-byte minimum header size.
2. Enforces hard caps: `MAX_ARENA_NODES = 65_536` and `MAX_STRING_POOL_STRINGS = 131_072`.
3. Computes expected byte size with `checked_mul` / `checked_add` to prevent integer overflow.
4. Verifies exact length equality: `buf.len() == expected_total`.
5. Ensures `end_offsets` is monotonically non-decreasing (`end_off >= prev_end`) and within `str_byte_len`.
6. Performs **one** `std::str::from_utf8(&str_bytes)` check across the entire string pool.
7. Validates every node's `parent_idx`, `first_child_idx`, `next_sibling_idx`, all 5 string IDs, and `active_package_str`.
8. Guards ancestor traversal (`is_ancestor`, `has_web_content_ancestor_or_self`) against cyclic links with `hops <= self.nodes.len()`.

A corrupt or malformed frame can never panic, OOM, or spin in an infinite loop — it returns a typed `ProtocolError::CorruptArena`.

## Four Algorithms Built on the Flat Array

The payoff of `FlatUiNode` is how cleanly anti-flake algorithms run directly over the contiguous slice.

### 1. Structural Quiescence Hash (`structural_quiescence_hash`)

Instead of fragile `sleep(1000)` calls, oxium waits for the screen to stop changing by computing a **64-bit XXH3 hash** across visible nodes (`role`, `window_layer`, `opacity_q8`, `flags`, `bounds`, and `test_id` / `label` / `text`).

One real-world Android lesson: when app or modal nodes are present, we **exclude passive `com.android.systemui` chrome** (status bar, clock, battery icon, nav bar). Otherwise the minute ticking over on the clock would break UI quiescence.

### 2. Occlusion Detection (`is_target_occluded`)

Before tapping `target_idx`, oxium takes its center `(cx, cy)` and scans the arena once to check whether any visible node contains `(cx, cy)` and either:
- sits on a **higher `WindowLayer`** (e.g., a system dialog or keyboard covering the target) and is not an ancestor of the target, or
- sits on the **same layer with a higher Z-index** (`idx > target_idx`) and acts as an active blocker (`clickable`, `Dialog` / `Alert`, or `BUSY_LOADING`).

### 3. Single-Pass `hit_test(x, y)`

Used by the causal recorder and diagnostics, `hit_test` scans the flat slice once and ranks hits by:
1. Higher `WindowLayer` (`Keyboard` > `SystemAlert` > `Modal` > `App`).
2. Interactivity (`clickable`, `Button` / `TextInput` / `Switch` / `Checkbox` roles, or non-empty `test_id`).
3. Smaller `bounds.area()` (most specific nested element).

### 4. Tier-2 ROI Luma Settling (`16×16`)

Sometimes the accessibility tree settles while pixels are still animating (e.g., inside a WebView). `compute_roi_bounds` computes a clamped Region of Interest:
- Target element bounds expanded by **24 px** (**48 px** for `WEB_CONTENT`).
- With no target, the middle band `[0, 0.08*H .. W, 0.92*H]`, skipping status and navigation bars.

The ROI is quantized into a **`16×16` luma grid (256 `u8` cells)**. Two consecutive samples count as settled when **`>= 252 / 256` cells** differ by `<= 6` (and for non-`TextInput` regions, no single cell jumps by `> 32`, so a blinking text cursor won't stall a test).

## Real Benchmarks

Same 15-step native Android flow (`com.oxium.benchapp`) on an isolated API 34 emulator (headless, animations disabled). Warm median across runs:

| Framework | Startup | Flow | Total (median) | vs oxium |
| :--- | ---: | ---: | ---: | ---: |
| **oxium** `v1.1.0` (release `.so`) | **76 ms** | **5.90 s** | **6.26 s** | **1.00×** |
| Detox `20.51.4` + Jest | 3,992 ms | 7.09 s | 11.22 s | 1.79× slower |
| Appium `UiAutomator2@10.8.8` | 3,043 ms | 10.63 s | 14.23 s | 2.27× slower |
| Maestro `2.14.0` CLI | *(bundled)* | *(bundled)* | 47.08 s | 7.53× slower |

See the full methodology and per-run breakdowns on the [Benchmarks page](/benchmarks/).

## Honest Trade-Offs

1. **Decoding builds `intern_map`** (`HashMap<String, u32>`) even for read-only snapshots. That keeps mutations O(1), though lazily initializing it would trim decode allocations even further.
2. **48 bytes is a strict budget.** Fields that don't fit either become bitflags or live outside the core record — a deliberate constraint that prevents silent protocol bloat.
3. **Singly linked children (`first_child_idx` / `next_sibling_idx`)** make appending the *n*-th child `O(deg)`, though real UI hierarchies rarely have wide enough fan-out for it to matter, and it avoids variable-length child vectors inside each node.
4. **Three-language coordination.** Changing the `FlatUiNode` byte layout requires coordinated updates across Rust (`oxium-protocol`), Kotlin (`android-daemon`), and Swift (`ios-daemon`), guarded by compile-time assertions and round-trip wire tests.

## Wrap-Up

`FlatUiNode` is a good reminder that order-of-magnitude speedups rarely come from magic. Often it is enough to stop pushing XML over localhost, pack nodes into a contiguous 48-byte array, intern repeated strings, and validate every index on arrival.

If you want to explore the code or try oxium:
- Arena & algorithms: [`crates/oxium-protocol/src/arena.rs`](https://github.com/mstieblov/oxium/blob/main/crates/oxium-protocol/src/arena.rs)
- Repository (Apache-2.0 / MIT): [github.com/mstieblov/oxium](https://github.com/mstieblov/oxium)
- Join the discussion on [Discord](https://discord.gg/Ph2FPjfPXK)
