use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::Request;
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use oxium_protocol::{
    AccessibilityEventRecord, ActionRequest, ActionResponse, AppState, AtomicAction,
    DeviceHandshake, DeviceOrientation, DisplayInfo, DisplayWindowInfo, ExpectCondition, FocusInfo,
    FrameStatsResponse, NodeBuilder, Opcode, PlatformKind, QuiescenceMode, ROI_LUMA_CELLS,
    RecordedTouchEvent, RectI16, Selector, UiArenaSnapshot, UiRole, WaitForEventRequest,
    WireFrame, compute_roi_bounds, flags, is_roi_luma_settled, node_flags, read_frame,
    render_arena_wireframe_png, synthesize_resilient_selector, write_frame,
};
use parking_lot::Mutex;
use regex::Regex;
use serde_json::json;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::Message;
use tokio_tungstenite::client_async;

#[derive(Clone, Debug, PartialEq, Eq)]
enum VirtualScreen {
    Login {
        email: String,
        anim_offset_y: i16,
        error_banner: Option<String>,
    },
    Dashboard {
        user_name: String,
        balance_text: String,
        biometrics_enabled: bool,
        scroll_page: u8,
        payment_status: Option<String>,
        live_ws_banner: Option<String>,
    },
}

#[derive(Clone, Debug, Default)]
struct VisualQuiescenceSim {
    overlay_scrim_frames: u32,
    gpu_fade_frames: u32,
    infinite_shimmer: bool,
    sample_counter: u64,
}

impl VisualQuiescenceSim {
    fn sample_roi(&mut self, _roi: RectI16) -> [u8; ROI_LUMA_CELLS] {
        self.sample_counter = self.sample_counter.wrapping_add(1);
        let luma = if self.infinite_shimmer {
            if self.sample_counter % 2 == 0 {
                80
            } else {
                180
            }
        } else if self.gpu_fade_frames > 0 {
            let v = 220u8.saturating_sub((self.gpu_fade_frames.min(4) as u8) * 40);
            self.gpu_fade_frames -= 1;
            v
        } else {
            220
        };
        [luma; ROI_LUMA_CELLS]
    }
}

fn should_run_tier2(mode: QuiescenceMode, action: &AtomicAction, is_web_content: bool) -> bool {
    match mode {
        QuiescenceMode::Structural => false,
        QuiescenceMode::Visual => true,
        QuiescenceMode::Hybrid => match action {
            AtomicAction::AssertVisible | AtomicAction::AssertNotVisible | AtomicAction::Expect { .. } => {
                is_web_content
            }
            AtomicAction::ScrollUntilVisible { .. } => false,
            _ => true,
        },
    }
}

async fn run_tier2_visual_settle<F>(
    sim: &Arc<Mutex<VisualQuiescenceSim>>,
    roi: RectI16,
    is_text_input: bool,
    roi_sample_prev: &mut Option<([u8; ROI_LUMA_CELLS], Instant)>,
    visual_settle_cap_ms: u64,
    remaining_timeout: Duration,
    mut tier1_still_valid: F,
) -> Option<bool>
where
    F: FnMut() -> bool,
{
    let min_gap = Duration::from_millis(24);
    let cap = Duration::from_millis(visual_settle_cap_ms).min(remaining_timeout);
    let visual_started = Instant::now();

    let mut prev = match roi_sample_prev.take() {
        Some((sample, taken_at)) => {
            let elapsed = taken_at.elapsed();
            if elapsed < min_gap {
                tokio::time::sleep(min_gap - elapsed).await;
            }
            sample
        }
        None => {
            let sample = sim.lock().sample_roi(roi);
            tokio::time::sleep(min_gap).await;
            sample
        }
    };

    loop {
        if !tier1_still_valid() {
            return None;
        }
        let curr = sim.lock().sample_roi(roi);
        if is_roi_luma_settled(&prev, &curr, is_text_input) {
            return Some(true);
        }
        if visual_started.elapsed() >= cap {
            return Some(false);
        }
        prev = curr;
        tokio::time::sleep(min_gap).await;
    }
}

#[derive(Clone, Debug)]
struct VirtualEnvState {
    permissions: HashSet<String>,
    orientation: DeviceOrientation,
    files: HashMap<String, Vec<u8>>,
    media: Vec<String>,
    installed_apps: HashSet<String>,
    app_states: HashMap<String, AppState>,
    appearance_dark: bool,
    font_scale: f32,
    locale: String,
    timezone: String,
    location: Option<(f64, f64)>,
    clipboard: String,
    keyboard_visible: bool,
    biometric_enrolled: bool,
    battery_level: u8,
    battery_charging: bool,
    wifi_enabled: bool,
    cellular_enabled: bool,
    airplane_mode: bool,
    locked: bool,
    notifications: Vec<String>,
    active_context: String,
    webview_contexts: Vec<String>,
}

impl Default for VirtualEnvState {
    fn default() -> Self {
        let mut installed_apps = HashSet::new();
        installed_apps.insert("com.example.shop".to_owned());
        let mut app_states = HashMap::new();
        app_states.insert("com.example.shop".to_owned(), AppState::RunningInForeground);
        Self {
            permissions: HashSet::new(),
            orientation: DeviceOrientation::Portrait,
            files: HashMap::new(),
            media: Vec::new(),
            installed_apps,
            app_states,
            appearance_dark: false,
            font_scale: 1.0,
            locale: "en-US".to_owned(),
            timezone: "UTC".to_owned(),
            location: None,
            clipboard: String::new(),
            keyboard_visible: false,
            biometric_enrolled: false,
            battery_level: 100,
            battery_charging: true,
            wifi_enabled: true,
            cellular_enabled: true,
            airplane_mode: false,
            locked: false,
            notifications: Vec::new(),
            active_context: "NATIVE".to_owned(),
            webview_contexts: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub struct VirtualDeviceController {
    state: Arc<Mutex<VirtualScreen>>,
    env: Arc<Mutex<VirtualEnvState>>,
    touch_tx: mpsc::UnboundedSender<(i16, i16, AtomicAction)>,
}

impl VirtualDeviceController {
    pub fn grant_permission(&self, permission: &str) {
        self.env.lock().permissions.insert(permission.to_owned());
    }

    pub fn revoke_permission(&self, permission: &str) {
        self.env.lock().permissions.remove(permission);
    }

    pub fn reset_permissions(&self) {
        self.env.lock().permissions.clear();
    }

    pub fn has_permission(&self, permission: &str) -> bool {
        self.env.lock().permissions.contains(permission)
    }

    pub fn set_orientation(&self, orientation: DeviceOrientation) {
        self.env.lock().orientation = orientation;
    }

    pub fn get_orientation(&self) -> DeviceOrientation {
        self.env.lock().orientation
    }

    pub fn push_file(&self, remote_path: &str, bytes: Vec<u8>) {
        self.env.lock().files.insert(remote_path.to_owned(), bytes);
    }

    pub fn pull_file(&self, remote_path: &str) -> Option<Vec<u8>> {
        self.env.lock().files.get(remote_path).cloned()
    }

    pub fn add_media(&self, path: &str) -> String {
        let mut guard = self.env.lock();
        guard.media.push(path.to_owned());
        path.to_owned()
    }

    pub fn media_files(&self) -> Vec<String> {
        self.env.lock().media.clone()
    }

    pub fn install_app(&self, app_id: &str) {
        let mut guard = self.env.lock();
        guard.installed_apps.insert(app_id.to_owned());
        guard.app_states.insert(app_id.to_owned(), AppState::NotRunning);
    }

    pub fn uninstall_app(&self, app_id: &str) {
        let mut guard = self.env.lock();
        guard.installed_apps.remove(app_id);
        guard.app_states.insert(app_id.to_owned(), AppState::NotInstalled);
    }

    pub fn is_app_installed(&self, app_id: &str) -> bool {
        self.env.lock().installed_apps.contains(app_id)
    }

    pub fn set_app_state(&self, app_id: &str, state: AppState) {
        let mut guard = self.env.lock();
        if state != AppState::NotInstalled {
            guard.installed_apps.insert(app_id.to_owned());
        }
        guard.app_states.insert(app_id.to_owned(), state);
    }

    pub fn get_app_state(&self, app_id: &str) -> AppState {
        let guard = self.env.lock();
        if !guard.installed_apps.contains(app_id) {
            return AppState::NotInstalled;
        }
        guard
            .app_states
            .get(app_id)
            .copied()
            .unwrap_or(AppState::NotRunning)
    }

    pub fn set_appearance(&self, dark: bool) {
        self.env.lock().appearance_dark = dark;
    }

    pub fn is_dark_mode(&self) -> bool {
        self.env.lock().appearance_dark
    }

    pub fn set_font_scale(&self, scale: f32) {
        self.env.lock().font_scale = scale.clamp(0.5, 3.0);
    }

    pub fn font_scale(&self) -> f32 {
        self.env.lock().font_scale
    }

    pub fn set_locale(&self, locale: &str) {
        self.env.lock().locale = locale.to_owned();
    }

    pub fn locale(&self) -> String {
        self.env.lock().locale.clone()
    }

    pub fn set_timezone(&self, tz: &str) {
        self.env.lock().timezone = tz.to_owned();
    }

    pub fn timezone(&self) -> String {
        self.env.lock().timezone.clone()
    }

    pub fn set_location(&self, lat: f64, lon: f64) {
        self.env.lock().location = Some((lat, lon));
    }

    pub fn clear_location(&self) {
        self.env.lock().location = None;
    }

    pub fn location(&self) -> Option<(f64, f64)> {
        self.env.lock().location
    }

    pub fn set_clipboard(&self, text: &str) {
        self.env.lock().clipboard = text.to_owned();
    }

    pub fn get_clipboard(&self) -> String {
        self.env.lock().clipboard.clone()
    }

    pub fn set_keyboard_visible(&self, visible: bool) {
        self.env.lock().keyboard_visible = visible;
    }

    pub fn is_keyboard_visible(&self) -> bool {
        self.env.lock().keyboard_visible
    }

    pub fn set_biometric_enrolled(&self, enrolled: bool) {
        self.env.lock().biometric_enrolled = enrolled;
    }

    pub fn is_biometric_enrolled(&self) -> bool {
        self.env.lock().biometric_enrolled
    }

    pub fn set_battery(&self, level: u8, charging: bool) {
        let mut g = self.env.lock();
        g.battery_level = level.min(100);
        g.battery_charging = charging;
    }

    pub fn battery(&self) -> (u8, bool) {
        let g = self.env.lock();
        (g.battery_level, g.battery_charging)
    }

    pub fn set_connectivity(&self, wifi: Option<bool>, cellular: Option<bool>, airplane: Option<bool>) {
        let mut g = self.env.lock();
        if let Some(w) = wifi {
            g.wifi_enabled = w;
        }
        if let Some(c) = cellular {
            g.cellular_enabled = c;
        }
        if let Some(a) = airplane {
            g.airplane_mode = a;
        }
    }

    pub fn connectivity(&self) -> (bool, bool, bool) {
        let g = self.env.lock();
        (g.wifi_enabled, g.cellular_enabled, g.airplane_mode)
    }

    pub fn set_locked(&self, locked: bool) {
        self.env.lock().locked = locked;
    }

    pub fn is_locked(&self) -> bool {
        self.env.lock().locked
    }

    pub fn push_notification(&self, payload_json: &str) {
        self.env.lock().notifications.push(payload_json.to_owned());
    }

    pub fn notifications(&self) -> Vec<String> {
        self.env.lock().notifications.clone()
    }

    pub fn set_webview_contexts(&self, contexts: Vec<String>) {
        self.env.lock().webview_contexts = contexts;
    }

    pub fn contexts(&self) -> Vec<String> {
        let mut out = vec!["NATIVE".to_owned()];
        out.extend(self.env.lock().webview_contexts.iter().cloned());
        out
    }

    pub fn set_active_context(&self, ctx: &str) {
        self.env.lock().active_context = ctx.to_owned();
    }

    pub fn active_context(&self) -> String {
        self.env.lock().active_context.clone()
    }

    /// Simulates a human tester interacting directly with the screen during `oxium record`.
    pub async fn simulate_human_gesture(&self, x: i16, y: i16, action: AtomicAction) {
        let _ = self.touch_tx.send((x, y, action));
        // Yield briefly so the daemon processes the touch + MITM HTTP call + emits stream frame
        tokio::time::sleep(Duration::from_millis(35)).await;
    }

    /// Triggers a 2-frame layout animation to test Oxium's 3-frame `XXH3` UI quiescence gate.
    pub fn trigger_layout_animation(&self) {
        let mut guard = self.state.lock();
        if let VirtualScreen::Login { anim_offset_y, .. } = &mut *guard {
            *anim_offset_y = 24;
        }
    }

    /// Resets the virtual app to a clean cold-launch `Login` screen (`clear_state`).
    pub fn reset_app_state(&self) {
        *self.state.lock() = VirtualScreen::Login {
            email: String::new(),
            anim_offset_y: 0,
            error_banner: None,
        };
    }

    /// Opens a deep link (`myapp://...`, `com.example.shop://...`, `https://...`, or Expo `exp://.../--/...`).
    pub fn open_deep_link(&self, url: &str) {
        let route_part = if let Some((_, expo_subpath)) = url.split_once("/--/") {
            expo_subpath
        } else if let Some((_, after_scheme)) = url.split_once("://") {
            after_scheme
        } else {
            url
        };
        let (path_part, query_part) = route_part
            .split_once('?')
            .unwrap_or((route_part, ""));
        let user = query_part
            .split('&')
            .find_map(|kv| kv.strip_prefix("user="))
            .unwrap_or("DeepLink User");
        let balance = query_part
            .split('&')
            .find_map(|kv| kv.strip_prefix("balance="))
            .unwrap_or("$3,750.00");

        if path_part.contains("dashboard") {
            *self.state.lock() = VirtualScreen::Dashboard {
                user_name: user.replace("%20", " "),
                balance_text: balance.to_owned(),
                biometrics_enabled: false,
                scroll_page: 0,
                payment_status: None,
                live_ws_banner: None,
            };
        } else if path_part.contains("login") {
            self.reset_app_state();
        }
    }
}

/// Spawns an in-memory mobile device micro-daemon speaking the exact `oxium-protocol` binary wire format
/// and routing real HTTP API requests through Oxium's embedded MITM proxy (`proxy_addr`).
pub fn spawn_virtual_device_daemon<S>(
    stream: S,
    proxy_addr: SocketAddr,
    session_epoch: Instant,
) -> VirtualDeviceController
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let state = Arc::new(Mutex::new(VirtualScreen::Login {
        email: String::new(),
        anim_offset_y: 16, // Starts mid-transition to exercise the 3-frame XXH3 quiescence loop!
        error_banner: None,
    }));
    let env = Arc::new(Mutex::new(VirtualEnvState::default()));
    let sim = Arc::new(Mutex::new(VisualQuiescenceSim::default()));
    let (touch_tx, mut touch_rx) = mpsc::unbounded_channel::<(i16, i16, AtomicAction)>();

    let state_task = Arc::clone(&state);
    let env_task = Arc::clone(&env);
    let sim_task = Arc::clone(&sim);
    tokio::spawn(async move {
        let (mut reader, mut writer) = tokio::io::split(stream);
        let mut record_mode = false;

        loop {
            tokio::select! {
                Some((x, y, gesture)) = touch_rx.recv() => {
                    let pre_arena = build_arena(&mut state_task.lock(), session_epoch);
                    if let Some(hit_idx) = pre_arena.hit_test(x, y) {
                        let selector = synthesize_resilient_selector(&pre_arena, hit_idx);
                        let mono_ms = session_epoch.elapsed().as_millis() as u64;
                        apply_interaction(&state_task, hit_idx, &pre_arena, &gesture, proxy_addr).await;
                        let post_arena = build_arena(&mut state_task.lock(), session_epoch);
                        let post_landmark = detect_screen_landmark(&post_arena);

                        if record_mode {
                            let ev = RecordedTouchEvent {
                                mono_ms,
                                x,
                                y,
                                action: gesture,
                                selector,
                                post_landmark,
                            };
                            if let Ok(bytes) = serde_json::to_vec(&ev)
                                && let Ok(frame) = WireFrame::encode(
                                    Opcode::EventTouchCaptured,
                                    0,
                                    flags::STREAM_EVENT,
                                    &bytes,
                                )
                            {
                                let _ = write_frame(&mut writer, &frame).await;
                            }
                        }
                    }
                }
                incoming = read_frame(&mut reader) => {
                    let Ok(frame) = incoming else { break; };
                    let req_id = frame.header.request_id;
                    let Ok(opcode) = frame.header.opcode_enum() else { continue; };
                    let Ok(payload) = frame.decode_payload() else { continue; };

                    let reply = match opcode {
                        Opcode::Ping => WireFrame::encode(Opcode::Ping, req_id, flags::RESPONSE, b"PONG"),
                        Opcode::DeviceInfo => {
                            let info = DeviceHandshake {
                                platform: PlatformKind::VirtualLoopback,
                                device_id: "oxium-virtual-pixel-9".into(),
                                os_version: "Android 16 / React Native Fabric 0.79".into(),
                                screen_width: 1080,
                                screen_height: 2400,
                                agent_version: env!("CARGO_PKG_VERSION").into(),
                            };
                            let bytes = serde_json::to_vec(&info).unwrap_or_default();
                            WireFrame::encode(Opcode::DeviceInfo, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::CaptureArena => {
                            let arena = build_arena(&mut state_task.lock(), session_epoch);
                            let raw = arena.to_wire_bytes();
                            WireFrame::encode(Opcode::CaptureArena, req_id, flags::RESPONSE, &raw)
                        }
                        Opcode::CaptureScreenshot => {
                            let arena = build_arena(&mut state_task.lock(), session_epoch);
                            let png = render_arena_wireframe_png(&arena, None, 4);
                            WireFrame::encode(Opcode::CaptureScreenshot, req_id, flags::RESPONSE, &png)
                        }
                        Opcode::SetRecordMode => {
                            record_mode = payload.first().copied().unwrap_or(0) != 0;
                            WireFrame::encode(Opcode::SetRecordMode, req_id, flags::RESPONSE, &[1])
                        }
                        Opcode::GlobalAction => {
                            let bytes = serde_json::to_vec(&json!({ "ok": true })).unwrap_or_default();
                            WireFrame::encode(Opcode::GlobalAction, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::ClearCache => {
                            let bytes = serde_json::to_vec(&json!({ "ok": true })).unwrap_or_default();
                            WireFrame::encode(Opcode::ClearCache, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::FindFocus => {
                            let info = FocusInfo {
                                found: false,
                                test_id: None,
                                label: None,
                                text: None,
                                role: None,
                                bounds: None,
                                window_id: None,
                            };
                            let bytes = serde_json::to_vec(&info).unwrap_or_default();
                            WireFrame::encode(Opcode::FindFocus, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::SetServiceConfig => {
                            let bytes = serde_json::to_vec(&json!({ "ok": true })).unwrap_or_default();
                            WireFrame::encode(Opcode::SetServiceConfig, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::WaitForIdle => {
                            let bytes = serde_json::to_vec(&json!({ "ok": true, "timed_out": false })).unwrap_or_default();
                            WireFrame::encode(Opcode::WaitForIdle, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::SetRotation => {
                            let bytes = serde_json::to_vec(&json!({ "ok": true })).unwrap_or_default();
                            WireFrame::encode(Opcode::SetRotation, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::FrameStats => {
                            let stats = FrameStatsResponse {
                                ok: true,
                                refresh_period_ns: 16_666_666,
                                frame_count: 0,
                                timestamps_ns: Vec::new(),
                                rendered_timestamps_ns: Vec::new(),
                            };
                            let bytes = serde_json::to_vec(&stats).unwrap_or_default();
                            WireFrame::encode(Opcode::FrameStats, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::ExecuteAndWaitEvent => {
                            if let Ok(wait_req) = serde_json::from_slice::<WaitForEventRequest>(&payload)
                                && let Some(act_req) = wait_req.action
                            {
                                let _ = execute_atomic_on_device(
                                    &state_task,
                                    &sim_task,
                                    act_req,
                                    proxy_addr,
                                    session_epoch,
                                )
                                .await;
                            }
                            let ev = AccessibilityEventRecord {
                                event_type: 32,
                                event_type_name: "TYPE_WINDOW_STATE_CHANGED".to_owned(),
                                package_name: Some("com.example.shop".to_owned()),
                                class_name: Some("android.widget.FrameLayout".to_owned()),
                                text: Vec::new(),
                                content_description: None,
                                event_time_ms: session_epoch.elapsed().as_millis() as i64,
                            };
                            let bytes = serde_json::to_vec(&ev).unwrap_or_default();
                            WireFrame::encode(Opcode::ExecuteAndWaitEvent, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::ListDisplays => {
                            let displays = vec![DisplayInfo {
                                display_id: 0,
                                windows: vec![DisplayWindowInfo {
                                    window_id: 1,
                                    window_type: "application".to_owned(),
                                    layer: 0,
                                    title: Some("VirtualApp".to_owned()),
                                    package_name: Some("com.example.shop".to_owned()),
                                    bounds: RectI16::new(0, 0, 1080, 2400),
                                    focused: true,
                                    active: true,
                                }],
                            }];
                            let bytes = serde_json::to_vec(&displays).unwrap_or_default();
                            WireFrame::encode(Opcode::ListDisplays, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::GetRotation => {
                            let bytes = serde_json::to_vec(&json!({ "orientation": "portrait" })).unwrap_or_default();
                            WireFrame::encode(Opcode::GetRotation, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::GetAppState => {
                            let bytes = serde_json::to_vec(&json!({ "state": "running_in_foreground" })).unwrap_or_default();
                            WireFrame::encode(Opcode::GetAppState, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::SetAppearance => {
                            let bytes = serde_json::to_vec(&json!({ "ok": true })).unwrap_or_default();
                            WireFrame::encode(Opcode::SetAppearance, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::ResetPermission => {
                            let bytes = serde_json::to_vec(&json!({ "ok": true })).unwrap_or_default();
                            WireFrame::encode(Opcode::ResetPermission, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::SetClipboard => {
                            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&payload)
                                && let Some(text) = v.get("text").and_then(|t| t.as_str())
                            {
                                env_task.lock().clipboard = text.to_owned();
                            }
                            let bytes = serde_json::to_vec(&json!({ "ok": true })).unwrap_or_default();
                            WireFrame::encode(Opcode::SetClipboard, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::GetClipboard => {
                            let text = env_task.lock().clipboard.clone();
                            let bytes = serde_json::to_vec(&json!({ "text": text })).unwrap_or_default();
                            WireFrame::encode(Opcode::GetClipboard, req_id, flags::RESPONSE, &bytes)
                        }
                        Opcode::ExecuteAction => {
                            match serde_json::from_slice::<ActionRequest>(&payload) {
                                Ok(req) => {
                                    let resp = execute_atomic_on_device(
                                        &state_task,
                                        &sim_task,
                                        req,
                                        proxy_addr,
                                        session_epoch,
                                    )
                                    .await;
                                    let bytes = serde_json::to_vec(&resp).unwrap_or_default();
                                    WireFrame::encode(Opcode::ExecuteAction, req_id, flags::RESPONSE, &bytes)
                                }
                                Err(e) => WireFrame::encode(
                                    Opcode::ExecuteAction,
                                    req_id,
                                    flags::RESPONSE | flags::ERROR,
                                    e.to_string().as_bytes(),
                                ),
                            }
                        }
                        _ => WireFrame::encode(
                            opcode,
                            req_id,
                            flags::RESPONSE | flags::ERROR,
                            b"unsupported opcode",
                        ),
                    };

                    if let Ok(out_frame) = reply
                        && write_frame(&mut writer, &out_frame).await.is_err()
                    {
                        break;
                    }
                }
            }
        }
    });

    VirtualDeviceController { state, env, touch_tx }
}

/// Deterministic on-device state machine implementing Tier 1 (structural hash, occlusion check,
/// bounded busy-indicator soft-wait) and Tier 2 (bookended `16x16` Target-ROI quantized luma
/// verification with graceful degradation at `visual_settle_cap_ms`).
async fn execute_atomic_on_device(
    state: &Arc<Mutex<VirtualScreen>>,
    sim: &Arc<Mutex<VisualQuiescenceSim>>,
    req: ActionRequest,
    proxy_addr: SocketAddr,
    epoch: Instant,
) -> ActionResponse {
    let started = Instant::now();
    let deadline = Duration::from_millis(req.timeout_ms.max(50));
    let required_stable = req.quiescence_frames.max(1);
    let busy_cap = Duration::from_millis(req.visual_settle_cap_ms.min(req.timeout_ms / 3).min(600));
    let enforce_occlusion = matches!(
        req.action,
        AtomicAction::Tap
            | AtomicAction::DoubleTap
            | AtomicAction::LongPress { .. }
            | AtomicAction::Swipe { .. }
            | AtomicAction::TypeText { .. }
    );

    let mut stable_streak: u8 = 0;
    let mut prev_hash: Option<u64> = None;
    let mut prev_bounds: Option<RectI16> = None;
    let mut last_failure_reason: Option<String>;
    let mut swipes_performed: u8 = 0;
    let mut busy_wait_started: Option<Instant> = None;
    let mut roi_sample_prev: Option<([u8; ROI_LUMA_CELLS], Instant)> = None;

    loop {
        let mut arena = build_arena(&mut state.lock(), epoch);
        {
            let mut sim_guard = sim.lock();
            if sim_guard.overlay_scrim_frames > 0 {
                if sim_guard.overlay_scrim_frames != u32::MAX {
                    sim_guard.overlay_scrim_frames -= 1;
                }
                arena.push_node(NodeBuilder {
                    parent_idx: Some(0),
                    role: UiRole::View,
                    flags: node_flags::VISIBLE
                        | node_flags::ENABLED
                        | node_flags::CLICKABLE
                        | node_flags::BUSY_LOADING,
                    bounds: RectI16::new(0, 0, arena.screen_width as i16, arena.screen_height as i16),
                    test_id: Some("loading_scrim"),
                    label: Some("Loading overlay"),
                    ..Default::default()
                });
            }
        }
        let matches = req.selector.resolve(&arena);

        if let AtomicAction::ScrollUntilVisible {
            max_swipes, dy, ..
        } = req.action
            && matches.is_empty()
            && swipes_performed < max_swipes
        {
            swipes_performed += 1;
            {
                let mut guard = state.lock();
                if let VirtualScreen::Dashboard { scroll_page, .. } = &mut *guard {
                    if dy < 0 {
                        *scroll_page = scroll_page.saturating_add(1).min(4);
                    } else if dy > 0 {
                        *scroll_page = scroll_page.saturating_sub(1);
                    }
                }
            }
            stable_streak = 0;
            prev_hash = None;
            prev_bounds = None;
            busy_wait_started = None;
            roi_sample_prev = None;
            tokio::time::sleep(Duration::from_millis(8)).await;
            continue;
        }

        let eval = evaluate_action_candidate(&arena, &matches, &req.action);
        match eval {
            CandidateEval::SatisfiedNoElement => {
                let tree_hash = arena.structural_quiescence_hash();
                if prev_hash == Some(tree_hash) {
                    stable_streak = stable_streak.saturating_add(1);
                } else {
                    stable_streak = 1;
                    prev_hash = Some(tree_hash);
                    roi_sample_prev = None;
                }
                let run_tier2 = should_run_tier2(req.quiescence_mode, &req.action, false);
                let roi_opt = if run_tier2 {
                    compute_roi_bounds(None, arena.screen_width, arena.screen_height, false)
                } else {
                    None
                };
                if run_tier2
                    && stable_streak == required_stable.saturating_sub(1).max(1)
                    && roi_sample_prev.is_none()
                    && let Some(roi) = roi_opt
                {
                    let sample = sim.lock().sample_roi(roi);
                    roi_sample_prev = Some((sample, Instant::now()));
                }
                if stable_streak >= required_stable {
                    let visual_settled = if let Some(roi) = roi_opt {
                        let expected_hash = tree_hash;
                        let settle_res = run_tier2_visual_settle(
                            sim,
                            roi,
                            false,
                            &mut roi_sample_prev,
                            req.visual_settle_cap_ms,
                            deadline.saturating_sub(started.elapsed()),
                            || {
                                let snap = build_arena(&mut state.lock(), epoch);
                                snap.structural_quiescence_hash() == expected_hash
                            },
                        )
                        .await;
                        match settle_res {
                            Some(settled) => Some(settled),
                            None => {
                                stable_streak = 0;
                                prev_hash = None;
                                prev_bounds = None;
                                roi_sample_prev = None;
                                continue;
                            }
                        }
                    } else if run_tier2 {
                        Some(false)
                    } else {
                        None
                    };
                    if matches!(
                        req.action,
                        AtomicAction::PressBack
                            | AtomicAction::PressKey {
                                key: oxium_protocol::rpc::DeviceKey::Back,
                                ..
                            }
                            | AtomicAction::GlobalAction {
                                action: oxium_protocol::rpc::GlobalActionKind::Back,
                            }
                    ) {
                        let mut guard = state.lock();
                        if matches!(*guard, VirtualScreen::Dashboard { .. }) {
                            *guard = VirtualScreen::Login {
                                email: String::new(),
                                anim_offset_y: 0,
                                error_banner: None,
                            };
                        }
                    }
                    return ActionResponse {
                        ok: true,
                        settled_frames: stable_streak,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        matched_bounds: None,
                        matched_text: None,
                        diagnostic: None,
                        visual_settled,
                    };
                }
                last_failure_reason = None;
            }
            CandidateEval::SatisfiedSingle(idx) => {
                if enforce_occlusion
                    && let Some(occ_idx) = arena.is_target_occluded(idx)
                {
                    let occ = &arena.nodes[occ_idx];
                    let (cx, cy) = arena.nodes[idx].bounds.center();
                    let desc = arena
                        .node_test_id(occ_idx)
                        .or_else(|| arena.node_label(occ_idx))
                        .unwrap_or("overlay");
                    stable_streak = 0;
                    prev_hash = None;
                    prev_bounds = None;
                    busy_wait_started = None;
                    roi_sample_prev = None;
                    last_failure_reason = Some(format!(
                        "target center ({cx}, {cy}) occluded by {:?} overlay ({desc})",
                        occ.layer_enum()
                    ));
                } else if arena.has_busy_loading_in_active_layers()
                    && busy_wait_started.get_or_insert_with(Instant::now).elapsed() < busy_cap
                {
                    stable_streak = 0;
                    prev_hash = None;
                    prev_bounds = None;
                    roi_sample_prev = None;
                    last_failure_reason = Some("waiting for BUSY_LOADING indicator to settle".into());
                } else {
                    let bounds = arena.nodes[idx].bounds;
                    let tree_hash = arena.structural_quiescence_hash();

                    if prev_hash == Some(tree_hash) && prev_bounds == Some(bounds) {
                        stable_streak = stable_streak.saturating_add(1);
                    } else {
                        stable_streak = 1;
                        prev_hash = Some(tree_hash);
                        prev_bounds = Some(bounds);
                        roi_sample_prev = None;
                    }

                    let is_web = arena.has_web_content_ancestor_or_self(idx);
                    let is_text_input = arena.nodes[idx].role_enum() == UiRole::TextInput;
                    let run_tier2 = should_run_tier2(req.quiescence_mode, &req.action, is_web);
                    let roi_opt = if run_tier2 {
                        compute_roi_bounds(Some(bounds), arena.screen_width, arena.screen_height, is_web)
                    } else {
                        None
                    };
                    if run_tier2
                        && stable_streak == required_stable.saturating_sub(1).max(1)
                        && roi_sample_prev.is_none()
                        && let Some(roi) = roi_opt
                    {
                        let sample = sim.lock().sample_roi(roi);
                        roi_sample_prev = Some((sample, Instant::now()));
                    }

                    if stable_streak >= required_stable {
                        let visual_settled = if let Some(roi) = roi_opt {
                            let expected_hash = tree_hash;
                            let expected_bounds = bounds;
                            let settle_res = run_tier2_visual_settle(
                                sim,
                                roi,
                                is_text_input,
                                &mut roi_sample_prev,
                                req.visual_settle_cap_ms,
                                deadline.saturating_sub(started.elapsed()),
                                || {
                                    let mut snap = build_arena(&mut state.lock(), epoch);
                                    if sim.lock().overlay_scrim_frames > 0 {
                                        snap.push_node(NodeBuilder {
                                            parent_idx: Some(0),
                                            role: UiRole::View,
                                            flags: node_flags::VISIBLE
                                                | node_flags::ENABLED
                                                | node_flags::CLICKABLE
                                                | node_flags::BUSY_LOADING,
                                            bounds: RectI16::new(
                                                0,
                                                0,
                                                snap.screen_width as i16,
                                                snap.screen_height as i16,
                                            ),
                                            test_id: Some("loading_scrim"),
                                            label: Some("Loading overlay"),
                                            ..Default::default()
                                        });
                                    }
                                    if snap.structural_quiescence_hash() != expected_hash {
                                        return false;
                                    }
                                    let re_matches = req.selector.resolve(&snap);
                                    match evaluate_action_candidate(&snap, &re_matches, &req.action) {
                                        CandidateEval::SatisfiedSingle(re_idx) => {
                                            snap.nodes[re_idx].bounds == expected_bounds
                                                && (!enforce_occlusion
                                                    || snap.is_target_occluded(re_idx).is_none())
                                        }
                                        _ => false,
                                    }
                                },
                            )
                            .await;
                            match settle_res {
                                Some(settled) => Some(settled),
                                None => {
                                    stable_streak = 0;
                                    prev_hash = None;
                                    prev_bounds = None;
                                    roi_sample_prev = None;
                                    continue;
                                }
                            }
                        } else if run_tier2 {
                            Some(false)
                        } else {
                            None
                        };
                        let matched_text = arena.node_text(idx).map(str::to_owned);
                        if !matches!(
                            req.action,
                            AtomicAction::AssertVisible
                                | AtomicAction::Expect { .. }
                                | AtomicAction::ScrollUntilVisible { .. }
                        ) {
                            apply_interaction(state, idx, &arena, &req.action, proxy_addr).await;
                        }
                        return ActionResponse {
                            ok: true,
                            settled_frames: stable_streak,
                            elapsed_ms: started.elapsed().as_millis() as u64,
                            matched_bounds: Some(bounds),
                            matched_text,
                            diagnostic: None,
                            visual_settled,
                        };
                    }
                    last_failure_reason = None;
                }
            }
            CandidateEval::Mismatch(reason) => {
                stable_streak = 0;
                prev_hash = None;
                prev_bounds = None;
                busy_wait_started = None;
                roi_sample_prev = None;
                last_failure_reason = Some(reason);
            }
        }

        if started.elapsed() >= deadline {
            let visible_ids: Vec<String> = (0..arena.nodes.len())
                .filter_map(|i| arena.node_test_id(i).map(str::to_owned))
                .collect();
            let detail = last_failure_reason.unwrap_or_else(|| {
                format!(
                    "selector {:?} matched {} nodes",
                    req.selector,
                    matches.len()
                )
            });
            return ActionResponse {
                ok: false,
                settled_frames: stable_streak,
                elapsed_ms: started.elapsed().as_millis() as u64,
                matched_bounds: None,
                matched_text: None,
                diagnostic: Some(format!(
                    "{detail} after {}ms (visible test_ids: {:?})",
                    started.elapsed().as_millis(),
                    visible_ids
                )),
                visual_settled: None,
            };
        }

        tokio::time::sleep(Duration::from_millis(8)).await;
    }
}

enum CandidateEval {
    SatisfiedNoElement,
    SatisfiedSingle(usize),
    Mismatch(String),
}

fn evaluate_action_candidate(
    arena: &UiArenaSnapshot,
    matches: &[usize],
    action: &AtomicAction,
) -> CandidateEval {
    match action {
        AtomicAction::PressBack
        | AtomicAction::PressKey { .. }
        | AtomicAction::PressKeyCombo { .. }
        | AtomicAction::RotaryScroll { .. }
        | AtomicAction::TapAt { .. }
        | AtomicAction::LongPressAt { .. }
        | AtomicAction::SwipeAt { .. }
        | AtomicAction::GlobalAction { .. }
        | AtomicAction::MultiTouchGesture { .. }
        | AtomicAction::StylusTap { .. }
        | AtomicAction::HoverAt { .. }
        | AtomicAction::HideKeyboard => CandidateEval::SatisfiedNoElement,
        AtomicAction::FocusWithDpad { .. } => match matches {
            [] => CandidateEval::Mismatch("target element not visible yet".to_owned()),
            [idx] => {
                if arena.nodes[*idx].is_focused() {
                    CandidateEval::SatisfiedSingle(*idx)
                } else {
                    CandidateEval::Mismatch("target element is visible but not focused yet".to_owned())
                }
            }
            many => CandidateEval::Mismatch(format!(
                "ambiguous focus target: matched {} visible nodes",
                many.len()
            )),
        },
        AtomicAction::AssertNotVisible
        | AtomicAction::Expect {
            condition: ExpectCondition::NotToBeVisible,
        } => {
            if matches.is_empty() {
                CandidateEval::SatisfiedNoElement
            } else {
                CandidateEval::Mismatch(format!(
                    "expected element not to be visible, but matched {} visible node(s)",
                    matches.len()
                ))
            }
        }
        AtomicAction::Expect {
            condition: ExpectCondition::ToHaveCount { count },
        } => {
            if matches.len() == *count {
                if matches.len() == 1 {
                    CandidateEval::SatisfiedSingle(matches[0])
                } else {
                    CandidateEval::SatisfiedNoElement
                }
            } else {
                CandidateEval::Mismatch(format!(
                    "expected count {count}, actual count {}",
                    matches.len()
                ))
            }
        }
        AtomicAction::Expect { condition } => {
            if matches.len() != 1 {
                return CandidateEval::Mismatch(format!(
                    "expected 1 matching visible element for {condition:?}, got {}",
                    matches.len()
                ));
            }
            let idx = matches[0];
            let node = &arena.nodes[idx];
            let actual_text = arena.node_text(idx).unwrap_or("");

            match condition {
                ExpectCondition::ToBeVisible => CandidateEval::SatisfiedSingle(idx),
                ExpectCondition::ToBeEnabled => {
                    if node.is_enabled() {
                        CandidateEval::SatisfiedSingle(idx)
                    } else {
                        CandidateEval::Mismatch("expected element to be enabled, but it is disabled".into())
                    }
                }
                ExpectCondition::ToBeDisabled => {
                    if !node.is_enabled() {
                        CandidateEval::SatisfiedSingle(idx)
                    } else {
                        CandidateEval::Mismatch("expected element to be disabled, but it is enabled".into())
                    }
                }
                ExpectCondition::ToBeChecked => {
                    if node.is_checked() {
                        CandidateEval::SatisfiedSingle(idx)
                    } else {
                        CandidateEval::Mismatch("expected element to be checked, but it is unchecked".into())
                    }
                }
                ExpectCondition::NotToBeChecked => {
                    if !node.is_checked() {
                        CandidateEval::SatisfiedSingle(idx)
                    } else {
                        CandidateEval::Mismatch("expected element not to be checked, but it is checked".into())
                    }
                }
                ExpectCondition::ToBeFocused => {
                    if node.is_focused() {
                        CandidateEval::SatisfiedSingle(idx)
                    } else {
                        CandidateEval::Mismatch("expected element to be focused".into())
                    }
                }
                ExpectCondition::ToHaveText { expected } => {
                    if actual_text == expected {
                        CandidateEval::SatisfiedSingle(idx)
                    } else {
                        CandidateEval::Mismatch(format!(
                            "expected text {expected:?}, actual text {actual_text:?}"
                        ))
                    }
                }
                ExpectCondition::ToContainText { substring } => {
                    if actual_text.contains(substring) {
                        CandidateEval::SatisfiedSingle(idx)
                    } else {
                        CandidateEval::Mismatch(format!(
                            "expected text containing {substring:?}, actual text {actual_text:?}"
                        ))
                    }
                }
                ExpectCondition::ToMatchText { pattern } => match Regex::new(pattern) {
                    Ok(re) if re.is_match(actual_text) => CandidateEval::SatisfiedSingle(idx),
                    Ok(_) => CandidateEval::Mismatch(format!(
                        "expected text matching /{pattern}/, actual text {actual_text:?}"
                    )),
                    Err(e) => CandidateEval::Mismatch(format!("invalid regex /{pattern}/: {e}")),
                },
                ExpectCondition::NotToBeVisible | ExpectCondition::ToHaveCount { .. } => {
                    unreachable!()
                }
            }
        }
        _ => {
            if matches.len() == 1 {
                CandidateEval::SatisfiedSingle(matches[0])
            } else {
                CandidateEval::Mismatch(format!(
                    "expected unique visible element, matched {}",
                    matches.len()
                ))
            }
        }
    }
}

async fn apply_interaction(
    state: &Arc<Mutex<VirtualScreen>>,
    idx: usize,
    arena: &UiArenaSnapshot,
    action: &AtomicAction,
    proxy_addr: SocketAddr,
) {
    let tid = arena.node_test_id(idx).unwrap_or("");
    match action {
        AtomicAction::TypeText { text, clear_first, .. } => {
            let mut guard = state.lock();
            if let VirtualScreen::Login { email, .. } = &mut *guard
                && tid.ends_with("email_input")
            {
                if *clear_first {
                    email.clear();
                }
                email.push_str(text);
            }
        }
        AtomicAction::ClearText => {
            let mut guard = state.lock();
            if let VirtualScreen::Login { email, .. } = &mut *guard
                && tid.ends_with("email_input")
            {
                email.clear();
            }
        }
        AtomicAction::Tap | AtomicAction::DoubleTap => {
            if tid == "login_submit_btn" {
                let email_val = {
                    let guard = state.lock();
                    match &*guard {
                        VirtualScreen::Login { email, .. } => email.clone(),
                        _ => String::new(),
                    }
                };
                let body = json!({ "email": email_val }).to_string();
                match proxy_http_call(proxy_addr, "POST", "api.shop.internal", "/v1/auth/login", &body).await {
                    Ok((200, resp_body)) => {
                        let parsed: serde_json::Value =
                            serde_json::from_str(&resp_body).unwrap_or_else(|_| json!({}));
                        let user_name = parsed["user"]
                            .as_str()
                            .unwrap_or("Enterprise User")
                            .to_owned();
                        let balance = parsed["balance"]
                            .as_str()
                            .unwrap_or("$1,250.00")
                            .to_owned();
                        *state.lock() = VirtualScreen::Dashboard {
                            user_name,
                            balance_text: balance,
                            biometrics_enabled: false,
                            scroll_page: 0,
                            payment_status: None,
                            live_ws_banner: None,
                        };
                        // Spawn background mobile app WebSocket listener ONLY when user taps `track_live_order_btn`
                        // (so hermetic HTTP-only tests never trigger unmocked WS calls automatically!)
                    }
                    Ok((code, _)) => {
                        let mut guard = state.lock();
                        if let VirtualScreen::Login { error_banner, .. } = &mut *guard {
                            *error_banner = Some(format!("Auth failed ({code})"));
                        }
                    }
                    Err(e) => {
                        let mut guard = state.lock();
                        if let VirtualScreen::Login { error_banner, .. } = &mut *guard {
                            *error_banner = Some(format!("Network error: {e}"));
                        }
                    }
                }
            } else if tid == "pay_now_btn" {
                // Simulates a resilient mobile SDK retrying once automatically on 503 Service Unavailable
                let payload = json!({ "amount": 4999, "currency": "USD" }).to_string();
                let mut final_status = "Payment failed".to_owned();
                for _attempt in 0..2 {
                    if let Ok((code, resp_body)) = proxy_http_call(
                        proxy_addr,
                        "POST",
                        "api.shop.internal",
                        "/v2/payments",
                        &payload,
                    )
                    .await
                    {
                        if code == 503 {
                            continue;
                        }
                        if code == 200 {
                            let parsed: serde_json::Value =
                                serde_json::from_str(&resp_body).unwrap_or_else(|_| json!({}));
                            let label = parsed["message"]
                                .as_str()
                                .unwrap_or("Payment confirmed");
                            final_status = label.to_owned();
                        } else {
                            final_status = format!("Payment rejected ({code})");
                        }
                        break;
                    }
                }
                let mut guard = state.lock();
                if let VirtualScreen::Dashboard { payment_status, .. } = &mut *guard {
                    *payment_status = Some(final_status);
                }
            } else if tid == "biometric_switch" {
                let mut guard = state.lock();
                if let VirtualScreen::Dashboard {
                    biometrics_enabled, ..
                } = &mut *guard
                {
                    *biometrics_enabled = !*biometrics_enabled;
                }
            } else if tid == "track_live_order_btn" {
                let state_ws = Arc::clone(state);
                tokio::spawn(async move {
                    run_virtual_order_ws_subscriber(state_ws, proxy_addr).await;
                });
                // Yield briefly so handshake completes cleanly
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        AtomicAction::Swipe { dy, .. } => {
            let mut guard = state.lock();
            if let VirtualScreen::Dashboard { scroll_page, .. } = &mut *guard {
                if *dy < 0 {
                    *scroll_page = scroll_page.saturating_add(1).min(4);
                } else if *dy > 0 {
                    *scroll_page = scroll_page.saturating_sub(1);
                }
            }
        }
        _ => {}
    }
}

async fn proxy_http_call(
    proxy_addr: SocketAddr,
    method: &str,
    host: &str,
    path: &str,
    json_body: &str,
) -> Result<(u16, String), std::io::Error> {
    let tcp = TcpStream::connect(proxy_addr).await?;
    let io = TokioIo::new(tcp);
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(std::io::Error::other)?;
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let req = Request::builder()
        .method(method)
        .uri(format!("http://{host}{path}"))
        .header("host", host)
        .header("content-type", "application/json")
        .header("authorization", "Bearer secret-live-token")
        .body(Full::new(Bytes::copy_from_slice(json_body.as_bytes())))
        .map_err(std::io::Error::other)?;

    let resp = sender
        .send_request(req)
        .await
        .map_err(std::io::Error::other)?;
    let code = resp.status().as_u16();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .map_err(std::io::Error::other)?
        .to_bytes();
    Ok((code, String::from_utf8_lossy(&bytes).into_owned()))
}

fn build_arena(screen: &mut VirtualScreen, epoch: Instant) -> UiArenaSnapshot {
    let mono_ms = epoch.elapsed().as_millis() as u64;
    let mut arena = UiArenaSnapshot::new(mono_ms, 1080, 2400, "com.example.shop");
    let root = arena.push_node(NodeBuilder {
        role: UiRole::Window,
        bounds: RectI16::new(0, 0, 1080, 2400),
        native_class: Some("android.widget.FrameLayout"),
        ..Default::default()
    });

    match screen {
        VirtualScreen::Login {
            email,
            anim_offset_y,
            error_banner,
        } => {
            let dy = *anim_offset_y;
            // Decay animation offset by 8px per frame until settled at 0
            *anim_offset_y = (*anim_offset_y - 8).max(0);

            arena.push_node(NodeBuilder {
                parent_idx: Some(root),
                role: UiRole::Text,
                bounds: RectI16::new(80, 280 + dy, 920, 90),
                test_id: Some("login_title"),
                text: Some("Welcome to Oxium Shop"),
                native_class: Some("android.widget.TextView"),
                ..Default::default()
            });

            arena.push_node(NodeBuilder {
                parent_idx: Some(root),
                role: UiRole::TextInput,
                flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::EDITABLE,
                bounds: RectI16::new(80, 560 + dy, 920, 140),
                test_id: Some("com.example.shop:id/email_input"),
                text: if email.is_empty() { None } else { Some(email) },
                placeholder: Some("Work Email"),
                native_class: Some("android.widget.EditText"),
                ..Default::default()
            });

            arena.push_node(NodeBuilder {
                parent_idx: Some(root),
                role: UiRole::Button,
                flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::CLICKABLE,
                bounds: RectI16::new(80, 820 + dy, 920, 150),
                test_id: Some("login_submit_btn"),
                label: Some("Sign In"),
                text: Some("Sign In"),
                native_class: Some("com.facebook.react.views.view.ReactViewGroup"),
                ..Default::default()
            });

            if let Some(err) = error_banner {
                arena.push_node(NodeBuilder {
                    parent_idx: Some(root),
                    role: UiRole::Alert,
                    bounds: RectI16::new(80, 1050, 920, 100),
                    test_id: Some("login_error_banner"),
                    text: Some(err),
                    ..Default::default()
                });
            }
        }
        VirtualScreen::Dashboard {
            user_name,
            balance_text,
            biometrics_enabled,
            scroll_page,
            payment_status,
            live_ws_banner,
        } => {
            arena.push_node(NodeBuilder {
                parent_idx: Some(root),
                role: UiRole::Text,
                bounds: RectI16::new(80, 240, 920, 90),
                test_id: Some("dashboard_greeting"),
                text: Some(&format!("Hello, {user_name}")),
                ..Default::default()
            });
            arena.push_node(NodeBuilder {
                parent_idx: Some(root),
                role: UiRole::Text,
                bounds: RectI16::new(80, 400, 920, 110),
                test_id: Some("account_balance"),
                text: Some(balance_text),
                ..Default::default()
            });
            let mut switch_flags = node_flags::VISIBLE | node_flags::ENABLED | node_flags::CLICKABLE;
            if *biometrics_enabled {
                switch_flags |= node_flags::CHECKED;
            }
            arena.push_node(NodeBuilder {
                parent_idx: Some(root),
                role: UiRole::Switch,
                flags: switch_flags,
                bounds: RectI16::new(80, 560, 320, 100),
                test_id: Some("biometric_switch"),
                label: Some("Biometric Login"),
                ..Default::default()
            });
            arena.push_node(NodeBuilder {
                parent_idx: Some(root),
                role: UiRole::Button,
                flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::CLICKABLE,
                bounds: RectI16::new(440, 560, 560, 100),
                test_id: Some("track_live_order_btn"),
                label: Some("Track Live Order"),
                text: Some("Track Live Order"),
                ..Default::default()
            });
            arena.push_node(NodeBuilder {
                parent_idx: Some(root),
                role: UiRole::Button,
                flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::CLICKABLE,
                bounds: RectI16::new(80, 720, 920, 150),
                test_id: Some("pay_now_btn"),
                label: Some("Pay Now"),
                text: Some("Pay Now"),
                ..Default::default()
            });
            if let Some(ws_msg) = live_ws_banner {
                arena.push_node(NodeBuilder {
                    parent_idx: Some(root),
                    role: UiRole::Text,
                    bounds: RectI16::new(80, 1560, 920, 100),
                    test_id: Some("live_order_banner"),
                    text: Some(ws_msg),
                    ..Default::default()
                });
            }
            let base_item = usize::from(*scroll_page) * 3;
            for offset in 1..=3 {
                let idx = base_item + offset;
                arena.push_node(NodeBuilder {
                    parent_idx: Some(root),
                    role: UiRole::ListItem,
                    bounds: RectI16::new(80, 1120 + ((offset as i16) * 90), 920, 80),
                    test_id: Some(&format!("recent_tx_{idx}")),
                    text: Some(&format!("Invoice #{idx}04")),
                    ..Default::default()
                });
            }
            if let Some(status) = payment_status {
                arena.push_node(NodeBuilder {
                    parent_idx: Some(root),
                    role: UiRole::Text,
                    bounds: RectI16::new(80, 960, 920, 110),
                    test_id: Some("payment_status_banner"),
                    text: Some(status),
                    ..Default::default()
                });
            }
        }
    }

    arena
}

fn detect_screen_landmark(arena: &UiArenaSnapshot) -> Option<Selector> {
    for candidate in [
        "live_order_banner",
        "payment_status_banner",
        "dashboard_greeting",
        "login_error_banner",
    ] {
        let sel = Selector::test_id(candidate);
        if !sel.resolve(arena).is_empty() {
            return Some(sel);
        }
    }
    None
}

async fn run_virtual_order_ws_subscriber(
    state: Arc<Mutex<VirtualScreen>>,
    proxy_addr: SocketAddr,
) {
    let Ok(tcp) = TcpStream::connect(proxy_addr).await else {
        return;
    };
    let Ok(mut req) = "ws://api.shop.internal/v1/orders/stream".into_client_request() else {
        return;
    };
    req.headers_mut()
        .insert("host", "api.shop.internal".parse().unwrap());
    let Ok((mut ws, _)) = client_async(req, tcp).await else {
        return;
    };

    while let Some(Ok(msg)) = ws.next().await {
        if let Message::Text(txt) = msg {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(txt.as_str()) {
                let order_id = val["order_id"].as_str().unwrap_or("UNKNOWN");
                let status = val["status"].as_str().unwrap_or("UPDATED");
                {
                    let mut guard = state.lock();
                    if let VirtualScreen::Dashboard { live_ws_banner, .. } = &mut *guard {
                        *live_ws_banner = Some(format!("Order {order_id}: {status}"));
                    }
                }
                let ack = json!({ "type": "ACK", "order_id": order_id }).to_string();
                let _ = ws.send(Message::Text(ack.into())).await;
            }
        } else if matches!(msg, Message::Close(_)) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_screen() -> Arc<Mutex<VirtualScreen>> {
        Arc::new(Mutex::new(VirtualScreen::Login {
            email: "a@b.com".into(),
            anim_offset_y: 0,
            error_banner: None,
        }))
    }

    #[tokio::test]
    async fn test_hybrid_waits_for_gpu_fade_while_structural_skips() {
        let epoch = Instant::now();
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();

        // Structural mode skips Tier 2 immediately even during a GPU fade.
        let s1 = test_screen();
        let sim1 = Arc::new(Mutex::new(VisualQuiescenceSim {
            gpu_fade_frames: 3,
            ..Default::default()
        }));
        let req_structural = ActionRequest {
            selector: Selector::test_id("login_submit_btn"),
            action: AtomicAction::AssertVisible,
            timeout_ms: 1500,
            quiescence_frames: 3,
            quiescence_mode: QuiescenceMode::Structural,
            visual_settle_cap_ms: 500,
            wait_for_animations: false,
            display_id: None,
        };
        let r_struct = execute_atomic_on_device(&s1, &sim1, req_structural, addr, epoch).await;
        assert!(r_struct.ok);
        assert_eq!(r_struct.visual_settled, None);

        // Hybrid mode waits for GPU fade frames to converge and reports visual_settled = Some(true).
        let s2 = test_screen();
        let sim2 = Arc::new(Mutex::new(VisualQuiescenceSim {
            gpu_fade_frames: 3,
            ..Default::default()
        }));
        let req_hybrid = ActionRequest {
            selector: Selector::test_id("login_submit_btn"),
            action: AtomicAction::AssertVisible,
            timeout_ms: 1500,
            quiescence_frames: 3,
            quiescence_mode: QuiescenceMode::Visual,
            visual_settle_cap_ms: 500,
            wait_for_animations: false,
            display_id: None,
        };
        let r_hybrid = execute_atomic_on_device(&s2, &sim2, req_hybrid, addr, epoch).await;
        assert!(r_hybrid.ok);
        assert_eq!(r_hybrid.visual_settled, Some(true));
        assert_eq!(sim2.lock().gpu_fade_frames, 0);
    }

    #[tokio::test]
    async fn test_occlusion_scrim_blocks_then_clears_or_times_out() {
        let epoch = Instant::now();
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();

        // Transient scrim clears after 2 polls -> action waits and succeeds.
        let s1 = test_screen();
        let sim1 = Arc::new(Mutex::new(VisualQuiescenceSim {
            overlay_scrim_frames: 2,
            ..Default::default()
        }));
        let req_clear = ActionRequest {
            selector: Selector::test_id("login_submit_btn"),
            action: AtomicAction::DoubleTap,
            timeout_ms: 1500,
            quiescence_frames: 2,
            quiescence_mode: QuiescenceMode::Structural,
            visual_settle_cap_ms: 300,
            wait_for_animations: false,
            display_id: None,
        };
        let r_ok = execute_atomic_on_device(&s1, &sim1, req_clear, addr, epoch).await;
        assert!(r_ok.ok);
        assert_eq!(sim1.lock().overlay_scrim_frames, 0);

        // Persistent scrim stays past timeout -> fails with occlusion diagnostic naming overlay.
        let s2 = test_screen();
        let sim2 = Arc::new(Mutex::new(VisualQuiescenceSim {
            overlay_scrim_frames: u32::MAX,
            ..Default::default()
        }));
        let req_timeout = ActionRequest {
            selector: Selector::test_id("login_submit_btn"),
            action: AtomicAction::Tap,
            timeout_ms: 120,
            quiescence_frames: 2,
            quiescence_mode: QuiescenceMode::Structural,
            visual_settle_cap_ms: 300,
            wait_for_animations: false,
            display_id: None,
        };
        let r_err = execute_atomic_on_device(&s2, &sim2, req_timeout, addr, epoch).await;
        assert!(!r_err.ok);
        let diag = r_err.diagnostic.unwrap_or_default();
        assert!(
            diag.contains("occluded") && diag.contains("loading_scrim"),
            "unexpected diagnostic: {diag}"
        );
    }

    #[tokio::test]
    async fn test_infinite_shimmer_degrades_gracefully_at_visual_cap() {
        let epoch = Instant::now();
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let s = test_screen();
        let sim = Arc::new(Mutex::new(VisualQuiescenceSim {
            infinite_shimmer: true,
            ..Default::default()
        }));
        let req = ActionRequest {
            selector: Selector::test_id("login_submit_btn"),
            action: AtomicAction::DoubleTap,
            timeout_ms: 2000,
            quiescence_frames: 2,
            quiescence_mode: QuiescenceMode::Hybrid,
            visual_settle_cap_ms: 120,
            wait_for_animations: false,
            display_id: None,
        };
        let r = execute_atomic_on_device(&s, &sim, req, addr, epoch).await;
        assert!(r.ok);
        assert_eq!(r.visual_settled, Some(false));
        assert!(r.elapsed_ms < 1000, "should cap gracefully, got {}ms", r.elapsed_ms);
    }

    #[tokio::test]
    async fn test_type_text_respects_occlusion_scrim() {
        let epoch = Instant::now();
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let s = test_screen();
        let sim = Arc::new(Mutex::new(VisualQuiescenceSim {
            overlay_scrim_frames: u32::MAX,
            ..Default::default()
        }));
        let req = ActionRequest {
            selector: Selector::test_id("email_input"),
            action: AtomicAction::TypeText {
                text: "blocked@example.com".into(),
                clear_first: true,
                ime_action: None,
            },
            timeout_ms: 120,
            quiescence_frames: 2,
            quiescence_mode: QuiescenceMode::Structural,
            visual_settle_cap_ms: 200,
            wait_for_animations: false,
            display_id: None,
        };
        let r = execute_atomic_on_device(&s, &sim, req, addr, epoch).await;
        assert!(!r.ok);
        let diag = r.diagnostic.unwrap_or_default();
        assert!(
            diag.contains("occluded") && diag.contains("loading_scrim"),
            "unexpected diagnostic: {diag}"
        );
    }
}
