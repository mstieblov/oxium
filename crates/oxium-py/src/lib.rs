use std::fs;
use std::path::Path;
use std::sync::Arc;

use oxium_core::{OxiumConfig, OxiumSession, TargetDevice};
use oxium_netmock::{NetworkConditions, NetworkMode, WireMockMapping, WsServerCommand};
use oxium_protocol::{
    AccessibilityEventFilter, AtomicAction, DeviceOrientation, FocusKind, FrameStatsRequest,
    GlobalActionKind, NetworkExpectation, PlatformKind, RotationCommand, Selector,
    ServiceConfigRequest,
};
use oxium_recorder::CausalRecorder;
use pyo3::exceptions::{PyAssertionError, PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use tokio::runtime::{Builder as RuntimeBuilder, Runtime};

#[pyclass(name = "NativeSession")]
pub struct PyOxiumSession {
    rt: Arc<Runtime>,
    inner: Arc<OxiumSession>,
}

#[pymethods]
impl PyOxiumSession {
    /// Connects to an Android, iOS, or built-in VirtualLoopback mobile target.
    #[staticmethod]
    #[pyo3(signature = (target = None, config_path = None, serial_or_addr = None, report_dir = None))]
    pub fn connect(
        py: Python<'_>,
        target: Option<&str>,
        config_path: Option<&str>,
        serial_or_addr: Option<&str>,
        report_dir: Option<&str>,
    ) -> PyResult<Self> {
        let cfg = OxiumConfig::load_or_env(config_path, report_dir)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let target_dev = TargetDevice::resolve_or_env(target, serial_or_addr)
            .map_err(PyValueError::new_err)?;

        let rt = RuntimeBuilder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| PyRuntimeError::new_err(format!("tokio init failed: {e}")))?;

        let session = py
            .detach(|| rt.block_on(OxiumSession::connect(cfg, target_dev)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;

        Ok(Self {
            rt: Arc::new(rt),
            inner: Arc::new(session),
        })
    }

    #[getter]
    pub fn device_id(&self) -> String {
        self.inner.handshake().device_id.clone()
    }

    #[getter]
    pub fn platform(&self) -> String {
        match self.inner.handshake().platform {
            PlatformKind::Android => "android",
            PlatformKind::Ios => "ios",
            PlatformKind::VirtualLoopback => "virtual_loopback",
        }
        .to_owned()
    }

    #[getter]
    pub fn os_version(&self) -> String {
        self.inner.handshake().os_version.clone()
    }

    #[getter]
    pub fn screen_width(&self) -> u16 {
        self.inner.handshake().screen_width
    }

    #[getter]
    pub fn screen_height(&self) -> u16 {
        self.inner.handshake().screen_height
    }

    #[getter]
    pub fn agent_version(&self) -> String {
        self.inner.handshake().agent_version.clone()
    }

    #[getter]
    pub fn proxy_url(&self) -> String {
        self.inner.proxy().proxy_url()
    }

    /// Executes an atomic UI action (`Tap`, `TypeText`, `AssertVisible`, etc.) with GIL released.
    #[pyo3(signature = (selector_json, action_json, timeout_ms = None))]
    pub fn act_json(
        &self,
        py: Python<'_>,
        selector_json: &str,
        action_json: &str,
        timeout_ms: Option<u64>,
    ) -> PyResult<String> {
        let selector: Selector = serde_json::from_str(selector_json)
            .map_err(|e| PyValueError::new_err(format!("invalid selector json: {e}")))?;
        let action: AtomicAction = serde_json::from_str(action_json)
            .map_err(|e| PyValueError::new_err(format!("invalid action json: {e}")))?;

        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let resp = py
            .detach(|| rt.block_on(inner.act(selector, action, timeout_ms)))
            .map_err(|e| PyAssertionError::new_err(e.to_string()))?;

        serde_json::to_string(&resp).map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    /// Evaluates a Rust-backed auto-retrying network / WireMock expectation with GIL released.
    #[pyo3(signature = (expectation_json, timeout_ms = None))]
    pub fn expect_network_json(
        &self,
        py: Python<'_>,
        expectation_json: &str,
        timeout_ms: Option<u64>,
    ) -> PyResult<()> {
        let expectation: NetworkExpectation = serde_json::from_str(expectation_json)
            .map_err(|e| PyValueError::new_err(format!("invalid network expectation json: {e}")))?;
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.expect_network(expectation, timeout_ms)))
            .map_err(|e| PyAssertionError::new_err(e.to_string()))
    }

    /// Captures a live PNG screenshot from the device (and optionally saves it to `save_path`).
    #[pyo3(signature = (save_path = None))]
    pub fn screenshot<'py>(
        &self,
        py: Python<'py>,
        save_path: Option<&str>,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let png = py
            .detach(|| rt.block_on(inner.capture_screenshot()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;

        if let Some(p) = save_path {
            let path = Path::new(p);
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)
                    .map_err(|e| PyRuntimeError::new_err(format!("mkdir failed: {e}")))?;
            }
            fs::write(path, &png)
                .map_err(|e| PyRuntimeError::new_err(format!("failed to write {p}: {e}")))?;
        }
        Ok(PyBytes::new(py, &png))
    }

    /// Starts the bounded in-RAM flight-recorder ring buffer for `test_name`.
    pub fn begin_test(&self, test_name: &str) {
        self.inner.begin_test(test_name);
    }

    /// Finalizes `test_name`, flushing failure screenshots, frame ring-buffer, HAR, Perfetto trace,
    /// and UI hierarchy dumps according to `[reporting]` policies. Returns JSON `CompletedTestRecord`.
    #[pyo3(signature = (passed, failure_message = None))]
    pub fn finish_test(
        &self,
        py: Python<'_>,
        passed: bool,
        failure_message: Option<String>,
    ) -> PyResult<Option<String>> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let rec = py
            .detach(|| rt.block_on(inner.finish_test(passed, failure_message)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        match rec {
            Some(r) => serde_json::to_string(&r)
                .map(Some)
                .map_err(|e| PyRuntimeError::new_err(e.to_string())),
            None => Ok(None),
        }
    }

    /// Writes suite-level reports (`index.html`, `junit.xml`, `summary.json`) and returns written paths.
    pub fn flush_suite_reports(&self, py: Python<'_>) -> PyResult<Vec<String>> {
        let inner = Arc::clone(&self.inner);
        let paths = py
            .detach(|| inner.flush_suite_reports())
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        Ok(paths
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect())
    }

    /// Registers a dynamic WireMock JSON stub scoped to the current test.
    pub fn register_stub_json(&self, mapping_json: &str) -> PyResult<String> {
        let mapping: WireMockMapping = serde_json::from_str(mapping_json)
            .map_err(|e| PyValueError::new_err(format!("invalid wiremock mapping json: {e}")))?;
        self.inner
            .store()
            .register_dynamic_stub(mapping)
            .map_err(|e| PyValueError::new_err(e.to_string()))
    }

    pub fn load_wiremock_dir(&self, dir_path: &str) -> PyResult<usize> {
        self.inner
            .store()
            .load_wiremock_dir(dir_path)
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn stub_call_count(&self, stub_id: &str) -> u64 {
        self.inner.store().stub_call_count(stub_id)
    }

    pub fn captured_exchanges_json(&self) -> PyResult<String> {
        let list = self.inner.store().captured_exchanges();
        serde_json::to_string(&list).map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (url_path, host = None))]
    pub fn register_ws_channel(&self, url_path: &str, host: Option<&str>) -> String {
        let ch = self.inner.store().ws_hub().register_channel(
            url_path.to_owned(),
            host.map(str::to_owned),
            true,
        );
        ch.id.clone()
    }

    pub fn ws_push_text(&self, channel_id: &str, text: &str) -> PyResult<()> {
        let ch = self
            .inner
            .store()
            .ws_hub()
            .get_channel(channel_id)
            .ok_or_else(|| {
                PyValueError::new_err(format!("unknown WebSocket channel '{channel_id}'"))
            })?;
        ch.push_command(WsServerCommand::Text(text.to_owned()));
        Ok(())
    }

    pub fn ws_add_auto_reply(
        &self,
        channel_id: &str,
        match_substring: &str,
        reply_payload: &str,
    ) -> PyResult<()> {
        let ch = self
            .inner
            .store()
            .ws_hub()
            .get_channel(channel_id)
            .ok_or_else(|| {
                PyValueError::new_err(format!("unknown WebSocket channel '{channel_id}'"))
            })?;
        ch.add_auto_reply(match_substring.to_owned(), reply_payload.to_owned());
        Ok(())
    }

    pub fn ws_close(&self, channel_id: &str) -> PyResult<()> {
        let ch = self
            .inner
            .store()
            .ws_hub()
            .get_channel(channel_id)
            .ok_or_else(|| {
                PyValueError::new_err(format!("unknown WebSocket channel '{channel_id}'"))
            })?;
        ch.push_command(WsServerCommand::Close);
        Ok(())
    }

    pub fn captured_ws_frames_json(&self) -> PyResult<String> {
        let frames = self.inner.store().ws_hub().captured_frames();
        serde_json::to_string(&frames).map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn set_network_mode(&self, mode: &str) -> PyResult<()> {
        let parsed = match mode {
            "passthrough" => NetworkMode::Passthrough,
            "hybrid" => NetworkMode::Hybrid,
            "hermetic" => NetworkMode::Hermetic,
            other => {
                return Err(PyValueError::new_err(format!(
                    "invalid network mode '{other}' (expected 'passthrough', 'hybrid', or 'hermetic')"
                )));
            }
        };
        self.inner.store().set_mode(parsed);
        Ok(())
    }

    #[pyo3(signature = (offline = false, latency_ms = 0, download_kbps = None, upload_kbps = None, packet_loss_percent = 0))]
    pub fn set_network_conditions(
        &self,
        offline: bool,
        latency_ms: u64,
        download_kbps: Option<u32>,
        upload_kbps: Option<u32>,
        packet_loss_percent: u8,
    ) {
        self.inner.set_network_conditions(NetworkConditions {
            offline,
            latency_ms,
            download_kbps,
            upload_kbps,
            packet_loss_percent,
        });
    }

    pub fn clear_network_conditions(&self) {
        self.inner.clear_network_conditions();
    }

    pub fn set_appearance(&self, py: Python<'_>, mode: &str) -> PyResult<()> {
        let dark = match mode.trim().to_ascii_lowercase().as_str() {
            "dark" => true,
            "light" => false,
            other => {
                return Err(PyValueError::new_err(format!(
                    "invalid appearance '{other}' (expected 'dark' or 'light')"
                )));
            }
        };
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.set_appearance(dark)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn set_font_scale(&self, py: Python<'_>, scale: f32) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.set_font_scale(scale)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn set_locale(&self, py: Python<'_>, locale: &str) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let loc = locale.to_owned();
        py.detach(|| rt.block_on(inner.set_locale(&loc)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn set_timezone(&self, py: Python<'_>, tz: &str) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let t = tz.to_owned();
        py.detach(|| rt.block_on(inner.set_timezone(&t)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn set_location(&self, py: Python<'_>, lat: f64, lon: f64) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.set_location(lat, lon)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn clear_location(&self, py: Python<'_>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.clear_location()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (payload_json, app_id = None))]
    pub fn send_push_notification(
        &self,
        py: Python<'_>,
        payload_json: &str,
        app_id: Option<&str>,
    ) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let payload = payload_json.to_owned();
        let owned_app = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.send_push_notification(&payload, owned_app.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn open_notifications(&self, py: Python<'_>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.open_notifications()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn lock_device(&self, py: Python<'_>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.lock_device()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn unlock_device(&self, py: Python<'_>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.unlock_device()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn set_battery(&self, py: Python<'_>, level: u8, charging: bool) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.set_battery(level, charging)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (wifi = None, cellular = None, airplane = None))]
    pub fn set_connectivity(
        &self,
        py: Python<'_>,
        wifi: Option<bool>,
        cellular: Option<bool>,
        airplane: Option<bool>,
    ) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.set_connectivity(wifi, cellular, airplane)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn set_biometric_enrolled(&self, py: Python<'_>, enrolled: bool) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.set_biometric_enrolled(enrolled)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn biometric_match(&self, py: Python<'_>, success: bool) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.biometric_match(success)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn set_clipboard(&self, py: Python<'_>, text: &str) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let t = text.to_owned();
        py.detach(|| rt.block_on(inner.set_clipboard(&t)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn get_clipboard(&self, py: Python<'_>) -> PyResult<String> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.get_clipboard()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn is_keyboard_visible(&self, py: Python<'_>) -> PyResult<bool> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.is_keyboard_visible()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn hide_keyboard(&self, py: Python<'_>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.hide_keyboard()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn query_element_json(&self, py: Python<'_>, selector_json: &str) -> PyResult<String> {
        let selector: Selector = serde_json::from_str(selector_json)
            .map_err(|e| PyValueError::new_err(format!("invalid selector json: {e}")))?;
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let info = py
            .detach(|| rt.block_on(inner.query_element(&selector)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        serde_json::to_string(&info).map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn list_contexts(&self, py: Python<'_>) -> PyResult<Vec<String>> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.list_contexts()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn switch_context(&self, py: Python<'_>, context: &str) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let ctx = context.to_owned();
        py.detach(|| rt.block_on(inner.switch_context(&ctx)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (baseline_path, max_diff_ratio = 0.01))]
    pub fn compare_screenshot_baseline(
        &self,
        py: Python<'_>,
        baseline_path: &str,
        max_diff_ratio: f64,
    ) -> PyResult<f64> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let p = Path::new(baseline_path).to_path_buf();
        py.detach(|| rt.block_on(inner.compare_screenshot_baseline(&p, max_diff_ratio)))
            .map_err(|e| PyAssertionError::new_err(e.to_string()))
    }

    pub fn reset_test_scope(&self) {
        self.inner.reset_test_scope();
    }

    pub fn add_passthrough_host(&self, host_pattern: &str) {
        self.inner.store().add_passthrough_host(host_pattern);
    }

    pub fn add_idle_ignore_url(&self, pattern: &str) {
        self.inner.store().add_idle_ignore_url(pattern);
    }

    pub fn install_app(&self, py: Python<'_>, app_path: &str) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let p = Path::new(app_path).to_path_buf();
        py.detach(|| rt.block_on(inner.install_app(&p)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (app_id = None, args = None))]
    pub fn launch_app(
        &self,
        py: Python<'_>,
        app_id: Option<&str>,
        args: Option<Vec<String>>,
    ) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let owned = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.launch_app_with_args(owned.as_deref(), args.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (app_id = None))]
    pub fn terminate_app(&self, py: Python<'_>, app_id: Option<&str>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let owned = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.terminate_app(owned.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (app_id = None))]
    pub fn clear_app_state(&self, py: Python<'_>, app_id: Option<&str>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let owned = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.clear_app_state(owned.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn open_deep_link(&self, py: Python<'_>, url: &str) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let owned = url.to_owned();
        py.detach(|| rt.block_on(inner.open_deep_link(&owned)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (permission, app_id = None))]
    pub fn grant_permission(
        &self,
        py: Python<'_>,
        permission: &str,
        app_id: Option<&str>,
    ) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let perm = permission.to_owned();
        let owned_app = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.grant_permission(&perm, owned_app.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (permission, app_id = None))]
    pub fn revoke_permission(
        &self,
        py: Python<'_>,
        permission: &str,
        app_id: Option<&str>,
    ) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let perm = permission.to_owned();
        let owned_app = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.revoke_permission(&perm, owned_app.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (app_id = None, service = None))]
    pub fn reset_permissions(
        &self,
        py: Python<'_>,
        app_id: Option<&str>,
        service: Option<&str>,
    ) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let owned_app = app_id.map(str::to_owned);
        let owned_svc = service.map(str::to_owned);
        py.detach(|| rt.block_on(inner.reset_permissions(owned_app.as_deref(), owned_svc.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn set_orientation(&self, py: Python<'_>, orientation: &str) -> PyResult<()> {
        let parsed = DeviceOrientation::from_name(orientation).ok_or_else(|| {
            PyValueError::new_err(format!(
                "invalid orientation '{orientation}' (expected 'portrait', 'landscape', 'landscape_left', 'portrait_upside_down', or 'landscape_right')"
            ))
        })?;
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.set_orientation(parsed)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn get_orientation(&self, py: Python<'_>) -> PyResult<String> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let ori = py
            .detach(|| rt.block_on(inner.get_orientation()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        Ok(ori.as_snake_case().to_owned())
    }

    #[pyo3(signature = (local_path, remote_path, app_id = None))]
    pub fn push_file(
        &self,
        py: Python<'_>,
        local_path: &str,
        remote_path: &str,
        app_id: Option<&str>,
    ) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let local = Path::new(local_path).to_path_buf();
        let remote = remote_path.to_owned();
        let owned_app = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.push_file(&local, &remote, owned_app.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (remote_path, local_path, app_id = None))]
    pub fn pull_file(
        &self,
        py: Python<'_>,
        remote_path: &str,
        local_path: &str,
        app_id: Option<&str>,
    ) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let remote = remote_path.to_owned();
        let local = Path::new(local_path).to_path_buf();
        let owned_app = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.pull_file(&remote, &local, owned_app.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (local_path, remote_dir = None))]
    pub fn add_media(
        &self,
        py: Python<'_>,
        local_path: &str,
        remote_dir: Option<&str>,
    ) -> PyResult<String> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let local = Path::new(local_path).to_path_buf();
        let dir = remote_dir.map(str::to_owned);
        py.detach(|| rt.block_on(inner.add_media(&local, dir.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (duration_ms = None, app_id = None))]
    pub fn send_to_background(
        &self,
        py: Python<'_>,
        duration_ms: Option<u64>,
        app_id: Option<&str>,
    ) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let owned_app = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.send_to_background(duration_ms, owned_app.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (app_id = None))]
    pub fn activate_app(&self, py: Python<'_>, app_id: Option<&str>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let owned_app = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.activate_app(owned_app.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (app_id = None))]
    pub fn uninstall_app(&self, py: Python<'_>, app_id: Option<&str>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let owned_app = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.uninstall_app(owned_app.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (app_id = None))]
    pub fn is_app_installed(&self, py: Python<'_>, app_id: Option<&str>) -> PyResult<bool> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let owned_app = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.is_app_installed(owned_app.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (app_id = None))]
    pub fn get_app_state(&self, py: Python<'_>, app_id: Option<&str>) -> PyResult<String> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let owned_app = app_id.map(str::to_owned);
        let state = py
            .detach(|| rt.block_on(inner.get_app_state(owned_app.as_deref())))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        Ok(state.as_snake_case().to_owned())
    }

    pub fn start_recording(&self, py: Python<'_>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.start_recording()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn perform_global_action(&self, py: Python<'_>, action: &str) -> PyResult<bool> {
        let parsed = GlobalActionKind::from_name(action).ok_or_else(|| {
            PyValueError::new_err(format!("unsupported global action '{action}'"))
        })?;
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.perform_global_action(parsed)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn clear_cache(&self, py: Python<'_>) -> PyResult<bool> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.clear_cache()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (kind = "input"))]
    pub fn find_focus_json(&self, py: Python<'_>, kind: &str) -> PyResult<String> {
        let parsed = FocusKind::from_name(kind).ok_or_else(|| {
            PyValueError::new_err(format!(
                "invalid focus kind '{kind}' (expected 'input' or 'accessibility')"
            ))
        })?;
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let info = py
            .detach(|| rt.block_on(inner.find_focus(parsed)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        serde_json::to_string(&info).map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn set_service_config_json(&self, py: Python<'_>, config_json: &str) -> PyResult<String> {
        let cfg: ServiceConfigRequest = serde_json::from_str(config_json)
            .map_err(|e| PyValueError::new_err(format!("invalid service config json: {e}")))?;
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let resp = py
            .detach(|| rt.block_on(inner.set_service_config(&cfg)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        serde_json::to_string(&resp).map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (idle_timeout_ms = 250, timeout_ms = 5000))]
    pub fn wait_for_idle(
        &self,
        py: Python<'_>,
        idle_timeout_ms: u64,
        timeout_ms: u64,
    ) -> PyResult<bool> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.wait_for_idle(idle_timeout_ms, timeout_ms)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn set_rotation(&self, py: Python<'_>, rotation: &str) -> PyResult<bool> {
        let parsed = RotationCommand::from_name(rotation).ok_or_else(|| {
            PyValueError::new_err(format!("invalid rotation '{rotation}'"))
        })?;
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.set_rotation(parsed)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (op, window_id = None))]
    pub fn frame_stats_json(
        &self,
        py: Python<'_>,
        op: &str,
        window_id: Option<i32>,
    ) -> PyResult<String> {
        let req = FrameStatsRequest {
            op: op.to_owned(),
            window_id,
        };
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let resp = py
            .detach(|| rt.block_on(inner.frame_stats(&req)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        serde_json::to_string(&resp).map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (filter_json, timeout_ms = 5000, selector_json = None, action_json = None))]
    pub fn execute_and_wait_for_event_json(
        &self,
        py: Python<'_>,
        filter_json: &str,
        timeout_ms: u64,
        selector_json: Option<&str>,
        action_json: Option<&str>,
    ) -> PyResult<String> {
        let filter: AccessibilityEventFilter = serde_json::from_str(filter_json)
            .map_err(|e| PyValueError::new_err(format!("invalid event filter json: {e}")))?;
        let action_opt = match (selector_json, action_json) {
            (Some(s), Some(a)) => {
                let sel: Selector = serde_json::from_str(s)
                    .map_err(|e| PyValueError::new_err(format!("invalid selector json: {e}")))?;
                let act: AtomicAction = serde_json::from_str(a)
                    .map_err(|e| PyValueError::new_err(format!("invalid action json: {e}")))?;
                Some((sel, act, Some(timeout_ms)))
            }
            (None, None) => None,
            _ => {
                return Err(PyValueError::new_err(
                    "selector_json and action_json must both be provided or both omitted",
                ));
            }
        };
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let ev = py
            .detach(|| rt.block_on(inner.execute_and_wait_for_event(action_opt, filter, timeout_ms)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        serde_json::to_string(&ev).map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn take_accessibility_events_json(&self) -> PyResult<String> {
        let events = self.inner.take_accessibility_events();
        serde_json::to_string(&events).map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    pub fn list_displays_json(&self, py: Python<'_>) -> PyResult<String> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let displays = py
            .detach(|| rt.block_on(inner.list_displays()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        serde_json::to_string(&displays).map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (permission, user_id, app_id = None))]
    pub fn grant_permission_as_user(
        &self,
        py: Python<'_>,
        permission: &str,
        user_id: u32,
        app_id: Option<&str>,
    ) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let perm = permission.to_owned();
        let owned_app = app_id.map(str::to_owned);
        py.detach(|| {
            rt.block_on(inner.grant_permission_as_user(&perm, user_id, owned_app.as_deref()))
        })
        .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (permission, user_id, app_id = None))]
    pub fn revoke_permission_as_user(
        &self,
        py: Python<'_>,
        permission: &str,
        user_id: u32,
        app_id: Option<&str>,
    ) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let perm = permission.to_owned();
        let owned_app = app_id.map(str::to_owned);
        py.detach(|| {
            rt.block_on(inner.revoke_permission_as_user(&perm, user_id, owned_app.as_deref()))
        })
        .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    /// Simulates a physical screen tap `(x, y)` on the VirtualLoopback device for E2E recorder verification.
    pub fn simulate_virtual_tap(&self, py: Python<'_>, x: i16, y: i16) -> PyResult<()> {
        let Some(ctrl) = self.inner.virtual_controller().cloned() else {
            return Err(PyRuntimeError::new_err(
                "simulate_virtual_tap is only available on VirtualLoopback target",
            ));
        };
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(ctrl.simulate_human_gesture(x, y, AtomicAction::Tap)));
        Ok(())
    }

    /// Stops recording and returns `(pytest_spec_code, wiremock_mappings_json)` correlated on monotonic time.
    pub fn stop_and_generate_recording(
        &self,
        py: Python<'_>,
        test_name: &str,
    ) -> PyResult<(String, String)> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let touches = py
            .detach(|| rt.block_on(inner.stop_recording()))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        let exchanges = self.inner.store().captured_exchanges();
        let recorder = CausalRecorder::new(self.inner.config().network.redact_headers.clone());
        let artifacts = recorder.correlate_and_generate(test_name, touches, exchanges);
        let mappings_json = serde_json::to_string_pretty(&artifacts.wiremock_mappings)
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        Ok((artifacts.pytest_spec_code, mappings_json))
    }
}

#[pymodule]
fn _oxium(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyOxiumSession>()?;
    Ok(())
}
