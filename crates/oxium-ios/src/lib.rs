use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::net::TcpStream;
use tokio::process::Command;

#[derive(Error, Debug)]
pub enum IosError {
    #[error("xcrun / Xcode tools are not available on this host (iOS requires macOS)")]
    XcrunUnavailable,
    #[error("simctl command failed: {0}")]
    SimctlFailed(String),
    #[error("simulator '{0}' not found")]
    SimulatorNotFound(String),
    #[error("failed to parse simctl json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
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

/// Manages iOS Simulators (`simctl`), zero-prompt MITM Root CA keychain provisioning, and XCTest socket transport.
#[derive(Clone, Debug, Default)]
pub struct IosDeviceManager;

impl IosDeviceManager {
    pub fn is_host_supported() -> bool {
        cfg!(target_os = "macos")
    }

    pub async fn list_simulators(&self) -> Result<Vec<IosSimulator>, IosError> {
        let output = Command::new("xcrun")
            .args(["simctl", "list", "devices", "available", "--json"])
            .output()
            .await
            .map_err(|_| IosError::XcrunUnavailable)?;

        if !output.status.success() {
            return Err(IosError::SimctlFailed(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }

        parse_simctl_devices_json(&output.stdout)
    }

    /// Silently installs Oxium's MITM Root CA into the target iOS Simulator keychain (zero user prompts in CI).
    pub async fn install_mitm_root_ca(
        &self,
        udid: &str,
        ca_pem_path: &Path,
    ) -> Result<(), IosError> {
        let output = Command::new("xcrun")
            .args([
                "simctl",
                "keychain",
                udid,
                "add-root-cert",
                &ca_pem_path.to_string_lossy(),
            ])
            .output()
            .await
            .map_err(|_| IosError::XcrunUnavailable)?;

        if !output.status.success() {
            return Err(IosError::SimctlFailed(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }
        Ok(())
    }

    /// Connects to the persistent Swift `XCTest` micro-daemon binary frame socket.
    pub async fn connect_xctest_daemon(&self, addr: SocketAddr) -> Result<TcpStream, IosError> {
        let stream = TcpStream::connect(addr).await?;
        let _ = stream.set_nodelay(true);
        Ok(stream)
    }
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

#[cfg(test)]
mod tests {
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
    fn simctl_multi_runtime_sorting_and_invalid_json_errors() {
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

        assert!(matches!(
            parse_simctl_devices_json(b"{not-valid-json"),
            Err(IosError::Json(_))
        ));
    }
}
