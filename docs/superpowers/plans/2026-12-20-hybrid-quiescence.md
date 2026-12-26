# Hybrid Structural + Target-ROI Visual Quiescence Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Upgrade Oxium's atomic action quiescence gate from structural-only accessibility hashing to a Two-Tier Hybrid state machine (hardened semantic/occlusion checks + bounded in-memory `16x16` Target-ROI quantized luma verification) across `oxium-protocol`, `oxium-core`, Android `app_process`, and iOS `XCTest` daemons for `v0.3.0`.

**Architecture:** Tier 1 runs on every `16ms` snapshot poll with cross-platform structural hash parity (window bounds, `label`, `text`, `BUSY_LOADING`/`WEB_CONTENT` flags, passive `systemui` chrome isolation), tap-center occlusion hit-testing, and a bounded busy-indicator soft-wait. Tier 2 bookends structural stability with an in-memory `16x16` `u8[256]` luma delta check over the target's expanded ROI (`24px` margin, `48px` for `WEB_CONTENT`, `0.08..0.92` app viewport for no-element actions) without PNG encoding, degrading gracefully (`visual_settled = false`) at `visual_settle_cap_ms` (`500ms`) or on `FLAG_SECURE` null surfaces.

**Tech Stack:** Rust (`oxium-protocol`, `oxium-core`, `oxium-ios`, `tokio`, `serde`, `xxhash-rust`), Kotlin/Android `app_process` (`UiAutomation`, `AccessibilityNodeInfo`, `Bitmap`), Swift/iOS `XCTest` (`XCUIElementSnapshot`, `XCUIScreen`, `CGContext`).

**Spec:** `/home/emkn/.gemini/antigravity/brain/23505062-2bb9-4aff-8947-c908f2e75b6a/hybrid_quiescence_design.md`

## Global Constraints

- `FrameHeader::WIRE_SIZE == 16` and `FlatUiNode::WIRE_SIZE == 48` compile-time assertions MUST remain intact.
- New node flags occupy reserved bits in `FlatUiNode.flags: u32`: `BUSY_LOADING = 1 << 8`, `WEB_CONTENT = 1 << 9`.
- `ActionRequest` and `ActionResponse` new JSON fields MUST carry `#[serde(default)]` for backward wire compatibility.
- Default config values: `quiescence_mode = QuiescenceMode::Hybrid` (`"hybrid"`), `visual_settle_cap_ms = 500`.
- Luma formula: `Y = (77 * R + 150 * G + 29 * B) >> 8` into `u8[256]` (`16x16`).
- Luma settle threshold: `>= 252 / 256` cells with `|A[i] - B[i]| <= 6`, and remaining/non-caret cells `<= 32` (at most 4 cells may exceed `6` for blinking caret/edge tolerance; in non-`TextInput` ROIs, no cell may exceed `32`).
- Busy-indicator soft-wait cap: `min(visual_settle_cap_ms, timeout_ms / 3, 600)`.
- Visual sampling cadence: minimum `24ms` wall-clock gap between consecutive ROI samples.
- 100% of quiescence logic lives in Rust crates and device daemons; `oxium-py` and `oxium-node` remain zero-logic FFI shims.
- Zero `.unwrap()`/`.expect()` on untrusted wire bytes, network payloads, or surface dimensions; clamp all ROI math strictly to `[0, width) x [0, height)`.

## Review Focus

1. **Zero-size or negative-origin bounds / `FLAG_SECURE` null surfaces:** ROI expansion clamping when a target is partially off-screen (e.g. `x = -10, y = 0, w = 100, h = 40`) or surface is `0x0` / `null` must not panic or divide by zero, and must degrade cleanly with `visual_settled = Some(false)`.
2. **Passive non-clickable React Native / Compose wrapper views overlapping a button:** A `ViewGroup` sibling with `idx > target.idx` that is neither clickable nor `Dialog`/`Alert` nor `BUSY_LOADING` must NOT trigger false-positive occlusion.
3. **Blinking caret inside a `TextInput`:** Up to 4 differing cells in a `TextInput` ROI (even with delta `> 32` from a solid cursor flash) must still be considered visually settled, whereas the same large delta on a `Button` must NOT be ignored.
4. **Backward compatibility with older `ActionRequest`/`ActionResponse` JSON:** Deserializing a JSON payload lacking `quiescence_mode`, `visual_settle_cap_ms`, or `visual_settled` must succeed using defaults (`Hybrid`, `500`, `None`).
5. **Passive `TYPE_SYSTEM` status-bar clock/battery churn:** A node on `WindowLayer::SystemAlert` that is passive system chrome must not reset `structural_quiescence_hash` when evaluating `App`/`Modal` quiescence, while active dialogs/alerts remain included.

---

## File Structure

- `crates/oxium-protocol/src/arena.rs`: `BUSY_LOADING`/`WEB_CONTENT` flags, `FlatUiNode` accessors, `structural_quiescence_hash()` parity, `is_target_occluded()`, `compute_roi_bounds()`, `is_roi_luma_settled()`, unit tests.
- `crates/oxium-protocol/src/rpc.rs`: `QuiescenceMode`, `default_visual_settle_cap_ms()`, `ActionRequest` & `ActionResponse` extensions, serde compat tests.
- `crates/oxium-protocol/src/lib.rs`: re-exports.
- `crates/oxium-core/src/config.rs`: `ProjectSection` `quiescence_mode` and `visual_settle_cap_ms`.
- `crates/oxium-core/src/session.rs`: forward config fields in `ActionRequest`.
- `crates/oxium-core/src/lib.rs`: re-export `QuiescenceMode`.
- `crates/oxium-ios/src/lib.rs`: update test `ActionRequest` literal.
- `crates/oxium-core/src/virtual_device.rs`: virtual Tier 1 + Tier 2 state machine and deterministic simulation tests (GPU fade, scrim occlusion, infinite shimmer).
- `agents/android-daemon/src/main/kotlin/dev/oxium/agent/Main.kt`: Kotlin Tier 1 + Tier 2 implementation.
- `agents/ios-daemon/Sources/OxiumIOSDaemon/OxiumDaemonServer.swift`: Swift Tier 1 + Tier 2 implementation.

---

### Task 1: Protocol Flags, `QuiescenceMode`, Occlusion & ROI Luma Helpers (`oxium-protocol`)

**Files:**
- Modify: `crates/oxium-protocol/src/arena.rs`
- Modify: `crates/oxium-protocol/src/rpc.rs`
- Modify: `crates/oxium-protocol/src/lib.rs`

**Interfaces:**
- Consumes: existing `FlatUiNode`, `RectI16`, `WindowLayer`, `UiRole`, `UiArenaSnapshot`, `ActionRequest`, `ActionResponse`.
- Produces:
  - `node_flags::BUSY_LOADING: u32 = 1 << 8`
  - `node_flags::WEB_CONTENT: u32 = 1 << 9`
  - `FlatUiNode::is_busy_loading(&self) -> bool`
  - `FlatUiNode::is_web_content(&self) -> bool`
  - `UiArenaSnapshot::is_target_occluded(&self, target_idx: usize) -> Option<usize>` (returns occluding node index if `(cx, cy)` is occluded by a higher-layer visible node or a same-layer higher-Z non-ancestor/descendant active blocker: `is_clickable()`, `Dialog`/`Alert`, or `is_busy_loading()`)
  - `UiArenaSnapshot::has_busy_loading_in_active_layers(&self) -> bool` (checks visible `BUSY_LOADING` nodes with `layer <= Modal`)
  - `UiArenaSnapshot::has_web_content_ancestor_or_self(&self, target_idx: usize) -> bool`
  - `pub const ROI_GRID_SIZE: usize = 16;`
  - `pub const ROI_LUMA_CELLS: usize = 256;`
  - `pub fn compute_roi_bounds(target: Option<RectI16>, screen_w: u16, screen_h: u16, is_web_content: bool) -> Option<RectI16>`
  - `pub fn is_roi_luma_settled(prev: &[u8; ROI_LUMA_CELLS], curr: &[u8; ROI_LUMA_CELLS], is_text_input: bool) -> bool`
  - `pub enum QuiescenceMode { Structural, Hybrid, Visual }` (default `Hybrid`, `serde(rename_all = "snake_case")`)
  - `pub fn default_visual_settle_cap_ms() -> u64` (`500`)
  - `ActionRequest`: adds `#[serde(default)] pub quiescence_mode: QuiescenceMode`, `#[serde(default = "default_visual_settle_cap_ms")] pub visual_settle_cap_ms: u64`
  - `ActionResponse`: adds `#[serde(default)] pub visual_settled: Option<bool>`

- [ ] **Step 1: Write failing unit tests in `crates/oxium-protocol/src/lib.rs`** (or inside `#[cfg(test)] mod tests` of `arena.rs` / `rpc.rs`):
  - `test_wire_sizes_and_new_flags`: asserts `FlatUiNode::WIRE_SIZE == 48`, `FrameHeader::WIRE_SIZE == 16`, `node_flags::BUSY_LOADING == 1 << 8`, `node_flags::WEB_CONTENT == 1 << 9`, and accessors `is_busy_loading()` / `is_web_content()`.
  - `test_action_serde_backward_compat`: deserializes legacy `ActionRequest` JSON without `quiescence_mode`/`visual_settle_cap_ms` -> defaults to `QuiescenceMode::Hybrid` and `500`; deserializes legacy `ActionResponse` JSON without `visual_settled` -> `None`.
  - `test_structural_hash_includes_label_flags_and_isolates_system_chrome`: verifies changing `label`, `BUSY_LOADING`, or `WEB_CONTENT` changes `structural_quiescence_hash()`; verifies mutating a passive `WindowLayer::SystemAlert` node with `"com.android.systemui"` test_id/label does not alter the hash when app nodes are present.
  - `test_is_target_occluded_cases`: covers higher-layer `Modal`/`Keyboard` occlusion, same-layer higher-Z clickable scrim occlusion, non-clickable wrapper `View` non-occlusion, and ancestor/descendant non-occlusion.
  - `test_compute_roi_bounds_and_clamping`: covers normal target (`+24px` margin), `WEB_CONTENT` target (`+48px`), negative-origin partially off-screen target clamped to `[0, screen_w) x [0, screen_h)`, `None` target -> viewport `[0, 0.08*H .. W, 0.92*H]`, and `0x0` screen -> `None`.
  - `test_is_roi_luma_settled_cases`: covers identical frames (`true`), subtle `<= 5` luma jitter (`true`), full alpha fade delta `>= 40` (`false`), 4-cell blinking caret in `TextInput` (`true`), and same 4-cell delta `> 32` in non-`TextInput` (`false`).

- [ ] **Step 2: Run tests to verify they fail**
  - Run: `$HOME/.cargo/bin/cargo test -p oxium-protocol`
  - Expected: FAIL (missing symbols `BUSY_LOADING`, `QuiescenceMode`, `is_target_occluded`, `compute_roi_bounds`, `is_roi_luma_settled`).

- [ ] **Step 3: Implement the minimal changes in `arena.rs`, `rpc.rs`, and `lib.rs`**
  - Add `BUSY_LOADING`, `WEB_CONTENT`, accessors, `structural_quiescence_hash()` updates (mixing `layer`, `label`, and filtering passive `com.android.systemui` system-layer nodes when `has_app_or_modal`), `is_target_occluded()`, `has_busy_loading_in_active_layers()`, `has_web_content_ancestor_or_self()`, `compute_roi_bounds()`, and `is_roi_luma_settled()` in `crates/oxium-protocol/src/arena.rs`.
  - Add `QuiescenceMode`, `default_visual_settle_cap_ms()`, and `#[serde(default)]` fields on `ActionRequest`/`ActionResponse` in `crates/oxium-protocol/src/rpc.rs`.
  - Re-export new public items from `crates/oxium-protocol/src/lib.rs`.

- [ ] **Step 4: Run tests to verify they pass**
  - Run: `$HOME/.cargo/bin/cargo test -p oxium-protocol`
  - Expected: PASS (all unit tests green).

- [ ] **Step 5: Commit**
  - `git add crates/oxium-protocol/`
  - `git commit -m "feat(protocol): add hybrid quiescence flags, mode, occlusion & ROI luma helpers"`

---

### Task 2: Config & Session Plumbing (`oxium-core` & `oxium-ios`)

**Files:**
- Modify: `crates/oxium-core/src/config.rs`
- Modify: `crates/oxium-core/src/session.rs`
- Modify: `crates/oxium-core/src/lib.rs`
- Modify: `crates/oxium-ios/src/lib.rs`

**Interfaces:**
- Consumes: `oxium_protocol::{QuiescenceMode, default_visual_settle_cap_ms, ActionRequest}`.
- Produces:
  - `ProjectSection.quiescence_mode: QuiescenceMode` (default `Hybrid`)
  - `ProjectSection.visual_settle_cap_ms: u64` (default `500`)
  - `oxium_core::QuiescenceMode` re-export

- [ ] **Step 1: Add failing config parsing test in `crates/oxium-core/src/config.rs`**
  - `test_project_section_quiescence_defaults_and_override`: parses minimal `[project]` TOML -> asserts `quiescence_mode == QuiescenceMode::Hybrid` and `visual_settle_cap_ms == 500`; parses explicit `quiescence_mode = "visual"` and `visual_settle_cap_ms = 800` -> asserts overrides.

- [ ] **Step 2: Run test to verify it fails**
  - Run: `$HOME/.cargo/bin/cargo test -p oxium-core test_project_section_quiescence`
  - Expected: FAIL (missing fields on `ProjectSection`).

- [ ] **Step 3: Update `config.rs`, `session.rs`, `lib.rs`, and `oxium-ios/src/lib.rs`**
  - Add `quiescence_mode` and `visual_settle_cap_ms` with serde defaults to `ProjectSection`.
  - Forward both fields into `ActionRequest` in `OxiumSession::act()`.
  - Re-export `QuiescenceMode` from `crates/oxium-core/src/lib.rs`.
  - Update the `ActionRequest` struct literal in `crates/oxium-ios/src/lib.rs` test.

- [ ] **Step 4: Run tests**
  - Run: `$HOME/.cargo/bin/cargo test -p oxium-core --lib config && $HOME/.cargo/bin/cargo test -p oxium-ios --no-run`
  - Expected: PASS / compiles cleanly.

- [ ] **Step 5: Commit**
  - `git add crates/oxium-core/src/config.rs crates/oxium-core/src/session.rs crates/oxium-core/src/lib.rs crates/oxium-ios/src/lib.rs`
  - `git commit -m "feat(core): wire quiescence_mode and visual_settle_cap_ms through config and session"`

---

### Task 3: Hybrid Quiescence State Machine in Virtual Device (`oxium-core/src/virtual_device.rs`)

**Files:**
- Modify: `crates/oxium-core/src/virtual_device.rs`

**Interfaces:**
- Consumes: Task 1 helpers (`is_target_occluded`, `has_busy_loading_in_active_layers`, `has_web_content_ancestor_or_self`, `compute_roi_bounds`, `is_roi_luma_settled`, `QuiescenceMode`, `ROI_LUMA_CELLS`).
- Produces:
  - Tier 1 + Tier 2 execution inside `execute_atomic_on_device()` returning `ActionResponse.visual_settled: Option<bool>`.
  - Deterministic test hooks on `VirtualScreen` / `VirtualDeviceController` for: blocking scrim overlay, transient busy spinner, GPU-only visual fade (constant a11y bounds while ROI luma mutates for `N` frames), and infinite shimmer (mutates every frame).

- [ ] **Step 1: Write failing simulation tests in `crates/oxium-core/src/virtual_device.rs`** (`#[cfg(test)] mod tests`):
  - `test_hybrid_waits_for_gpu_fade_while_structural_skips`: triggers 3-frame GPU-only alpha fade on target button (constant bounds); asserts `QuiescenceMode::Hybrid` returns `visual_settled == Some(true)` after fade settles, while `QuiescenceMode::Structural` returns `visual_settled == None` immediately on structural stability.
  - `test_occlusion_scrim_blocks_then_clears_or_times_out`: places a clickable/busy overlay scrim above the button center; asserts action waits until scrim clears, and when scrim stays past `timeout_ms` returns `ok == false` with diagnostic naming the occluding overlay.
  - `test_infinite_shimmer_degrades_gracefully_at_visual_cap`: mutates ROI luma on every poll indefinitely; asserts `Hybrid` with `visual_settle_cap_ms = 120` succeeds (`ok == true`) with `visual_settled == Some(false)` rather than deadlocking until `timeout_ms`.

- [ ] **Step 2: Run tests to verify they fail**
  - Run: `$HOME/.cargo/bin/cargo test -p oxium-core virtual_device::tests`
  - Expected: FAIL (missing simulation helpers / Tier 1+2 logic).

- [ ] **Step 3: Implement Tier 1 + Tier 2 inside `execute_atomic_on_device()`**
  - Enforce `is_target_occluded` on `Tap`, `DoubleTap`, `LongPress`, `Swipe`.
  - Enforce bounded busy-indicator soft-wait (`min(req.visual_settle_cap_ms, req.timeout_ms / 3).min(600)`).
  - Run bookended `16x16` ROI luma verification for `Hybrid` (mutating actions + `WEB_CONTENT` assertions) and `Visual` (all actions + assertions) using `compute_roi_bounds`, `is_roi_luma_settled`, `24ms` gap, and graceful degradation at `visual_settle_cap_ms`.
  - Populate `visual_settled` on all 3 `ActionResponse` return paths.

- [ ] **Step 4: Run tests**
  - Run: `$HOME/.cargo/bin/cargo test -p oxium-core`
  - Expected: PASS (all `oxium-core` tests green).

- [ ] **Step 5: Commit**
  - `git add crates/oxium-core/src/virtual_device.rs`
  - `git commit -m "feat(core): implement two-tier hybrid quiescence in virtual device state machine"`

---

### Task 4: Android `app_process` Daemon Tier 1 + Tier 2 (`agents/android-daemon`)

**Files:**
- Modify: `agents/android-daemon/src/main/kotlin/dev/oxium/agent/Main.kt`
- Modify (if `kotlinc` + `d8` available): `crates/oxium-core/assets/oxium-agent.dex`

**Interfaces:**
- Consumes: `ActionRequest` JSON fields `quiescence_mode` (`"structural"|"hybrid"|"visual"`, default `"hybrid"`) and `visual_settle_cap_ms` (default `500`).
- Produces: `ActionResponse` JSON field `visual_settled` (`true`, `false`, or `null`).

- [ ] **Step 1: Update `captureLiveSnapshot()` in `Main.kt`**
  - Set `BUSY_LOADING` (`1 shl 8`) for `ProgressBar`/`CircularProgressIndicator` or incomplete `rangeInfo` (`current < max`) or busy `stateDescription`.
  - Set `WEB_CONTENT` (`1 shl 9`) when `clsName.contains("WebView")`.
  - Mix interactive window count and non-status-bar window screen bounds `(left, top, width, height, layer)` before traversal.
  - Exclude passive `TYPE_SYSTEM` `com.android.systemui` status/nav chrome (when unfocused & non-modal) from `structuralHash` while preserving active system dialogs.
  - Mix `layer`, `label`, `rangeInfo`, and `stateDescription` into `structuralHash`.

- [ ] **Step 2: Add Tier 1 (`isTargetOccluded`, `hasBusyLoading`, `hasWebContentAncestorOrSelf`) and Tier 2 (`computeRoiBounds`, `sampleRoiLuma16x16`, `isRoiLumaSettled`) helpers in `Main.kt`**
  - `sampleRoiLuma16x16(uiAuto, roi)`: calls `uiAuto.takeScreenshot()`, immediately recycles `Bitmap` in `finally`, returns `null` on `FLAG_SECURE`/unavailable surfaces without throwing.
  - `isRoiLumaSettled(prev, curr, isTextInput)`: exact `u8[256]` cell delta rules from Global Constraints.

- [ ] **Step 3: Wire Tier 1 + bookended Tier 2 loop into `executeAtomicActionJson()` and emit `visual_settled` in `buildActionResponseJson()`**
  - Match the exact semantics of Task 3 (occlusion gate on `tap`/`double_tap`/`long_press`/`swipe`, bounded busy soft-wait, bookended sample #1 at `requiredStable - 1` and sample #2 at `requiredStable` with `>= 24ms` gap, `24ms` visual settle loop with Tier 1 re-check, graceful degradation at `visual_settle_cap_ms`).

- [ ] **Step 4: Compile Android DEX (if `kotlinc` is installed) and note toolchain status**
  - Run: `ANDROID_HOME="$HOME/Android/Sdk" bash agents/android-daemon/build.sh` (if `kotlinc` available; otherwise verify Kotlin syntax/balance carefully and note `kotlinc` is absent on this host so CI / local SDK rebuilds `oxium-agent.dex`).

- [ ] **Step 5: Commit**
  - `git add agents/android-daemon/src/main/kotlin/dev/oxium/agent/Main.kt` (and `crates/oxium-core/assets/oxium-agent.dex` if rebuilt)
  - `git commit -m "feat(android-daemon): add two-tier hybrid quiescence and occlusion gate"`

---

### Task 5: iOS `XCTest` Daemon Tier 1 + Tier 2 & Final Verification (`agents/ios-daemon`)

**Files:**
- Modify: `agents/ios-daemon/Sources/OxiumIOSDaemon/OxiumDaemonServer.swift`

**Interfaces:**
- Consumes: `ActionRequest` JSON fields `quiescence_mode` (default `"hybrid"`) and `visual_settle_cap_ms` (default `500`).
- Produces: `ActionResponse` JSON field `visual_settled` (`true`, `false`, or `null`).

- [ ] **Step 1: Update `captureArenaOnMainThread()` in `OxiumDaemonServer.swift`**
  - Set `BUSY_LOADING` (`1 << 8`) for `.activityIndicator` / `.progressIndicator`.
  - Set `WEB_CONTENT` (`1 << 9`) for `.webView`.
  - Mix `layer`, `flags`, `frame`, `testId`, `label`, `text`, and `value` into `structuralHash` (parity with Rust & Android).

- [ ] **Step 2: Add Tier 1 (`isTargetOccluded`, `hasBusyLoading`, `hasWebContentAncestorOrSelf`) and Tier 2 (`computeRoiBounds`, `sampleRoiLuma16x16`, `isRoiLumaSettled`) helpers in `OxiumDaemonServer.swift`**
  - `sampleRoiLuma16x16(roi:)`: uses `XCUIScreen.main.screenshot().image.cgImage` cropped and drawn into a `16x16` grayscale `CGContext` (zero PNG encoding) under `#if canImport(XCTest) && os(iOS)`, returning `nil` safely otherwise.

- [ ] **Step 3: Wire Tier 1 + bookended Tier 2 loop into `executeAtomicActionJson()` and emit `visual_settled` in `encodeActionResponse()`**

- [ ] **Step 4: Run full workspace tests**
  - Run: `$HOME/.cargo/bin/cargo test --workspace`
  - Expected: PASS across all Rust crates.

- [ ] **Step 5: Commit**
  - `git add agents/ios-daemon/Sources/OxiumIOSDaemon/OxiumDaemonServer.swift`
  - `git commit -m "feat(ios-daemon): add two-tier hybrid quiescence, hash parity & occlusion gate"`
