use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use oxium_adb::{AdbClient, AdbError};
use oxium_ios::{IosDeviceManager, IosError, SimctlVideoRecorder};
use oxium_netmock::{CaError, MitmCa, MitmProxyServer, WireMockError, WireMockStore};
use oxium_protocol::{
    ActionRequest, ActionResponse, AtomicAction, DeviceHandshake, NetworkExpectation, PlatformKind,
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
use crate::pool::{DeviceLease, DevicePool, PoolError};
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
    #[error("device pool error: {0}")]
    Pool(#[from] PoolError),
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

impl TargetDevice {
    /// Resolves a `TargetDevice` from explicit FFI parameters or `OXIUM_TARGET` / `OXIUM_DEVICE` env vars.
    pub fn resolve_or_env(
        target: Option<&str>,
        serial_or_addr: Option<&str>,
    ) -> Result<Self, String> {
        let env_target = std::env::var("OXIUM_TARGET").ok();
        let resolved_target = target
            .filter(|s| !s.is_empty())
            .or_else(|| env_target.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or("virtual");

        let env_device = std::env::var("OXIUM_DEVICE").ok();
        let resolved_device = serial_or_addr
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| env_device.filter(|s| !s.is_empty()));

        match resolved_target {
            "virtual" | "loopback" => Ok(Self::VirtualLoopback),
            "android" => Ok(Self::Android {
                serial: resolved_device,
                abstract_socket: "oxium_agent".into(),
            }),
            "ios" => {
                let addr_str = resolved_device.as_deref().unwrap_or("127.0.0.1:27951");
                let daemon_addr = addr_str
                    .parse()
                    .map_err(|e| format!("invalid iOS daemon addr: {e}"))?;
                Ok(Self::Ios { daemon_addr })
            }
            other => Err(format!(
                "unknown target '{other}' (expected 'virtual', 'android', or 'ios')"
            )),
        }
    }
}

enum RuntimeBackend {
    Virtual(VirtualDeviceController),
    Android {
        adb: AdbClient,
        serial: String,
        proxy_port: u16,
        _lease: Option<DeviceLease>,
    },
    Ios {
        ios: IosDeviceManager,
        udid: Option<String>,
        _lease: Option<DeviceLease>,
    },
}

enum ActiveNativeVideo {
    Android { remote_mp4_path: String },
    Ios(SimctlVideoRecorder),
}

/// Active, hermetic single-device automation, MITM WireMock, and Flight-Recorder session.
pub struct OxiumSession {
    rt_handle: tokio::runtime::Handle,
    config: OxiumConfig,
    handshake: DeviceHandshake,
    agent: AgentConnection,
    proxy: MitmProxyServer,
    backend: RuntimeBackend,
    active_flight: Mutex<Option<FlightRecorder>>,
    active_video: Mutex<Option<ActiveNativeVideo>>,
    report_manager: SuiteReportManager,
}

impl OxiumSession {
    pub async fn connect(
        config: OxiumConfig,
        target: TargetDevice,
    ) -> Result<Self, OxiumError> {
        let rt_handle = tokio::runtime::Handle::current();
        let session_epoch = Instant::now();
        let ca = MitmCa::generate()?;
        let store = WireMockStore::new(config.network.mode);
        store.set_passthrough_hosts(config.network.passthrough_hosts.clone());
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

        let (agent, pre_handshake, backend) = match target {
            TargetDevice::VirtualLoopback => {
                let (host_io, device_io) = tokio::io::duplex(256 * 1024);
                let ctrl =
                    spawn_virtual_device_daemon(device_io, proxy.listen_addr(), session_epoch);
                (AgentConnection::new(host_io), None, RuntimeBackend::Virtual(ctrl))
            }
            TargetDevice::Android {
                serial,
                abstract_socket,
            } => {
                let adb = AdbClient::default();
                let (target_serial, lease, socket_name) = match serial {
                    Some(explicit_serial) => (explicit_serial, None, abstract_socket),
                    None => {
                        let online: Vec<String> = adb
                            .list_devices()
                            .await?
                            .into_iter()
                            .filter(|d| d.state == "device")
                            .map(|d| d.serial)
                            .collect();
                        if online.is_empty() {
                            return Err(AdbError::Fail("no online Android device found".into()).into());
                        }
                        let lease = DevicePool::default()
                            .acquire_any(PlatformKind::Android, &online, None, 15_000)
                            .await?;
                        let sock = if abstract_socket == "oxium_agent" {
                            lease.android_abstract_socket()
                        } else {
                            abstract_socket
                        };
                        let chosen = lease.device_id().to_owned();
                        (chosen, Some(lease), sock)
                    }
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

                if !config.app.android.apk.is_empty() && Path::new(&config.app.android.apk).exists() {
                    adb.install_apk(&target_serial, Path::new(&config.app.android.apk))
                        .await?;
                }

                let dex_bytes = resolve_android_agent_dex(&config.app.android.agent_dex_path);
                let dex_current = match dex_bytes.as_deref() {
                    Some(dex) => adb.is_agent_dex_current(&target_serial, dex).await?,
                    None => true,
                };

                // Fast warm path: if current DEX is already on device, probe existing daemon socket + handshake first!
                let active_conn = if dex_current
                    && let Ok(stream) = adb
                        .connect_agent_abstract_socket(&target_serial, &socket_name)
                        .await
                {
                    let candidate =
                        AgentConnection::new_with_host_epoch(stream, Some(session_epoch));
                    candidate.handshake().await.ok().map(|hs| (candidate, hs))
                } else {
                    None
                };

                let (conn, hs) = match active_conn {
                    Some(pair) => pair,
                    None => {
                        if let Some(dex) = dex_bytes.as_deref() {
                            adb.spawn_agent_daemon(&target_serial, dex, &socket_name, !dex_current)
                                .await?;
                        }
                        let boot_started = Instant::now();
                        let boot_budget = Duration::from_millis(8_000);
                        loop {
                            match adb
                                .connect_agent_abstract_socket(&target_serial, &socket_name)
                                .await
                            {
                                Ok(stream) => {
                                    let candidate = AgentConnection::new_with_host_epoch(
                                        stream,
                                        Some(session_epoch),
                                    );
                                    match candidate.handshake().await {
                                        Ok(hs) => break (candidate, hs),
                                        Err(TransportError::ConnectionClosed)
                                            if boot_started.elapsed() < boot_budget =>
                                        {
                                            tokio::time::sleep(Duration::from_millis(90)).await;
                                        }
                                        Err(e) => return Err(OxiumError::Transport(e)),
                                    }
                                }
                                Err(_) if boot_started.elapsed() < boot_budget => {
                                    tokio::time::sleep(Duration::from_millis(90)).await;
                                }
                                Err(e) => return Err(OxiumError::Adb(e)),
                            }
                        }
                    }
                };
                (
                    conn,
                    Some(hs),
                    RuntimeBackend::Android {
                        adb,
                        serial: target_serial,
                        proxy_port: host_port,
                        _lease: lease,
                    },
                )
            }
            TargetDevice::Ios { mut daemon_addr } => {
                let ios = IosDeviceManager;
                let mut resolved_udid = None;
                let mut lease = None;

                if IosDeviceManager::is_host_supported()
                    && let Ok(sims) = ios.list_simulators().await
                {
                    let supported: Vec<_> = sims
                        .iter()
                        .filter(|s| {
                            s.is_available && oxium_ios::validate_ios_version(&s.runtime).is_ok()
                        })
                        .collect();
                    let pool_source = if supported.is_empty() {
                        sims.iter().filter(|s| s.is_available).collect::<Vec<_>>()
                    } else {
                        supported
                    };
                    let booted: Vec<String> = pool_source
                        .iter()
                        .filter(|s| s.state == "Booted")
                        .map(|s| s.udid.clone())
                        .collect();
                    let candidates = if !booted.is_empty() {
                        booted
                    } else {
                        pool_source.into_iter().map(|s| s.udid.clone()).collect()
                    };
                    if !candidates.is_empty()
                        && let Ok(l) = DevicePool::default()
                            .acquire_any(PlatformKind::Ios, &candidates, None, 15_000)
                            .await
                    {
                        if daemon_addr.port() == 27951 {
                            daemon_addr.set_port(l.ios_xctest_port());
                        }
                        let udid = l.device_id().to_owned();
                        let _ = ios.boot_simulator(&udid).await;
                        // Silently install MITM Root CA into Simulator keychain
                        let ca_dir = Path::new(".oxium-cache/ca");
                        let cert_pem = ca_dir.join(format!("oxium-sim-{udid}.pem"));
                        let key_pem = ca_dir.join(format!("oxium-sim-{udid}-key.pem"));
                        if proxy.ca().write_ca_pem_files(&cert_pem, &key_pem).is_ok() {
                            let _ = ios.install_mitm_root_ca(&udid, &cert_pem).await;
                        }
                        if !config.app.ios.app_path.is_empty()
                            && Path::new(&config.app.ios.app_path).exists()
                        {
                            let _ = ios
                                .install_app(&udid, Path::new(&config.app.ios.app_path))
                                .await;
                        }
                        resolved_udid = Some(udid);
                        lease = Some(l);
                    }
                }

                let xctestrun = (!config.app.ios.xctestrun_path.is_empty())
                    .then(|| Path::new(config.app.ios.xctestrun_path.as_str()));
                let bundle_opt = (!config.app.ios.bundle_id.is_empty())
                    .then_some(config.app.ios.bundle_id.as_str());
                let stream = ios
                    .ensure_xctest_daemon_running(
                        resolved_udid.as_deref(),
                        xctestrun,
                        bundle_opt,
                        daemon_addr,
                        6_000,
                    )
                    .await?;
                (
                    AgentConnection::new_with_host_epoch(stream, Some(session_epoch)),
                    None,
                    RuntimeBackend::Ios {
                        ios,
                        udid: resolved_udid,
                        _lease: lease,
                    },
                )
            }
        };

        let handshake = match pre_handshake {
            Some(hs) => hs,
            None => agent.handshake().await?,
        };
        let report_manager = SuiteReportManager::new(
            config.reporting.clone(),
            config.network.redact_headers.clone(),
        );

        Ok(Self {
            rt_handle,
            config,
            handshake,
            agent,
            proxy,
            backend,
            active_flight: Mutex::new(None),
            active_video: Mutex::new(None),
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
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => Some(ctrl),
            _ => None,
        }
    }

    /// Installs an `.apk` (Android) or `.app` bundle (iOS Simulator) onto the active target.
    pub async fn install_app(&self, app_path: &Path) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.reset_app_state();
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.install_apk(serial, app_path).await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                if let Some(u) = udid {
                    ios.install_app(u, app_path).await?;
                }
                Ok(())
            }
        }
    }

    /// Cold-launches or foregrounds the target mobile application (`package` or `bundle_id`).
    pub async fn launch_app(&self, app_id: Option<&str>) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(_) => Ok(()),
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                adb.launch_app(serial, pkg).await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                if let Some(u) = udid {
                    let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                    let proxy_url = self.proxy.proxy_url();
                    ios.launch_app(u, bid, Some(&proxy_url)).await?;
                }
                Ok(())
            }
        }
    }

    /// Force-stops / terminates the target mobile application.
    pub async fn terminate_app(&self, app_id: Option<&str>) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(_) => Ok(()),
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                adb.terminate_app(serial, pkg).await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                if let Some(u) = udid {
                    let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                    ios.terminate_app(u, bid).await?;
                }
                Ok(())
            }
        }
    }

    /// Clears app storage, keychain/permissions, and resets to clean cold-launch state.
    pub async fn clear_app_state(&self, app_id: Option<&str>) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.reset_app_state();
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                adb.clear_app_state(serial, pkg).await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                if let Some(u) = udid {
                    let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                    let reinstall = (!self.config.app.ios.app_path.is_empty())
                        .then(|| Path::new(self.config.app.ios.app_path.as_str()));
                    ios.clear_app_state(u, bid, reinstall).await?;
                }
                Ok(())
            }
        }
    }

    /// Opens a custom URI scheme (`myapp://...`), Universal/App Link (`https://...`), or Expo Go route (`exp://.../--/...`).
    pub async fn open_deep_link(&self, url: &str) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.open_deep_link(url);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = (!self.config.app.android.package.is_empty())
                    .then_some(self.config.app.android.package.as_str());
                adb.open_deep_link(serial, url, pkg).await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                if let Some(u) = udid {
                    ios.open_deep_link(u, url).await?;
                }
                Ok(())
            }
        }
    }

    /// Executes an atomic quiescence-gated system Back navigation (`AtomicAction::PressBack`).
    pub async fn press_back(&self, timeout_ms: Option<u64>) -> Result<ActionResponse, OxiumError> {
        self.act(Selector::test_id("__system_back__"), AtomicAction::PressBack, timeout_ms)
            .await
    }

    /// Executes an atomic quiescence-gated hardware/remote key press (`AtomicAction::PressKey`).
    pub async fn press_key(
        &self,
        key: oxium_protocol::rpc::DeviceKey,
        timeout_ms: Option<u64>,
    ) -> Result<ActionResponse, OxiumError> {
        self.act(
            Selector::test_id("__device_key__"),
            AtomicAction::PressKey {
                key,
                duration_ms: None,
            },
            timeout_ms,
        )
        .await
    }

    /// Executes an atomic quiescence-gated long-press of a hardware/remote key (`AtomicAction::PressKey`).
    pub async fn long_press_key(
        &self,
        key: oxium_protocol::rpc::DeviceKey,
        duration_ms: u32,
        timeout_ms: Option<u64>,
    ) -> Result<ActionResponse, OxiumError> {
        self.act(
            Selector::test_id("__device_key__"),
            AtomicAction::PressKey {
                key,
                duration_ms: Some(duration_ms),
            },
            timeout_ms,
        )
        .await
    }

    /// Moves D-pad focus with `key` up to `max_steps` times until `selector` matches a focused element.
    pub async fn focus_with_dpad(
        &self,
        selector: Selector,
        key: oxium_protocol::rpc::DeviceKey,
        max_steps: u8,
        timeout_ms: Option<u64>,
    ) -> Result<ActionResponse, OxiumError> {
        self.act(
            selector,
            AtomicAction::FocusWithDpad { key, max_steps },
            timeout_ms,
        )
        .await
    }

    /// Executes an atomic quiescence-gated Wear OS rotary crown/bezel scroll (`AtomicAction::RotaryScroll`).
    pub async fn rotary_scroll(
        &self,
        delta: i16,
        timeout_ms: Option<u64>,
    ) -> Result<ActionResponse, OxiumError> {
        self.act(
            Selector::test_id("__rotary_scroll__"),
            AtomicAction::RotaryScroll { delta },
            timeout_ms,
        )
        .await
    }

    pub async fn capture_arena(&self) -> Result<UiArenaSnapshot, OxiumError> {
        Ok(self.agent.capture_arena().await?)
    }

    pub async fn capture_screenshot(&self) -> Result<Vec<u8>, OxiumError> {
        Ok(self.agent.capture_screenshot().await?)
    }

    /// Starts per-test isolation and initializes the bounded in-RAM flight-recorder ring buffer
    /// (plus native `.mp4` screen recording on Android/iOS when `reporting.video != "never"`).
    pub fn begin_test(&self, test_name: &str) {
        self.reset_test_scope();
        let flight = FlightRecorder::new(
            test_name,
            self.proxy.mono_ms(),
            self.config.reporting.ring_buffer_secs,
            self.config.reporting.max_ring_frames,
        );
        *self.active_flight.lock() = Some(flight);

        if self.config.reporting.video != ArtifactPolicy::Never {
            match &self.backend {
                RuntimeBackend::Android { adb, serial, .. } => {
                    let remote_mp4 = format!(
                        "/data/local/tmp/oxium-rec-{}.mp4",
                        std::process::id()
                    );
                    let adb_cl = adb.clone();
                    let ser = serial.clone();
                    let remote_cl = remote_mp4.clone();
                    let limit = (self.config.reporting.ring_buffer_secs.clamp(15, 180)) as u32;
                    self.rt_handle.spawn(async move {
                        let _ = adb_cl.start_screen_recording(&ser, &remote_cl, limit).await;
                    });
                    *self.active_video.lock() = Some(ActiveNativeVideo::Android {
                        remote_mp4_path: remote_mp4,
                    });
                }
                RuntimeBackend::Ios {
                    ios,
                    udid: Some(u),
                    ..
                } => {
                    let tmp_mp4 = std::env::temp_dir().join(format!(
                        "oxium-sim-rec-{}-{}.mp4",
                        u,
                        std::process::id()
                    ));
                    if let Ok(rec) = ios.start_video_recording(u, tmp_mp4) {
                        *self.active_video.lock() = Some(ActiveNativeVideo::Ios(rec));
                    }
                }
                _ => {}
            }
        }
    }

    /// Finalizes the active test, flushing screenshots, native `.mp4` video, ring-buffer frames, HAR,
    /// Perfetto trace, and UI hierarchy dumps ONLY when triggered by configured `ArtifactPolicy`.
    pub async fn finish_test(
        &self,
        passed: bool,
        failure_message: Option<String>,
    ) -> Result<Option<CompletedTestRecord>, OxiumError> {
        let Some(flight) = self.active_flight.lock().take() else {
            return Ok(None);
        };
        let pending_video = self.active_video.lock().take();
        let duration_ms = self
            .proxy
            .mono_ms()
            .saturating_sub(flight.test_started_mono_ms);

        let rep_cfg = &self.config.reporting;
        let need_arena = rep_cfg.hierarchy.should_flush(passed);
        let need_screen = rep_cfg.screenshots.should_flush(passed);
        let need_video = rep_cfg.video.should_flush(passed);

        let native_video_mp4 = match pending_video {
            Some(ActiveNativeVideo::Android { remote_mp4_path }) => {
                if let RuntimeBackend::Android { adb, serial, .. } = &self.backend {
                    if need_video {
                        adb.stop_and_pull_screen_recording(serial, &remote_mp4_path)
                            .await
                            .ok()
                    } else {
                        let _ = adb
                            .shell(
                                serial,
                                &format!("pkill -SIGINT screenrecord || true; rm -f '{remote_mp4_path}'"),
                            )
                            .await;
                        None
                    }
                } else {
                    None
                }
            }
            Some(ActiveNativeVideo::Ios(recorder)) => {
                if let Ok(mp4_path) = recorder.stop().await {
                    let bytes = if need_video {
                        fs::read(&mp4_path).ok()
                    } else {
                        None
                    };
                    let _ = fs::remove_file(&mp4_path);
                    bytes
                } else {
                    None
                }
            }
            None => None,
        };

        let final_arena = if need_arena {
            self.agent.capture_arena().await.ok()
        } else {
            None
        };

        let final_png = if need_screen {
            match self.agent.capture_screenshot().await {
                Ok(bytes) if !bytes.is_empty() => Some(bytes),
                _ => final_arena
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
            native_video_mp4,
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
            quiescence_mode: self.config.project.quiescence_mode,
            visual_settle_cap_ms: self.config.project.visual_settle_cap_ms,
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
                let expr = match &action {
                    AtomicAction::PressBack => "app.press_back()".to_owned(),
                    AtomicAction::PressKey {
                        key,
                        duration_ms: Some(ms),
                    } => {
                        format!(
                            "app.press_key({:?}, duration_ms={ms})",
                            key.as_snake_case()
                        )
                    }
                    AtomicAction::PressKey { key, .. } => {
                        format!("app.press_key({:?})", key.as_snake_case())
                    }
                    AtomicAction::RotaryScroll { delta } => {
                        format!("app.rotary_scroll({delta})")
                    }
                    AtomicAction::FocusWithDpad { key, max_steps } => {
                        format!(
                            "{}.focus_with_dpad(key={:?}, max_steps={max_steps})",
                            selector.to_python_expr("app"),
                            key.as_snake_case()
                        )
                    }
                    _ => selector.to_python_expr("app"),
                };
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

    pub fn take_recorded_touches(&self) -> Vec<RecordedTouchEvent> {
        self.agent.take_recorded_touches()
    }

    pub fn reset_test_scope(&self) {
        self.store().reset_test_scope();
        let _ = self.agent.take_recorded_touches();
    }
}

impl Drop for OxiumSession {
    fn drop(&mut self) {
        // Best-effort cleanup of Android global HTTP proxy & `adb reverse` port so devices are never left stranded offline!
        if let RuntimeBackend::Android {
            adb,
            serial,
            proxy_port,
            ..
        } = &self.backend
        {
            let adb_cl = adb.clone();
            let ser = serial.clone();
            let port = *proxy_port;
            let cleanup = async move {
                let _ = tokio::time::timeout(Duration::from_millis(500), async {
                    let _ = adb_cl.configure_global_http_proxy(&ser, None).await;
                    let _ = adb_cl.remove_reverse_proxy_tunnel(&ser, port).await;
                })
                .await;
            };
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(cleanup);
            } else if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
            {
                rt.block_on(cleanup);
            }
        }
    }
}

const BUNDLED_ANDROID_AGENT_DEX: &[u8] = include_bytes!("../assets/oxium-agent.dex");

fn resolve_android_agent_dex(configured_path: &str) -> Option<Vec<u8>> {
    if !configured_path.is_empty() && Path::new(configured_path).exists() {
        return fs::read(configured_path).ok();
    }
    let default_built = Path::new("agents/android-daemon/build/oxium-agent.dex");
    if default_built.exists() {
        return fs::read(default_built).ok();
    }
    if !BUNDLED_ANDROID_AGENT_DEX.is_empty() {
        return Some(BUNDLED_ANDROID_AGENT_DEX.to_vec());
    }
    None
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

#[cfg(test)]
mod android_regression_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn bundled_android_agent_dex_is_self_contained_with_kotlin_stdlib() {
        let dex = resolve_android_agent_dex("").expect("embedded oxium-agent.dex must exist");
        assert!(
            dex.starts_with(b"dex\n"),
            "embedded oxium-agent.dex must start with DEX magic header"
        );
        let needle = b"Lkotlin/jvm/internal/Intrinsics;";
        assert!(
            dex.windows(needle.len()).any(|w| w == needle),
            "embedded oxium-agent.dex must bundle kotlin-stdlib so app_process does not throw NoClassDefFoundError"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn android_session_drop_cleans_up_proxy_and_reverse_from_sync_thread() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proxy_cleared = Arc::new(AtomicBool::new(false));
        let reverse_removed = Arc::new(AtomicBool::new(false));
        let pc = Arc::clone(&proxy_cleared);
        let rr = Arc::clone(&reverse_removed);

        let server = tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                let pc = Arc::clone(&pc);
                let rr = Arc::clone(&rr);
                tokio::spawn(async move {
                    async fn read_cmd(s: &mut tokio::net::TcpStream) -> String {
                        let mut len_hex = [0u8; 4];
                        if s.read_exact(&mut len_hex).await.is_err() {
                            return String::new();
                        }
                        let n = usize::from_str_radix(
                            std::str::from_utf8(&len_hex).unwrap(),
                            16,
                        )
                        .unwrap();
                        let mut buf = vec![0u8; n];
                        s.read_exact(&mut buf).await.unwrap();
                        String::from_utf8_lossy(&buf).into_owned()
                    }

                    let cmd = read_cmd(&mut s).await;
                    if !cmd.starts_with("host:transport:") {
                        return;
                    }
                    s.write_all(b"OKAY").await.unwrap();
                    let sub = read_cmd(&mut s).await;
                    if sub == "shell:settings put global http_proxy :0" {
                        pc.store(true, Ordering::Release);
                        s.write_all(b"OKAY").await.unwrap();
                    } else if sub == "reverse:killforward:tcp:41234" {
                        rr.store(true, Ordering::Release);
                        s.write_all(b"OKAY").await.unwrap();
                    }
                });
            }
        });

        let mut session = OxiumSession::connect(
            OxiumConfig::default(),
            TargetDevice::VirtualLoopback,
        )
        .await
        .unwrap();
        session.backend = RuntimeBackend::Android {
            adb: AdbClient::new(addr),
            serial: "emulator-5554".to_owned(),
            proxy_port: 41234,
            _lease: None,
        };

        // Drop on a plain OS thread with NO active Tokio runtime (mirrors synchronous PyO3 / napi-rs drop).
        std::thread::spawn(move || {
            drop(session);
        })
        .join()
        .unwrap();

        assert!(
            proxy_cleared.load(Ordering::Acquire),
            "OxiumSession::drop must reset global http_proxy to :0 from sync threads"
        );
        assert!(
            reverse_removed.load(Ordering::Acquire),
            "OxiumSession::drop must remove adb reverse tunnel from sync threads"
        );
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn android_begin_test_does_not_panic_from_sync_ffi_thread() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let screenrecord_started = Arc::new(AtomicBool::new(false));
        let sr = Arc::clone(&screenrecord_started);

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                let sr = Arc::clone(&sr);
                tokio::spawn(async move {
                    let mut len_hex = [0u8; 4];
                    if s.read_exact(&mut len_hex).await.is_err() {
                        return;
                    }
                    let n = usize::from_str_radix(std::str::from_utf8(&len_hex).unwrap(), 16).unwrap();
                    let mut buf = vec![0u8; n];
                    if s.read_exact(&mut buf).await.is_err() {
                        return;
                    }
                    let _ = s.write_all(b"OKAY").await;
                    let mut sub_hex = [0u8; 4];
                    if s.read_exact(&mut sub_hex).await.is_ok()
                        && let Ok(sn) = usize::from_str_radix(std::str::from_utf8(&sub_hex).unwrap_or("0"), 16)
                    {
                        let mut sub = vec![0u8; sn];
                        if s.read_exact(&mut sub).await.is_ok() {
                            if String::from_utf8_lossy(&sub).contains("screenrecord") {
                                sr.store(true, Ordering::Release);
                            }
                            let _ = s.write_all(b"OKAY").await;
                        }
                    }
                });
            }
        });

        let mut cfg = OxiumConfig::default();
        cfg.reporting.video = ArtifactPolicy::OnFailure;
        let mut session = OxiumSession::connect(cfg, TargetDevice::VirtualLoopback)
            .await
            .unwrap();
        session.backend = RuntimeBackend::Android {
            adb: AdbClient::new(addr),
            serial: "emulator-5554".to_owned(),
            proxy_port: 41235,
            _lease: None,
        };

        // Call `begin_test` on a plain OS thread with NO active Tokio reactor (mirrors PyO3 / napi-rs sync method call!)
        let session = std::thread::spawn(move || {
            session.begin_test("tests/test_apk.py::test_login");
            session
        })
        .join()
        .expect("OxiumSession::begin_test must NOT panic when called from a synchronous FFI thread");

        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            screenrecord_started.load(Ordering::Acquire),
            "background screenrecord task must spawn onto OxiumSession's Tokio runtime handle"
        );
        drop(session);
        server.abort();
    }
}
