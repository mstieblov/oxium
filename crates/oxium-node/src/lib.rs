use std::fs;
use std::path::Path;
use std::sync::Arc;

use napi::bindgen_prelude::*;
use napi_derive::napi;
use oxium_core::{OxiumConfig, OxiumSession, TargetDevice};
use oxium_netmock::{NetworkConditions, NetworkMode, WireMockMapping, WsServerCommand};
use oxium_protocol::{AtomicAction, DeviceOrientation, NetworkExpectation, PlatformKind, Selector};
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
        let cfg = OxiumConfig::load_or_env(config_path.as_deref(), report_dir.as_deref())
            .map_err(|e| Error::from_reason(e.to_string()))?;
        let target_dev = TargetDevice::resolve_or_env(target.as_deref(), serial_or_addr.as_deref())
            .map_err(Error::from_reason)?;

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
    pub fn platform(&self) -> String {
        match self.inner.handshake().platform {
            PlatformKind::Android => "android",
            PlatformKind::Ios => "ios",
            PlatformKind::VirtualLoopback => "virtual_loopback",
        }
        .to_owned()
    }

    #[napi(getter)]
    pub fn os_version(&self) -> String {
        self.inner.handshake().os_version.clone()
    }

    #[napi(getter)]
    pub fn screen_width(&self) -> u32 {
        u32::from(self.inner.handshake().screen_width)
    }

    #[napi(getter)]
    pub fn screen_height(&self) -> u32 {
        u32::from(self.inner.handshake().screen_height)
    }

    #[napi(getter)]
    pub fn agent_version(&self) -> String {
        self.inner.handshake().agent_version.clone()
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
    pub fn set_network_conditions(
        &self,
        offline: Option<bool>,
        latency_ms: Option<u32>,
        download_kbps: Option<u32>,
        upload_kbps: Option<u32>,
        packet_loss_percent: Option<u32>,
    ) {
        self.inner.set_network_conditions(NetworkConditions {
            offline: offline.unwrap_or(false),
            latency_ms: u64::from(latency_ms.unwrap_or(0)),
            download_kbps,
            upload_kbps,
            packet_loss_percent: packet_loss_percent.unwrap_or(0).min(100) as u8,
        });
    }

    #[napi]
    pub fn clear_network_conditions(&self) {
        self.inner.clear_network_conditions();
    }

    #[napi]
    pub async fn set_appearance(&self, mode: String) -> Result<()> {
        let dark = match mode.trim().to_ascii_lowercase().as_str() {
            "dark" => true,
            "light" => false,
            other => {
                return Err(Error::from_reason(format!(
                    "invalid appearance '{other}' (expected 'dark' or 'light')"
                )));
            }
        };
        self.inner
            .set_appearance(dark)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn set_font_scale(&self, scale: f64) -> Result<()> {
        self.inner
            .set_font_scale(scale as f32)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn set_locale(&self, locale: String) -> Result<()> {
        self.inner
            .set_locale(&locale)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn set_timezone(&self, tz: String) -> Result<()> {
        self.inner
            .set_timezone(&tz)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn set_location(&self, lat: f64, lon: f64) -> Result<()> {
        self.inner
            .set_location(lat, lon)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn clear_location(&self) -> Result<()> {
        self.inner
            .clear_location()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn send_push_notification(
        &self,
        payload_json: String,
        app_id: Option<String>,
    ) -> Result<()> {
        self.inner
            .send_push_notification(&payload_json, app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn open_notifications(&self) -> Result<()> {
        self.inner
            .open_notifications()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn lock_device(&self) -> Result<()> {
        self.inner
            .lock_device()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn unlock_device(&self) -> Result<()> {
        self.inner
            .unlock_device()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn set_battery(&self, level: u32, charging: bool) -> Result<()> {
        self.inner
            .set_battery(level.min(100) as u8, charging)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn set_connectivity(
        &self,
        wifi: Option<bool>,
        cellular: Option<bool>,
        airplane: Option<bool>,
    ) -> Result<()> {
        self.inner
            .set_connectivity(wifi, cellular, airplane)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn set_biometric_enrolled(&self, enrolled: bool) -> Result<()> {
        self.inner
            .set_biometric_enrolled(enrolled)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn biometric_match(&self, success: bool) -> Result<()> {
        self.inner
            .biometric_match(success)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn set_clipboard(&self, text: String) -> Result<()> {
        self.inner
            .set_clipboard(&text)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn get_clipboard(&self) -> Result<String> {
        self.inner
            .get_clipboard()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn is_keyboard_visible(&self) -> Result<bool> {
        self.inner
            .is_keyboard_visible()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn hide_keyboard(&self) -> Result<()> {
        self.inner
            .hide_keyboard()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn query_element_json(&self, selector_json: String) -> Result<String> {
        let selector: Selector = serde_json::from_str(&selector_json)
            .map_err(|e| Error::from_reason(format!("invalid selector json: {e}")))?;
        let info = self
            .inner
            .query_element(&selector)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))?;
        serde_json::to_string(&info).map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn list_contexts(&self) -> Result<Vec<String>> {
        self.inner
            .list_contexts()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn switch_context(&self, context: String) -> Result<()> {
        self.inner
            .switch_context(&context)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn compare_screenshot_baseline(
        &self,
        baseline_path: String,
        max_diff_ratio: Option<f64>,
    ) -> Result<f64> {
        self.inner
            .compare_screenshot_baseline(Path::new(&baseline_path), max_diff_ratio.unwrap_or(0.01))
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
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
    pub async fn grant_permission(
        &self,
        permission: String,
        app_id: Option<String>,
    ) -> Result<()> {
        self.inner
            .grant_permission(&permission, app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn revoke_permission(
        &self,
        permission: String,
        app_id: Option<String>,
    ) -> Result<()> {
        self.inner
            .revoke_permission(&permission, app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn reset_permissions(
        &self,
        app_id: Option<String>,
        service: Option<String>,
    ) -> Result<()> {
        self.inner
            .reset_permissions(app_id.as_deref(), service.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn set_orientation(&self, orientation: String) -> Result<()> {
        let parsed = DeviceOrientation::from_name(&orientation).ok_or_else(|| {
            Error::from_reason(format!("invalid orientation '{orientation}'"))
        })?;
        self.inner
            .set_orientation(parsed)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn get_orientation(&self) -> Result<String> {
        let ori = self
            .inner
            .get_orientation()
            .await
            .map_err(|e| Error::from_reason(e.to_string()))?;
        Ok(ori.as_snake_case().to_owned())
    }

    #[napi]
    pub async fn push_file(
        &self,
        local_path: String,
        remote_path: String,
        app_id: Option<String>,
    ) -> Result<()> {
        self.inner
            .push_file(Path::new(&local_path), &remote_path, app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn pull_file(
        &self,
        remote_path: String,
        local_path: String,
        app_id: Option<String>,
    ) -> Result<()> {
        self.inner
            .pull_file(&remote_path, Path::new(&local_path), app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn add_media(
        &self,
        local_path: String,
        remote_dir: Option<String>,
    ) -> Result<String> {
        self.inner
            .add_media(Path::new(&local_path), remote_dir.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn send_to_background(
        &self,
        duration_ms: Option<u32>,
        app_id: Option<String>,
    ) -> Result<()> {
        self.inner
            .send_to_background(duration_ms.map(u64::from), app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn activate_app(&self, app_id: Option<String>) -> Result<()> {
        self.inner
            .activate_app(app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn uninstall_app(&self, app_id: Option<String>) -> Result<()> {
        self.inner
            .uninstall_app(app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn is_app_installed(&self, app_id: Option<String>) -> Result<bool> {
        self.inner
            .is_app_installed(app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    #[napi]
    pub async fn get_app_state(&self, app_id: Option<String>) -> Result<String> {
        let state = self
            .inner
            .get_app_state(app_id.as_deref())
            .await
            .map_err(|e| Error::from_reason(e.to_string()))?;
        Ok(state.as_snake_case().to_owned())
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
