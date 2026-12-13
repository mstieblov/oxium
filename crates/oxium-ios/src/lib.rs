use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::net::TcpStream;
use tokio::process::{Child, Command};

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
    #[error("failed to parse xcrun json: {0}")]
    Json(#[from] serde_json::Error),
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
        let _ = Command::new("xcrun")
            .args(["simctl", "boot", udid])
            .output()
            .await
            .map_err(|_| IosError::XcrunUnavailable)?;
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

    /// Starts native H.264 video capture (`xcrun simctl io <udid> recordVideo --codec=h264 --force <out.mp4>`).
    pub fn start_video_recording(
        &self,
        udid: &str,
        output_mp4_path: impl Into<PathBuf>,
    ) -> Result<SimctlVideoRecorder, IosError> {
        let out_path = output_mp4_path.into();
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
        if let Ok(existing) = self.connect_xctest_daemon(addr).await {
            return Ok(existing);
        }

        if let (Some(sim_udid), Some(xctestrun)) = (udid, xctestrun_path)
            && xctestrun.exists()
        {
            let mut cmd = Command::new("xcodebuild");
            cmd.args([
                "test-without-building",
                "-xctestrun",
                &xctestrun.to_string_lossy(),
                "-destination",
                &format!("platform=iOS Simulator,id={sim_udid}"),
            ]);
            cmd.env("TEST_RUNNER_OXIUM_DAEMON_PORT", addr.port().to_string());
            if let Some(bid) = target_bundle_id {
                cmd.env("TEST_RUNNER_OXIUM_TARGET_BUNDLE_ID", bid);
            }
            let _ = cmd.spawn().map_err(|_| IosError::XcrunUnavailable)?;
        }

        let started = Instant::now();
        let budget = Duration::from_millis(ready_timeout_ms.max(100));
        loop {
            match self.connect_xctest_daemon(addr).await {
                Ok(stream) => return Ok(stream),
                Err(_) if started.elapsed() < budget => {
                    tokio::time::sleep(Duration::from_millis(45)).await;
                }
                Err(_) => {
                    return Err(IosError::DaemonBootstrapTimeout {
                        addr,
                        timeout_ms: ready_timeout_ms,
                    });
                }
            }
        }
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
        let tmp_json = std::env::temp_dir().join(format!(
            "oxium-devicectl-{}.json",
            std::process::id()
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
        if let Ok(existing) = self.connect_xctest_daemon(addr).await {
            return Ok(existing);
        }

        if let Some(xctestrun) = xctestrun_path
            && xctestrun.exists()
        {
            let mut cmd = Command::new("xcodebuild");
            cmd.args([
                "test-without-building",
                "-xctestrun",
                &xctestrun.to_string_lossy(),
                "-destination",
                &format!("platform=iOS,id={udid}"),
            ]);
            cmd.env("TEST_RUNNER_OXIUM_DAEMON_PORT", addr.port().to_string());
            if let Some(bid) = target_bundle_id {
                cmd.env("TEST_RUNNER_OXIUM_TARGET_BUNDLE_ID", bid);
            }
            let _ = cmd.spawn().map_err(|_| IosError::XcrunUnavailable)?;
        }

        let started = Instant::now();
        let budget = Duration::from_millis(ready_timeout_ms.max(100));
        loop {
            match self.connect_xctest_daemon(addr).await {
                Ok(stream) => return Ok(stream),
                Err(_) if started.elapsed() < budget => {
                    tokio::time::sleep(Duration::from_millis(45)).await;
                }
                Err(_) => {
                    return Err(IosError::DaemonBootstrapTimeout {
                        addr,
                        timeout_ms: ready_timeout_ms,
                    });
                }
            }
        }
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
    sims.sort_by(|a, b| a.name.cmp(&b.name));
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
    trimmed
        .trim_start_matches("iOS ")
        .split('.')
        .next()?
        .parse::<u32>()
        .ok()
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

    if let Some(wired) = paired
        .iter()
        .find(|d| d.transport_type.eq_ignore_ascii_case("wired"))
    {
        return Ok((*wired).clone());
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
}
