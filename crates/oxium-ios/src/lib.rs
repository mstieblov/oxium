use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::process::{Child, Command};

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Minimum supported iOS major version (iOS 16+).
pub const IOS_MIN_SUPPORTED_MAJOR: u32 = 16;

#[derive(Error, Debug)]
pub enum IosError {
    #[error("xcrun / Xcode tools are not available on this host (iOS requires macOS)")]
    XcrunUnavailable,
    #[error("simctl command failed: {0}")]
    SimctlFailed(String),
    #[error("devicectl command failed: {0}")]
    DevicectlFailed(String),
    #[error("simulator '{0}' not found")]
    SimulatorNotFound(String),
    #[error("physical iOS device '{0}' not found")]
    PhysicalDeviceNotFound(String),
    #[error("iOS version '{version}' is below Oxium's minimum supported iOS {min_major}+")]
    UnsupportedIosVersion { version: String, min_major: u32 },
    #[error("xctest daemon at {addr} did not become ready within {timeout_ms}ms")]
    DaemonBootstrapTimeout { addr: SocketAddr, timeout_ms: u64 },
    #[error("xcodebuild xctest runner exited early ({status}): {stderr}")]
    XcodebuildFailed { status: String, stderr: String },
    #[error("failed to parse xcrun json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported iOS operation: {0}")]
    Unsupported(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IosPhysicalDevice {
    pub udid: String,
    pub identifier: String,
    pub name: String,
    pub os_version: String,
    pub transport_type: String,
    pub tunnel_state: String,
    pub is_paired: bool,
}

/// Active `iproxy` USB port-forwarding child process for reaching `OxiumIOSDaemon` on a physical iOS device.
pub struct IosUsbTunnel {
    child: Child,
    local_port: u16,
    device_port: u16,
}

impl IosUsbTunnel {
    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub fn device_port(&self) -> u16 {
        self.device_port
    }

    pub async fn stop(mut self) -> Result<(), IosError> {
        let _ = self.child.kill().await;
        let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IosSimulator {
    pub udid: String,
    pub name: String,
    pub state: String,
    pub runtime: String,
    pub is_available: bool,
}

#[derive(Deserialize)]
struct SimctlListOutput {
    devices: HashMap<String, Vec<RawSimDevice>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSimDevice {
    udid: String,
    name: String,
    state: String,
    #[serde(default)]
    is_available: bool,
}

/// Active `xcrun simctl io <udid> recordVideo` child process handle.
pub struct SimctlVideoRecorder {
    child: Child,
    output_path: PathBuf,
}

impl SimctlVideoRecorder {
    pub fn output_path(&self) -> &Path {
        &self.output_path
    }

    /// Sends `SIGINT` so CoreSimulator writes the MP4 `moov` trailer cleanly before exiting.
    pub async fn stop(mut self) -> Result<PathBuf, IosError> {
        if let Some(pid) = self.child.id() {
            let _ = Command::new("kill")
                .args(["-INT", &pid.to_string()])
                .status()
                .await;
        }
        let _ = tokio::time::timeout(Duration::from_secs(3), self.child.wait()).await;
        Ok(self.output_path)
    }
}

/// Manages iOS Simulators (`simctl`), zero-prompt MITM Root CA keychain provisioning,
/// app lifecycle (`install`, `launch` with MITM proxy env, `terminate`, `clear_state`, `open_deep_link`),
/// `xcodebuild test-without-building` runner bootstrap, and XCTest socket transport.
#[derive(Clone, Debug, Default)]
pub struct IosDeviceManager;

impl IosDeviceManager {
    pub fn is_host_supported() -> bool {
        cfg!(target_os = "macos")
    }

    async fn run_simctl(&self, args: &[&str]) -> Result<Vec<u8>, IosError> {
        let output = Command::new("xcrun")
            .arg("simctl")
            .args(args)
            .output()
            .await
            .map_err(|_| IosError::XcrunUnavailable)?;

        if !output.status.success() {
            return Err(IosError::SimctlFailed(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        Ok(output.stdout)
    }

    pub async fn list_simulators(&self) -> Result<Vec<IosSimulator>, IosError> {
        let stdout = self
            .run_simctl(&["list", "devices", "available", "--json"])
            .await?;
        parse_simctl_devices_json(&stdout)
    }

    /// Resolves a Simulator UDID by exact UDID, booted preference, or device name (e.g. `"iPhone 16"`).
    pub async fn resolve_simulator(&self, name_or_udid: Option<&str>) -> Result<IosSimulator, IosError> {
        let sims = self.list_simulators().await?;
        select_matching_simulator(&sims, name_or_udid)
    }

    /// Boots a Shutdown iOS Simulator and waits for CoreSimulator `bootstatus` readiness.
    pub async fn boot_simulator(&self, udid: &str) -> Result<(), IosError> {
        let output = Command::new("xcrun")
            .args(["simctl", "boot", udid])
            .output()
            .await
            .map_err(|_| IosError::XcrunUnavailable)?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            if !stderr.to_ascii_lowercase().contains("booted") {
                return Err(IosError::SimctlFailed(stderr));
            }
        }
        let _ = self.run_simctl(&["bootstatus", udid, "-b"]).await?;
        Ok(())
    }

    /// Silently installs Oxium's MITM Root CA into the target iOS Simulator keychain (zero user prompts in CI).
    pub async fn install_mitm_root_ca(
        &self,
        udid: &str,
        ca_pem_path: &Path,
    ) -> Result<(), IosError> {
        let pem_str = ca_pem_path.to_string_lossy();
        let _ = self
            .run_simctl(&["keychain", udid, "add-root-cert", &pem_str])
            .await?;
        Ok(())
    }

    /// Installs an `.app` bundle onto the target iOS Simulator.
    pub async fn install_app(&self, udid: &str, app_bundle_path: &Path) -> Result<(), IosError> {
        let app_str = app_bundle_path.to_string_lossy();
        let _ = self.run_simctl(&["install", udid, &app_str]).await?;
        Ok(())
    }

    /// Launches `bundle_id` on the iOS Simulator, injecting `SIMCTL_CHILD_HTTP_PROXY` / `HTTPS_PROXY`
    /// so `URLSession` / `CFNetwork` traffic routes directly into Oxium's MITM proxy!
    pub async fn launch_app(
        &self,
        udid: &str,
        bundle_id: &str,
        mitm_proxy_url: Option<&str>,
    ) -> Result<(), IosError> {
        let mut cmd = Command::new("xcrun");
        cmd.args(["simctl", "launch", udid, bundle_id]);
        if let Some(proxy) = mitm_proxy_url {
            cmd.env("SIMCTL_CHILD_HTTP_PROXY", proxy);
            cmd.env("SIMCTL_CHILD_HTTPS_PROXY", proxy);
            cmd.env("SIMCTL_CHILD_OXIUM_PROXY_URL", proxy);
        }
        let output = cmd.output().await.map_err(|_| IosError::XcrunUnavailable)?;
        if !output.status.success() {
            return Err(IosError::SimctlFailed(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        Ok(())
    }

    /// Terminates a running app on the iOS Simulator (`simctl terminate`).
    pub async fn terminate_app(&self, udid: &str, bundle_id: &str) -> Result<(), IosError> {
        let _ = Command::new("xcrun")
            .args(["simctl", "terminate", udid, bundle_id])
            .output()
            .await
            .map_err(|_| IosError::XcrunUnavailable)?;
        Ok(())
    }

    /// Resets app privacy permissions and clears app container state (`terminate` + `privacy reset all`).
    pub async fn clear_app_state(
        &self,
        udid: &str,
        bundle_id: &str,
        reinstall_app_path: Option<&Path>,
    ) -> Result<(), IosError> {
        let _ = self.terminate_app(udid, bundle_id).await;
        let _ = Command::new("xcrun")
            .args(["simctl", "privacy", udid, "reset", "all", bundle_id])
            .output()
            .await;
        if let Some(app_path) = reinstall_app_path
            && app_path.exists()
        {
            let _ = Command::new("xcrun")
                .args(["simctl", "uninstall", udid, bundle_id])
                .output()
                .await;
            self.install_app(udid, app_path).await?;
        }
        Ok(())
    }

    /// Opens a custom URI scheme (`myapp://...`), Universal Link (`https://...`), or Expo Go route (`exp://127.0.0.1:8081/--/...`).
    pub async fn open_deep_link(&self, udid: &str, url: &str) -> Result<(), IosError> {
        let _ = self.run_simctl(&["openurl", udid, url]).await?;
        Ok(())
    }

    /// Grants a privacy permission on the iOS Simulator (`simctl privacy <udid> grant <service> <bundle_id>`).
    pub async fn grant_permission(
        &self,
        udid: &str,
        bundle_id: &str,
        service: &str,
    ) -> Result<(), IosError> {
        let _ = self
            .run_simctl(&["privacy", udid, "grant", service, bundle_id])
            .await?;
        Ok(())
    }

    /// Revokes a privacy permission on the iOS Simulator (`simctl privacy <udid> revoke <service> <bundle_id>`).
    pub async fn revoke_permission(
        &self,
        udid: &str,
        bundle_id: &str,
        service: &str,
    ) -> Result<(), IosError> {
        let _ = self
            .run_simctl(&["privacy", udid, "revoke", service, bundle_id])
            .await?;
        Ok(())
    }

    /// Resets a privacy permission (or `"all"`) on the iOS Simulator (`simctl privacy <udid> reset <service> <bundle_id>`).
    pub async fn reset_permissions(
        &self,
        udid: &str,
        bundle_id: &str,
        service: Option<&str>,
    ) -> Result<(), IosError> {
        let svc = service.filter(|s| !s.is_empty()).unwrap_or("all");
        let _ = self
            .run_simctl(&["privacy", udid, "reset", svc, bundle_id])
            .await?;
        Ok(())
    }

    /// Adds a photo/video/contact file into the iOS Simulator library (`simctl addmedia <udid> <path>`).
    pub async fn add_media(&self, udid: &str, local_path: &Path) -> Result<String, IosError> {
        let p = local_path.to_string_lossy();
        let _ = self.run_simctl(&["addmedia", udid, &p]).await?;
        Ok(p.into_owned())
    }

    /// Resolves the app's sandboxed `data` container path on the host macOS filesystem.
    pub async fn get_app_data_container(
        &self,
        udid: &str,
        bundle_id: &str,
    ) -> Result<PathBuf, IosError> {
        let out = self
            .run_simctl(&["get_app_container", udid, bundle_id, "data"])
            .await?;
        let trimmed = String::from_utf8_lossy(&out).trim().to_owned();
        if trimmed.is_empty() {
            return Err(IosError::SimctlFailed(format!(
                "empty data container path for {bundle_id}"
            )));
        }
        Ok(PathBuf::from(trimmed))
    }

    /// Copies a host file into the app's simulator data container (e.g. `Documents/avatar.png`).
    pub async fn push_file(
        &self,
        udid: &str,
        bundle_id: &str,
        local_path: &Path,
        remote_rel_path: &str,
    ) -> Result<(), IosError> {
        let container = self.get_app_data_container(udid, bundle_id).await?;
        let dest = resolve_container_rel_path(&container, remote_rel_path)?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(local_path, &dest)?;
        Ok(())
    }

    /// Copies a file from the app's simulator data container back to the host.
    pub async fn pull_file(
        &self,
        udid: &str,
        bundle_id: &str,
        remote_rel_path: &str,
        local_path: &Path,
    ) -> Result<(), IosError> {
        let container = self.get_app_data_container(udid, bundle_id).await?;
        let src = resolve_container_rel_path(&container, remote_rel_path)?;
        if let Some(parent) = local_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&src, local_path)?;
        Ok(())
    }

    /// Uninstalls `bundle_id` from the iOS Simulator (`simctl uninstall`).
    pub async fn uninstall_app(&self, udid: &str, bundle_id: &str) -> Result<(), IosError> {
        let _ = self.run_simctl(&["uninstall", udid, bundle_id]).await?;
        Ok(())
    }

    /// Returns `true` if `bundle_id` is installed on the iOS Simulator.
    pub async fn is_app_installed(&self, udid: &str, bundle_id: &str) -> Result<bool, IosError> {
        let output = Command::new("xcrun")
            .args(["simctl", "get_app_container", udid, bundle_id, "app"])
            .output()
            .await
            .map_err(|_| IosError::XcrunUnavailable)?;
        Ok(output.status.success())
    }

    /// Sets iOS Simulator UI appearance (`dark` or `light`) via `simctl ui <udid> appearance`.
    pub async fn set_appearance(&self, udid: &str, dark: bool) -> Result<(), IosError> {
        let mode = if dark { "dark" } else { "light" };
        let _ = self.run_simctl(&["ui", udid, "appearance", mode]).await?;
        Ok(())
    }

    /// Sets simulated GPS coordinates on the iOS Simulator (`simctl location <udid> set <lat>,<lon>`).
    pub async fn set_location(&self, udid: &str, lat: f64, lon: f64) -> Result<(), IosError> {
        let coord = format!("{lat:.6},{lon:.6}");
        let _ = self.run_simctl(&["location", udid, "set", &coord]).await?;
        Ok(())
    }

    /// Clears simulated GPS coordinates on the iOS Simulator (`simctl location <udid> clear`).
    pub async fn clear_location(&self, udid: &str) -> Result<(), IosError> {
        let _ = self.run_simctl(&["location", udid, "clear"]).await?;
        Ok(())
    }

    /// Delivers a simulated APNs push notification JSON payload via `simctl push <udid> <bundle_id> <file>`.
    pub async fn send_push_notification(
        &self,
        udid: &str,
        bundle_id: &str,
        payload_json: &str,
    ) -> Result<(), IosError> {
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = std::env::temp_dir().join(format!("oxium-apns-{seq}.json"));
        std::fs::write(&tmp_path, payload_json)?;
        let res = self
            .run_simctl(&["push", udid, bundle_id, &tmp_path.to_string_lossy()])
            .await;
        let _ = std::fs::remove_file(&tmp_path);
        res.map(|_| ())
    }

    /// Sets the iOS Simulator pasteboard text (`simctl pbcopy <udid>`).
    pub async fn set_clipboard(&self, udid: &str, text: &str) -> Result<(), IosError> {
        use tokio::io::AsyncWriteExt;
        let mut child = Command::new("xcrun")
            .args(["simctl", "pbcopy", udid])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| IosError::XcrunUnavailable)?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes()).await?;
        }
        let output = child.wait_with_output().await?;
        if !output.status.success() {
            return Err(IosError::SimctlFailed(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        Ok(())
    }

    /// Reads the iOS Simulator pasteboard text (`simctl pbpaste <udid>`).
    pub async fn get_clipboard(&self, udid: &str) -> Result<String, IosError> {
        let out = self.run_simctl(&["pbpaste", udid]).await?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// Simulates biometric enrollment or match/fail on the iOS Simulator via `notifyutil`.
    pub async fn set_biometric_enrolled(&self, udid: &str, enrolled: bool) -> Result<(), IosError> {
        let val = if enrolled { "1" } else { "0" };
        let _ = self
            .run_simctl(&[
                "spawn",
                udid,
                "notifyutil",
                "-s",
                "com.apple.BiometricKit.enrollmentChanged",
                val,
            ])
            .await?;
        let _ = self
            .run_simctl(&[
                "spawn",
                udid,
                "notifyutil",
                "-p",
                "com.apple.BiometricKit.enrollmentChanged",
            ])
            .await?;
        Ok(())
    }

    pub async fn biometric_match(&self, udid: &str, success: bool) -> Result<(), IosError> {
        let event = if success {
            "com.apple.BiometricKit_Sim.fingerTouch.match"
        } else {
            "com.apple.BiometricKit_Sim.fingerTouch.nomatch"
        };
        let _ = self
            .run_simctl(&["spawn", udid, "notifyutil", "-p", event])
            .await?;
        Ok(())
    }

    /// Starts native H.264 video capture (`xcrun simctl io <udid> recordVideo --codec=h264 --force <out.mp4>`).
    pub fn start_video_recording(
        &self,
        udid: &str,
        output_mp4_path: impl Into<PathBuf>,
    ) -> Result<SimctlVideoRecorder, IosError> {
        let out_path = output_mp4_path.into();
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let child = Command::new("xcrun")
            .args([
                "simctl",
                "io",
                udid,
                "recordVideo",
                "--codec=h264",
                "--force",
                &out_path.to_string_lossy(),
            ])
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| IosError::XcrunUnavailable)?;
        Ok(SimctlVideoRecorder {
            child,
            output_path: out_path,
        })
    }

    async fn spawn_and_poll_xctest_daemon(
        &self,
        destination: Option<String>,
        xctestrun_path: Option<&Path>,
        target_bundle_id: Option<&str>,
        addr: SocketAddr,
        ready_timeout_ms: u64,
    ) -> Result<TcpStream, IosError> {
        if let Ok(existing) = self.connect_xctest_daemon(addr).await {
            return Ok(existing);
        }

        let mut spawned: Option<Child> = None;
        if let (Some(dest), Some(xctestrun)) = (destination, xctestrun_path)
            && xctestrun.exists()
        {
            let mut cmd = Command::new("xcodebuild");
            cmd.args([
                "test-without-building",
                "-xctestrun",
                &xctestrun.to_string_lossy(),
                "-destination",
                &dest,
            ]);
            cmd.env("TEST_RUNNER_OXIUM_DAEMON_PORT", addr.port().to_string());
            if let Some(bid) = target_bundle_id {
                cmd.env("TEST_RUNNER_OXIUM_TARGET_BUNDLE_ID", bid);
            }
            cmd.stdout(Stdio::null()).stderr(Stdio::piped());
            spawned = Some(cmd.spawn().map_err(|_| IosError::XcrunUnavailable)?);
        }

        let started = Instant::now();
        let budget = Duration::from_millis(ready_timeout_ms.max(100));
        loop {
            match self.connect_xctest_daemon(addr).await {
                Ok(stream) => return Ok(stream),
                Err(_) if started.elapsed() < budget => {
                    if let Some(child) = spawned.as_mut()
                        && let Ok(Some(status)) = child.try_wait()
                    {
                        let mut stderr_buf = String::new();
                        if let Some(mut err_pipe) = child.stderr.take() {
                            let _ = err_pipe.read_to_string(&mut stderr_buf).await;
                        }
                        return Err(IosError::XcodebuildFailed {
                            status: status.to_string(),
                            stderr: stderr_buf.trim().to_owned(),
                        });
                    }
                    tokio::time::sleep(Duration::from_millis(45)).await;
                }
                Err(_) => {
                    if let Some(mut child) = spawned {
                        let _ = child.start_kill();
                    }
                    return Err(IosError::DaemonBootstrapTimeout {
                        addr,
                        timeout_ms: ready_timeout_ms,
                    });
                }
            }
        }
    }

    /// Connects to the persistent Swift `XCTest` micro-daemon binary frame socket, optionally spawning
    /// `xcodebuild test-without-building` if `xctestrun_path` is provided and the port isn't open yet.
    pub async fn ensure_xctest_daemon_running(
        &self,
        udid: Option<&str>,
        xctestrun_path: Option<&Path>,
        target_bundle_id: Option<&str>,
        addr: SocketAddr,
        ready_timeout_ms: u64,
    ) -> Result<TcpStream, IosError> {
        let dest = udid.map(|id| format!("platform=iOS Simulator,id={id}"));
        self.spawn_and_poll_xctest_daemon(
            dest,
            xctestrun_path,
            target_bundle_id,
            addr,
            ready_timeout_ms,
        )
        .await
    }

    async fn run_devicectl(&self, args: &[&str]) -> Result<Vec<u8>, IosError> {
        let output = Command::new("xcrun")
            .arg("devicectl")
            .args(args)
            .output()
            .await
            .map_err(|_| IosError::XcrunUnavailable)?;

        if !output.status.success() {
            return Err(IosError::DevicectlFailed(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        Ok(output.stdout)
    }

    /// Lists paired physical iOS devices via Xcode 15+ CoreDevice (`xcrun devicectl list devices`).
    pub async fn list_physical_devices(&self) -> Result<Vec<IosPhysicalDevice>, IosError> {
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_json = std::env::temp_dir().join(format!(
            "oxium-devicectl-{}-{}.json",
            std::process::id(),
            seq
        ));
        let tmp_str = tmp_json.to_string_lossy().into_owned();
        let res = self
            .run_devicectl(&["list", "devices", "--json-output", &tmp_str])
            .await;
        let bytes = std::fs::read(&tmp_json);
        let _ = std::fs::remove_file(&tmp_json);
        res?;
        parse_devicectl_devices_json(&bytes?)
    }

    /// Resolves a physical iOS device by UDID, CoreDevice identifier, or device name.
    pub async fn resolve_physical_device(
        &self,
        name_or_udid: Option<&str>,
    ) -> Result<IosPhysicalDevice, IosError> {
        let devices = self.list_physical_devices().await?;
        select_matching_physical_device(&devices, name_or_udid)
    }

    /// Installs an `.app` or `.ipa` bundle onto a physical iOS device via `xcrun devicectl`.
    pub async fn install_app_on_device(
        &self,
        udid: &str,
        app_or_ipa_path: &Path,
    ) -> Result<(), IosError> {
        let app_str = app_or_ipa_path.to_string_lossy();
        let _ = self
            .run_devicectl(&["device", "install", "app", "--device", udid, &app_str])
            .await?;
        Ok(())
    }

    /// Launches `bundle_id` on a physical iOS device via `xcrun devicectl`.
    pub async fn launch_app_on_device(
        &self,
        udid: &str,
        bundle_id: &str,
        mitm_proxy_url: Option<&str>,
    ) -> Result<(), IosError> {
        let mut args: Vec<String> = vec![
            "device".into(),
            "process".into(),
            "launch".into(),
            "--device".into(),
            udid.into(),
        ];
        if let Some(proxy) = mitm_proxy_url {
            let env_json = serde_json::json!({
                "HTTP_PROXY": proxy,
                "HTTPS_PROXY": proxy,
                "OXIUM_PROXY_URL": proxy,
            })
            .to_string();
            args.push("--environment-variables".into());
            args.push(env_json);
        }
        args.push(bundle_id.into());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let _ = self.run_devicectl(&arg_refs).await?;
        Ok(())
    }

    /// Terminates a running process by PID on a physical iOS device via `xcrun devicectl`.
    pub async fn terminate_app_on_device(&self, udid: &str, pid: u32) -> Result<(), IosError> {
        let pid_str = pid.to_string();
        let _ = self
            .run_devicectl(&[
                "device",
                "process",
                "terminate",
                "--device",
                udid,
                "--pid",
                &pid_str,
            ])
            .await?;
        Ok(())
    }

    /// Starts a USB TCP port forward (`iproxy <local>:<device> -u <udid>`) so the Rust host can
    /// speak Oxium's binary frame protocol to `OxiumIOSDaemon` running on a physical iOS device.
    pub fn start_usb_port_forward(
        &self,
        udid: &str,
        local_port: u16,
        device_port: u16,
    ) -> Result<IosUsbTunnel, IosError> {
        let mapping = format!("{local_port}:{device_port}");
        let child = Command::new("iproxy")
            .args([&mapping, "-u", udid])
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                IosError::DevicectlFailed(format!(
                    "failed to spawn `iproxy` for USB tunnel ({mapping}, udid={udid}): {e}"
                ))
            })?;
        Ok(IosUsbTunnel {
            child,
            local_port,
            device_port,
        })
    }

    /// Connects to `OxiumIOSDaemon` on a physical iOS device, optionally spawning
    /// `xcodebuild test-without-building -destination "platform=iOS,id=<udid>"` if `xctestrun_path` is provided.
    pub async fn ensure_xctest_daemon_running_on_device(
        &self,
        udid: &str,
        xctestrun_path: Option<&Path>,
        target_bundle_id: Option<&str>,
        addr: SocketAddr,
        ready_timeout_ms: u64,
    ) -> Result<TcpStream, IosError> {
        self.spawn_and_poll_xctest_daemon(
            Some(format!("platform=iOS,id={udid}")),
            xctestrun_path,
            target_bundle_id,
            addr,
            ready_timeout_ms,
        )
        .await
    }

    /// Connects directly to the persistent Swift `XCTest` micro-daemon binary frame socket.
    pub async fn connect_xctest_daemon(&self, addr: SocketAddr) -> Result<TcpStream, IosError> {
        let stream = TcpStream::connect(addr).await?;
        let _ = stream.set_nodelay(true);
        Ok(stream)
    }
}

pub fn select_matching_simulator(
    sims: &[IosSimulator],
    name_or_udid: Option<&str>,
) -> Result<IosSimulator, IosError> {
    let available: Vec<&IosSimulator> = sims.iter().filter(|s| s.is_available).collect();
    if let Some(query) = name_or_udid.filter(|q| !q.is_empty()) {
        if let Some(exact_udid) = available
            .iter()
            .find(|s| s.udid.eq_ignore_ascii_case(query))
        {
            return Ok((*exact_udid).clone());
        }
        // Prefer already-Booted simulator matching name, then Shutdown matching name
        if let Some(booted_match) = available
            .iter()
            .find(|s| s.state == "Booted" && s.name == query)
        {
            return Ok((*booted_match).clone());
        }
        if let Some(named) = available.iter().find(|s| s.name == query) {
            return Ok((*named).clone());
        }
        return Err(IosError::SimulatorNotFound(query.to_owned()));
    }

    if let Some(first_booted) = available.iter().find(|s| s.state == "Booted") {
        return Ok((*first_booted).clone());
    }
    available
        .first()
        .map(|s| (*s).clone())
        .ok_or_else(|| IosError::SimulatorNotFound("any available simulator".into()))
}

pub fn parse_simctl_devices_json(json_bytes: &[u8]) -> Result<Vec<IosSimulator>, IosError> {
    let parsed: SimctlListOutput = serde_json::from_slice(json_bytes)?;
    let mut sims = Vec::new();
    for (runtime, list) in parsed.devices {
        for dev in list {
            sims.push(IosSimulator {
                udid: dev.udid,
                name: dev.name,
                state: dev.state,
                runtime: runtime.clone(),
                is_available: dev.is_available,
            });
        }
    }
    sims.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| {
                let va = parse_ios_major_version(&a.runtime).unwrap_or(0);
                let vb = parse_ios_major_version(&b.runtime).unwrap_or(0);
                vb.cmp(&va)
            })
            .then_with(|| a.udid.cmp(&b.udid))
    });
    Ok(sims)
}

/// Extracts the major iOS version number from either a plain version (`"18.2"`, `"26.0"`)
/// or a CoreSimulator runtime identifier (`"com.apple.CoreSimulator.SimRuntime.iOS-18-2"`).
pub fn parse_ios_major_version(version_or_runtime: &str) -> Option<u32> {
    let trimmed = version_or_runtime.trim();
    if let Some(after_ios) = trimmed.rsplit("iOS-").next()
        && trimmed.contains("iOS-")
    {
        return after_ios.split(['-', '.']).next()?.parse::<u32>().ok();
    }
    let without_prefix = if trimmed.len() >= 4 && trimmed[..4].eq_ignore_ascii_case("ios ") {
        &trimmed[4..]
    } else {
        trimmed
    };
    without_prefix.split('.').next()?.parse::<u32>().ok()
}

/// Validates that an iOS version or Simulator runtime meets Oxium's iOS 16+ floor.
pub fn validate_ios_version(version_or_runtime: &str) -> Result<u32, IosError> {
    let major = parse_ios_major_version(version_or_runtime).ok_or_else(|| {
        IosError::UnsupportedIosVersion {
            version: version_or_runtime.to_owned(),
            min_major: IOS_MIN_SUPPORTED_MAJOR,
        }
    })?;
    if major < IOS_MIN_SUPPORTED_MAJOR {
        return Err(IosError::UnsupportedIosVersion {
            version: version_or_runtime.to_owned(),
            min_major: IOS_MIN_SUPPORTED_MAJOR,
        });
    }
    Ok(major)
}

pub fn select_matching_physical_device(
    devices: &[IosPhysicalDevice],
    name_or_udid: Option<&str>,
) -> Result<IosPhysicalDevice, IosError> {
    let paired: Vec<&IosPhysicalDevice> = devices.iter().filter(|d| d.is_paired).collect();
    if let Some(query) = name_or_udid.filter(|q| !q.is_empty()) {
        if let Some(exact) = paired
            .iter()
            .find(|d| d.udid.eq_ignore_ascii_case(query) || d.identifier.eq_ignore_ascii_case(query))
        {
            return Ok((*exact).clone());
        }
        if let Some(named) = paired.iter().find(|d| d.name == query) {
            return Ok((*named).clone());
        }
        return Err(IosError::PhysicalDeviceNotFound(query.to_owned()));
    }

    if let Some(wired_connected) = paired.iter().find(|d| {
        d.transport_type.eq_ignore_ascii_case("wired")
            && d.tunnel_state.eq_ignore_ascii_case("connected")
    }) {
        return Ok((*wired_connected).clone());
    }
    if let Some(wired) = paired
        .iter()
        .find(|d| d.transport_type.eq_ignore_ascii_case("wired"))
    {
        return Ok((*wired).clone());
    }
    if let Some(connected) = paired
        .iter()
        .find(|d| d.tunnel_state.eq_ignore_ascii_case("connected"))
    {
        return Ok((*connected).clone());
    }
    paired
        .first()
        .map(|d| (*d).clone())
        .ok_or_else(|| IosError::PhysicalDeviceNotFound("any paired physical device".into()))
}

#[derive(Deserialize)]
struct DevicectlOutput {
    result: DevicectlResult,
}

#[derive(Deserialize)]
struct DevicectlResult {
    #[serde(default)]
    devices: Vec<RawDevicectlDevice>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDevicectlDevice {
    identifier: String,
    #[serde(default)]
    hardware_properties: RawHardwareProps,
    #[serde(default)]
    device_properties: RawDeviceProps,
    #[serde(default)]
    connection_properties: RawConnectionProps,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHardwareProps {
    #[serde(default)]
    udid: String,
    #[serde(default)]
    platform: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDeviceProps {
    #[serde(default)]
    name: String,
    #[serde(default)]
    os_version_number: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawConnectionProps {
    #[serde(default)]
    transport_type: String,
    #[serde(default)]
    tunnel_state: String,
    #[serde(default)]
    pairing_state: String,
}

/// Parses `xcrun devicectl list devices --json-output <file>` into typed `IosPhysicalDevice` records.
pub fn parse_devicectl_devices_json(json_bytes: &[u8]) -> Result<Vec<IosPhysicalDevice>, IosError> {
    let parsed: DevicectlOutput = serde_json::from_slice(json_bytes)?;
    let mut devices = Vec::new();
    for d in parsed.result.devices {
        if !d.hardware_properties.platform.is_empty()
            && !d.hardware_properties.platform.eq_ignore_ascii_case("iOS")
        {
            continue;
        }
        let udid = if d.hardware_properties.udid.is_empty() {
            d.identifier.clone()
        } else {
            d.hardware_properties.udid
        };
        let is_paired = d.connection_properties.pairing_state.is_empty()
            || d.connection_properties
                .pairing_state
                .eq_ignore_ascii_case("paired");
        devices.push(IosPhysicalDevice {
            udid,
            identifier: d.identifier,
            name: d.device_properties.name,
            os_version: d.device_properties.os_version_number,
            transport_type: d.connection_properties.transport_type,
            tunnel_state: d.connection_properties.tunnel_state,
            is_paired,
        });
    }
    devices.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(devices)
}

/// Safely resolves a relative path inside an iOS Simulator app container,
/// rejecting NUL bytes, `..` traversal components, and symlink escapes.
fn resolve_container_rel_path(container: &Path, remote_rel_path: &str) -> Result<PathBuf, IosError> {
    use std::path::Component;

    if remote_rel_path.is_empty() || remote_rel_path.contains('\0') {
        return Err(IosError::SimctlFailed(
            "remote_path must be non-empty and must not contain NUL bytes".to_owned(),
        ));
    }
    let rel_str = remote_rel_path.trim_start_matches('/');
    let rel = Path::new(rel_str);
    let mut normalized = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(IosError::SimctlFailed(format!(
                    "remote_path '{remote_rel_path}' escapes the iOS app data container"
                )));
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(IosError::SimctlFailed(format!(
            "invalid remote_path '{remote_rel_path}'"
        )));
    }
    let joined = container.join(&normalized);
    if container.exists() {
        let canon_container = std::fs::canonicalize(container)?;
        if joined.exists() {
            let canon_joined = std::fs::canonicalize(&joined)?;
            if !canon_joined.starts_with(&canon_container) {
                return Err(IosError::SimctlFailed(format!(
                    "remote_path '{remote_rel_path}' escapes the iOS app data container via symlink"
                )));
            }
            return Ok(canon_joined);
        }
        return Ok(canon_container.join(normalized));
    }
    Ok(joined)
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn parses_simctl_json_cleanly() {
        let sample = br#"{
            "devices": {
                "com.apple.CoreSimulator.SimRuntime.iOS-18-2": [
                    {
                        "udid": "A1B2C3D4-1111-2222-3333-444455556666",
                        "name": "iPhone 16 Pro",
                        "state": "Booted",
                        "isAvailable": true
                    }
                ]
            }
        }"#;
        let sims = parse_simctl_devices_json(sample).unwrap();
        assert_eq!(sims.len(), 1);
        assert_eq!(sims[0].name, "iPhone 16 Pro");
        assert_eq!(sims[0].state, "Booted");
        assert!(sims[0].is_available);
    }

    #[test]
    fn simctl_multi_runtime_sorting_selection_and_invalid_json_errors() {
        let multi = br#"{
            "devices": {
                "iOS-18-2": [
                    { "udid": "2", "name": "iPhone SE", "state": "Shutdown", "isAvailable": true },
                    { "udid": "1", "name": "iPad Pro", "state": "Booted", "isAvailable": true }
                ]
            }
        }"#;
        let sims = parse_simctl_devices_json(multi).unwrap();
        assert_eq!(sims.len(), 2);
        assert_eq!(sims[0].name, "iPad Pro");
        assert_eq!(sims[1].name, "iPhone SE");

        // Default selection picks already-Booted simulator first
        let picked = select_matching_simulator(&sims, None).unwrap();
        assert_eq!(picked.udid, "1");

        // Explicit name selection finds Shutdown simulator
        let se = select_matching_simulator(&sims, Some("iPhone SE")).unwrap();
        assert_eq!(se.udid, "2");

        assert!(matches!(
            select_matching_simulator(&sims, Some("iPhone 99")),
            Err(IosError::SimulatorNotFound(_))
        ));
        assert!(matches!(
            parse_simctl_devices_json(b"{not-valid-json"),
            Err(IosError::Json(_))
        ));
    }

    #[tokio::test]
    async fn ensure_xctest_daemon_polls_until_socket_ready() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            s.write_all(b"OX").await.unwrap();
        });

        let mgr = IosDeviceManager;
        let mut conn = mgr
            .ensure_xctest_daemon_running(None, None, None, addr, 500)
            .await
            .unwrap();
        let mut magic = [0u8; 2];
        conn.read_exact(&mut magic).await.unwrap();
        assert_eq!(&magic, b"OX");
    }

    #[test]
    fn parses_devicectl_json_and_selects_wired_ios_device() {
        let sample = br#"{
            "result": {
                "devices": [
                    {
                        "identifier": "CORE-DEV-1",
                        "hardwareProperties": { "udid": "00008130-0011223344556677", "platform": "iOS" },
                        "deviceProperties": { "name": "QA iPhone 16 Pro", "osVersionNumber": "18.3" },
                        "connectionProperties": { "transportType": "wired", "tunnelState": "connected", "pairingState": "paired" }
                    },
                    {
                        "identifier": "CORE-DEV-2",
                        "hardwareProperties": { "udid": "00008120-AAAABBBBCCCCDDDD", "platform": "iOS" },
                        "deviceProperties": { "name": "Lab iPhone 15", "osVersionNumber": "17.6" },
                        "connectionProperties": { "transportType": "localNetwork", "tunnelState": "connected", "pairingState": "paired" }
                    },
                    {
                        "identifier": "WATCH-1",
                        "hardwareProperties": { "udid": "WATCH-UDID", "platform": "watchOS" },
                        "deviceProperties": { "name": "Apple Watch", "osVersionNumber": "11.0" },
                        "connectionProperties": { "transportType": "localNetwork", "pairingState": "paired" }
                    }
                ]
            }
        }"#;
        let devs = parse_devicectl_devices_json(sample).unwrap();
        assert_eq!(devs.len(), 2);
        let default_pick = select_matching_physical_device(&devs, None).unwrap();
        assert_eq!(default_pick.udid, "00008130-0011223344556677");

        let by_name = select_matching_physical_device(&devs, Some("Lab iPhone 15")).unwrap();
        assert_eq!(by_name.identifier, "CORE-DEV-2");

        assert!(matches!(
            select_matching_physical_device(&devs, Some("Missing iPhone")),
            Err(IosError::PhysicalDeviceNotFound(_))
        ));
    }

    #[test]
    fn validates_ios_16_minimum_floor() {
        assert_eq!(validate_ios_version("16.0").unwrap(), 16);
        assert_eq!(validate_ios_version("18.3.1").unwrap(), 18);
        assert_eq!(validate_ios_version("26.0").unwrap(), 26);
        assert_eq!(
            validate_ios_version("com.apple.CoreSimulator.SimRuntime.iOS-18-2").unwrap(),
            18
        );
        assert!(matches!(
            validate_ios_version("15.8"),
            Err(IosError::UnsupportedIosVersion { min_major: 16, .. })
        ));
        assert!(matches!(
            validate_ios_version("com.apple.CoreSimulator.SimRuntime.iOS-15-5"),
            Err(IosError::UnsupportedIosVersion { min_major: 16, .. })
        ));
    }

    #[test]
    fn parse_ios_major_version_handles_case_and_edge_cases() {
        assert_eq!(parse_ios_major_version("iOS 18.2"), Some(18));
        assert_eq!(parse_ios_major_version("ios 16.4"), Some(16));
        assert_eq!(parse_ios_major_version("17"), Some(17));
        assert_eq!(parse_ios_major_version(""), None);
        assert_eq!(parse_ios_major_version("invalid"), None);
        assert!(matches!(
            validate_ios_version("invalid"),
            Err(IosError::UnsupportedIosVersion { min_major: 16, .. })
        ));
    }

    #[test]
    fn simulator_selection_prefers_newest_runtime_and_filters_unavailable() {
        let json = br#"{
            "devices": {
                "com.apple.CoreSimulator.SimRuntime.iOS-17-5": [
                    { "udid": "UDID-17", "name": "iPhone 16", "state": "Shutdown", "isAvailable": true }
                ],
                "com.apple.CoreSimulator.SimRuntime.iOS-18-2": [
                    { "udid": "UDID-18", "name": "iPhone 16", "state": "Shutdown", "isAvailable": true },
                    { "udid": "UDID-UNAVAIL", "name": "iPhone 15", "state": "Shutdown", "isAvailable": false }
                ]
            }
        }"#;
        let sims = parse_simctl_devices_json(json).unwrap();
        let picked = select_matching_simulator(&sims, Some("iPhone 16")).unwrap();
        assert_eq!(picked.udid, "UDID-18");

        // Case-insensitive UDID match
        let by_udid = select_matching_simulator(&sims, Some("udid-17")).unwrap();
        assert_eq!(by_udid.udid, "UDID-17");

        // Unavailable simulator is ignored
        assert!(matches!(
            select_matching_simulator(&sims, Some("iPhone 15")),
            Err(IosError::SimulatorNotFound(_))
        ));
    }

    #[test]
    fn physical_device_selection_prioritizes_wired_connected_and_filters_unpaired() {
        let json = br#"{
            "result": {
                "devices": [
                    {
                        "identifier": "DEV-UNPAIRED",
                        "hardwareProperties": { "udid": "UNPAIRED-UDID", "platform": "iOS" },
                        "deviceProperties": { "name": "Unpaired iPhone", "osVersionNumber": "18.0" },
                        "connectionProperties": { "transportType": "wired", "tunnelState": "connected", "pairingState": "unpaired" }
                    },
                    {
                        "identifier": "DEV-WIFI",
                        "hardwareProperties": { "udid": "", "platform": "iOS" },
                        "deviceProperties": { "name": "WiFi iPhone", "osVersionNumber": "18.1" },
                        "connectionProperties": { "transportType": "localNetwork", "tunnelState": "connected", "pairingState": "paired" }
                    },
                    {
                        "identifier": "DEV-WIRED-DISCONNECTED",
                        "hardwareProperties": { "udid": "WIRED-DISC", "platform": "iOS" },
                        "deviceProperties": { "name": "Wired Disconnected", "osVersionNumber": "18.2" },
                        "connectionProperties": { "transportType": "wired", "tunnelState": "disconnected", "pairingState": "paired" }
                    },
                    {
                        "identifier": "DEV-WIRED-CONNECTED",
                        "hardwareProperties": { "udid": "WIRED-CONN", "platform": "iOS" },
                        "deviceProperties": { "name": "Wired Connected", "osVersionNumber": "18.3" },
                        "connectionProperties": { "transportType": "wired", "tunnelState": "connected", "pairingState": "paired" }
                    }
                ]
            }
        }"#;
        let devs = parse_devicectl_devices_json(json).unwrap();
        assert_eq!(devs.len(), 4);
        // Unpaired device should not be selectable
        assert!(matches!(
            select_matching_physical_device(&devs, Some("Unpaired iPhone")),
            Err(IosError::PhysicalDeviceNotFound(_))
        ));
        // Empty udid falls back to identifier
        let wifi = select_matching_physical_device(&devs, Some("WiFi iPhone")).unwrap();
        assert_eq!(wifi.udid, "DEV-WIFI");
        // Default selection prefers wired + connected
        let best = select_matching_physical_device(&devs, None).unwrap();
        assert_eq!(best.udid, "WIRED-CONN");
    }

    #[tokio::test]
    async fn ensure_xctest_daemon_times_out_when_unreachable() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);

        let mgr = IosDeviceManager;
        let res = mgr
            .ensure_xctest_daemon_running(None, None, None, addr, 120)
            .await;
        assert!(matches!(res, Err(IosError::DaemonBootstrapTimeout { .. })));
    }

    #[tokio::test]
    async fn ios_daemon_wire_protocol_handshake_and_arena_roundtrip() {
        use oxium_protocol::{
            ActionRequest, ActionResponse, AtomicAction, DeviceHandshake, Opcode, PlatformKind,
            Selector, UiArenaSnapshot, WireFrame, flags, read_frame, write_frame,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            // 1. DeviceInfo request -> DeviceHandshake JSON
            let req1 = read_frame(&mut sock).await.unwrap();
            assert_eq!(req1.header.opcode_enum().unwrap(), Opcode::DeviceInfo);
            let handshake_json = serde_json::json!({
                "platform": "ios",
                "device_id": "iPhone 16 Pro",
                "os_version": "iOS 18.2",
                "screen_width": 393,
                "screen_height": 852,
                "agent_version": "0.2.0"
            })
            .to_string();
            let resp1 = WireFrame::encode(
                Opcode::DeviceInfo,
                req1.header.request_id,
                flags::RESPONSE,
                handshake_json.as_bytes(),
            )
            .unwrap();
            write_frame(&mut sock, &resp1).await.unwrap();

            // 2. CaptureArena request -> OXUI binary arena matching OxiumDaemonServer.swift
            let req2 = read_frame(&mut sock).await.unwrap();
            assert_eq!(req2.header.opcode_enum().unwrap(), Opcode::CaptureArena);
            let mut arena_bytes = Vec::new();
            arena_bytes.extend_from_slice(b"OXUI");
            arena_bytes.extend_from_slice(&42u64.to_le_bytes()); // mono_ms
            arena_bytes.extend_from_slice(&393u16.to_le_bytes()); // width
            arena_bytes.extend_from_slice(&852u16.to_le_bytes()); // height
            arena_bytes.extend_from_slice(&0u32.to_le_bytes()); // active_package_str = 0
            arena_bytes.extend_from_slice(&1u32.to_le_bytes()); // node_count = 1
            arena_bytes.extend_from_slice(&2u32.to_le_bytes()); // str_count = 2
            let s0 = b"com.example.ios";
            let s1 = b"login_btn";
            let pool_len = (s0.len() + s1.len()) as u32;
            arena_bytes.extend_from_slice(&pool_len.to_le_bytes());
            // 48-byte FlatUiNode
            arena_bytes.extend_from_slice(&u32::MAX.to_le_bytes()); // parent
            arena_bytes.extend_from_slice(&u32::MAX.to_le_bytes()); // first_child
            arena_bytes.extend_from_slice(&u32::MAX.to_le_bytes()); // next_sibling
            arena_bytes.extend_from_slice(&0b111u32.to_le_bytes()); // flags: visible|enabled|clickable
            arena_bytes.extend_from_slice(&3u16.to_le_bytes()); // role: Button
            arena_bytes.push(0); // layer: App
            arena_bytes.push(255); // opacity_q8
            arena_bytes.extend_from_slice(&20i16.to_le_bytes());
            arena_bytes.extend_from_slice(&100i16.to_le_bytes());
            arena_bytes.extend_from_slice(&200i16.to_le_bytes());
            arena_bytes.extend_from_slice(&44i16.to_le_bytes());
            arena_bytes.extend_from_slice(&1u32.to_le_bytes()); // test_id_str = 1 ("login_btn")
            arena_bytes.extend_from_slice(&u32::MAX.to_le_bytes());
            arena_bytes.extend_from_slice(&u32::MAX.to_le_bytes());
            arena_bytes.extend_from_slice(&u32::MAX.to_le_bytes());
            arena_bytes.extend_from_slice(&u32::MAX.to_le_bytes());
            // end_offsets
            arena_bytes.extend_from_slice(&(s0.len() as u32).to_le_bytes());
            arena_bytes.extend_from_slice(&pool_len.to_le_bytes());
            arena_bytes.extend_from_slice(s0);
            arena_bytes.extend_from_slice(s1);
            let resp2 = WireFrame::encode(
                Opcode::CaptureArena,
                req2.header.request_id,
                flags::RESPONSE,
                &arena_bytes,
            )
            .unwrap();
            write_frame(&mut sock, &resp2).await.unwrap();

            // 3. ExecuteAction request -> ActionResponse JSON
            let req3 = read_frame(&mut sock).await.unwrap();
            assert_eq!(req3.header.opcode_enum().unwrap(), Opcode::ExecuteAction);
            let parsed_req: ActionRequest =
                serde_json::from_slice(&req3.decode_payload().unwrap()).unwrap();
            assert_eq!(parsed_req.selector, Selector::test_id("login_btn"));
            let action_resp = serde_json::json!({
                "ok": true,
                "settled_frames": 3,
                "elapsed_ms": 51,
                "matched_bounds": { "x": 20, "y": 100, "w": 200, "h": 44 },
                "matched_text": null,
                "diagnostic": null
            })
            .to_string();
            let resp3 = WireFrame::encode(
                Opcode::ExecuteAction,
                req3.header.request_id,
                flags::RESPONSE,
                action_resp.as_bytes(),
            )
            .unwrap();
            write_frame(&mut sock, &resp3).await.unwrap();
        });

        let mgr = IosDeviceManager;
        let mut stream = mgr
            .ensure_xctest_daemon_running(None, None, None, addr, 500)
            .await
            .unwrap();

        let f1 = WireFrame::encode(Opcode::DeviceInfo, 1, 0, &[]).unwrap();
        write_frame(&mut stream, &f1).await.unwrap();
        let r1 = read_frame(&mut stream).await.unwrap();
        let hs: DeviceHandshake = serde_json::from_slice(&r1.decode_payload().unwrap()).unwrap();
        assert_eq!(hs.platform, PlatformKind::Ios);
        assert_eq!(hs.screen_width, 393);

        let f2 = WireFrame::encode(Opcode::CaptureArena, 2, 0, &[]).unwrap();
        write_frame(&mut stream, &f2).await.unwrap();
        let r2 = read_frame(&mut stream).await.unwrap();
        let arena = UiArenaSnapshot::from_wire_bytes(&r2.decode_payload().unwrap()).unwrap();
        assert_eq!(arena.nodes.len(), 1);
        assert_eq!(arena.node_test_id(0), Some("login_btn"));

        let act_req = ActionRequest {
            selector: Selector::test_id("login_btn"),
            action: AtomicAction::Tap,
            timeout_ms: 5000,
            quiescence_frames: 3,
            quiescence_mode: oxium_protocol::QuiescenceMode::default(),
            visual_settle_cap_ms: oxium_protocol::default_visual_settle_cap_ms(),
            wait_for_animations: false,
            display_id: None,
        };
        let f3 = WireFrame::encode(
            Opcode::ExecuteAction,
            3,
            0,
            &serde_json::to_vec(&act_req).unwrap(),
        )
        .unwrap();
        write_frame(&mut stream, &f3).await.unwrap();
        let r3 = read_frame(&mut stream).await.unwrap();
        let act_resp: ActionResponse =
            serde_json::from_slice(&r3.decode_payload().unwrap()).unwrap();
        assert!(act_resp.ok);
        assert_eq!(act_resp.settled_frames, 3);
    }

    #[test]
    fn resolve_container_rel_path_blocks_traversal() {
        let base = std::env::temp_dir().join("oxium_ios_container_test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("Documents")).unwrap();

        let ok = resolve_container_rel_path(&base, "Documents/file.txt").unwrap();
        assert!(ok.ends_with("Documents/file.txt"));

        assert!(resolve_container_rel_path(&base, "../etc/passwd").is_err());
        assert!(resolve_container_rel_path(&base, "Documents/../../etc/passwd").is_err());
        assert!(resolve_container_rel_path(&base, "a\0b").is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
