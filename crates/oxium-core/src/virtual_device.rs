use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::Request;
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use oxium_protocol::{
    ActionRequest, ActionResponse, AtomicAction, DeviceHandshake, ExpectCondition, NodeBuilder,
    Opcode, PlatformKind, RecordedTouchEvent, RectI16, Selector, UiArenaSnapshot, UiRole,
    WireFrame, flags, node_flags, read_frame, render_arena_wireframe_png,
    synthesize_resilient_selector, write_frame,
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

#[derive(Clone)]
pub struct VirtualDeviceController {
    state: Arc<Mutex<VirtualScreen>>,
    touch_tx: mpsc::UnboundedSender<(i16, i16, AtomicAction)>,
}

impl VirtualDeviceController {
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
    let (touch_tx, mut touch_rx) = mpsc::unbounded_channel::<(i16, i16, AtomicAction)>();

    let state_task = Arc::clone(&state);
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
                        Opcode::ExecuteAction => {
                            match serde_json::from_slice::<ActionRequest>(&payload) {
                                Ok(req) => {
                                    let resp = execute_atomic_on_device(
                                        &state_task,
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

    VirtualDeviceController { state, touch_tx }
}

/// Deterministic on-device state machine: polls `UiArenaSnapshot`, waits for `quiescence_frames`
/// consecutive frames with identical `XXH3` structural hash & target bounds, then executes atomically!
async fn execute_atomic_on_device(
    state: &Arc<Mutex<VirtualScreen>>,
    req: ActionRequest,
    proxy_addr: SocketAddr,
    epoch: Instant,
) -> ActionResponse {
    let started = Instant::now();
    let deadline = Duration::from_millis(req.timeout_ms.max(50));
    let required_stable = req.quiescence_frames.max(1);

    let mut stable_streak: u8 = 0;
    let mut prev_hash: Option<u64> = None;
    let mut prev_bounds: Option<RectI16> = None;
    let mut last_failure_reason: Option<String>;
    let mut swipes_performed: u8 = 0;

    loop {
        let arena = build_arena(&mut state.lock(), epoch);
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
                }
                if stable_streak >= required_stable {
                    if matches!(req.action, AtomicAction::PressBack) {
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
                        visual_settled: None,
                    };
                }
                last_failure_reason = None;
            }
            CandidateEval::SatisfiedSingle(idx) => {
                let bounds = arena.nodes[idx].bounds;
                let tree_hash = arena.structural_quiescence_hash();

                if prev_hash == Some(tree_hash) && prev_bounds == Some(bounds) {
                    stable_streak = stable_streak.saturating_add(1);
                } else {
                    stable_streak = 1;
                    prev_hash = Some(tree_hash);
                    prev_bounds = Some(bounds);
                }

                if stable_streak >= required_stable {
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
                        visual_settled: None,
                    };
                }
                last_failure_reason = None;
            }
            CandidateEval::Mismatch(reason) => {
                stable_streak = 0;
                prev_hash = None;
                prev_bounds = None;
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
        AtomicAction::PressBack => CandidateEval::SatisfiedNoElement,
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
        AtomicAction::TypeText { text, clear_first } => {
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
