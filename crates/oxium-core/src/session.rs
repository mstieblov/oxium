use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use oxium_adb::{AdbClient, AdbError};
use oxium_ios::{IosDeviceManager, IosError, SimctlVideoRecorder};
use oxium_netmock::{
    CaError, MitmCa, MitmProxyServer, NetworkConditions, WireMockError, WireMockStore,
};
use oxium_protocol::{
    AccessibilityEventFilter, AccessibilityEventRecord, ActionRequest, ActionResponse, AppState,
    AtomicAction, DeviceHandshake, DeviceOrientation, DisplayInfo, ElementInfo, FocusInfo,
    FocusKind, FrameStatsRequest, FrameStatsResponse, GlobalActionKind, NetworkExpectation,
    PlatformKind, RecordedTouchEvent, RotationCommand, Selector, ServiceConfigRequest,
    UiArenaSnapshot, WaitForEventRequest, WindowLayer, render_arena_wireframe_png,
};
use oxium_reporter::{
    ActionStepTrace, ArtifactPolicy, CompletedTestRecord, FlightRecorder, ReporterError,
    SuiteReportManager,
};
use parking_lot::Mutex;
use thiserror::Error;

use crate::config::{ConfigError, OxiumConfig};
use crate::connection::{AgentConnection, TransportError};
use crate::pool::{DeviceLease, DevicePool, PoolError, android_abstract_socket_for_serial};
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
    #[error("unsupported operation: {0}")]
    Unsupported(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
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
    active_display: Mutex<Option<i32>>,
    report_manager: SuiteReportManager,
}

impl OxiumSession {
    pub async fn connect(
        config: OxiumConfig,
        target: TargetDevice,
    ) -> Result<Self, OxiumError> {
        let rt_handle = tokio::runtime::Handle::current();
        let session_epoch = Instant::now();
        let ca = match &target {
            TargetDevice::VirtualLoopback => MitmCa::generate()?,
            _ => MitmCa::load_or_generate(
                Path::new(".oxium-cache/ca/oxium-root-ca.pem"),
                Path::new(".oxium-cache/ca/oxium-root-ca-key.pem"),
            )?,
        };
        let store = WireMockStore::new(config.network.mode);
        store.set_passthrough_hosts(config.network.passthrough_hosts.clone());
        store.set_idle_ignore_urls(config.network.idle_ignore_urls.clone());
        let default_conditions = config.network.effective_conditions();
        if default_conditions != NetworkConditions::default() {
            store.set_default_conditions(default_conditions);
        }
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
                    Some(explicit_serial) => {
                        let sock = resolve_android_socket_name(&explicit_serial, abstract_socket);
                        (explicit_serial, None, sock)
                    }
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
                        let chosen = lease.device_id().to_owned();
                        let sock = resolve_android_socket_name(&chosen, abstract_socket);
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

                let (conn, hs) = connect_or_spawn_android_agent(
                    &adb,
                    &target_serial,
                    &socket_name,
                    dex_bytes.as_deref(),
                    dex_current,
                    session_epoch,
                    Duration::from_millis(8_000),
                )
                .await?;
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
            active_display: Mutex::new(None),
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
        self.launch_app_with_args(app_id, None).await
    }

    /// Cold-launches the target app with optional Android `am start` intent extras / flags.
    /// When `args` is `None`, falls back to `[app.android].launch_args` from `oxium.toml`.
    pub async fn launch_app_with_args(
        &self,
        app_id: Option<&str>,
        args: Option<&[String]>,
    ) -> Result<(), OxiumError> {
        let configured_perms = match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                let id = app_id.unwrap_or(&self.config.app.android.package);
                ctrl.set_app_state(id, AppState::RunningInForeground);
                self.config.app.android.permissions.clone()
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                let launch_args = args.unwrap_or(&self.config.app.android.launch_args);
                adb.launch_app_with_args(serial, pkg, launch_args).await?;
                self.config.app.android.permissions.clone()
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                if let Some(u) = udid {
                    let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                    let proxy_url = self.proxy.proxy_url();
                    ios.launch_app(u, bid, Some(&proxy_url)).await?;
                }
                self.config.app.ios.permissions.clone()
            }
        };
        for perm in &configured_perms {
            let _ = self.grant_permission(perm, app_id).await;
        }
        Ok(())
    }

    /// Force-stops / terminates the target mobile application.
    pub async fn terminate_app(&self, app_id: Option<&str>) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                let id = app_id.unwrap_or(&self.config.app.android.package);
                ctrl.set_app_state(id, AppState::NotRunning);
                Ok(())
            }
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
        let configured_perms = match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.reset_app_state();
                ctrl.reset_permissions();
                self.config.app.android.permissions.clone()
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                adb.clear_app_state(serial, pkg).await?;
                self.config.app.android.permissions.clone()
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                if let Some(u) = udid {
                    let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                    let reinstall = (!self.config.app.ios.app_path.is_empty())
                        .then(|| Path::new(self.config.app.ios.app_path.as_str()));
                    ios.clear_app_state(u, bid, reinstall).await?;
                }
                self.config.app.ios.permissions.clone()
            }
        };
        for perm in &configured_perms {
            let _ = self.grant_permission(perm, app_id).await;
        }
        Ok(())
    }

    /// Grants a runtime permission (`android.permission.*` or cross-platform alias like `"camera"`, `"photos"`, `"location"`, `"microphone"`, `"contacts"`, `"calendar"`, `"notifications"`).
    pub async fn grant_permission(
        &self,
        permission: &str,
        app_id: Option<&str>,
    ) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.grant_permission(permission);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                let normalized = normalize_permission_for_android(permission);
                adb.grant_permission(serial, pkg, normalized).await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "grant_permission requires an iOS Simulator UDID".to_owned(),
                    )
                })?;
                let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                let normalized = normalize_permission_for_ios(permission);
                ios.grant_permission(u, bid, normalized).await?;
                Ok(())
            }
        }
    }

    /// Revokes a runtime permission (supports cross-platform aliases like `"camera"`, `"location"`, `"notifications"`).
    pub async fn revoke_permission(
        &self,
        permission: &str,
        app_id: Option<&str>,
    ) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.revoke_permission(permission);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                let normalized = normalize_permission_for_android(permission);
                adb.revoke_permission(serial, pkg, normalized).await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "revoke_permission requires an iOS Simulator UDID".to_owned(),
                    )
                })?;
                let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                let normalized = normalize_permission_for_ios(permission);
                ios.revoke_permission(u, bid, normalized).await?;
                Ok(())
            }
        }
    }

    /// Resets runtime permissions for the app (all permissions on Android; optional specific service on iOS).
    pub async fn reset_permissions(
        &self,
        app_id: Option<&str>,
        service: Option<&str>,
    ) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.reset_permissions();
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                adb.reset_permissions(serial, pkg).await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                if let Some(svc) = service {
                    let normalized = normalize_permission_for_ios(svc);
                    if self.agent.reset_permission(normalized).await.unwrap_or(false) {
                        return Ok(());
                    }
                }
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "reset_permissions requires an iOS Simulator UDID or a single daemon-supported service"
                            .to_owned(),
                    )
                })?;
                let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                ios.reset_permissions(u, bid, service).await?;
                Ok(())
            }
        }
    }

    /// Sets the device screen orientation (`portrait`, `landscape_left`, `portrait_upside_down`, `landscape_right`).
    pub async fn set_orientation(&self, orientation: DeviceOrientation) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_orientation(orientation);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.set_orientation(serial, orientation.android_user_rotation())
                    .await?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => {
                let cmd = match orientation {
                    DeviceOrientation::Portrait => RotationCommand::Freeze0,
                    DeviceOrientation::LandscapeLeft => RotationCommand::Freeze90,
                    DeviceOrientation::PortraitUpsideDown => RotationCommand::Freeze180,
                    DeviceOrientation::LandscapeRight => RotationCommand::Freeze270,
                };
                let ok = self.agent.set_rotation(cmd).await?;
                if !ok {
                    return Err(OxiumError::Unsupported(
                        "iOS daemon rejected set_rotation request".to_owned(),
                    ));
                }
                Ok(())
            }
        }
    }

    /// Reads the current device screen orientation.
    pub async fn get_orientation(&self) -> Result<DeviceOrientation, OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => Ok(ctrl.get_orientation()),
            RuntimeBackend::Android { adb, serial, .. } => {
                let rot = adb.get_orientation(serial).await?;
                Ok(DeviceOrientation::from_android_user_rotation(rot)
                    .unwrap_or(DeviceOrientation::Portrait))
            }
            RuntimeBackend::Ios { .. } => {
                let raw = self.agent.get_rotation().await?;
                Ok(DeviceOrientation::from_name(&raw).unwrap_or(DeviceOrientation::Portrait))
            }
        }
    }

    /// Pushes a local host file to `remote_path` on the device (app data container path on iOS Simulator).
    pub async fn push_file(
        &self,
        local_path: &Path,
        remote_path: &str,
        app_id: Option<&str>,
    ) -> Result<(), OxiumError> {
        let bytes = fs::read(local_path)?;
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.push_file(remote_path, bytes);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.sync_push_bytes(serial, remote_path, &bytes, 0o644)
                    .await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported("push_file requires an iOS Simulator UDID".to_owned())
                })?;
                let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                ios.push_file(u, bid, local_path, remote_path).await?;
                Ok(())
            }
        }
    }

    /// Pulls `remote_path` from the device to `local_path` on the host.
    pub async fn pull_file(
        &self,
        remote_path: &str,
        local_path: &Path,
        app_id: Option<&str>,
    ) -> Result<(), OxiumError> {
        if let Some(parent) = local_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                let data = ctrl.pull_file(remote_path).ok_or_else(|| {
                    OxiumError::Io(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        format!("virtual file not found: {remote_path}"),
                    ))
                })?;
                fs::write(local_path, data)?;
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let data = adb.sync_pull_bytes(serial, remote_path).await?;
                fs::write(local_path, data)?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported("pull_file requires an iOS Simulator UDID".to_owned())
                })?;
                let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                ios.pull_file(u, bid, remote_path, local_path).await?;
                Ok(())
            }
        }
    }

    /// Adds a photo/video file to the device media gallery (`MediaStore` on Android, `simctl addmedia` on iOS Simulator).
    pub async fn add_media(
        &self,
        local_path: &Path,
        remote_dir: Option<&str>,
    ) -> Result<String, OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                let name = local_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("media");
                Ok(ctrl.add_media(&format!("/sdcard/Pictures/{name}")))
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                Ok(adb.add_media(serial, local_path, remote_dir).await?)
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported("add_media requires an iOS Simulator UDID".to_owned())
                })?;
                Ok(ios.add_media(u, local_path).await?)
            }
        }
    }

    /// Sends the app to the background and optionally re-activates it after `duration_ms`.
    pub async fn send_to_background(
        &self,
        duration_ms: Option<u64>,
        app_id: Option<&str>,
    ) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                let id = app_id.unwrap_or(&self.config.app.android.package);
                ctrl.set_app_state(id, AppState::RunningInBackground);
                if let Some(ms) = duration_ms {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                    ctrl.set_app_state(id, AppState::RunningInForeground);
                }
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.send_to_background(serial).await?;
                if let Some(ms) = duration_ms {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                    let pkg = app_id.unwrap_or(&self.config.app.android.package);
                    adb.launch_app(serial, pkg).await?;
                }
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let ok = self.agent.global_action(GlobalActionKind::Home).await?;
                if !ok {
                    return Err(OxiumError::Unsupported(
                        "iOS daemon rejected global_action 'home' for send_to_background"
                            .to_owned(),
                    ));
                }
                if let Some(ms) = duration_ms {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                    if let Some(u) = udid {
                        let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                        let proxy_url = self.proxy.proxy_url();
                        ios.launch_app(u, bid, Some(&proxy_url)).await?;
                    }
                }
                Ok(())
            }
        }
    }

    /// Brings an already-running or installed app to the foreground.
    pub async fn activate_app(&self, app_id: Option<&str>) -> Result<(), OxiumError> {
        self.launch_app(app_id).await
    }

    /// Uninstalls the target application.
    pub async fn uninstall_app(&self, app_id: Option<&str>) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                let id = app_id.unwrap_or(&self.config.app.android.package);
                ctrl.uninstall_app(id);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                adb.uninstall_app(serial, pkg).await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "uninstall_app requires an iOS Simulator UDID".to_owned(),
                    )
                })?;
                let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                ios.uninstall_app(u, bid).await?;
                Ok(())
            }
        }
    }

    /// Returns `true` if `app_id` (or the configured app) is installed on the target device.
    pub async fn is_app_installed(&self, app_id: Option<&str>) -> Result<bool, OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                let id = app_id.unwrap_or(&self.config.app.android.package);
                Ok(ctrl.is_app_installed(id))
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                Ok(adb.is_app_installed(serial, pkg).await?)
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "is_app_installed requires an iOS Simulator UDID".to_owned(),
                    )
                })?;
                let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                Ok(ios.is_app_installed(u, bid).await?)
            }
        }
    }

    /// Returns the app's lifecycle state (`not_installed`, `not_running`, `running_in_background`, `running_in_foreground`).
    pub async fn get_app_state(&self, app_id: Option<&str>) -> Result<AppState, OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                let id = app_id.unwrap_or(&self.config.app.android.package);
                Ok(ctrl.get_app_state(id))
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                let state = match adb.get_app_state(serial, pkg).await? {
                    "not_installed" => AppState::NotInstalled,
                    "not_running" => AppState::NotRunning,
                    "running_in_background" => AppState::RunningInBackground,
                    _ => AppState::RunningInForeground,
                };
                Ok(state)
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                if let Some(u) = udid.as_deref()
                    && !ios.is_app_installed(u, bid).await?
                {
                    return Ok(AppState::NotInstalled);
                }
                let raw = self.agent.get_app_state(Some(bid)).await?;
                let state = match raw.as_str() {
                    "running_in_foreground" => AppState::RunningInForeground,
                    "running_in_background" => AppState::RunningInBackground,
                    "not_installed" => AppState::NotInstalled,
                    _ => AppState::NotRunning,
                };
                Ok(state)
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

    /// Sets per-device hermetic network conditions (offline, latency, bandwidth caps, packet loss).
    pub fn set_network_conditions(&self, conditions: NetworkConditions) {
        self.store().set_conditions(conditions);
    }

    pub fn network_conditions(&self) -> NetworkConditions {
        self.store().conditions()
    }

    pub fn clear_network_conditions(&self) {
        self.store().clear_conditions();
    }

    /// Sets system appearance (`"dark"` or `"light"`).
    pub async fn set_appearance(&self, dark: bool) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_appearance(dark);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.set_appearance(serial, dark).await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                if self.agent.set_appearance(dark).await.unwrap_or(false) {
                    return Ok(());
                }
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "set_appearance requires iOS 15+ daemon support or a Simulator UDID"
                            .to_owned(),
                    )
                })?;
                ios.set_appearance(u, dark).await?;
                Ok(())
            }
        }
    }

    /// Sets system font scale (e.g. `1.0`, `1.5`, `2.0`).
    pub async fn set_font_scale(&self, scale: f32) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_font_scale(scale);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.set_font_scale(serial, scale).await?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "set_font_scale is only supported on Android and VirtualLoopback".to_owned(),
            )),
        }
    }

    /// Sets device locale (e.g. `"fr-FR"`, `"en-US"`).
    pub async fn set_locale(&self, locale: &str) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_locale(locale);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.set_locale(serial, locale).await?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "set_locale at runtime requires relaunching with -AppleLanguages on iOS".to_owned(),
            )),
        }
    }

    /// Sets device timezone (e.g. `"America/New_York"`, `"UTC"`).
    pub async fn set_timezone(&self, tz: &str) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_timezone(tz);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.set_timezone(serial, tz).await?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "set_timezone is not supported by simctl on iOS Simulator".to_owned(),
            )),
        }
    }

    /// Sets simulated GPS coordinates (`lat`, `lon`).
    pub async fn set_location(&self, lat: f64, lon: f64) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_location(lat, lon);
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "set_location requires an iOS Simulator UDID".to_owned(),
                    )
                })?;
                ios.set_location(u, lat, lon).await?;
                Ok(())
            }
            RuntimeBackend::Android { .. } => Err(OxiumError::Unsupported(
                "set_location on Android requires emulator console (`adb emu geo fix`) or mock-location app".to_owned(),
            )),
        }
    }

    pub async fn clear_location(&self) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.clear_location();
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "clear_location requires an iOS Simulator UDID".to_owned(),
                    )
                })?;
                ios.clear_location(u).await?;
                Ok(())
            }
            RuntimeBackend::Android { .. } => Err(OxiumError::Unsupported(
                "clear_location is only supported on iOS Simulator and VirtualLoopback".to_owned(),
            )),
        }
    }

    /// Sends a simulated push notification payload (iOS `simctl push`; in-memory queue on `VirtualLoopback`).
    pub async fn send_push_notification(
        &self,
        payload_json: &str,
        app_id: Option<&str>,
    ) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.push_notification(payload_json);
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "send_push_notification requires an iOS Simulator UDID".to_owned(),
                    )
                })?;
                let bid = app_id.unwrap_or(&self.config.app.ios.bundle_id);
                ios.send_push_notification(u, bid, payload_json).await?;
                Ok(())
            }
            RuntimeBackend::Android { .. } => Err(OxiumError::Unsupported(
                "send_push_notification on Android requires FCM/broadcast receiver integration".to_owned(),
            )),
        }
    }

    pub async fn open_notifications(&self) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(_) => Ok(()),
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.open_notifications(serial).await?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "open_notifications is only supported on Android and VirtualLoopback".to_owned(),
            )),
        }
    }

    pub async fn lock_device(&self) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_locked(true);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.lock_device(serial).await?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "lock_device is only supported on Android and VirtualLoopback".to_owned(),
            )),
        }
    }

    pub async fn unlock_device(&self) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_locked(false);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.unlock_device(serial).await?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "unlock_device is only supported on Android and VirtualLoopback".to_owned(),
            )),
        }
    }

    pub async fn set_battery(&self, level: u8, charging: bool) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_battery(level, charging);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.set_battery(serial, level, charging).await?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "set_battery is only supported on Android and VirtualLoopback".to_owned(),
            )),
        }
    }

    pub async fn set_connectivity(
        &self,
        wifi: Option<bool>,
        cellular: Option<bool>,
        airplane: Option<bool>,
    ) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_connectivity(wifi, cellular, airplane);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.set_connectivity(serial, wifi, cellular, airplane).await?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "set_connectivity is only supported on Android and VirtualLoopback".to_owned(),
            )),
        }
    }

    pub async fn set_biometric_enrolled(&self, enrolled: bool) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_biometric_enrolled(enrolled);
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "set_biometric_enrolled requires an iOS Simulator UDID".to_owned(),
                    )
                })?;
                ios.set_biometric_enrolled(u, enrolled).await?;
                Ok(())
            }
            RuntimeBackend::Android { .. } => Err(OxiumError::Unsupported(
                "set_biometric_enrolled requires emulator fingerprint setup on Android".to_owned(),
            )),
        }
    }

    pub async fn biometric_match(&self, success: bool) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(_) => Ok(()),
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.biometric_match(serial, if success { 1 } else { 0 })
                    .await?;
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "biometric_match requires an iOS Simulator UDID".to_owned(),
                    )
                })?;
                ios.biometric_match(u, success).await?;
                Ok(())
            }
        }
    }

    /// Sets the system clipboard text.
    pub async fn set_clipboard(&self, text: &str) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.set_clipboard(text);
                Ok(())
            }
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "set_clipboard requires an iOS Simulator UDID".to_owned(),
                    )
                })?;
                ios.set_clipboard(u, text).await?;
                Ok(())
            }
            RuntimeBackend::Android { .. } => {
                self.agent.set_clipboard(text).await?;
                Ok(())
            }
        }
    }

    /// Reads the system clipboard text.
    pub async fn get_clipboard(&self) -> Result<String, OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => Ok(ctrl.get_clipboard()),
            RuntimeBackend::Ios { ios, udid, .. } => {
                let u = udid.as_deref().ok_or_else(|| {
                    OxiumError::Unsupported(
                        "get_clipboard requires an iOS Simulator UDID".to_owned(),
                    )
                })?;
                Ok(ios.get_clipboard(u).await?)
            }
            RuntimeBackend::Android { .. } => Ok(self.agent.get_clipboard().await?),
        }
    }

    /// Checks whether a software keyboard window (`WindowLayer::Keyboard`) is currently visible.
    pub async fn is_keyboard_visible(&self) -> Result<bool, OxiumError> {
        if let RuntimeBackend::Virtual(ctrl) = &self.backend
            && ctrl.is_keyboard_visible()
        {
            return Ok(true);
        }
        let arena = self.capture_arena().await?;
        Ok(arena
            .nodes
            .iter()
            .any(|n| WindowLayer::from_u8(n.window_layer) == WindowLayer::Keyboard))
    }

    /// Dismisses the active software keyboard if visible.
    pub async fn hide_keyboard(&self) -> Result<(), OxiumError> {
        if let RuntimeBackend::Virtual(ctrl) = &self.backend {
            ctrl.set_keyboard_visible(false);
            return Ok(());
        }
        let _ = self
            .act(
                Selector::test_id("__keyboard__"),
                AtomicAction::HideKeyboard,
                Some(2_000),
            )
            .await?;
        Ok(())
    }

    /// Resolves `selector` against a live `UiArenaSnapshot` and returns element count, flags, text, label, and bounds.
    pub async fn query_element(&self, selector: &Selector) -> Result<ElementInfo, OxiumError> {
        let arena = self.capture_arena().await?;
        let matches = selector.resolve(&arena);
        if let Some(&idx) = matches.first() {
            let node = &arena.nodes[idx];
            Ok(ElementInfo {
                count: matches.len(),
                visible: node.is_visible(),
                enabled: node.is_enabled(),
                checked: node.is_checked(),
                focused: node.is_focused(),
                text: arena.node_text(idx).map(str::to_owned),
                label: arena.node_label(idx).map(str::to_owned),
                bounds: Some(node.bounds),
            })
        } else {
            Ok(ElementInfo {
                count: 0,
                visible: false,
                enabled: false,
                checked: false,
                focused: false,
                text: None,
                label: None,
                bounds: None,
            })
        }
    }

    /// Discovers available automation contexts (`["NATIVE", ...]` plus any Android WebView CDP sockets).
    pub async fn list_contexts(&self) -> Result<Vec<String>, OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => Ok(ctrl.contexts()),
            RuntimeBackend::Android { adb, serial, .. } => {
                let mut ctx = vec!["NATIVE".to_owned()];
                let wvs = adb.list_webview_sockets(serial).await?;
                ctx.extend(wvs.into_iter().map(|s| format!("WEBVIEW:{s}")));
                Ok(ctx)
            }
            RuntimeBackend::Ios { .. } => Ok(vec!["NATIVE".to_owned()]),
        }
    }

    /// Switches the active automation context (e.g. `"NATIVE"` or `"WEBVIEW:..."`).
    pub async fn switch_context(&self, context: &str) -> Result<(), OxiumError> {
        let available = self.list_contexts().await?;
        if !available.iter().any(|c| c == context) {
            return Err(OxiumError::Unsupported(format!(
                "context '{context}' not found (available: {available:?})"
            )));
        }
        if let RuntimeBackend::Virtual(ctrl) = &self.backend {
            ctrl.set_active_context(context);
        }
        Ok(())
    }

    /// Returns the currently active screenshot bytes and compares them against a baseline PNG path
    /// (writes baseline on first run if missing; fails if byte difference exceeds `max_diff_ratio`).
    pub async fn compare_screenshot_baseline(
        &self,
        baseline_path: &Path,
        max_diff_ratio: f64,
    ) -> Result<f64, OxiumError> {
        let current = self.capture_screenshot().await?;
        if !baseline_path.exists() {
            if let Some(parent) = baseline_path.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)?;
            }
            fs::write(baseline_path, &current)?;
            return Ok(0.0);
        }
        let baseline = fs::read(baseline_path)?;
        if baseline == current {
            return Ok(0.0);
        }
        let max_len = baseline.len().max(current.len()).max(1);
        let common = baseline.len().min(current.len());
        let mut diff_bytes = baseline.len().abs_diff(current.len());
        for i in 0..common {
            if baseline[i] != current[i] {
                diff_bytes += 1;
            }
        }
        let ratio = (diff_bytes as f64) / (max_len as f64);
        if ratio > max_diff_ratio {
            return Err(OxiumError::NetworkExpectationFailed(format!(
                "screenshot diff ratio {ratio:.4} exceeded threshold {max_diff_ratio:.4} for {}",
                baseline_path.display()
            )));
        }
        Ok(ratio)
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

    /// Executes a system-wide `UiAutomation.performGlobalAction` directly on the daemon.
    pub async fn perform_global_action(
        &self,
        action: GlobalActionKind,
    ) -> Result<bool, OxiumError> {
        Ok(self.agent.global_action(action).await?)
    }

    /// Clears the `UiAutomation` accessibility node cache (API 33+).
    pub async fn clear_cache(&self) -> Result<bool, OxiumError> {
        Ok(self.agent.clear_cache().await?)
    }

    /// Queries the currently focused node via `UiAutomation.findFocus(FOCUS_INPUT | FOCUS_ACCESSIBILITY)`.
    pub async fn find_focus(&self, kind: FocusKind) -> Result<FocusInfo, OxiumError> {
        Ok(self.agent.find_focus(kind).await?)
    }

    /// Updates `AccessibilityServiceInfo` flags/event types and event streaming dynamically at runtime.
    pub async fn set_service_config(
        &self,
        config: &ServiceConfigRequest,
    ) -> Result<serde_json::Value, OxiumError> {
        Ok(self.agent.set_service_config(config).await?)
    }

    /// Waits for Android accessibility event stream idleness (`UiAutomation.waitForIdle`).
    pub async fn wait_for_idle(
        &self,
        idle_timeout_ms: u64,
        timeout_ms: u64,
    ) -> Result<bool, OxiumError> {
        Ok(self.agent.wait_for_idle(idle_timeout_ms, timeout_ms).await?)
    }

    /// Sets or unfreezes screen rotation via `UiAutomation.setRotation`.
    pub async fn set_rotation(&self, rotation: RotationCommand) -> Result<bool, OxiumError> {
        Ok(self.agent.set_rotation(rotation).await?)
    }

    /// Reads or clears window animation/content frame stats (`UiAutomation` frame stats APIs).
    pub async fn frame_stats(
        &self,
        req: &FrameStatsRequest,
    ) -> Result<FrameStatsResponse, OxiumError> {
        Ok(self.agent.frame_stats(req).await?)
    }

    /// Executes an optional action and waits for a matching `AccessibilityEvent` (`UiAutomation.executeAndWaitForEvent`).
    pub async fn execute_and_wait_for_event(
        &self,
        action: Option<(Selector, AtomicAction, Option<u64>)>,
        filter: AccessibilityEventFilter,
        timeout_ms: u64,
    ) -> Result<AccessibilityEventRecord, OxiumError> {
        let display_id = *self.active_display.lock();
        let action_req = action.map(|(selector, act, tmo)| ActionRequest {
            selector,
            action: act,
            timeout_ms: tmo.unwrap_or(timeout_ms),
            quiescence_frames: self.config.project.quiescence_frames,
            quiescence_mode: self.config.project.quiescence_mode,
            visual_settle_cap_ms: self.config.project.visual_settle_cap_ms,
            wait_for_animations: false,
            display_id,
        });
        let req = WaitForEventRequest {
            action: action_req,
            filter,
            timeout_ms,
        };
        Ok(self.agent.execute_and_wait_for_event(&req).await?)
    }

    /// Drains any unsolicited `AccessibilityEvent` records received while `stream_events` is enabled.
    pub fn take_accessibility_events(&self) -> Vec<AccessibilityEventRecord> {
        self.agent.take_accessibility_events()
    }

    /// Lists windows across all connected displays (`UiAutomation.getWindowsOnAllDisplays`).
    pub async fn list_displays(&self) -> Result<Vec<DisplayInfo>, OxiumError> {
        Ok(self.agent.list_displays().await?)
    }

    /// Grants a runtime Android permission for a specific user/work profile (`pm grant --user <uid>`).
    pub async fn grant_permission_as_user(
        &self,
        permission: &str,
        user_id: u32,
        app_id: Option<&str>,
    ) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.grant_permission(permission);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                let normalized = normalize_permission_for_android(permission);
                adb.grant_permission_as_user(serial, pkg, normalized, user_id)
                    .await?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "grant_permission_as_user is only supported on Android and VirtualLoopback"
                    .to_owned(),
            )),
        }
    }

    /// Revokes a runtime Android permission for a specific user/work profile (`pm revoke --user <uid>`).
    pub async fn revoke_permission_as_user(
        &self,
        permission: &str,
        user_id: u32,
        app_id: Option<&str>,
    ) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Virtual(ctrl) => {
                ctrl.revoke_permission(permission);
                Ok(())
            }
            RuntimeBackend::Android { adb, serial, .. } => {
                let pkg = app_id.unwrap_or(&self.config.app.android.package);
                let normalized = normalize_permission_for_android(permission);
                adb.revoke_permission_as_user(serial, pkg, normalized, user_id)
                    .await?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "revoke_permission_as_user is only supported on Android and VirtualLoopback"
                    .to_owned(),
            )),
        }
    }

    /// Sets the active target display ID for subsequent UI captures and atomic actions
    /// (for Android Automotive OS multi-display / cluster / passenger screens).
    /// Pass `None` to reset to the default display.
    pub fn set_active_display(&self, display_id: Option<i32>) {
        *self.active_display.lock() = display_id.filter(|id| *id >= 0);
    }

    /// Returns the currently targeted display ID, or `None` for the default display.
    pub fn active_display(&self) -> Option<i32> {
        *self.active_display.lock()
    }

    /// Emulates an Android Automotive OS (AAOS) driving state (`parked`, `idling`, `drive`, `moving`, `reverse`)
    /// via `cmd car_service`. No-op on `VirtualLoopback`; returns `OxiumError::Unsupported` on non-Android backends.
    pub async fn emulate_driving_state(&self, state: &str) -> Result<(), OxiumError> {
        match &self.backend {
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.car_emulate_driving_state(serial, state).await?;
                Ok(())
            }
            RuntimeBackend::Virtual(_) => {
                oxium_adb::validate_car_driving_state(state)?;
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "emulate_driving_state is only supported on Android Automotive OS targets"
                    .to_owned(),
            )),
        }
    }

    /// Injects rotary controller clicks via `cmd car_service inject-rotary` on Android Automotive OS.
    /// Automatically targets the session's active display when `set_active_display` has been called.
    pub async fn inject_car_rotary(&self, clockwise: bool, steps: u32) -> Result<(), OxiumError> {
        let display_id = *self.active_display.lock();
        match &self.backend {
            RuntimeBackend::Android { adb, serial, .. } => {
                adb.car_inject_rotary(serial, clockwise, steps, display_id)
                    .await?;
                Ok(())
            }
            RuntimeBackend::Virtual(_) => {
                if steps == 0 || steps > 50 {
                    return Err(OxiumError::Adb(oxium_adb::AdbError::Protocol(format!(
                        "invalid rotary step count {steps}; expected 1..=50"
                    ))));
                }
                Ok(())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "inject_car_rotary is only supported on Android Automotive OS targets".to_owned(),
            )),
        }
    }

    /// Queries distraction-optimized activity names for `package` on Android Automotive OS.
    pub async fn get_distraction_optimized_activities(
        &self,
        package: Option<&str>,
    ) -> Result<Vec<String>, OxiumError> {
        let pkg = package.unwrap_or(&self.config.app.android.package);
        if pkg.trim().is_empty() {
            return Err(OxiumError::Unsupported(
                "get_distraction_optimized_activities requires a package name or [app.android].package".to_owned(),
            ));
        }
        match &self.backend {
            RuntimeBackend::Android { adb, serial, .. } => Ok(adb
                .car_get_distraction_optimized_activities(serial, pkg)
                .await?),
            RuntimeBackend::Virtual(_) => {
                oxium_adb::validate_android_package_name(pkg)?;
                Ok(Vec::new())
            }
            RuntimeBackend::Ios { .. } => Err(OxiumError::Unsupported(
                "get_distraction_optimized_activities is only supported on Android Automotive OS targets".to_owned(),
            )),
        }
    }

    pub async fn capture_arena(&self) -> Result<UiArenaSnapshot, OxiumError> {
        let display_id = *self.active_display.lock();
        if let Some(display_id) = display_id {
            Ok(self.agent.capture_arena_for_display(display_id).await?)
        } else {
            Ok(self.agent.capture_arena().await?)
        }
    }

    /// Captures the UI arena for a specific display ID (`UiAutomation.getWindowsOnAllDisplays`, Android API 30+).
    pub async fn capture_arena_for_display(
        &self,
        display_id: i32,
    ) -> Result<UiArenaSnapshot, OxiumError> {
        Ok(self.agent.capture_arena_for_display(display_id).await?)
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
        self.wait_network_quiescence(budget.min(self.config.network.idle_pre_action_ms))
            .await;

        let started_mono_ms = self.proxy.mono_ms();
        let display_id = *self.active_display.lock();
        let req = ActionRequest {
            selector: selector.clone(),
            action: action.clone(),
            timeout_ms: budget,
            quiescence_frames: self.config.project.quiescence_frames,
            quiescence_mode: self.config.project.quiescence_mode,
            visual_settle_cap_ms: self.config.project.visual_settle_cap_ms,
            wait_for_animations: false,
            display_id,
        };
        let resp = self.agent.execute_action(&req).await?;
        self.wait_network_quiescence(self.config.network.idle_post_action_ms)
            .await;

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
            let raw_reason = resp
                .diagnostic
                .unwrap_or_else(|| "element did not settle before deadline".into());
            return Err(OxiumError::ActionFailed {
                reason: enrich_action_failure_diagnostic(&selector, raw_reason),
                selector,
                action,
            });
        }

        Ok(resp)
    }

    pub async fn wait_network_quiescence(&self, max_wait_ms: u64) {
        if max_wait_ms == 0 {
            return;
        }
        let started = Instant::now();
        let limit = Duration::from_millis(max_wait_ms);
        while self.store().in_flight_count() > 0 && started.elapsed() < limit {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        if self.store().in_flight_count() > 0 {
            let pending = self.store().in_flight_urls();
            tracing::warn!(
                max_wait_ms,
                in_flight = pending.len(),
                pending = ?pending,
                "network quiescence cap reached with requests still in flight"
            );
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
                        } else if count == exact
                            && self.store().in_flight_count_for_stub(stub_id) == 0
                        {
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
                        } else if count == exact
                            && self.store().in_flight_count_for_endpoint(method, url_path) == 0
                        {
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
        self.store().clear_conditions();
        let _ = self.agent.take_recorded_touches();
    }
}

/// Maps cross-platform permission aliases (`"camera"`, `"location"`, `"notifications"`, etc.)
/// to Android runtime permission names while passing explicit `android.permission.*` names through unchanged.
pub fn normalize_permission_for_android(permission: &str) -> &str {
    match permission.trim().to_ascii_lowercase().as_str() {
        "camera" => "android.permission.CAMERA",
        "photos" | "media" | "media_images" => "android.permission.READ_MEDIA_IMAGES",
        "media_video" => "android.permission.READ_MEDIA_VIDEO",
        "storage" => "android.permission.READ_EXTERNAL_STORAGE",
        "location" | "location_always" | "location_when_in_use" => {
            "android.permission.ACCESS_FINE_LOCATION"
        }
        "microphone" | "audio" => "android.permission.RECORD_AUDIO",
        "contacts" => "android.permission.READ_CONTACTS",
        "calendar" => "android.permission.READ_CALENDAR",
        "notifications" => "android.permission.POST_NOTIFICATIONS",
        "bluetooth" => "android.permission.BLUETOOTH_CONNECT",
        _ => permission,
    }
}

/// Maps cross-platform aliases or `android.permission.*` names to `xcrun simctl privacy` service names.
pub fn normalize_permission_for_ios(permission: &str) -> &str {
    match permission.trim().to_ascii_lowercase().as_str() {
        "camera" | "android.permission.camera" => "camera",
        "photos"
        | "media"
        | "media_images"
        | "media_video"
        | "android.permission.read_media_images"
        | "android.permission.read_media_video"
        | "android.permission.read_external_storage" => "photos",
        "location" | "android.permission.access_fine_location" => "location",
        "location_always" | "android.permission.access_background_location" => "location-always",
        "microphone" | "audio" | "android.permission.record_audio" => "microphone",
        "contacts" | "android.permission.read_contacts" => "contacts",
        "calendar" | "android.permission.read_calendar" => "calendar",
        "reminders" => "reminders",
        "motion" => "motion",
        "notifications" | "android.permission.post_notifications" => "all",
        _ => permission,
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

fn resolve_android_socket_name(serial: &str, abstract_socket: String) -> String {
    if abstract_socket == "oxium_agent" {
        android_abstract_socket_for_serial(serial)
    } else {
        abstract_socket
    }
}

async fn connect_or_spawn_android_agent(
    adb: &AdbClient,
    target_serial: &str,
    socket_name: &str,
    dex_bytes: Option<&[u8]>,
    dex_current: bool,
    session_epoch: Instant,
    boot_budget: Duration,
) -> Result<(AgentConnection, DeviceHandshake), OxiumError> {
    // Fast warm path: if current DEX is already on device, probe existing daemon socket + handshake first.
    if dex_current
        && let Ok(stream) = adb
            .connect_agent_abstract_socket(target_serial, socket_name)
            .await
    {
        let candidate = AgentConnection::new_with_host_epoch(stream, Some(session_epoch));
        if let Ok(hs) = candidate.handshake().await {
            return Ok((candidate, hs));
        }
    }

    if let Some(dex) = dex_bytes {
        // Always replace any stale or differently-named `dev.oxium.agent.Main`
        // before spawning so Android's single-session UiAutomation lock never
        // causes the new daemon to exit before binding `socket_name`.
        adb.spawn_agent_daemon(target_serial, dex, socket_name, true)
            .await?;
    }

    let boot_started = Instant::now();
    loop {
        match adb
            .connect_agent_abstract_socket(target_serial, socket_name)
            .await
        {
            Ok(stream) => {
                let candidate = AgentConnection::new_with_host_epoch(stream, Some(session_epoch));
                match candidate.handshake().await {
                    Ok(hs) => return Ok((candidate, hs)),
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
            Err(AdbError::Fail(msg)) if msg.eq_ignore_ascii_case("closed") => {
                let timeout_ms = boot_budget.as_millis() as u64;
                if let Some(log_tail) = adb.agent_logcat_tail(target_serial, 8).await {
                    return Err(OxiumError::Adb(AdbError::Fail(format!(
                        "android agent socket '{socket_name}' did not become ready within {timeout_ms}ms (last adb error: {msg})\nrecent device logs:\n{log_tail}"
                    ))));
                }
                return Err(OxiumError::Adb(AdbError::AgentBootstrapTimeout {
                    socket: socket_name.to_owned(),
                    timeout_ms,
                }));
            }
            Err(e) => return Err(OxiumError::Adb(e)),
        }
    }
}

fn selector_targets_test_id(selector: &Selector) -> bool {
    match selector {
        Selector::TestId(_) => true,
        Selector::All(items) => items.iter().any(selector_targets_test_id),
        Selector::Within { ancestor, target } => {
            selector_targets_test_id(ancestor) || selector_targets_test_id(target)
        }
        _ => false,
    }
}

fn enrich_action_failure_diagnostic(selector: &Selector, raw: String) -> String {
    let mut out = if raw.contains("selector matched 1 nodes") {
        raw.replace(
            "selector matched 1 nodes",
            "selector matched 1 node, timed out waiting for quiescence/actionable state",
        )
    } else if raw.contains("selector matched 0 nodes") {
        raw.replace("selector matched 0 nodes", "selector matched 0 nodes (not found)")
    } else {
        raw
    };

    if selector_targets_test_id(selector)
        && out.contains("matched 0 nodes")
        && out.contains("visible app ids/labels: [")
        && !out.contains("visible app ids/labels: []")
    {
        out.push_str(
            " — hint: for Jetpack Compose Dialog/ModalBottomSheet windows, add semantics { testTagsAsResourceId = true } on the dialog/sheet content",
        );
    }
    out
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
    fn enrich_action_failure_diagnostic_clarifies_matches_and_compose_hint() {
        let matched_one = enrich_action_failure_diagnostic(
            &Selector::test_id("pack_size_8"),
            "selector matched 1 nodes after 6461ms (visible app ids/labels: [pack_size_8])".into(),
        );
        assert!(matched_one.contains("matched 1 node, timed out waiting for quiescence/actionable state"));
        assert!(!matched_one.contains("testTagsAsResourceId"));

        let missing_test_id = enrich_action_failure_diagnostic(
            &Selector::test_id("sheet_confirm"),
            "selector matched 0 nodes after 5000ms (visible app ids/labels: [Confirm, Cancel])".into(),
        );
        assert!(missing_test_id.contains("matched 0 nodes (not found)"));
        assert!(missing_test_id.contains("testTagsAsResourceId = true"));

        let missing_text = enrich_action_failure_diagnostic(
            &Selector::text("Confirm"),
            "selector matched 0 nodes after 5000ms (visible app ids/labels: [Cancel])".into(),
        );
        assert!(!missing_text.contains("testTagsAsResourceId"));
    }

    #[test]
    fn explicit_android_serial_uses_isolated_socket_name() {
        assert_eq!(
            resolve_android_socket_name("emulator-5554", "oxium_agent".to_owned()),
            "oxium_agent_emulator_5554"
        );
        assert_eq!(
            resolve_android_socket_name("emulator-5554", "custom_sock".to_owned()),
            "custom_sock"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn android_warm_fallback_replaces_stale_daemon_and_maps_closed_to_timeout() {
        use std::sync::atomic::AtomicUsize;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let saw_pkill = Arc::new(AtomicBool::new(false));
        let saw_spawn = Arc::new(AtomicBool::new(false));
        let connect_attempts = Arc::new(AtomicUsize::new(0));
        let sp = Arc::clone(&saw_pkill);
        let ss = Arc::clone(&saw_spawn);
        let ca = Arc::clone(&connect_attempts);

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                let sp = Arc::clone(&sp);
                let ss = Arc::clone(&ss);
                let ca = Arc::clone(&ca);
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
                    if sub.starts_with("localabstract:") {
                        assert_eq!(sub, "localabstract:oxium_agent_emulator_5554");
                        ca.fetch_add(1, Ordering::AcqRel);
                        s.write_all(b"FAIL0006closed").await.unwrap();
                    } else if sub == "sync:" {
                        s.write_all(b"OKAY").await.unwrap();
                        let mut tag = [0u8; 4];
                        s.read_exact(&mut tag).await.unwrap();
                        let mut len_b = [0u8; 4];
                        s.read_exact(&mut len_b).await.unwrap();
                        let plen = u32::from_le_bytes(len_b) as usize;
                        let mut pbuf = vec![0u8; plen];
                        s.read_exact(&mut pbuf).await.unwrap();
                        if &tag == b"STAT" {
                            let mut st = [0u8; 16];
                            st[0..4].copy_from_slice(b"STAT");
                            st[4..8].copy_from_slice(&0o100644u32.to_le_bytes());
                            st[8..12].copy_from_slice(&(4u32).to_le_bytes());
                            s.write_all(&st).await.unwrap();
                        }
                    } else if sub.starts_with("shell:") {
                        s.write_all(b"OKAY").await.unwrap();
                        if sub.contains("pkill -f '^app_process") {
                            sp.store(true, Ordering::Release);
                        } else if sub.contains("app_process / dev.oxium.agent.Main --socket oxium_agent_emulator_5554") {
                            ss.store(true, Ordering::Release);
                        }
                    }
                });
            }
        });

        let adb = AdbClient::new(addr);
        let err = match connect_or_spawn_android_agent(
            &adb,
            "emulator-5554",
            "oxium_agent_emulator_5554",
            Some(b"dex!"),
            true,
            Instant::now(),
            Duration::from_millis(120),
        )
        .await
        {
            Ok(_) => panic!("expected AgentBootstrapTimeout when socket stays closed"),
            Err(e) => e,
        };

        assert!(
            matches!(
                err,
                OxiumError::Adb(AdbError::AgentBootstrapTimeout { ref socket, .. })
                if socket == "oxium_agent_emulator_5554"
            ),
            "expected AgentBootstrapTimeout instead of raw closed error, got: {err}"
        );
        assert!(
            saw_pkill.load(Ordering::Acquire),
            "fallback spawn must replace stale dev.oxium.agent.Main even when dex_current=true"
        );
        assert!(saw_spawn.load(Ordering::Acquire));
        assert!(connect_attempts.load(Ordering::Acquire) >= 2);

        server.abort();
    }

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

    #[tokio::test]
    async fn phase1_permissions_orientation_files_and_lifecycle_roundtrip() {
        let mut cfg = OxiumConfig::default();
        cfg.app.android.permissions = vec!["android.permission.CAMERA".to_owned()];

        let session = OxiumSession::connect(cfg, TargetDevice::VirtualLoopback)
            .await
            .unwrap();
        let ctrl = session.virtual_controller().unwrap().clone();

        // Configured permission auto-applies on launch and after clear_app_state
        session.launch_app(None).await.unwrap();
        assert!(ctrl.has_permission("android.permission.CAMERA"));

        session
            .grant_permission("android.permission.POST_NOTIFICATIONS", None)
            .await
            .unwrap();
        assert!(ctrl.has_permission("android.permission.POST_NOTIFICATIONS"));

        session
            .revoke_permission("android.permission.POST_NOTIFICATIONS", None)
            .await
            .unwrap();
        assert!(!ctrl.has_permission("android.permission.POST_NOTIFICATIONS"));

        session.clear_app_state(None).await.unwrap();
        assert!(ctrl.has_permission("android.permission.CAMERA"));

        session.reset_permissions(None, None).await.unwrap();
        assert!(!ctrl.has_permission("android.permission.CAMERA"));

        // Orientation
        assert_eq!(session.get_orientation().await.unwrap(), DeviceOrientation::Portrait);
        session
            .set_orientation(DeviceOrientation::LandscapeLeft)
            .await
            .unwrap();
        assert_eq!(
            session.get_orientation().await.unwrap(),
            DeviceOrientation::LandscapeLeft
        );

        // File push/pull & media seeding
        let tmp_dir = std::env::temp_dir().join(format!(
            "oxium-phase1-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let src = tmp_dir.join("upload.txt");
        let dst = tmp_dir.join("downloaded.txt");
        std::fs::write(&src, b"hello oxium").unwrap();
        session
            .push_file(&src, "/sdcard/Download/upload.txt", None)
            .await
            .unwrap();
        session
            .pull_file("/sdcard/Download/upload.txt", &dst, None)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"hello oxium");
        let media_path = session.add_media(&src, None).await.unwrap();
        assert!(media_path.ends_with("upload.txt"));
        assert_eq!(ctrl.media_files(), vec![media_path]);
        let _ = std::fs::remove_dir_all(&tmp_dir);

        // Lifecycle
        assert!(session.is_app_installed(None).await.unwrap());
        assert_eq!(
            session.get_app_state(None).await.unwrap(),
            AppState::RunningInForeground
        );
        session.send_to_background(None, None).await.unwrap();
        assert_eq!(
            session.get_app_state(None).await.unwrap(),
            AppState::RunningInBackground
        );
        session.activate_app(None).await.unwrap();
        assert_eq!(
            session.get_app_state(None).await.unwrap(),
            AppState::RunningInForeground
        );
        session.uninstall_app(None).await.unwrap();
        assert!(!session.is_app_installed(None).await.unwrap());
        assert_eq!(
            session.get_app_state(None).await.unwrap(),
            AppState::NotInstalled
        );
    }

    #[tokio::test]
    async fn phases_2_3_4_env_controls_queries_network_and_contexts_roundtrip() {
        let session = OxiumSession::connect(OxiumConfig::default(), TargetDevice::VirtualLoopback)
            .await
            .unwrap();
        let ctrl = session.virtual_controller().unwrap().clone();

        // Phase 2: Network conditions
        session.set_network_conditions(NetworkConditions {
            offline: true,
            latency_ms: 50,
            download_kbps: Some(500),
            upload_kbps: Some(250),
            packet_loss_percent: 10,
        });
        assert!(session.network_conditions().offline);
        assert_eq!(session.network_conditions().latency_ms, 50);
        session.clear_network_conditions();
        assert!(!session.network_conditions().offline);

        // Phase 2: OS Environment
        session.set_appearance(true).await.unwrap();
        assert!(ctrl.is_dark_mode());
        session.set_font_scale(1.5).await.unwrap();
        assert!((ctrl.font_scale() - 1.5).abs() < 0.01);
        session.set_locale("fr-FR").await.unwrap();
        assert_eq!(ctrl.locale(), "fr-FR");
        session.set_timezone("Europe/Paris").await.unwrap();
        assert_eq!(ctrl.timezone(), "Europe/Paris");
        session.set_location(48.8566, 2.3522).await.unwrap();
        assert_eq!(ctrl.location(), Some((48.8566, 2.3522)));
        session.clear_location().await.unwrap();
        assert_eq!(ctrl.location(), None);
        session
            .send_push_notification(r#"{"aps":{"alert":"Hi"}}"#, None)
            .await
            .unwrap();
        assert_eq!(ctrl.notifications().len(), 1);
        session.lock_device().await.unwrap();
        assert!(ctrl.is_locked());
        session.unlock_device().await.unwrap();
        assert!(!ctrl.is_locked());
        session.set_battery(42, false).await.unwrap();
        assert_eq!(ctrl.battery(), (42, false));
        session
            .set_connectivity(Some(false), Some(true), Some(false))
            .await
            .unwrap();
        assert_eq!(ctrl.connectivity(), (false, true, false));
        session.set_biometric_enrolled(true).await.unwrap();
        assert!(ctrl.is_biometric_enrolled());
        session.biometric_match(true).await.unwrap();

        // Phase 3: Clipboard, keyboard, element queries, screenshot baseline
        session.set_clipboard("OTP-9942").await.unwrap();
        assert_eq!(session.get_clipboard().await.unwrap(), "OTP-9942");

        ctrl.set_keyboard_visible(true);
        assert!(session.is_keyboard_visible().await.unwrap());
        session.hide_keyboard().await.unwrap();
        assert!(!session.is_keyboard_visible().await.unwrap());

        let info = session
            .query_element(&Selector::test_id("login_submit_btn"))
            .await
            .unwrap();
        assert_eq!(info.count, 1);
        assert!(info.visible);
        assert!(info.enabled);
        assert!(info.bounds.is_some());

        let tmp_dir = std::env::temp_dir().join(format!(
            "oxium-p234-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let baseline = tmp_dir.join("login.png");
        let diff0 = session
            .compare_screenshot_baseline(&baseline, 0.01)
            .await
            .unwrap();
        assert_eq!(diff0, 0.0);
        let diff1 = session
            .compare_screenshot_baseline(&baseline, 0.01)
            .await
            .unwrap();
        assert_eq!(diff1, 0.0);
        let _ = std::fs::remove_dir_all(&tmp_dir);

        // Phase 4: Context discovery & switching
        ctrl.set_webview_contexts(vec!["WEBVIEW:webview_devtools_remote_1234".to_owned()]);
        let ctxs = session.list_contexts().await.unwrap();
        assert_eq!(
            ctxs,
            vec![
                "NATIVE".to_owned(),
                "WEBVIEW:webview_devtools_remote_1234".to_owned()
            ]
        );
        session
            .switch_context("WEBVIEW:webview_devtools_remote_1234")
            .await
            .unwrap();
        assert_eq!(ctrl.active_context(), "WEBVIEW:webview_devtools_remote_1234");
        assert!(session.switch_context("WEBVIEW:missing").await.is_err());

        // Cross-platform permission alias normalization & automatic condition reset
        assert_eq!(
            normalize_permission_for_android("camera"),
            "android.permission.CAMERA"
        );
        assert_eq!(
            normalize_permission_for_android("android.permission.CUSTOM"),
            "android.permission.CUSTOM"
        );
        assert_eq!(
            normalize_permission_for_ios("android.permission.CAMERA"),
            "camera"
        );
        assert_eq!(
            normalize_permission_for_ios("location_always"),
            "location-always"
        );

        session.set_network_conditions(NetworkConditions {
            offline: true,
            ..Default::default()
        });
        assert!(session.network_conditions().offline);
        session.reset_test_scope();
        assert!(!session.network_conditions().offline);
    }

    #[tokio::test]
    async fn uiautomation_parity_rpcs_roundtrip() {
        let cfg = OxiumConfig::default();
        let session = OxiumSession::connect(cfg, TargetDevice::VirtualLoopback)
            .await
            .unwrap();

        assert!(session.perform_global_action(GlobalActionKind::QuickSettings).await.unwrap());
        assert!(session.clear_cache().await.unwrap());
        let focus = session.find_focus(FocusKind::Input).await.unwrap();
        assert!(!focus.found);
        let svc = session
            .set_service_config(&ServiceConfigRequest {
                include_not_important_views: Some(true),
                stream_events: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(svc.get("ok").and_then(|v| v.as_bool()), Some(true));
        assert!(session.wait_for_idle(50, 500).await.unwrap());
        assert!(session.set_rotation(RotationCommand::Unfreeze).await.unwrap());

        let stats = session
            .frame_stats(&FrameStatsRequest {
                op: "get_animation".to_owned(),
                window_id: None,
            })
            .await
            .unwrap();
        assert!(stats.ok);
        assert_eq!(stats.refresh_period_ns, 16_666_666);

        let ev = session
            .execute_and_wait_for_event(
                Some((
                    Selector::test_id("__system_back__"),
                    AtomicAction::GlobalAction {
                        action: GlobalActionKind::Back,
                    },
                    Some(1_000),
                )),
                AccessibilityEventFilter::default(),
                1_000,
            )
            .await
            .unwrap();
        assert_eq!(ev.event_type_name, "TYPE_WINDOW_STATE_CHANGED");

        let displays = session.list_displays().await.unwrap();
        assert_eq!(displays.len(), 1);
        assert_eq!(displays[0].display_id, 0);
        assert!(!displays[0].windows.is_empty());

        session
            .grant_permission_as_user("camera", 10, Some("com.example.shop"))
            .await
            .unwrap();
        session
            .revoke_permission_as_user("camera", 10, Some("com.example.shop"))
            .await
            .unwrap();
        assert!(session.take_accessibility_events().is_empty());
    }
}
