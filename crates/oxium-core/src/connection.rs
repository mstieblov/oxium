use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use oxium_protocol::{
    AccessibilityEventRecord, ActionRequest, ActionResponse, DeviceHandshake, DisplayInfo,
    FocusInfo, FocusKind, FrameStatsRequest, FrameStatsResponse, GlobalActionKind, Opcode,
    ProtocolError, RecordedTouchEvent, RotationCommand, ServiceConfigRequest, UiArenaSnapshot,
    WaitForEventRequest, WireFrame, flags, read_frame, write_frame,
};
use parking_lot::Mutex;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use tokio::task::JoinHandle;

#[derive(Error, Debug)]
pub enum TransportError {
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("device daemon error: {0}")]
    DaemonError(String),
    #[error("rpc timed out after {0}ms")]
    Timeout(u64),
    #[error("agent stream closed unexpectedly")]
    ConnectionClosed,
    #[error("json payload decode error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Multiplexed full-duplex binary connection to an Android, iOS, or Virtual micro-daemon.
pub struct AgentConnection {
    writer: AsyncMutex<Box<dyn AsyncWrite + Send + Unpin>>,
    pending: Arc<Mutex<HashMap<u32, oneshot::Sender<WireFrame>>>>,
    recorded_touches: Arc<Mutex<Vec<RecordedTouchEvent>>>,
    a11y_events: Arc<Mutex<Vec<AccessibilityEventRecord>>>,
    next_req_id: AtomicU32,
    reader_task: JoinHandle<()>,
}

impl AgentConnection {
    pub fn new<S>(stream: S) -> Self
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        Self::new_with_host_epoch(stream, None)
    }

    /// Creates an `AgentConnection` that optionally rebases unsolicited device touch timestamps (`mono_ms`)
    /// onto the host's `session_epoch` so live Android/iOS touches share the exact clock of `MitmProxyServer`.
    pub fn new_with_host_epoch<S>(stream: S, host_epoch: Option<Instant>) -> Self
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let (mut reader, writer) = tokio::io::split(stream);
        let pending: Arc<Mutex<HashMap<u32, oneshot::Sender<WireFrame>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let recorded_touches: Arc<Mutex<Vec<RecordedTouchEvent>>> =
            Arc::new(Mutex::new(Vec::new()));
        let a11y_events: Arc<Mutex<Vec<AccessibilityEventRecord>>> =
            Arc::new(Mutex::new(Vec::new()));

        let pending_reader = Arc::clone(&pending);
        let touches_reader = Arc::clone(&recorded_touches);
        let a11y_reader = Arc::clone(&a11y_events);

        let reader_task = tokio::spawn(async move {
            while let Ok(frame) = read_frame(&mut reader).await {
                if frame.header.request_id == 0
                    && (frame.header.flags & flags::STREAM_EVENT) != 0
                {
                    match frame.header.opcode_enum() {
                        Ok(Opcode::EventTouchCaptured) => {
                            if let Ok(bytes) = frame.decode_payload()
                                && let Ok(mut ev) =
                                    serde_json::from_slice::<RecordedTouchEvent>(&bytes)
                            {
                                if let Some(epoch) = host_epoch {
                                    ev.mono_ms = epoch.elapsed().as_millis() as u64;
                                }
                                touches_reader.lock().push(ev);
                            }
                        }
                        Ok(Opcode::EventAccessibility) => {
                            if let Ok(bytes) = frame.decode_payload()
                                && let Ok(ev) =
                                    serde_json::from_slice::<AccessibilityEventRecord>(&bytes)
                            {
                                let mut q = a11y_reader.lock();
                                if q.len() >= 1024 {
                                    q.remove(0);
                                }
                                q.push(ev);
                            }
                        }
                        _ => {}
                    }
                    continue;
                }

                let tx = pending_reader.lock().remove(&frame.header.request_id);
                if let Some(sender) = tx {
                    let _ = sender.send(frame);
                }
            }
            // Wake any in-flight callers if the stream closes
            pending_reader.lock().clear();
        });

        Self {
            writer: AsyncMutex::new(Box::new(writer)),
            pending,
            recorded_touches,
            a11y_events,
            next_req_id: AtomicU32::new(1),
            reader_task,
        }
    }

    pub async fn request_raw(
        &self,
        opcode: Opcode,
        payload: &[u8],
        timeout_ms: u64,
    ) -> Result<Vec<u8>, TransportError> {
        let mut req_id = self.next_req_id.fetch_add(1, Ordering::Relaxed);
        if req_id == 0 {
            req_id = self.next_req_id.fetch_add(1, Ordering::Relaxed);
        }

        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(req_id, tx);

        let frame = WireFrame::encode(opcode, req_id, 0, payload)?;
        {
            let mut w = self.writer.lock().await;
            if let Err(e) = write_frame(&mut *w, &frame).await {
                self.pending.lock().remove(&req_id);
                return Err(TransportError::Protocol(e));
            }
        }

        let reply = match tokio::time::timeout(Duration::from_millis(timeout_ms), rx).await {
            Ok(Ok(frame)) => frame,
            Ok(Err(_)) => return Err(TransportError::ConnectionClosed),
            Err(_) => {
                self.pending.lock().remove(&req_id);
                return Err(TransportError::Timeout(timeout_ms));
            }
        };

        let decoded = reply.decode_payload()?;
        if (reply.header.flags & flags::ERROR) != 0 {
            return Err(TransportError::DaemonError(
                String::from_utf8_lossy(&decoded).into_owned(),
            ));
        }
        Ok(decoded)
    }

    pub async fn handshake(&self) -> Result<DeviceHandshake, TransportError> {
        let raw = self.request_raw(Opcode::DeviceInfo, &[], 3_000).await?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub async fn capture_arena(&self) -> Result<UiArenaSnapshot, TransportError> {
        let raw = self.request_raw(Opcode::CaptureArena, &[], 5_000).await?;
        Ok(UiArenaSnapshot::from_wire_bytes(&raw)?)
    }

    pub async fn capture_arena_for_display(
        &self,
        display_id: i32,
    ) -> Result<UiArenaSnapshot, TransportError> {
        let payload = serde_json::to_vec(&serde_json::json!({ "display_id": display_id }))?;
        let raw = self
            .request_raw(Opcode::CaptureArena, &payload, 5_000)
            .await?;
        Ok(UiArenaSnapshot::from_wire_bytes(&raw)?)
    }

    pub async fn capture_screenshot(&self) -> Result<Vec<u8>, TransportError> {
        self.request_raw(Opcode::CaptureScreenshot, &[], 5_000).await
    }

    pub async fn execute_action(
        &self,
        req: &ActionRequest,
    ) -> Result<ActionResponse, TransportError> {
        let payload = serde_json::to_vec(req)?;
        let rpc_deadline = req.timeout_ms.saturating_add(2_000);
        let raw = self
            .request_raw(Opcode::ExecuteAction, &payload, rpc_deadline)
            .await?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub async fn set_record_mode(&self, enabled: bool) -> Result<(), TransportError> {
        let byte = [u8::from(enabled)];
        let _ = self.request_raw(Opcode::SetRecordMode, &byte, 2_000).await?;
        Ok(())
    }

    pub fn take_recorded_touches(&self) -> Vec<RecordedTouchEvent> {
        std::mem::take(&mut *self.recorded_touches.lock())
    }

    pub fn take_accessibility_events(&self) -> Vec<AccessibilityEventRecord> {
        std::mem::take(&mut *self.a11y_events.lock())
    }

    pub async fn global_action(&self, action: GlobalActionKind) -> Result<bool, TransportError> {
        let payload = serde_json::to_vec(&serde_json::json!({ "action": action }))?;
        let raw = self.request_raw(Opcode::GlobalAction, &payload, 3_000).await?;
        let val: serde_json::Value = serde_json::from_slice(&raw)?;
        Ok(val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
    }

    pub async fn clear_cache(&self) -> Result<bool, TransportError> {
        let raw = self.request_raw(Opcode::ClearCache, &[], 3_000).await?;
        let val: serde_json::Value = serde_json::from_slice(&raw)?;
        Ok(val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
    }

    pub async fn find_focus(&self, kind: FocusKind) -> Result<FocusInfo, TransportError> {
        let payload = serde_json::to_vec(&serde_json::json!({ "kind": kind }))?;
        let raw = self.request_raw(Opcode::FindFocus, &payload, 3_000).await?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub async fn set_service_config(
        &self,
        config: &ServiceConfigRequest,
    ) -> Result<serde_json::Value, TransportError> {
        let payload = serde_json::to_vec(config)?;
        let raw = self
            .request_raw(Opcode::SetServiceConfig, &payload, 3_000)
            .await?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub async fn wait_for_idle(
        &self,
        idle_timeout_ms: u64,
        timeout_ms: u64,
    ) -> Result<bool, TransportError> {
        let payload = serde_json::to_vec(&serde_json::json!({
            "idle_timeout_ms": idle_timeout_ms,
            "timeout_ms": timeout_ms,
        }))?;
        let rpc_deadline = timeout_ms.saturating_add(2_000);
        let raw = self
            .request_raw(Opcode::WaitForIdle, &payload, rpc_deadline)
            .await?;
        let val: serde_json::Value = serde_json::from_slice(&raw)?;
        Ok(val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
    }

    pub async fn set_rotation(&self, rotation: RotationCommand) -> Result<bool, TransportError> {
        let payload = serde_json::to_vec(&serde_json::json!({ "rotation": rotation }))?;
        let raw = self
            .request_raw(Opcode::SetRotation, &payload, 3_000)
            .await?;
        let val: serde_json::Value = serde_json::from_slice(&raw)?;
        Ok(val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
    }

    pub async fn frame_stats(
        &self,
        req: &FrameStatsRequest,
    ) -> Result<FrameStatsResponse, TransportError> {
        let payload = serde_json::to_vec(req)?;
        let raw = self.request_raw(Opcode::FrameStats, &payload, 3_000).await?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub async fn execute_and_wait_for_event(
        &self,
        req: &WaitForEventRequest,
    ) -> Result<AccessibilityEventRecord, TransportError> {
        let payload = serde_json::to_vec(req)?;
        let rpc_deadline = req.timeout_ms.saturating_add(2_000);
        let raw = self
            .request_raw(Opcode::ExecuteAndWaitEvent, &payload, rpc_deadline)
            .await?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub async fn list_displays(&self) -> Result<Vec<DisplayInfo>, TransportError> {
        let raw = self.request_raw(Opcode::ListDisplays, &[], 3_000).await?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub async fn get_rotation(&self) -> Result<String, TransportError> {
        let raw = self.request_raw(Opcode::GetRotation, &[], 3_000).await?;
        let val: serde_json::Value = serde_json::from_slice(&raw)?;
        Ok(val
            .get("orientation")
            .and_then(|v| v.as_str())
            .unwrap_or("portrait")
            .to_owned())
    }

    pub async fn get_app_state(&self, app_id: Option<&str>) -> Result<String, TransportError> {
        let payload = serde_json::to_vec(&serde_json::json!({ "app_id": app_id }))?;
        let raw = self.request_raw(Opcode::GetAppState, &payload, 3_000).await?;
        let val: serde_json::Value = serde_json::from_slice(&raw)?;
        Ok(val
            .get("state")
            .and_then(|v| v.as_str())
            .unwrap_or("not_running")
            .to_owned())
    }

    pub async fn set_appearance(&self, dark: bool) -> Result<bool, TransportError> {
        let payload = serde_json::to_vec(&serde_json::json!({ "dark": dark }))?;
        let raw = self
            .request_raw(Opcode::SetAppearance, &payload, 3_000)
            .await?;
        let val: serde_json::Value = serde_json::from_slice(&raw)?;
        Ok(val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
    }

    pub async fn reset_permission(&self, service: &str) -> Result<bool, TransportError> {
        let payload = serde_json::to_vec(&serde_json::json!({ "service": service }))?;
        let raw = self
            .request_raw(Opcode::ResetPermission, &payload, 3_000)
            .await?;
        let val: serde_json::Value = serde_json::from_slice(&raw)?;
        Ok(val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
    }

    pub async fn set_clipboard(&self, text: &str) -> Result<bool, TransportError> {
        let payload = serde_json::to_vec(&serde_json::json!({ "text": text }))?;
        let raw = self
            .request_raw(Opcode::SetClipboard, &payload, 3_000)
            .await?;
        let val: serde_json::Value = serde_json::from_slice(&raw)?;
        Ok(val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
    }

    pub async fn get_clipboard(&self) -> Result<String, TransportError> {
        let raw = self.request_raw(Opcode::GetClipboard, &[], 3_000).await?;
        let val: serde_json::Value = serde_json::from_slice(&raw)?;
        Ok(val
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned())
    }
}

impl Drop for AgentConnection {
    fn drop(&mut self) {
        self.reader_task.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;
    use oxium_protocol::{AtomicAction, Selector};
    use super::*;

    #[tokio::test]
    async fn external_device_touch_events_rebase_daemon_uptime_onto_host_session_epoch() {
        let (host_io, mut device_io) = tokio::io::duplex(64 * 1024);
        let session_epoch = Instant::now();
        let conn = AgentConnection::new_with_host_epoch(host_io, Some(session_epoch));

        // Simulate a warm Android app_process daemon running for 10 minutes (`mono_ms = 600_000`)
        let warm_touch = RecordedTouchEvent {
            mono_ms: 600_000,
            x: 540,
            y: 900,
            action: AtomicAction::Tap,
            selector: Selector::test_id("pay_btn"),
            post_landmark: None,
        };
        let payload = serde_json::to_vec(&warm_touch).unwrap();
        let frame = WireFrame::encode(
            Opcode::EventTouchCaptured,
            0,
            flags::STREAM_EVENT,
            &payload,
        )
        .unwrap();
        write_frame(&mut device_io, &frame).await.unwrap();
        tokio::time::sleep(Duration::from_millis(15)).await;

        let captured = conn.take_recorded_touches();
        assert_eq!(captured.len(), 1);
        assert!(
            captured[0].mono_ms < 5_000,
            "expected touch mono_ms to be rebased onto host session_epoch (<5000ms), got {}",
            captured[0].mono_ms
        );
    }
}
