# Oxium Engineering Guidelines (`AGENTS.md`)

Oxium is an enterprise-grade, deterministic mobile UI & network automation engine written in Rust, targeting Native (Kotlin/Compose/Views, Swift/SwiftUI/UIKit) and React Native (Paper & Fabric) apps across Android and iOS, with Tier-1 synchronous Python (`pytest`) bindings.

## Non-Negotiable Architecture Invariants

1. **Zero Business Logic in Language Bindings (`oxium-py`, future `oxium-node`):**
   - Selector matching, UI quiescence detection, retry state machines, ADB/iOS socket multiplexing, MITM TLS interception, WireMock stub evaluation, and causal recording **must** live 100% in Rust crates (`oxium-protocol`, `oxium-netmock`, `oxium-core`, `oxium-recorder`).
   - FFI crates only convert types, release the host runtime lock (e.g. Python GIL via `py.detach`), invoke `oxium-core`, and map `OxiumError` to idiomatic target exceptions.

2. **Binary Wire Protocol & Memory Layout (`oxium-protocol`):**
   - Never introduce XML hierarchies or W3C WebDriver JSON endpoints on the hot path.
   - All wire headers (`FrameHeader`) and node records (`FlatUiNode`) must enforce fixed sizes, explicit little-endian byte serialization, compile-time size assertions, and bounded allocation limits (`MAX_FRAME_PAYLOAD_BYTES`).

3. **Zero-Flake Atomic Device Actions:**
   - Never split `find_element` and `tap(x, y)` across separate host-to-device roundtrips for standard element interactions. Send atomic selector actions with explicit deadlines and quiescence gates.

4. **Hermetic Per-Device Network Isolation (`oxium-netmock`):**
   - Each parallel device worker binds its own isolated proxy listener and stub state table on the shared Tokio runtime. Stub mutations in Test A on Device 1 must never leak into Test B or Device 2.

5. **No Panics Across FFI or Malformed Wire Frames:**
   - Deny `.unwrap()` / `.expect()` on untrusted wire bytes, network payloads, or FFI inputs. Return typed `Result<T, OxiumError>`.
