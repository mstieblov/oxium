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

/// Cross-platform hardware / remote / Wear OS keys for TV, watch, and phone navigation.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKey {
    Back,
    Home,
    Menu,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    DpadCenter,
    Enter,
    VolumeUp,
    VolumeDown,
    VolumeMute,
    MediaPlayPause,
    MediaNext,
    MediaPrevious,
    Power,
    /// Wear OS primary side / stem button.
    StemPrimary,
    Stem1,
    Stem2,
    Stem3,
    Wakeup,
    AppSwitch,
    Search,
}

impl DeviceKey {
    pub fn as_snake_case(self) -> &'static str {
        match self {
            Self::Back => "back",
            Self::Home => "home",
            Self::Menu => "menu",
            Self::DpadUp => "dpad_up",
            Self::DpadDown => "dpad_down",
            Self::DpadLeft => "dpad_left",
            Self::DpadRight => "dpad_right",
            Self::DpadCenter => "dpad_center",
            Self::Enter => "enter",
            Self::VolumeUp => "volume_up",
            Self::VolumeDown => "volume_down",
            Self::VolumeMute => "volume_mute",
            Self::MediaPlayPause => "media_play_pause",
            Self::MediaNext => "media_next",
            Self::MediaPrevious => "media_previous",
            Self::Power => "power",
            Self::StemPrimary => "stem_primary",
            Self::Stem1 => "stem_1",
            Self::Stem2 => "stem_2",
            Self::Stem3 => "stem_3",
            Self::Wakeup => "wakeup",
            Self::AppSwitch => "app_switch",
            Self::Search => "search",
        }
    }

    pub fn from_snake_case(name: &str) -> Option<Self> {
        match name {
            "back" => Some(Self::Back),
            "home" => Some(Self::Home),
            "menu" => Some(Self::Menu),
            "dpad_up" => Some(Self::DpadUp),
            "dpad_down" => Some(Self::DpadDown),
            "dpad_left" => Some(Self::DpadLeft),
            "dpad_right" => Some(Self::DpadRight),
            "dpad_center" => Some(Self::DpadCenter),
            "enter" => Some(Self::Enter),
            "volume_up" => Some(Self::VolumeUp),
            "volume_down" => Some(Self::VolumeDown),
            "volume_mute" => Some(Self::VolumeMute),
            "media_play_pause" => Some(Self::MediaPlayPause),
            "media_next" => Some(Self::MediaNext),
            "media_previous" => Some(Self::MediaPrevious),
            "power" => Some(Self::Power),
            "stem_primary" => Some(Self::StemPrimary),
            "stem_1" => Some(Self::Stem1),
            "stem_2" => Some(Self::Stem2),
            "stem_3" => Some(Self::Stem3),
            "wakeup" => Some(Self::Wakeup),
            "app_switch" => Some(Self::AppSwitch),
            "search" => Some(Self::Search),
            _ => None,
        }
    }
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
    PressKey {
        key: DeviceKey,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u32>,
    },
    /// Wear OS rotary crown / bezel scroll using standard Android `AXIS_SCROLL` polarity
    /// (`delta > 0` scrolls up / toward top, `delta < 0` scrolls down / toward bottom).
    RotaryScroll { delta: i16 },
    /// Android TV / D-pad navigation: presses `key` up to `max_steps` times until target is focused.
    FocusWithDpad { key: DeviceKey, max_steps: u8 },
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
