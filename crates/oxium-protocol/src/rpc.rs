use serde::{Deserialize, Serialize};

use crate::arena::RectI16;
use crate::selector::Selector;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformKind {
    Android,
    Ios,
    VirtualLoopback,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceHandshake {
    pub platform: PlatformKind,
    pub device_id: String,
    pub os_version: String,
    pub screen_width: u16,
    pub screen_height: u16,
    pub agent_version: String,
}

/// Playwright-style auto-retrying UI assertion conditions evaluated inside Rust's quiescence loop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "condition", rename_all = "snake_case")]
pub enum ExpectCondition {
    ToBeVisible,
    NotToBeVisible,
    ToBeEnabled,
    ToBeDisabled,
    ToBeChecked,
    NotToBeChecked,
    ToBeFocused,
    ToHaveText { expected: String },
    ToContainText { substring: String },
    ToMatchText { pattern: String },
    ToHaveCount { count: usize },
}

/// Auto-retrying network / WireMock assertion conditions evaluated inside `OxiumSession`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NetworkExpectation {
    StubCalled {
        stub_id: String,
        #[serde(default)]
        times: Option<u64>,
        #[serde(default)]
        min_times: Option<u64>,
    },
    EndpointCalled {
        method: String,
        url_path: String,
        #[serde(default)]
        times: Option<usize>,
        #[serde(default)]
        status: Option<u16>,
    },
    NoUnmockedRequests,
    WsConnected {
        channel_id: String,
        #[serde(default)]
        min_connections: Option<usize>,
    },
    WsReceivedText {
        channel_id: String,
        #[serde(default)]
        exact: Option<String>,
        #[serde(default)]
        contains: Option<String>,
        #[serde(default)]
        times: Option<usize>,
    },
    WsReceivedJson {
        channel_id: String,
        expected: serde_json::Value,
    },
    WsClosed {
        channel_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AtomicAction {
    Tap,
    DoubleTap,
    LongPress { duration_ms: u32 },
    TypeText { text: String, clear_first: bool },
    ClearText,
    Swipe { dx: i16, dy: i16, duration_ms: u32 },
    ScrollUntilVisible {
        max_swipes: u8,
        dx: i16,
        dy: i16,
        duration_ms: u32,
    },
    PressBack,
    AssertVisible,
    AssertNotVisible,
    Expect {
        #[serde(flatten)]
        condition: ExpectCondition,
    },
}

/// Quiescence verification strategy executed on-device before atomic actions and assertions.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuiescenceMode {
    /// Tier 1 only: structural hash + window bounds + occlusion + bounded busy wait.
    Structural,
    /// Default: Tier 1 + bounded in-memory Target-ROI (or viewport) `16x16` luma settle.
    #[default]
    Hybrid,
    /// Strict visual settle: Tier 1 + Target-ROI / viewport luma settle on all actions and assertions.
    Visual,
}

pub fn default_visual_settle_cap_ms() -> u64 {
    500
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActionRequest {
    pub selector: Selector,
    pub action: AtomicAction,
    pub timeout_ms: u64,
    pub quiescence_frames: u8,
    #[serde(default)]
    pub quiescence_mode: QuiescenceMode,
    #[serde(default = "default_visual_settle_cap_ms")]
    pub visual_settle_cap_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActionResponse {
    pub ok: bool,
    pub settled_frames: u8,
    pub elapsed_ms: u64,
    pub matched_bounds: Option<RectI16>,
    pub matched_text: Option<String>,
    pub diagnostic: Option<String>,
    #[serde(default)]
    pub visual_settled: Option<bool>,
}

/// Unsolicited event streamed from device micro-daemon during `oxium record`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordedTouchEvent {
    pub mono_ms: u64,
    pub x: i16,
    pub y: i16,
    pub action: AtomicAction,
    pub selector: Selector,
    pub post_landmark: Option<Selector>,
}
