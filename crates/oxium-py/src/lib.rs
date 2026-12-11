use std::fs;
use std::path::Path;
use std::sync::Arc;

use oxium_core::{OxiumConfig, OxiumSession, TargetDevice};
use oxium_netmock::{NetworkMode, WireMockMapping, WsServerCommand};
use oxium_protocol::{AtomicAction, NetworkExpectation, Selector};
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
    #[pyo3(signature = (target = "virtual", config_path = None, serial_or_addr = None, report_dir = None))]
    pub fn connect(
        py: Python<'_>,
        target: &str,
        config_path: Option<&str>,
        serial_or_addr: Option<&str>,
        report_dir: Option<&str>,
    ) -> PyResult<Self> {
        let mut cfg = match config_path {
            Some(p) if Path::new(p).exists() => OxiumConfig::from_file(p)
                .map_err(|e| PyValueError::new_err(format!("failed to load {p}: {e}")))?,
            _ => {
                if Path::new("oxium.toml").exists() {
                    OxiumConfig::from_file("oxium.toml")
                        .map_err(|e| PyValueError::new_err(e.to_string()))?
                } else {
                    OxiumConfig::default()
                }
            }
        };
        if let Some(dir) = report_dir {
            cfg.reporting.output_dir = dir.to_owned();
        }

        let target_dev = match target {
            "virtual" | "loopback" => TargetDevice::VirtualLoopback,
            "android" => TargetDevice::Android {
                serial: serial_or_addr.map(str::to_owned),
                abstract_socket: "oxium_agent".into(),
            },
            "ios" => {
                let addr_str = serial_or_addr.unwrap_or("127.0.0.1:27951");
                let daemon_addr = addr_str
                    .parse()
                    .map_err(|e| PyValueError::new_err(format!("invalid iOS daemon addr: {e}")))?;
                TargetDevice::Ios { daemon_addr }
            }
            other => {
                return Err(PyValueError::new_err(format!(
                    "unknown target '{other}' (expected 'virtual', 'android', or 'ios')"
                )));
            }
        };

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

    pub fn reset_test_scope(&self) {
        self.inner.reset_test_scope();
    }

    pub fn add_passthrough_host(&self, host_pattern: &str) {
        self.inner.store().add_passthrough_host(host_pattern);
    }

    pub fn install_app(&self, py: Python<'_>, app_path: &str) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let p = Path::new(app_path).to_path_buf();
        py.detach(|| rt.block_on(inner.install_app(&p)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    #[pyo3(signature = (app_id = None))]
    pub fn launch_app(&self, py: Python<'_>, app_id: Option<&str>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        let owned = app_id.map(str::to_owned);
        py.detach(|| rt.block_on(inner.launch_app(owned.as_deref())))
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

    pub fn start_recording(&self, py: Python<'_>) -> PyResult<()> {
        let inner = Arc::clone(&self.inner);
        let rt = Arc::clone(&self.rt);
        py.detach(|| rt.block_on(inner.start_recording()))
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
