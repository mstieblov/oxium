use std::fs;
use std::path::Path;
use std::sync::Arc;

use napi::bindgen_prelude::*;
use napi_derive::napi;
use oxium_core::{OxiumConfig, OxiumSession, TargetDevice};
use oxium_netmock::{NetworkMode, WireMockMapping, WsServerCommand};
use oxium_protocol::{AtomicAction, NetworkExpectation, Selector};
use oxium_recorder::CausalRecorder;
use serde_json::json;

#[napi]
pub struct NativeNodeSession {
    inner: Arc<OxiumSession>,
}

#[napi]
impl NativeNodeSession {
    /// Connects asynchronously to an Android, iOS, or VirtualLoopback mobile target on napi's Tokio runtime.
    #[napi(factory)]
    pub async fn connect(
        target: Option<String>,
        config_path: Option<String>,
        serial_or_addr: Option<String>,
        report_dir: Option<String>,
    ) -> Result<Self> {
        let mut cfg = match config_path.as_deref() {
            Some(p) if Path::new(p).exists() => OxiumConfig::from_file(p)
                .map_err(|e| Error::from_reason(format!("failed to load {p}: {e}")))?,
            _ => {
                if Path::new("oxium.toml").exists() {
                    OxiumConfig::from_file("oxium.toml")
                        .map_err(|e| Error::from_reason(e.to_string()))?
                } else {
                    OxiumConfig::default()
                }
            }
        };
        if let Some(dir) = report_dir {
            cfg.reporting.output_dir = dir;
        }

        let target_dev = match target.as_deref().unwrap_or("virtual") {
            "virtual" | "loopback" => TargetDevice::VirtualLoopback,
            "android" => TargetDevice::Android {
                serial: serial_or_addr,
                abstract_socket: "oxium_agent".into(),
            },
            "ios" => {
                let addr_str = serial_or_addr.as_deref().unwrap_or("127.0.0.1:27951");
                let daemon_addr = addr_str
                    .parse()
                    .map_err(|e| Error::from_reason(format!("invalid iOS daemon addr: {e}")))?;
                TargetDevice::Ios { daemon_addr }
            }
            other => {
                return Err(Error::from_reason(format!(
                    "unknown target '{other}' (expected 'virtual', 'android', or 'ios')"
                )));
            }
        };

        let session = OxiumSession::connect(cfg, target_dev)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))?;

        Ok(Self {
            inner: Arc::new(session),
        })
    }

    #[napi(getter)]
    pub fn device_id(&self) -> String {
        self.inner.handshake().device_id.clone()
    }

    #[napi(getter)]
    pub fn proxy_url(&self) -> String {
        self.inner.proxy().proxy_url()
    }

    #[napi]
    pub async fn act_json(
        &self,
        selector_json: String,
        action_json: String,
        timeout_ms: Option<u32>,
    ) -> Result<String> {
        let selector: Selector = serde_json::from_str(&selector_json)
            .map_err(|e| Error::from_reason(format!("invalid selector json: {e}")))?;
        let action: AtomicAction = serde_json::from_str(&action_json)
            .map_err(|e| Error::from_reason(format!("invalid action json: {e}")))?;

        let resp = self
            .inner
            .act(selector, action, timeout_ms.map(u64::from))
            .await
            .map_err(|e| Error::from_reason(e.to_string()))?;

        serde_json::to_string(&resp).map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn expect_network_json(
        &self,
        expectation_json: String,
        timeout_ms: Option<u32>,
    ) -> Result<()> {
        let expectation: NetworkExpectation = serde_json::from_str(&expectation_json)
            .map_err(|e| Error::from_reason(format!("invalid network expectation json: {e}")))?;
        self.inner
            .expect_network(expectation, timeout_ms.map(u64::from))
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn screenshot(&self, save_path: Option<String>) -> Result<Buffer> {
        let png = self
            .inner
            .capture_screenshot()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))?;
        if let Some(p) = save_path {
            let path = Path::new(&p);
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent).map_err(|e| Error::from_reason(e.to_string()))?;
            }
            fs::write(path, &png).map_err(|e| Error::from_reason(e.to_string()))?;
        }
        Ok(Buffer::from(png))
    }

    #[napi]
    pub fn register_stub_json(&self, mapping_json: String) -> Result<String> {
        let mapping: WireMockMapping = serde_json::from_str(&mapping_json)
            .map_err(|e| Error::from_reason(format!("invalid wiremock mapping json: {e}")))?;
        self.inner
            .store()
            .register_dynamic_stub(mapping)
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub fn load_wiremock_dir(&self, dir_path: String) -> Result<u32> {
        let count = self
            .inner
            .store()
            .load_wiremock_dir(&dir_path)
            .map_err(|e| Error::from_reason(e.to_string()))?;
        Ok(count as u32)
    }

    #[napi]
    pub fn stub_call_count(&self, stub_id: String) -> f64 {
        self.inner.store().stub_call_count(&stub_id) as f64
    }

    #[napi]
    pub fn captured_exchanges_json(&self) -> Result<String> {
        let list = self.inner.store().captured_exchanges();
        serde_json::to_string(&list).map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub fn register_ws_channel(&self, url_path: String, host: Option<String>) -> String {
        let ch = self
            .inner
            .store()
            .ws_hub()
            .register_channel(url_path, host, true);
        ch.id.clone()
    }

    #[napi]
    pub fn ws_push_text(&self, channel_id: String, text: String) -> Result<()> {
        let ch = self
            .inner
            .store()
            .ws_hub()
            .get_channel(&channel_id)
            .ok_or_else(|| Error::from_reason(format!("unknown WebSocket channel '{channel_id}'")))?;
        ch.push_command(WsServerCommand::Text(text));
        Ok(())
    }

    #[napi]
    pub fn ws_add_auto_reply(
        &self,
        channel_id: String,
        match_substring: String,
        reply_payload: String,
    ) -> Result<()> {
        let ch = self
            .inner
            .store()
            .ws_hub()
            .get_channel(&channel_id)
            .ok_or_else(|| Error::from_reason(format!("unknown WebSocket channel '{channel_id}'")))?;
        ch.add_auto_reply(match_substring, reply_payload);
        Ok(())
    }

    #[napi]
    pub fn ws_close(&self, channel_id: String) -> Result<()> {
        let ch = self
            .inner
            .store()
            .ws_hub()
            .get_channel(&channel_id)
            .ok_or_else(|| Error::from_reason(format!("unknown WebSocket channel '{channel_id}'")))?;
        ch.push_command(WsServerCommand::Close);
        Ok(())
    }

    #[napi]
    pub fn captured_ws_frames_json(&self) -> Result<String> {
        let frames = self.inner.store().ws_hub().captured_frames();
        serde_json::to_string(&frames).map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub fn set_network_mode(&self, mode: String) -> Result<()> {
        let parsed = match mode.as_str() {
            "passthrough" => NetworkMode::Passthrough,
            "hybrid" => NetworkMode::Hybrid,
            "hermetic" => NetworkMode::Hermetic,
            other => {
                return Err(Error::from_reason(format!(
                    "invalid network mode '{other}' (expected 'passthrough', 'hybrid', or 'hermetic')"
                )));
            }
        };
        self.inner.store().set_mode(parsed);
        Ok(())
    }

    #[napi]
    pub fn reset_test_scope(&self) {
        self.inner.reset_test_scope();
    }

    #[napi]
    pub fn add_passthrough_host(&self, host_pattern: String) {
        self.inner.store().add_passthrough_host(host_pattern);
    }

    #[napi]
    pub async fn install_app(&self, app_path: String) -> Result<()> {
        self.inner
            .install_app(Path::new(&app_path))
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn launch_app(&self, app_id: Option<String>) -> Result<()> {
        self.inner
            .launch_app(app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn terminate_app(&self, app_id: Option<String>) -> Result<()> {
        self.inner
            .terminate_app(app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn clear_app_state(&self, app_id: Option<String>) -> Result<()> {
        self.inner
            .clear_app_state(app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn open_deep_link(&self, url: String) -> Result<()> {
        self.inner
            .open_deep_link(&url)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub fn begin_test(&self, test_name: String) {
        self.inner.begin_test(&test_name);
    }

    #[napi]
    pub async fn finish_test(
        &self,
        passed: bool,
        failure_message: Option<String>,
    ) -> Result<Option<String>> {
        let rec = self
            .inner
            .finish_test(passed, failure_message)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))?;
        match rec {
            Some(r) => serde_json::to_string(&r)
                .map(Some)
                .map_err(|e| Error::from_reason(e.to_string())),
            None => Ok(None),
        }
    }

    #[napi]
    pub fn flush_suite_reports(&self) -> Result<Vec<String>> {
        let paths = self
            .inner
            .flush_suite_reports()
            .map_err(|e| Error::from_reason(e.to_string()))?;
        Ok(paths
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect())
    }

    #[napi]
    pub async fn start_recording(&self) -> Result<()> {
        self.inner
            .start_recording()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn simulate_virtual_tap(&self, x: i16, y: i16) -> Result<()> {
        let Some(ctrl) = self.inner.virtual_controller().cloned() else {
            return Err(Error::from_reason(
                "simulateVirtualTap is only available on VirtualLoopback target",
            ));
        };
        ctrl.simulate_human_gesture(x, y, AtomicAction::Tap).await;
        Ok(())
    }

    #[napi]
    pub async fn stop_and_generate_recording(&self, test_name: String) -> Result<String> {
        let touches = self
            .inner
            .stop_recording()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))?;
        let exchanges = self.inner.store().captured_exchanges();
        let recorder = CausalRecorder::new(self.inner.config().network.redact_headers.clone());
        let artifacts = recorder.correlate_and_generate(&test_name, touches, exchanges);
        serde_json::to_string(&json!({
            "pytestSpecCode": artifacts.pytest_spec_code,
            "typescriptSpecCode": artifacts.typescript_spec_code,
            "wiremockMappings": artifacts.wiremock_mappings,
        }))
        .map_err(|e| Error::from_reason(e.to_string()))
    }
}
