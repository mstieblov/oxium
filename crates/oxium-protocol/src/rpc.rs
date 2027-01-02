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

/// Device screen orientation shared across config, runtime RPCs, and language bindings.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceOrientation {
    #[default]
    Portrait,
    LandscapeLeft,
    PortraitUpsideDown,
    LandscapeRight,
}

impl DeviceOrientation {
    pub fn as_snake_case(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::LandscapeLeft => "landscape_left",
            Self::PortraitUpsideDown => "portrait_upside_down",
            Self::LandscapeRight => "landscape_right",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "portrait" => Some(Self::Portrait),
            "landscape" | "landscape_left" => Some(Self::LandscapeLeft),
            "portrait_upside_down" | "reverse_portrait" => Some(Self::PortraitUpsideDown),
            "landscape_right" | "reverse_landscape" => Some(Self::LandscapeRight),
            _ => None,
        }
    }

    /// Android `settings put system user_rotation` value (`0..=3`).
    pub fn android_user_rotation(self) -> u8 {
        match self {
            Self::Portrait => 0,
            Self::LandscapeLeft => 1,
            Self::PortraitUpsideDown => 2,
            Self::LandscapeRight => 3,
        }
    }

    pub fn from_android_user_rotation(val: u8) -> Option<Self> {
        match val {
            0 => Some(Self::Portrait),
            1 => Some(Self::LandscapeLeft),
            2 => Some(Self::PortraitUpsideDown),
            3 => Some(Self::LandscapeRight),
            _ => None,
        }
    }
}

/// Application lifecycle state reported by `OxiumSession::get_app_state`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppState {
    NotInstalled,
    NotRunning,
    RunningInBackground,
    RunningInForeground,
}

impl AppState {
    pub fn as_snake_case(self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::NotRunning => "not_running",
            Self::RunningInBackground => "running_in_background",
            Self::RunningInForeground => "running_in_foreground",
        }
    }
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

/// Optional soft-keyboard IME action triggered after `TypeText`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImeAction {
    Done,
    Search,
    Next,
    Send,
    Go,
}

/// System-wide global accessibility actions backed by `UiAutomation.performGlobalAction`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlobalActionKind {
    Back,
    Home,
    Recents,
    Notifications,
    QuickSettings,
    PowerDialog,
    ToggleSplitScreen,
    LockScreen,
    TakeScreenshot,
    DismissNotificationShade,
}

impl GlobalActionKind {
    pub fn as_snake_case(self) -> &'static str {
        match self {
            Self::Back => "back",
            Self::Home => "home",
            Self::Recents => "recents",
            Self::Notifications => "notifications",
            Self::QuickSettings => "quick_settings",
            Self::PowerDialog => "power_dialog",
            Self::ToggleSplitScreen => "toggle_split_screen",
            Self::LockScreen => "lock_screen",
            Self::TakeScreenshot => "take_screenshot",
            Self::DismissNotificationShade => "dismiss_notification_shade",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "back" => Some(Self::Back),
            "home" => Some(Self::Home),
            "recents" | "app_switch" => Some(Self::Recents),
            "notifications" => Some(Self::Notifications),
            "quick_settings" => Some(Self::QuickSettings),
            "power_dialog" => Some(Self::PowerDialog),
            "toggle_split_screen" | "split_screen" => Some(Self::ToggleSplitScreen),
            "lock_screen" | "lock" => Some(Self::LockScreen),
            "take_screenshot" | "screenshot" => Some(Self::TakeScreenshot),
            "dismiss_notification_shade" | "dismiss_notifications" => {
                Some(Self::DismissNotificationShade)
            }
            _ => None,
        }
    }
}

/// Target focus type for `UiAutomation.findFocus`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusKind {
    Input,
    Accessibility,
}

impl FocusKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "input" => Some(Self::Input),
            "accessibility" | "a11y" => Some(Self::Accessibility),
            _ => None,
        }
    }
}

/// Result returned by `find_focus` (`Opcode::FindFocus`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusInfo {
    pub found: bool,
    pub test_id: Option<String>,
    pub label: Option<String>,
    pub text: Option<String>,
    pub role: Option<String>,
    pub bounds: Option<RectI16>,
    pub window_id: Option<i32>,
}

/// Rotation command for `UiAutomation.setRotation` (`Opcode::SetRotation`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RotationCommand {
    Freeze0,
    Freeze90,
    Freeze180,
    Freeze270,
    FreezeCurrent,
    Unfreeze,
}

impl RotationCommand {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "0" | "freeze_0" | "portrait" => Some(Self::Freeze0),
            "90" | "freeze_90" | "landscape" | "landscape_left" => Some(Self::Freeze90),
            "180" | "freeze_180" | "portrait_upside_down" | "reverse_portrait" => {
                Some(Self::Freeze180)
            }
            "270" | "freeze_270" | "landscape_right" | "reverse_landscape" => {
                Some(Self::Freeze270)
            }
            "freeze_current" | "freeze" | "lock" => Some(Self::FreezeCurrent),
            "unfreeze" | "auto" | "unlock" => Some(Self::Unfreeze),
            _ => None,
        }
    }
}

/// Runtime `AccessibilityServiceInfo` configuration (`Opcode::SetServiceConfig`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceConfigRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_not_important_views: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_view_ids: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retrieve_interactive_windows: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_accessibility_volume: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_types_mask: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_events: Option<bool>,
}

/// Request for `UiAutomation` frame stats (`Opcode::FrameStats`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameStatsRequest {
    /// One of `"get_animation"`, `"clear_animation"`, `"get_content"`, `"clear_content"`.
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<i32>,
}

/// Response returned by `Opcode::FrameStats`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameStatsResponse {
    pub ok: bool,
    pub refresh_period_ns: u64,
    pub frame_count: usize,
    #[serde(default)]
    pub timestamps_ns: Vec<i64>,
    #[serde(default)]
    pub rendered_timestamps_ns: Vec<i64>,
}

/// Metadata for a single window across all displays (`Opcode::ListDisplays`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayWindowInfo {
    pub window_id: i32,
    pub window_type: String,
    pub layer: i32,
    pub title: Option<String>,
    pub package_name: Option<String>,
    pub bounds: RectI16,
    pub focused: bool,
    pub active: bool,
}

/// Display entry returned by `getWindowsOnAllDisplays` (`Opcode::ListDisplays`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayInfo {
    pub display_id: i32,
    pub windows: Vec<DisplayWindowInfo>,
}

/// Filter used by `executeAndWaitForEvent` (`Opcode::ExecuteAndWaitEvent`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessibilityEventFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_contains: Option<String>,
}

/// Captured `AccessibilityEvent` streamed or returned by `executeAndWaitForEvent`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessibilityEventRecord {
    pub event_type: i32,
    pub event_type_name: String,
    pub package_name: Option<String>,
    pub class_name: Option<String>,
    #[serde(default)]
    pub text: Vec<String>,
    pub content_description: Option<String>,
    pub event_time_ms: i64,
}

/// Request for `Opcode::ExecuteAndWaitEvent`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WaitForEventRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionRequest>,
    pub filter: AccessibilityEventFilter,
    pub timeout_ms: u64,
}

/// Point inside a multi-touch gesture stroke.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GesturePoint {
    pub x: i16,
    pub y: i16,
    pub t_ms: u32,
}

/// One finger stroke inside `AtomicAction::MultiTouchGesture`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointerGestureStroke {
    pub points: Vec<GesturePoint>,
}

/// Clipboard edit action on a focused / targeted `AccessibilityNodeInfo`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardActionKind {
    Copy,
    Cut,
    Paste,
}

/// Standard `AccessibilityNodeInfo` actions not covered by touch gestures.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeActionKind {
    Expand,
    Collapse,
    Dismiss,
    Select,
    ScrollForward,
    ScrollBackward,
}

/// Snapshot metadata returned by arena-backed element queries (`text`, `bounds`, `is_visible`, etc.).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElementInfo {
    pub count: usize,
    pub visible: bool,
    pub enabled: bool,
    pub checked: bool,
    pub focused: bool,
    pub text: Option<String>,
    pub label: Option<String>,
    pub bounds: Option<RectI16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AtomicAction {
    Tap,
    DoubleTap,
    LongPress { duration_ms: u32 },
    TypeText {
        text: String,
        clear_first: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ime_action: Option<ImeAction>,
    },
    ClearText,
    Swipe { dx: i16, dy: i16, duration_ms: u32 },
    ScrollUntilVisible {
        max_swipes: u8,
        dx: i16,
        dy: i16,
        duration_ms: u32,
    },
    /// Two-finger pinch/zoom centered on the matched element (`scale_percent`: 100 = 1.0x, 200 = 2.0x, 50 = 0.5x).
    Pinch {
        scale_percent: u16,
        duration_ms: u32,
    },
    /// Drag the matched element to `target` selector.
    DragTo {
        target: Selector,
        duration_ms: u32,
    },
    /// Set a slider, stepper, or picker value natively (e.g. `"0.75"`, `"2026-12-22"`).
    SetValue {
        value: String,
    },
    /// Raw coordinate tap escape hatch for canvas / map / chart surfaces.
    TapAt {
        x: i16,
        y: i16,
    },
    LongPressAt {
        x: i16,
        y: i16,
        duration_ms: u32,
    },
    SwipeAt {
        x1: i16,
        y1: i16,
        x2: i16,
        y2: i16,
        duration_ms: u32,
    },
    HideKeyboard,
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
    /// System-wide accessibility action (`UiAutomation.performGlobalAction`).
    GlobalAction { action: GlobalActionKind },
    /// Hardware/keyboard press with explicit Android `KeyEvent` `meta_state` bitmask (e.g. `META_CTRL_ON`).
    PressKeyCombo {
        key: DeviceKey,
        meta_state: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u32>,
    },
    /// Arbitrary N-finger touch gesture using simultaneous `MotionEvent` pointers.
    MultiTouchGesture { strokes: Vec<PointerGestureStroke> },
    /// Stylus tap (`TOOL_TYPE_STYLUS`, `SOURCE_STYLUS`).
    StylusTap {
        x: i16,
        y: i16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pressure_percent: Option<u8>,
    },
    /// Mouse/pointer hover event (`ACTION_HOVER_MOVE`, `SOURCE_MOUSE`).
    HoverAt { x: i16, y: i16 },
    /// Sets text selection range on the matched node (`ACTION_SET_SELECTION`).
    SetSelection { start: i32, end: i32 },
    /// Executes `ACTION_COPY`, `ACTION_CUT`, or `ACTION_PASTE` on the matched node.
    ClipboardAction { action: ClipboardActionKind },
    /// Executes `ACTION_EXPAND`, `ACTION_COLLAPSE`, `ACTION_DISMISS`, `ACTION_SELECT`, `ACTION_SCROLL_FORWARD/BACKWARD`.
    NodeAction { action: NodeActionKind },
    /// Invokes a custom `AccessibilityAction` by label (e.g. Jetpack Compose `customActions`).
    CustomAction { action_label: String },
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
    /// Optional Android API 33+ flag passed to `UiAutomation.injectInputEvent(event, sync, waitForAnimations)`.
    #[serde(default)]
    pub wait_for_animations: bool,
    /// Optional target display ID for multi-display / Android Automotive OS (AAOS)
    /// capture and input injection (`InputEvent.setDisplayId`, API 29+ / `getWindowsOnAllDisplays`, API 30+).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_id: Option<i32>,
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
