use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use oxium_adb::{AdbClient, AdbError};
use oxium_ios::{IosDeviceManager, IosError};
use oxium_netmock::{CaError, MitmCa, MitmProxyServer, WireMockError, WireMockStore};
use oxium_protocol::{
    ActionRequest, ActionResponse, AtomicAction, DeviceHandshake, NetworkExpectation,
    RecordedTouchEvent, Selector, UiArenaSnapshot, render_arena_wireframe_png,
};
use oxium_reporter::{
    ActionStepTrace, ArtifactPolicy, CompletedTestRecord, FlightRecorder, ReporterError,
    SuiteReportManager,
};
use parking_lot::Mutex;
use thiserror::Error;

use crate::config::{ConfigError, OxiumConfig};
use crate::connection::{AgentConnection, TransportError};
use crate::virtual_device::{VirtualDeviceController, spawn_virtual_device_daemon};

#[derive(Error, Debug)]
pub enum OxiumError {
    #[error("config error: {0}")]
    Config(#[from] ConfigError),
    #[error("transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("mitm proxy error: {0}")]
    Mitm(#[from] CaError),
    #[error("wiremock error: {0}")]
    WireMock(#[from] WireMockError),
    #[error("adb error: {0}")]
    Adb(#[from] AdbError),
    #[error("ios error: {0}")]
    Ios(#[from] IosError),
    #[error("reporter error: {0}")]
    Reporter(#[from] ReporterError),
    #[error("ui action failed ({action:?} on {selector:?}): {reason}")]
    ActionFailed {
        selector: Selector,
        action: AtomicAction,
        reason: String,
    },
    #[error("network expectation failed: {0}")]
    NetworkExpectationFailed(String),
}

#[derive(Clone, Debug)]
pub enum TargetDevice {
    /// Connects to a real Android Emulator or USB device via `adbd` (`127.0.0.1:5037`).
    Android {
        serial: Option<String>,
        abstract_socket: String,
    },
    /// Connects to an iOS Simulator / device Swift `XCTest` micro-daemon socket.
    Ios { daemon_addr: SocketAddr },
    /// Built-in high-speed in-memory mobile device speaking full `oxium-protocol` + real MITM proxy calls.
    VirtualLoopback,
}

/// Active, hermetic single-device automation, MITM WireMock, and Flight-Recorder session.
pub struct OxiumSession {
    config: OxiumConfig,
    handshake: DeviceHandshake,
    agent: AgentConnection,
    proxy: MitmProxyServer,
    virtual_ctrl: Option<VirtualDeviceController>,
    active_flight: Mutex<Option<FlightRecorder>>,
    report_manager: SuiteReportManager,
}

impl OxiumSession {
    pub async fn connect(
        config: OxiumConfig,
        target: TargetDevice,
    ) -> Result<Self, OxiumError> {
        let session_epoch = Instant::now();
        let ca = MitmCa::generate()?;
        let store = WireMockStore::new(config.network.mode);
        for dir in &config.network.wiremock_dirs {
            if Path::new(dir).exists() {
                store.load_wiremock_dir(dir)?;
            }
        }

        let proxy = MitmProxyServer::start(
            "127.0.0.1:0".parse().unwrap(),
            ca,
            store,
            session_epoch,
        )
        .await?;

        let (agent, virtual_ctrl) = match target {
            TargetDevice::VirtualLoopback => {
                let (host_io, device_io) = tokio::io::duplex(256 * 1024);
                let ctrl =
                    spawn_virtual_device_daemon(device_io, proxy.listen_addr(), session_epoch);
                (AgentConnection::new(host_io), Some(ctrl))
            }
            TargetDevice::Android {
                serial,
                abstract_socket,
            } => {
                let adb = AdbClient::default();
                let target_serial = match serial {
                    Some(s) => s,
                    None => adb
                        .list_devices()
                        .await?
                        .into_iter()
                        .find(|d| d.state == "device")
                        .map(|d| d.serial)
                        .ok_or_else(|| AdbError::Fail("no online Android device found".into()))?,
                };
                if config.app.android.disable_animations {
                    let _ = adb.disable_system_animations(&target_serial).await;
                }
                let host_port = proxy.listen_addr().port();
                let _ = adb
                    .setup_reverse_proxy_tunnel(&target_serial, host_port, host_port)
                    .await;
                let _ = adb
                    .configure_global_http_proxy(&target_serial, Some(host_port))
                    .await;
                let stream = adb
                    .connect_agent_abstract_socket(&target_serial, &abstract_socket)
                    .await?;
                (AgentConnection::new(stream), None)
            }
            TargetDevice::Ios { daemon_addr } => {
                let ios = IosDeviceManager;
                let stream = ios.connect_xctest_daemon(daemon_addr).await?;
                (AgentConnection::new(stream), None)
            }
        };

        let handshake = agent.handshake().await?;
        let report_manager = SuiteReportManager::new(
            config.reporting.clone(),
            config.network.redact_headers.clone(),
        );

        Ok(Self {
            config,
            handshake,
            agent,
            proxy,
            virtual_ctrl,
            active_flight: Mutex::new(None),
            report_manager,
        })
    }

    pub fn config(&self) -> &OxiumConfig {
        &self.config
    }

    pub fn handshake(&self) -> &DeviceHandshake {
        &self.handshake
    }

    pub fn proxy(&self) -> &MitmProxyServer {
        &self.proxy
    }

    pub fn store(&self) -> &WireMockStore {
        self.proxy.store()
    }

    pub fn report_manager(&self) -> &SuiteReportManager {
        &self.report_manager
    }

    pub fn virtual_controller(&self) -> Option<&VirtualDeviceController> {
        self.virtual_ctrl.as_ref()
    }

    pub async fn capture_arena(&self) -> Result<UiArenaSnapshot, OxiumError> {
        Ok(self.agent.capture_arena().await?)
    }

    pub async fn capture_screenshot(&self) -> Result<Vec<u8>, OxiumError> {
        Ok(self.agent.capture_screenshot().await?)
    }

    /// Starts per-test isolation and initializes the bounded in-RAM flight-recorder ring buffer.
    pub fn begin_test(&self, test_name: &str) {
        self.reset_test_scope();
        let flight = FlightRecorder::new(
            test_name,
            self.proxy.mono_ms(),
            self.config.reporting.ring_buffer_secs,
            self.config.reporting.max_ring_frames,
        );
        *self.active_flight.lock() = Some(flight);
    }

    /// Finalizes the active test, flushing screenshots, ring-buffer frames, HAR, Perfetto trace,
    /// and UI hierarchy dumps ONLY when triggered by configured `ArtifactPolicy` (`on-failure`, `always`, etc.).
    pub async fn finish_test(
        &self,
        passed: bool,
        failure_message: Option<String>,
    ) -> Result<Option<CompletedTestRecord>, OxiumError> {
        let Some(flight) = self.active_flight.lock().take() else {
            return Ok(None);
        };
        let duration_ms = self
            .proxy
            .mono_ms()
            .saturating_sub(flight.test_started_mono_ms);

        let rep_cfg = &self.config.reporting;
        let need_arena = rep_cfg.hierarchy.should_flush(passed);
        let need_screen = rep_cfg.screenshots.should_flush(passed);

        let final_arena = if need_arena {
            self.agent.capture_arena().await.ok()
        } else {
            None
        };

        let final_png = if need_screen {
            match self.agent.capture_screenshot().await {
                Ok(bytes) => Some(bytes),
                Err(_) => final_arena
                    .as_ref()
                    .map(|a| render_arena_wireframe_png(a, None, 4)),
            }
        } else {
            None
        };

        let exchanges = self.store().captured_exchanges();
        let ws_frames = self.store().ws_hub().captured_frames();
        let rec = self.report_manager.finalize_test(
            flight,
            &self.handshake.device_id,
            passed,
            duration_ms,
            failure_message,
            final_png,
            final_arena.as_ref(),
            exchanges,
            ws_frames,
        )?;
        Ok(Some(rec))
    }

    /// Writes suite-level reports (`reports/index.html`, `reports/junit.xml`, `reports/summary.json`).
    pub fn flush_suite_reports(&self) -> Result<Vec<PathBuf>, OxiumError> {
        Ok(self.report_manager.flush_suite_reports()?)
    }

    /// Waits for active in-flight MITM HTTP/HTTPS calls to drain, executes an atomic device UI action,
    /// and records the action span + in-RAM ring-buffer frame snapshot.
    pub async fn act(
        &self,
        selector: Selector,
        action: AtomicAction,
        timeout_ms: Option<u64>,
    ) -> Result<ActionResponse, OxiumError> {
        let budget = timeout_ms.unwrap_or(self.config.project.default_timeout_ms);
        self.wait_network_quiescence(budget.min(1_500)).await;

        let started_mono_ms = self.proxy.mono_ms();
        let req = ActionRequest {
            selector: selector.clone(),
            action: action.clone(),
            timeout_ms: budget,
            quiescence_frames: self.config.project.quiescence_frames,
        };
        let resp = self.agent.execute_action(&req).await?;
        self.wait_network_quiescence(500).await;

        // Capture lightweight in-RAM ring-buffer frame if video recording or per-step screenshots are enabled
        let keep_ring_frames = self.config.reporting.video != ArtifactPolicy::Never
            || self.config.reporting.screenshots.should_capture_each_step();
        let ring_png = if keep_ring_frames && self.active_flight.lock().is_some() {
            if let Ok(arena) = self.agent.capture_arena().await {
                Some(render_arena_wireframe_png(&arena, resp.matched_bounds, 4))
            } else {
                self.agent.capture_screenshot().await.ok()
            }
        } else {
            None
        };

        {
            let mut guard = self.active_flight.lock();
            if let Some(flight) = guard.as_mut() {
                let step_index = flight.steps.len() + 1;
                let expr = selector.to_python_expr("app");
                if let Some(png) = ring_png {
                    flight.push_frame(
                        self.proxy.mono_ms(),
                        format!("#{step_index} {expr} -> {:?}", action),
                        png,
                    );
                }
                flight.push_step(ActionStepTrace {
                    step_index,
                    started_mono_ms,
                    duration_ms: resp.elapsed_ms,
                    selector_expr: expr,
                    action: action.clone(),
                    ok: resp.ok,
                    settled_frames: resp.settled_frames,
                    matched_bounds: resp.matched_bounds,
                    error_diagnostic: resp.diagnostic.clone(),
                    step_screenshot_b64: None,
                });
            }
        }

        if !resp.ok {
            return Err(OxiumError::ActionFailed {
                selector,
                action,
                reason: resp
                    .diagnostic
                    .unwrap_or_else(|| "element did not settle before deadline".into()),
            });
        }

        Ok(resp)
    }

    pub async fn wait_network_quiescence(&self, max_wait_ms: u64) {
        let started = Instant::now();
        let limit = Duration::from_millis(max_wait_ms);
        while self.store().in_flight_count() > 0 && started.elapsed() < limit {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Auto-retrying network & WireMock expectation evaluated in Rust up to `timeout_ms`.
    pub async fn expect_network(
        &self,
        expectation: NetworkExpectation,
        timeout_ms: Option<u64>,
    ) -> Result<(), OxiumError> {
        let budget = Duration::from_millis(
            timeout_ms
                .unwrap_or(self.config.project.default_timeout_ms)
                .max(30),
        );
        let started = Instant::now();

        loop {
            let in_flight = self.store().in_flight_count();
            let check: Result<(), (bool, String)> = match &expectation {
                NetworkExpectation::StubCalled {
                    stub_id,
                    times,
                    min_times,
                } => {
                    let count = self.store().stub_call_count(stub_id);
                    if let Some(exact) = *times {
                        if count > exact {
                            // Monotonic counter already exceeded `exact` -> fail immediately
                            Err((
                                true,
                                format!(
                                    "expected stub '{stub_id}' to be called {exact} time(s), already called {count} time(s)"
                                ),
                            ))
                        } else if count == exact && in_flight == 0 {
                            Ok(())
                        } else {
                            Err((
                                false,
                                format!(
                                    "expected stub '{stub_id}' to be called {exact} time(s), got {count}"
                                ),
                            ))
                        }
                    } else {
                        let min_req = min_times.unwrap_or(1);
                        if count >= min_req {
                            Ok(())
                        } else {
                            Err((
                                false,
                                format!(
                                    "expected stub '{stub_id}' to be called at least {min_req} time(s), got {count}"
                                ),
                            ))
                        }
                    }
                }
                NetworkExpectation::EndpointCalled {
                    method,
                    url_path,
                    times,
                    status,
                } => {
                    let exchanges = self.store().captured_exchanges();
                    let matched: Vec<_> = exchanges
                        .iter()
                        .filter(|ex| {
                            ex.method.eq_ignore_ascii_case(method)
                                && ex.path_and_query.split_once('?').map_or(
                                    ex.path_and_query.as_str(),
                                    |(p, _)| p,
                                ) == url_path
                                && status.is_none_or(|st| ex.response_status == st)
                        })
                        .collect();
                    let count = matched.len();

                    if let Some(exact) = *times {
                        if count > exact {
                            Err((
                                true,
                                format!(
                                    "expected {method} {url_path} to be called {exact} time(s), already called {count} time(s)"
                                ),
                            ))
                        } else if count == exact && in_flight == 0 {
                            Ok(())
                        } else {
                            Err((
                                false,
                                format!(
                                    "expected {method} {url_path} to be called {exact} time(s), got {count}"
                                ),
                            ))
                        }
                    } else if count >= 1 {
                        Ok(())
                    } else {
                        Err((
                            false,
                            format!(
                                "expected {method} {url_path} to be called at least once, got 0 calls"
                            ),
                        ))
                    }
                }
                NetworkExpectation::NoUnmockedRequests => {
                    if in_flight > 0 {
                        Err((false, format!("{in_flight} request(s) still in flight")))
                    } else {
                        let leaks: Vec<String> = self
                            .store()
                            .captured_exchanges()
                            .into_iter()
                            .filter(|ex| ex.response_status == 599 || ex.matched_stub_id.is_none())
                            .map(|ex| {
                                format!(
                                    "{} {}://{}{} ({})",
                                    ex.method,
                                    ex.scheme,
                                    ex.host,
                                    ex.path_and_query,
                                    ex.response_status
                                )
                            })
                            .collect();
                        if leaks.is_empty() {
                            Ok(())
                        } else {
                            Err((
                                true,
                                format!("detected unmocked request(s): {}", leaks.join(", ")),
                            ))
                        }
                    }
                }
                NetworkExpectation::WsConnected {
                    channel_id,
                    min_connections,
                } => {
                    let Some(ch) = self.store().ws_hub().get_channel(channel_id) else {
                        return Err(OxiumError::NetworkExpectationFailed(format!(
                            "unknown WebSocket mock channel '{channel_id}'"
                        )));
                    };
                    let min_req = min_connections.unwrap_or(1);
                    let total = ch.total_connections();
                    if total >= min_req && ch.active_connections() >= 1 {
                        Ok(())
                    } else {
                        Err((
                            false,
                            format!(
                                "expected WebSocket channel '{}' ({}) to have >= {min_req} active connection(s), active={} total={total}",
                                ch.id,
                                ch.url_path,
                                ch.active_connections()
                            ),
                        ))
                    }
                }
                NetworkExpectation::WsReceivedText {
                    channel_id,
                    exact,
                    contains,
                    times,
                } => {
                    let Some(ch) = self.store().ws_hub().get_channel(channel_id) else {
                        return Err(OxiumError::NetworkExpectationFailed(format!(
                            "unknown WebSocket mock channel '{channel_id}'"
                        )));
                    };
                    let texts = ch.received_texts();
                    let matched_cnt = texts
                        .iter()
                        .filter(|t| {
                            exact.as_ref().is_none_or(|e| *t == e)
                                && contains.as_ref().is_none_or(|sub| t.contains(sub))
                        })
                        .count();
                    if let Some(req_times) = *times {
                        if matched_cnt > req_times {
                            Err((
                                true,
                                format!(
                                    "expected WebSocket '{}' to receive matching text {req_times} time(s), already received {matched_cnt}",
                                    ch.url_path
                                ),
                            ))
                        } else if matched_cnt == req_times {
                            Ok(())
                        } else {
                            Err((
                                false,
                                format!(
                                    "expected WebSocket '{}' to receive matching text {req_times} time(s), got {matched_cnt}",
                                    ch.url_path
                                ),
                            ))
                        }
                    } else if matched_cnt >= 1 {
                        Ok(())
                    } else {
                        Err((
                            false,
                            format!(
                                "expected WebSocket '{}' to receive matching text frame, received: {:?}",
                                ch.url_path, texts
                            ),
                        ))
                    }
                }
                NetworkExpectation::WsReceivedJson {
                    channel_id,
                    expected,
                } => {
                    let Some(ch) = self.store().ws_hub().get_channel(channel_id) else {
                        return Err(OxiumError::NetworkExpectationFailed(format!(
                            "unknown WebSocket mock channel '{channel_id}'"
                        )));
                    };
                    let texts = ch.received_texts();
                    let found = texts.iter().any(|raw| {
                        serde_json::from_str::<serde_json::Value>(raw)
                            .is_ok_and(|actual| json_subset_matches(&actual, expected))
                    });
                    if found {
                        Ok(())
                    } else {
                        Err((
                            false,
                            format!(
                                "expected WebSocket '{}' to receive JSON matching {expected}, received: {:?}",
                                ch.url_path, texts
                            ),
                        ))
                    }
                }
                NetworkExpectation::WsClosed { channel_id } => {
                    let Some(ch) = self.store().ws_hub().get_channel(channel_id) else {
                        return Err(OxiumError::NetworkExpectationFailed(format!(
                            "unknown WebSocket mock channel '{channel_id}'"
                        )));
                    };
                    if ch.active_connections() == 0 && ch.closed_connections() >= 1 {
                        Ok(())
                    } else {
                        Err((
                            false,
                            format!(
                                "expected WebSocket '{}' to be closed (active={}, closed={})",
                                ch.url_path,
                                ch.active_connections(),
                                ch.closed_connections()
                            ),
                        ))
                    }
                }
            };

            match check {
                Ok(()) => return Ok(()),
                Err((true, fatal_msg)) => {
                    return Err(OxiumError::NetworkExpectationFailed(fatal_msg));
                }
                Err((false, pending_msg)) => {
                    if started.elapsed() >= budget {
                        return Err(OxiumError::NetworkExpectationFailed(format!(
                            "{pending_msg} (timed out after {}ms)",
                            started.elapsed().as_millis()
                        )));
                    }
                    tokio::time::sleep(Duration::from_millis(8)).await;
                }
            }
        }
    }

    pub async fn start_recording(&self) -> Result<(), OxiumError> {
        let _ = self.agent.take_recorded_touches();
        self.agent.set_record_mode(true).await?;
        Ok(())
    }

    pub async fn stop_recording(&self) -> Result<Vec<RecordedTouchEvent>, OxiumError> {
        self.agent.set_record_mode(false).await?;
        Ok(self.agent.take_recorded_touches())
    }

    pub fn reset_test_scope(&self) {
        self.store().reset_test_scope();
        let _ = self.agent.take_recorded_touches();
    }
}

fn json_subset_matches(actual: &serde_json::Value, expected: &serde_json::Value) -> bool {
    match (actual, expected) {
        (serde_json::Value::Object(a_map), serde_json::Value::Object(e_map)) => {
            e_map
                .iter()
                .all(|(k, e_val)| a_map.get(k).is_some_and(|a_val| json_subset_matches(a_val, e_val)))
        }
        _ => actual == expected,
    }
}
