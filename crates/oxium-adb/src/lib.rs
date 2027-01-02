use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const DEFAULT_ADBD_ADDR: &str = "127.0.0.1:5037";
/// Minimum supported Android API level (Android 9 / Pie).
pub const ANDROID_MIN_SUPPORTED_API: u32 = 28;
/// Highest CI-verified Android API level (Android 16).
pub const ANDROID_MAX_TESTED_API: u32 = 36;
const ADB_SYNC_DATA_MAX: usize = 64 * 1024;

#[derive(Error, Debug)]
pub enum AdbError {
    #[error("failed to connect to adbd at {addr}: {source}")]
    Connect {
        addr: SocketAddr,
        source: std::io::Error,
    },
    #[error("adb protocol error: {0}")]
    Protocol(String),
    #[error("adb server rejected command: {0}")]
    Fail(String),
    #[error("android API {api_level} is below Oxium's minimum supported API {min_supported} (Android 9+)")]
    UnsupportedApiLevel { api_level: u32, min_supported: u32 },
    #[error("android agent socket '{socket}' did not become ready within {timeout_ms}ms")]
    AgentBootstrapTimeout { socket: String, timeout_ms: u64 },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdbDevice {
    pub serial: String,
    pub state: String,
    pub model: Option<String>,
    pub product: Option<String>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AdbRemoteStat {
    pub mode: u32,
    pub size: u32,
    pub mtime: u32,
}

/// Pure-Rust async client speaking the ADB smart-socket (`127.0.0.1:5037`) & binary `SYNC` wire protocols.
#[derive(Clone, Debug)]
pub struct AdbClient {
    server_addr: SocketAddr,
}

impl Default for AdbClient {
    fn default() -> Self {
        Self {
            server_addr: DEFAULT_ADBD_ADDR.parse().unwrap(),
        }
    }
}

impl AdbClient {
    pub fn new(server_addr: SocketAddr) -> Self {
        Self { server_addr }
    }

    pub fn server_addr(&self) -> SocketAddr {
        self.server_addr
    }

    async fn open_socket(&self) -> Result<TcpStream, AdbError> {
        let stream =
            TcpStream::connect(self.server_addr)
                .await
                .map_err(|source| AdbError::Connect {
                    addr: self.server_addr,
                    source,
                })?;
        let _ = stream.set_nodelay(true);
        Ok(stream)
    }

    async fn send_packet(stream: &mut TcpStream, cmd: &str) -> Result<(), AdbError> {
        let header = format!("{:04x}", cmd.len());
        stream.write_all(header.as_bytes()).await?;
        stream.write_all(cmd.as_bytes()).await?;
        stream.flush().await?;

        let mut status = [0u8; 4];
        stream.read_exact(&mut status).await?;
        match &status {
            b"OKAY" => Ok(()),
            b"FAIL" => {
                let msg = Self::read_length_prefixed_string(stream).await?;
                Err(AdbError::Fail(msg))
            }
            other => Err(AdbError::Protocol(format!(
                "unexpected adb status: {}",
                String::from_utf8_lossy(other)
            ))),
        }
    }

    async fn read_length_prefixed_string(stream: &mut TcpStream) -> Result<String, AdbError> {
        let mut len_hex = [0u8; 4];
        stream.read_exact(&mut len_hex).await?;
        let hex_str = std::str::from_utf8(&len_hex)
            .map_err(|_| AdbError::Protocol("invalid hex length prefix".into()))?;
        let len = usize::from_str_radix(hex_str, 16)
            .map_err(|_| AdbError::Protocol(format!("malformed hex length '{hex_str}'")))?;
        let mut buf = vec![0u8; len];
        if len > 0 {
            stream.read_exact(&mut buf).await?;
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    async fn open_sync_stream(&self, serial: &str) -> Result<TcpStream, AdbError> {
        let mut stream = self.open_socket().await?;
        Self::send_packet(&mut stream, &format!("host:transport:{serial}")).await?;
        Self::send_packet(&mut stream, "sync:").await?;
        Ok(stream)
    }

    /// Queries `host:version` from `adbd`.
    pub async fn server_version(&self) -> Result<u32, AdbError> {
        let mut stream = self.open_socket().await?;
        Self::send_packet(&mut stream, "host:version").await?;
        let ver_hex = Self::read_length_prefixed_string(&mut stream).await?;
        u32::from_str_radix(ver_hex.trim(), 16)
            .map_err(|_| AdbError::Protocol(format!("invalid version hex '{ver_hex}'")))
    }

    /// Lists connected Android Emulators and USB devices via `host:devices-l`.
    pub async fn list_devices(&self) -> Result<Vec<AdbDevice>, AdbError> {
        let mut stream = self.open_socket().await?;
        Self::send_packet(&mut stream, "host:devices-l").await?;
        let raw = Self::read_length_prefixed_string(&mut stream).await?;
        Ok(parse_devices_l(&raw))
    }

    /// Executes a non-interactive shell command on `serial` (`UID 2000` shell privilege).
    pub async fn shell(&self, serial: &str, command: &str) -> Result<String, AdbError> {
        let mut stream = self.open_socket().await?;
        Self::send_packet(&mut stream, &format!("host:transport:{serial}")).await?;
        Self::send_packet(&mut stream, &format!("shell:{command}")).await?;
        let mut out = Vec::new();
        stream.read_to_end(&mut out).await?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// Queries file metadata on device via binary ADB `SYNC STAT` (`mode == 0` when absent).
    pub async fn sync_stat(
        &self,
        serial: &str,
        remote_path: &str,
    ) -> Result<Option<AdbRemoteStat>, AdbError> {
        let mut stream = self.open_sync_stream(serial).await?;
        let path_bytes = remote_path.as_bytes();
        stream.write_all(b"STAT").await?;
        stream
            .write_all(&(path_bytes.len() as u32).to_le_bytes())
            .await?;
        stream.write_all(path_bytes).await?;
        stream.flush().await?;

        let mut resp = [0u8; 16];
        stream.read_exact(&mut resp).await?;
        let _ = stream.write_all(b"QUIT\0\0\0\0").await;

        if &resp[0..4] != b"STAT" {
            return Err(AdbError::Protocol("invalid SYNC STAT response tag".into()));
        }
        let mode = u32::from_le_bytes([resp[4], resp[5], resp[6], resp[7]]);
        let size = u32::from_le_bytes([resp[8], resp[9], resp[10], resp[11]]);
        let mtime = u32::from_le_bytes([resp[12], resp[13], resp[14], resp[15]]);
        if mode == 0 {
            Ok(None)
        } else {
            Ok(Some(AdbRemoteStat { mode, size, mtime }))
        }
    }

    /// Uploads raw bytes directly to `remote_path` using the binary ADB `SYNC SEND` sub-protocol
    /// in 64 KiB `DATA` chunks (`0` shell overhead, binary safe).
    pub async fn sync_push_bytes(
        &self,
        serial: &str,
        remote_path: &str,
        data: &[u8],
        unix_mode: u32,
    ) -> Result<(), AdbError> {
        let mut stream = self.open_sync_stream(serial).await?;
        let mode = if unix_mode == 0 { 0o100644 } else { unix_mode };
        let spec = format!("{remote_path},{mode}");
        stream.write_all(b"SEND").await?;
        stream.write_all(&(spec.len() as u32).to_le_bytes()).await?;
        stream.write_all(spec.as_bytes()).await?;

        for chunk in data.chunks(ADB_SYNC_DATA_MAX) {
            stream.write_all(b"DATA").await?;
            stream
                .write_all(&(chunk.len() as u32).to_le_bytes())
                .await?;
            stream.write_all(chunk).await?;
        }

        let mtime = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as u32;
        stream.write_all(b"DONE").await?;
        stream.write_all(&mtime.to_le_bytes()).await?;
        stream.flush().await?;

        let mut reply_hdr = [0u8; 8];
        stream.read_exact(&mut reply_hdr).await?;
        let tag = &reply_hdr[0..4];
        let msg_len =
            u32::from_le_bytes([reply_hdr[4], reply_hdr[5], reply_hdr[6], reply_hdr[7]]) as usize;

        let result = match tag {
            b"OKAY" => Ok(()),
            b"FAIL" => {
                let mut err_buf = vec![0u8; msg_len];
                if msg_len > 0 {
                    stream.read_exact(&mut err_buf).await?;
                }
                Err(AdbError::Fail(
                    String::from_utf8_lossy(&err_buf).into_owned(),
                ))
            }
            other => Err(AdbError::Protocol(format!(
                "unexpected SYNC SEND status: {}",
                String::from_utf8_lossy(other)
            ))),
        };
        let _ = stream.write_all(b"QUIT\0\0\0\0").await;
        result
    }

    /// Pushes `data` to `remote_path` ONLY if `SYNC STAT` reports the file is missing or differs in byte size (`0ms` warm check).
    pub async fn sync_push_if_missing(
        &self,
        serial: &str,
        remote_path: &str,
        data: &[u8],
        unix_mode: u32,
    ) -> Result<bool, AdbError> {
        if let Some(st) = self.sync_stat(serial, remote_path).await?
            && st.size as usize == data.len()
        {
            return Ok(false);
        }
        self.sync_push_bytes(serial, remote_path, data, unix_mode)
            .await?;
        Ok(true)
    }

    /// Downloads a remote file from the Android device via binary ADB `SYNC RECV`.
    pub async fn sync_pull_bytes(
        &self,
        serial: &str,
        remote_path: &str,
    ) -> Result<Vec<u8>, AdbError> {
        let mut stream = self.open_sync_stream(serial).await?;
        let path_bytes = remote_path.as_bytes();
        stream.write_all(b"RECV").await?;
        stream
            .write_all(&(path_bytes.len() as u32).to_le_bytes())
            .await?;
        stream.write_all(path_bytes).await?;
        stream.flush().await?;

        let mut out = Vec::new();
        let mut hdr = [0u8; 8];
        loop {
            stream.read_exact(&mut hdr).await?;
            let tag = &hdr[0..4];
            let chunk_len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
            match tag {
                b"DATA" => {
                    let cur = out.len();
                    out.resize(cur + chunk_len, 0);
                    stream.read_exact(&mut out[cur..cur + chunk_len]).await?;
                }
                b"DONE" => break,
                b"FAIL" => {
                    let mut err_buf = vec![0u8; chunk_len];
                    if chunk_len > 0 {
                        stream.read_exact(&mut err_buf).await?;
                    }
                    let _ = stream.write_all(b"QUIT\0\0\0\0").await;
                    return Err(AdbError::Fail(
                        String::from_utf8_lossy(&err_buf).into_owned(),
                    ));
                }
                other => {
                    let _ = stream.write_all(b"QUIT\0\0\0\0").await;
                    return Err(AdbError::Protocol(format!(
                        "unexpected SYNC RECV tag: {}",
                        String::from_utf8_lossy(other)
                    )));
                }
            }
        }
        let _ = stream.write_all(b"QUIT\0\0\0\0").await;
        Ok(out)
    }

    /// Checks whether the content-addressed `oxium-agent-<sha256>.dex` is already present on the device.
    pub async fn is_agent_dex_current(&self, serial: &str, dex: &[u8]) -> Result<bool, AdbError> {
        if dex.is_empty() {
            return Ok(true);
        }
        let remote_dex = content_addressed_dex_path(dex);
        Ok(self
            .sync_stat(serial, &remote_dex)
            .await?
            .is_some_and(|st| st.size as usize == dex.len()))
    }

    /// Pushes `dex` if missing, stops any stale `dev.oxium.agent.Main` instance, and spawns `app_process` in background.
    pub async fn spawn_agent_daemon(
        &self,
        serial: &str,
        dex: &[u8],
        abstract_name: &str,
        replace_existing: bool,
    ) -> Result<(), AdbError> {
        let remote_dex = content_addressed_dex_path(dex);
        self.sync_push_if_missing(serial, &remote_dex, dex, 0o100644)
            .await?;
        if replace_existing {
            // Run `pkill` in a separate `shell` invocation anchored to `^app_process` so `/system/bin/sh -c` never self-matches!
            let kill_cmd = format!(
                "pkill -f '^app_process .*dev\\.oxium\\.agent\\.Main.*--socket {abstract_name}' >/dev/null 2>&1 || pkill -f '^app_process .*dev\\.oxium\\.agent\\.Main' >/dev/null 2>&1 || true; sleep 0.35"
            );
            let _ = self.shell(serial, &kill_cmd).await;
        }
        let launch = build_app_process_launch_cmd(&remote_dex, abstract_name);
        let bg_cmd = format!(
            "if command -v setsid >/dev/null 2>&1; then setsid env {launch} </dev/null >/dev/null 2>&1 & else nohup env {launch} </dev/null >/dev/null 2>&1 & fi; sleep 0.3"
        );
        let _ = self.shell(serial, &bg_cmd).await?;
        Ok(())
    }

    /// Ensures the content-addressed `oxium-agent-<sha256>.dex` is pushed, launches `app_process` in
    /// the background if `localabstract:<abstract_name>` is not already listening, and connects!
    pub async fn ensure_agent_daemon_running(
        &self,
        serial: &str,
        dex_bytes: Option<&[u8]>,
        abstract_name: &str,
        ready_timeout_ms: u64,
    ) -> Result<TcpStream, AdbError> {
        if let Ok(existing) = self
            .connect_agent_abstract_socket(serial, abstract_name)
            .await
        {
            return Ok(existing);
        }

        if let Some(dex) = dex_bytes
            && !dex.is_empty()
        {
            self.spawn_agent_daemon(serial, dex, abstract_name, false)
                .await?;
        }

        let started = Instant::now();
        let budget = Duration::from_millis(ready_timeout_ms.max(100));
        loop {
            match self
                .connect_agent_abstract_socket(serial, abstract_name)
                .await
            {
                Ok(stream) => return Ok(stream),
                Err(_) if started.elapsed() < budget => {
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
                Err(_) => {
                    return Err(AdbError::AgentBootstrapTimeout {
                        socket: abstract_name.to_owned(),
                        timeout_ms: ready_timeout_ms,
                    });
                }
            }
        }
    }

    /// Configures `adb reverse tcp:<device_port> tcp:<host_port>` so the app routes straight into Oxium's MITM proxy.
    pub async fn setup_reverse_proxy_tunnel(
        &self,
        serial: &str,
        device_port: u16,
        host_port: u16,
    ) -> Result<(), AdbError> {
        let mut stream = self.open_socket().await?;
        Self::send_packet(&mut stream, &format!("host:transport:{serial}")).await?;
        Self::send_packet(
            &mut stream,
            &format!("reverse:forward:tcp:{device_port};tcp:{host_port}"),
        )
        .await?;
        Ok(())
    }

    /// Removes a reverse port tunnel during session teardown.
    pub async fn remove_reverse_proxy_tunnel(
        &self,
        serial: &str,
        device_port: u16,
    ) -> Result<(), AdbError> {
        let mut stream = self.open_socket().await?;
        Self::send_packet(&mut stream, &format!("host:transport:{serial}")).await?;
        Self::send_packet(
            &mut stream,
            &format!("reverse:killforward:tcp:{device_port}"),
        )
        .await?;
        Ok(())
    }

    /// Disables Android window, transition, and animator scales for zero-animation CI determinism.
    pub async fn disable_system_animations(&self, serial: &str) -> Result<(), AdbError> {
        let cmd = "settings put global window_animation_scale 0.0 && \
                   settings put global transition_animation_scale 0.0 && \
                   settings put global animator_duration_scale 0.0";
        let _ = self.shell(serial, cmd).await?;
        Ok(())
    }

    /// Sets or clears Android's global HTTP proxy (`127.0.0.1:<device_port>` over `adb reverse`).
    pub async fn configure_global_http_proxy(
        &self,
        serial: &str,
        device_port: Option<u16>,
    ) -> Result<(), AdbError> {
        let cmd = match device_port {
            Some(port) => format!("settings put global http_proxy 127.0.0.1:{port}"),
            None => "settings put global http_proxy :0".to_owned(),
        };
        let _ = self.shell(serial, &cmd).await?;
        Ok(())
    }

    /// Installs an APK via binary `SYNC SEND` + `pm install -r -g` (auto-granting runtime permissions for CI).
    pub async fn install_apk(&self, serial: &str, host_apk_path: &Path) -> Result<(), AdbError> {
        let apk_bytes = fs::read(host_apk_path)?;
        let remote_tmp = format!("/data/local/tmp/oxium-install-{}.apk", std::process::id());
        self.sync_push_bytes(serial, &remote_tmp, &apk_bytes, 0o100644)
            .await?;
        let out = self
            .shell(
                serial,
                &format!("pm install -r -g '{remote_tmp}'; rm -f '{remote_tmp}'"),
            )
            .await?;
        if !out.contains("Success") {
            return Err(AdbError::Fail(format!(
                "pm install failed: {}",
                out.trim()
            )));
        }
        Ok(())
    }

    /// Cold-launches or brings `package` to foreground via Android's `LAUNCHER` intent.
    pub async fn launch_app(&self, serial: &str, package: &str) -> Result<(), AdbError> {
        self.launch_app_with_args(serial, package, &[]).await
    }

    /// Cold-launches `package` with optional `am start` intent extras / flags (e.g. `["--ez", "fake_ads", "true"]`).
    /// When `args` is empty, uses `monkey` launcher dispatch for zero-config foreground launch.
    pub async fn launch_app_with_args(
        &self,
        serial: &str,
        package: &str,
        args: &[String],
    ) -> Result<(), AdbError> {
        let clean_pkg = sanitize_shell_token(package);
        let cmd = if args.is_empty() {
            format!("monkey -p '{clean_pkg}' -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1")
        } else {
            let escaped_args = args
                .iter()
                .map(|a| format!("'{}'", a.replace('\'', "'\\''")))
                .collect::<Vec<_>>()
                .join(" ");
            format!(
                "COMP=$(cmd package resolve-activity --brief '{clean_pkg}' | tail -n 1 | tr -d '\\r'); \
                 if [ -n \"$COMP\" ] && [ \"$COMP\" != \"No activity found\" ]; then \
                   am start -S -W -n \"$COMP\" {escaped_args}; \
                 else \
                   monkey -p '{clean_pkg}' -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1; \
                 fi"
            )
        };
        let _ = self.shell(serial, &cmd).await?;
        Ok(())
    }

    /// Returns a bounded tail of recent `logcat` lines relevant to `dev.oxium.agent`, `UiAutomation`,
    /// or `adbd` so bootstrap failures surface the real root cause.
    pub async fn agent_logcat_tail(&self, serial: &str, max_lines: usize) -> Option<String> {
        let n = max_lines.clamp(1, 20);
        let cmd = format!(
            "logcat -d -t 80 2>/dev/null | grep -iE 'oxium|UiAutomation|AndroidRuntime|adbd' | tail -n {n} || true"
        );
        let out = self.shell(serial, &cmd).await.ok()?;
        let trimmed = out.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    }

    /// Force-stops `package` (`am force-stop`).
    pub async fn terminate_app(&self, serial: &str, package: &str) -> Result<(), AdbError> {
        let clean_pkg = sanitize_shell_token(package);
        let _ = self
            .shell(serial, &format!("am force-stop '{clean_pkg}'"))
            .await?;
        Ok(())
    }

    /// Wipes app storage, preferences, and databases (`pm clear <package>`) for clean per-test state.
    pub async fn clear_app_state(&self, serial: &str, package: &str) -> Result<(), AdbError> {
        let clean_pkg = sanitize_shell_token(package);
        let out = self
            .shell(serial, &format!("pm clear '{clean_pkg}'"))
            .await?;
        if out.contains("Failed") {
            return Err(AdbError::Fail(format!(
                "pm clear failed for {clean_pkg}: {}",
                out.trim()
            )));
        }
        Ok(())
    }

    /// Opens a custom URI scheme (`myapp://...`), Universal/App Link (`https://...`), or Expo Go route (`exp://.../--/...`).
    pub async fn open_deep_link(
        &self,
        serial: &str,
        url: &str,
        package: Option<&str>,
    ) -> Result<(), AdbError> {
        let safe_url = url.replace('\'', "%27");
        let cmd = match package.filter(|p| !p.is_empty()) {
            Some(pkg) => {
                let clean_pkg = sanitize_shell_token(pkg);
                format!(
                    "am start -W -a android.intent.action.VIEW -c android.intent.category.BROWSABLE -d '{safe_url}' '{clean_pkg}'"
                )
            }
            None => format!(
                "am start -W -a android.intent.action.VIEW -c android.intent.category.BROWSABLE -d '{safe_url}'"
            ),
        };
        let _ = self.shell(serial, &cmd).await?;
        Ok(())
    }

    /// Grants a runtime Android permission (`pm grant <package> <permission>`).
    pub async fn grant_permission(
        &self,
        serial: &str,
        package: &str,
        permission: &str,
    ) -> Result<(), AdbError> {
        let clean_pkg = sanitize_shell_token(package);
        let clean_perm = sanitize_shell_token(permission);
        let out = self
            .shell(serial, &format!("pm grant '{clean_pkg}' '{clean_perm}'"))
            .await?;
        let trimmed = out.trim();
        if trimmed.contains("Exception") || trimmed.contains("Failure") || trimmed.contains("Error") {
            return Err(AdbError::Fail(format!(
                "pm grant failed for {clean_pkg} {clean_perm}: {trimmed}"
            )));
        }
        Ok(())
    }

    /// Revokes a runtime Android permission (`pm revoke <package> <permission>`).
    pub async fn revoke_permission(
        &self,
        serial: &str,
        package: &str,
        permission: &str,
    ) -> Result<(), AdbError> {
        let clean_pkg = sanitize_shell_token(package);
        let clean_perm = sanitize_shell_token(permission);
        let out = self
            .shell(serial, &format!("pm revoke '{clean_pkg}' '{clean_perm}'"))
            .await?;
        let trimmed = out.trim();
        if trimmed.contains("Exception") || trimmed.contains("Failure") || trimmed.contains("Error") {
            return Err(AdbError::Fail(format!(
                "pm revoke failed for {clean_pkg} {clean_perm}: {trimmed}"
            )));
        }
        Ok(())
    }

    /// Grants a runtime Android permission for a specific user / work profile (`pm grant --user <uid>`).
    pub async fn grant_permission_as_user(
        &self,
        serial: &str,
        package: &str,
        permission: &str,
        user_id: u32,
    ) -> Result<(), AdbError> {
        let clean_pkg = sanitize_shell_token(package);
        let clean_perm = sanitize_shell_token(permission);
        let out = self
            .shell(
                serial,
                &format!("pm grant --user {user_id} '{clean_pkg}' '{clean_perm}'"),
            )
            .await?;
        let trimmed = out.trim();
        if trimmed.contains("Exception") || trimmed.contains("Failure") || trimmed.contains("Error") {
            return Err(AdbError::Fail(format!(
                "pm grant --user {user_id} failed for {clean_pkg} {clean_perm}: {trimmed}"
            )));
        }
        Ok(())
    }

    /// Revokes a runtime Android permission for a specific user / work profile (`pm revoke --user <uid>`).
    pub async fn revoke_permission_as_user(
        &self,
        serial: &str,
        package: &str,
        permission: &str,
        user_id: u32,
    ) -> Result<(), AdbError> {
        let clean_pkg = sanitize_shell_token(package);
        let clean_perm = sanitize_shell_token(permission);
        let out = self
            .shell(
                serial,
                &format!("pm revoke --user {user_id} '{clean_pkg}' '{clean_perm}'"),
            )
            .await?;
        let trimmed = out.trim();
        if trimmed.contains("Exception") || trimmed.contains("Failure") || trimmed.contains("Error") {
            return Err(AdbError::Fail(format!(
                "pm revoke --user {user_id} failed for {clean_pkg} {clean_perm}: {trimmed}"
            )));
        }
        Ok(())
    }

    /// Resets all runtime permissions for `package` (`pm reset-permissions -p <package>`).
    pub async fn reset_permissions(&self, serial: &str, package: &str) -> Result<(), AdbError> {
        let clean_pkg = sanitize_shell_token(package);
        let out = self
            .shell(
                serial,
                &format!("pm reset-permissions -p '{clean_pkg}' 2>&1 || true"),
            )
            .await?;
        let trimmed = out.trim();
        if trimmed.contains("SecurityException") {
            return Err(AdbError::Fail(format!(
                "pm reset-permissions failed for {clean_pkg}: {trimmed}"
            )));
        }
        Ok(())
    }

    /// Locks auto-rotation off and sets `settings put system user_rotation` (`0..=3`).
    pub async fn set_orientation(&self, serial: &str, user_rotation: u8) -> Result<(), AdbError> {
        let rot = user_rotation.min(3);
        let _ = self
            .shell(
                serial,
                &format!(
                    "settings put system accelerometer_rotation 0 && settings put system user_rotation {rot}"
                ),
            )
            .await?;
        Ok(())
    }

    /// Reads the current `user_rotation` setting (`0..=3`), defaulting to `0` if unset.
    pub async fn get_orientation(&self, serial: &str) -> Result<u8, AdbError> {
        let out = self
            .shell(serial, "settings get system user_rotation")
            .await?;
        let trimmed = out.trim();
        if trimmed.is_empty() || trimmed == "null" {
            return Ok(0);
        }
        trimmed.parse::<u8>().map(|v| v.min(3)).map_err(|_| {
            AdbError::Protocol(format!("invalid user_rotation response '{trimmed}'"))
        })
    }

    /// Pushes a media file (image/video) onto `/sdcard/Pictures/` (or `remote_dir`) via `SYNC SEND`
    /// and notifies Android's MediaStore so gallery/photo pickers see it immediately.
    pub async fn add_media(
        &self,
        serial: &str,
        local_path: &Path,
        remote_dir: Option<&str>,
    ) -> Result<String, AdbError> {
        let bytes = fs::read(local_path)?;
        let file_name = local_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| AdbError::Protocol("media path has no valid UTF-8 filename".to_owned()))?;
        let clean_name = sanitize_shell_token(file_name);
        let dir = remote_dir
            .filter(|d| !d.is_empty())
            .unwrap_or("/sdcard/Pictures");
        let clean_dir = dir.trim_end_matches('/');
        if clean_dir.contains('\0')
            || clean_dir
                .split('/')
                .any(|seg| seg == "..")
        {
            return Err(AdbError::Protocol(format!(
                "invalid remote_dir '{dir}': path traversal or NUL byte rejected"
            )));
        }
        let remote_path = format!("{clean_dir}/{clean_name}");
        self.sync_push_bytes(serial, &remote_path, &bytes, 0o644)
            .await?;
        let _ = self
            .shell(
                serial,
                &format!(
                    "am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d {} >/dev/null 2>&1 || true",
                    shell_single_quote(&format!("file://{remote_path}"))
                ),
            )
            .await?;
        Ok(remote_path)
    }

    /// Uninstalls `package` (`pm uninstall <package>`).
    pub async fn uninstall_app(&self, serial: &str, package: &str) -> Result<(), AdbError> {
        let clean_pkg = sanitize_shell_token(package);
        let out = self
            .shell(serial, &format!("pm uninstall '{clean_pkg}'"))
            .await?;
        let trimmed = out.trim();
        if trimmed.contains("Failure") && !trimmed.contains("DELETE_FAILED_INTERNAL_ERROR") {
            return Err(AdbError::Fail(format!(
                "pm uninstall failed for {clean_pkg}: {trimmed}"
            )));
        }
        Ok(())
    }

    /// Returns `true` if `package` is installed on the device.
    pub async fn is_app_installed(&self, serial: &str, package: &str) -> Result<bool, AdbError> {
        let clean_pkg = sanitize_shell_token(package);
        let out = self
            .shell(serial, &format!("pm list packages '{clean_pkg}'"))
            .await?;
        let needle = format!("package:{clean_pkg}");
        Ok(out.lines().any(|line| line.trim() == needle))
    }

    /// Presses the Home key (`KEYCODE_HOME`) to send the active app to the background.
    pub async fn send_to_background(&self, serial: &str) -> Result<(), AdbError> {
        let _ = self.shell(serial, "input keyevent 3").await?;
        Ok(())
    }

    /// Inspects installation, process, and foreground activity status for `package`.
    /// Returns `"not_installed"`, `"not_running"`, `"running_in_background"`, or `"running_in_foreground"`.
    pub async fn get_app_state(
        &self,
        serial: &str,
        package: &str,
    ) -> Result<&'static str, AdbError> {
        if !self.is_app_installed(serial, package).await? {
            return Ok("not_installed");
        }
        let clean_pkg = sanitize_shell_token(package);
        let pid_out = self
            .shell(serial, &format!("pidof '{clean_pkg}' 2>/dev/null || true"))
            .await?;
        if pid_out.trim().is_empty() {
            return Ok("not_running");
        }
        let act_out = self
            .shell(
                serial,
                "dumpsys activity activities 2>/dev/null | grep -E 'topResumedActivity|mResumedActivity' | head -n 4 || true",
            )
            .await?;
        if act_out.contains(&format!("{clean_pkg}/")) || act_out.contains(&clean_pkg) {
            Ok("running_in_foreground")
        } else {
            Ok("running_in_background")
        }
    }

    /// Sets system dark/light UI mode (`cmd uimode night yes|no`).
    pub async fn set_appearance(&self, serial: &str, dark: bool) -> Result<(), AdbError> {
        let mode = if dark { "yes" } else { "no" };
        let _ = self
            .shell(serial, &format!("cmd uimode night {mode}"))
            .await?;
        Ok(())
    }

    /// Sets system accessibility font scale (e.g. `1.0`, `1.3`, `2.0`).
    pub async fn set_font_scale(&self, serial: &str, scale: f32) -> Result<(), AdbError> {
        let clamped = scale.clamp(0.5, 3.0);
        let _ = self
            .shell(
                serial,
                &format!("settings put system font_scale {clamped:.2}"),
            )
            .await?;
        Ok(())
    }

    /// Sets device locale (`persist.sys.locale`) and broadcasts `LOCALE_CHANGED` (best-effort on userdebug/emulators).
    pub async fn set_locale(&self, serial: &str, locale: &str) -> Result<(), AdbError> {
        let clean = sanitize_shell_token(locale);
        let _ = self
            .shell(
                serial,
                &format!(
                    "setprop persist.sys.locale '{clean}' && am broadcast -a android.intent.action.LOCALE_CHANGED >/dev/null 2>&1 || true"
                ),
            )
            .await?;
        Ok(())
    }

    /// Sets device timezone (`cmd alarm set-timezone` / `persist.sys.timezone`).
    pub async fn set_timezone(&self, serial: &str, tz: &str) -> Result<(), AdbError> {
        let clean = sanitize_shell_token(tz);
        let _ = self
            .shell(
                serial,
                &format!("cmd alarm set-timezone '{clean}' || setprop persist.sys.timezone '{clean}'"),
            )
            .await?;
        Ok(())
    }

    /// Expands the Android notification shade (`cmd statusbar expand-notifications`).
    pub async fn open_notifications(&self, serial: &str) -> Result<(), AdbError> {
        let _ = self
            .shell(serial, "cmd statusbar expand-notifications")
            .await?;
        Ok(())
    }

    /// Locks the screen (`KEYCODE_SLEEP`).
    pub async fn lock_device(&self, serial: &str) -> Result<(), AdbError> {
        let _ = self.shell(serial, "input keyevent 223").await?;
        Ok(())
    }

    /// Wakes and dismisses the keyguard (`KEYCODE_WAKEUP` + `wm dismiss-keyguard`).
    pub async fn unlock_device(&self, serial: &str) -> Result<(), AdbError> {
        let _ = self
            .shell(serial, "input keyevent 224 && wm dismiss-keyguard")
            .await?;
        Ok(())
    }

    /// Overrides battery percentage (`0..=100`) and charging state via `dumpsys battery`.
    pub async fn set_battery(
        &self,
        serial: &str,
        level: u8,
        charging: bool,
    ) -> Result<(), AdbError> {
        let lvl = level.min(100);
        let status = if charging { 2 } else { 3 };
        let ac = if charging { 1 } else { 0 };
        let _ = self
            .shell(
                serial,
                &format!(
                    "dumpsys battery set level {lvl} && dumpsys battery set status {status} && dumpsys battery set ac {ac}"
                ),
            )
            .await?;
        Ok(())
    }

    /// Toggles Wi-Fi, cellular data, and airplane mode on Android.
    pub async fn set_connectivity(
        &self,
        serial: &str,
        wifi: Option<bool>,
        cellular: Option<bool>,
        airplane: Option<bool>,
    ) -> Result<(), AdbError> {
        if let Some(ap) = airplane {
            let val = if ap { 1 } else { 0 };
            let bool_str = if ap { "true" } else { "false" };
            let _ = self
                .shell(
                    serial,
                    &format!(
                        "settings put global airplane_mode_on {val} && am broadcast -a android.intent.action.AIRPLANE_MODE --ez state {bool_str} >/dev/null 2>&1 || true"
                    ),
                )
                .await?;
        }
        if let Some(w) = wifi {
            let verb = if w { "enable" } else { "disable" };
            let _ = self.shell(serial, &format!("svc wifi {verb}")).await?;
        }
        if let Some(c) = cellular {
            let verb = if c { "enable" } else { "disable" };
            let _ = self.shell(serial, &format!("svc data {verb}")).await?;
        }
        Ok(())
    }

    /// Simulates a fingerprint biometric touch on Android (`cmd fingerprint` / `emu` fallback).
    pub async fn biometric_match(&self, serial: &str, finger_id: u32) -> Result<(), AdbError> {
        let _ = self
            .shell(serial, &format!("cmd fingerprint touch {finger_id} 2>&1 || true"))
            .await?;
        Ok(())
    }

    /// Lists active Android WebView CDP Unix abstract sockets (`@webview_devtools_remote_<pid>`).
    pub async fn list_webview_sockets(&self, serial: &str) -> Result<Vec<String>, AdbError> {
        let out = self
            .shell(serial, "cat /proc/net/unix 2>/dev/null || true")
            .await?;
        let mut sockets = Vec::new();
        for line in out.lines() {
            if let Some(idx) = line.find("@webview_devtools_remote_") {
                let name = line[idx + 1..].trim().to_owned();
                if !name.is_empty() && !sockets.contains(&name) {
                    sockets.push(name);
                }
            }
        }
        Ok(sockets)
    }

    /// Starts hardware-accelerated Android `screenrecord` into `remote_mp4_path` in the background.
    pub async fn start_screen_recording(
        &self,
        serial: &str,
        remote_mp4_path: &str,
        time_limit_secs: u32,
    ) -> Result<(), AdbError> {
        if remote_mp4_path.is_empty()
            || remote_mp4_path.contains('\0')
            || remote_mp4_path.split('/').any(|seg| seg == "..")
        {
            return Err(AdbError::Protocol(format!(
                "invalid remote_mp4_path '{remote_mp4_path}'"
            )));
        }
        let limit = time_limit_secs.clamp(5, 180);
        let escaped = shell_single_quote(remote_mp4_path);
        let cmd = format!(
            "rm -f {escaped} && nohup screenrecord --bit-rate 4000000 --time-limit {limit} {escaped} >/dev/null 2>&1 </dev/null &"
        );
        let _ = self.shell(serial, &cmd).await?;
        Ok(())
    }

    /// Gracefully stops `screenrecord` (`SIGINT` so MP4 `moov` atom flushes), pulls `.mp4` bytes via `SYNC RECV`, and deletes remote temp file.
    pub async fn stop_and_pull_screen_recording(
        &self,
        serial: &str,
        remote_mp4_path: &str,
    ) -> Result<Vec<u8>, AdbError> {
        if remote_mp4_path.is_empty()
            || remote_mp4_path.contains('\0')
            || remote_mp4_path.split('/').any(|seg| seg == "..")
        {
            return Err(AdbError::Protocol(format!(
                "invalid remote_mp4_path '{remote_mp4_path}'"
            )));
        }
        let escaped = shell_single_quote(remote_mp4_path);
        let _ = self
            .shell(serial, "pkill -SIGINT screenrecord || killall -2 screenrecord || true")
            .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mp4 = self.sync_pull_bytes(serial, remote_mp4_path).await?;
        let _ = self
            .shell(serial, &format!("rm -f {escaped}"))
            .await;
        Ok(mp4)
    }

    /// Opens a persistent raw binary stream directly to the on-device `app_process` micro-daemon's Unix abstract socket.
    pub async fn connect_agent_abstract_socket(
        &self,
        serial: &str,
        abstract_name: &str,
    ) -> Result<TcpStream, AdbError> {
        let mut stream = self.open_socket().await?;
        Self::send_packet(&mut stream, &format!("host:transport:{serial}")).await?;
        Self::send_packet(&mut stream, &format!("localabstract:{abstract_name}")).await?;
        Ok(stream)
    }

    /// Reads `ro.build.version.sdk` from the target Android device.
    pub async fn device_sdk_int(&self, serial: &str) -> Result<u32, AdbError> {
        let raw = self.shell(serial, "getprop ro.build.version.sdk").await?;
        let trimmed = raw.trim();
        trimmed.parse::<u32>().map_err(|_| {
            AdbError::Protocol(format!(
                "invalid ro.build.version.sdk response '{trimmed}'"
            ))
        })
    }

    /// Installs Oxium's MITM Root CA into the Android system trust store on rooted / `userdebug`
    /// emulators & devices (supports both API 28–33 `/system/etc/security/cacerts` and API 34+
    /// Conscrypt APEX `/apex/com.android.conscrypt/cacerts` via tmpfs bind-mount overlay).
    ///
    /// `cert_subject_hash` must be the OpenSSL old-style 8-hex-char subject hash (e.g. `"9a5ba575"`),
    /// producing `<hash>.0` inside the system CA directory.
    pub async fn install_system_mitm_ca(
        &self,
        serial: &str,
        ca_pem_bytes: &[u8],
        cert_subject_hash: &str,
    ) -> Result<u32, AdbError> {
        let api_level = self.device_sdk_int(serial).await?;
        if api_level < ANDROID_MIN_SUPPORTED_API {
            return Err(AdbError::UnsupportedApiLevel {
                api_level,
                min_supported: ANDROID_MIN_SUPPORTED_API,
            });
        }

        let clean_hash = sanitize_shell_token(cert_subject_hash);
        if clean_hash.is_empty() {
            return Err(AdbError::Protocol(
                "cert_subject_hash must not be empty".to_owned(),
            ));
        }
        let cert_filename = if clean_hash.ends_with(".0") {
            clean_hash
        } else {
            format!("{clean_hash}.0")
        };

        let remote_pem = "/data/local/tmp/oxium_mitm_ca.pem";
        self.sync_push_bytes(serial, remote_pem, ca_pem_bytes, 0o644)
            .await?;

        let script = build_system_ca_install_script(api_level, remote_pem, &cert_filename);
        let uid_out = self.shell(serial, "id -u").await?;
        let run_cmd = if uid_out.trim() == "0" {
            format!("sh -c '{script}'")
        } else {
            format!("su 0 sh -c '{script}'")
        };
        let out = self.shell(serial, &run_cmd).await?;
        if out.to_ascii_lowercase().contains("permission denied")
            || out.to_ascii_lowercase().contains("not found")
        {
            return Err(AdbError::Fail(format!(
                "system CA install requires rooted/userdebug device (API {api_level}): {}",
                out.trim()
            )));
        }
        Ok(api_level)
    }
}

/// Builds an idempotent root shell script that mounts a tmpfs overlay containing existing system CAs
/// plus Oxium's MITM Root CA.
///
/// - API 28–33: overlays `/system/etc/security/cacerts` without disabling dm-verity.
/// - API 34+ (Android 14–16+): overlays `/apex/com.android.conscrypt/cacerts` and propagates the
///   mount into active Zygote/system_server namespaces via `nsenter`.
pub fn build_system_ca_install_script(
    api_level: u32,
    remote_pem_path: &str,
    cert_hash_filename: &str,
) -> String {
    let clean_file = sanitize_shell_token(cert_hash_filename);
    let cert_file = if clean_file.ends_with(".0") {
        clean_file
    } else {
        format!("{clean_file}.0")
    };
    let clean_src = remote_pem_path.replace('\'', "");

    if api_level >= 34 {
        format!(
            "set -e; \
             TMPDIR=/data/local/tmp/oxium-cacerts; \
             mkdir -p \"$TMPDIR\"; \
             mount -t tmpfs tmpfs \"$TMPDIR\" 2>/dev/null || true; \
             cp -a /apex/com.android.conscrypt/cacerts/* \"$TMPDIR/\" 2>/dev/null || cp -a /system/etc/security/cacerts/* \"$TMPDIR/\"; \
             cp \"{clean_src}\" \"$TMPDIR/{cert_file}\"; \
             chown -R 0:0 \"$TMPDIR\"; \
             chmod 0644 \"$TMPDIR/{cert_file}\"; \
             chcon -R u:object_r:system_file:s0 \"$TMPDIR\" 2>/dev/null || true; \
             mount --bind \"$TMPDIR\" /apex/com.android.conscrypt/cacerts; \
             for pid in $(pidof zygote zygote64 system_server 2>/dev/null); do \
               nsenter --mount=/proc/$pid/ns/mnt -- /bin/mount --bind \"$TMPDIR\" /apex/com.android.conscrypt/cacerts 2>/dev/null || true; \
             done"
        )
    } else {
        format!(
            "set -e; \
             TMPDIR=/data/local/tmp/oxium-cacerts; \
             mkdir -p \"$TMPDIR\"; \
             mount -t tmpfs tmpfs \"$TMPDIR\" 2>/dev/null || true; \
             cp -a /system/etc/security/cacerts/* \"$TMPDIR/\"; \
             cp \"{clean_src}\" \"$TMPDIR/{cert_file}\"; \
             chown -R 0:0 \"$TMPDIR\"; \
             chmod 0644 \"$TMPDIR/{cert_file}\"; \
             chcon -R u:object_r:system_file:s0 \"$TMPDIR\" 2>/dev/null || true; \
             mount --bind \"$TMPDIR\" /system/etc/security/cacerts"
        )
    }
}

fn sanitize_shell_token(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect()
}

/// Computes content-addressed remote path (`/data/local/tmp/oxium-agent-<sha256_12>.dex`) for `0ms` warm-start check.
pub fn content_addressed_dex_path(dex_bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(dex_bytes);
    let digest = hasher.finalize();
    let hex_prefix: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("/data/local/tmp/oxium-agent-{hex_prefix}.dex")
}

/// Builds the `app_process` (`UID 2000`) launch command requiring zero APK installation or app resigning.
pub fn build_app_process_launch_cmd(remote_dex_path: &str, abstract_socket_name: &str) -> String {
    format!(
        "CLASSPATH={remote_dex_path} app_process / dev.oxium.agent.Main --socket {abstract_socket_name}"
    )
}

/// Generates an Android `res/xml/network_security_config.xml` trusting Oxium's MITM Root CA in `<debug-overrides>`
/// (and user-installed CAs in debug/staging builds) while keeping production `<base-config>` locked to system CAs.
pub fn generate_android_network_security_config_xml(raw_cert_resource_name: &str) -> String {
    let res_name = sanitize_shell_token(raw_cert_resource_name);
    let res_name = if res_name.is_empty() {
        "oxium_root_ca"
    } else {
        res_name.as_str()
    };
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Auto-generated by `oxium android-netsec` for deterministic MITM TLS WireMock interception -->
<network-security-config>
    <base-config cleartextTrafficPermitted="true">
        <trust-anchors>
            <certificates src="system" />
        </trust-anchors>
    </base-config>
    <debug-overrides>
        <trust-anchors>
            <certificates src="system" />
            <certificates src="user" />
            <certificates src="@raw/{res_name}" />
        </trust-anchors>
    </debug-overrides>
</network-security-config>
"#
    )
}

pub fn parse_devices_l(raw: &str) -> Vec<AdbDevice> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state) = parts.next() else {
            continue;
        };
        let mut model = None;
        let mut product = None;
        for token in parts {
            if let Some(m) = token.strip_prefix("model:") {
                model = Some(m.to_owned());
            } else if let Some(p) = token.strip_prefix("product:") {
                product = Some(p.to_owned());
            }
        }
        out.push(AdbDevice {
            serial: serial.to_owned(),
            state: state.to_owned(),
            model,
            product,
        });
    }
    out
}

/// POSIX single-quote escapes an untrusted string for safe embedding in `adb shell` commands.
pub fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Normalizes and validates an Android Automotive OS (AAOS) driving state string.
///
/// Accepts `parked`, `drive`, `reverse`, `idling`, and `moving` (alias for `drive`).
pub fn validate_car_driving_state(state: &str) -> Result<&'static str, AdbError> {
    match state.trim().to_ascii_lowercase().as_str() {
        "parked" => Ok("parked"),
        "drive" | "moving" => Ok("drive"),
        "reverse" => Ok("reverse"),
        "idling" => Ok("idling"),
        other => Err(AdbError::Protocol(format!(
            "invalid AAOS driving state '{other}'; expected one of: parked, idling, drive, moving, reverse"
        ))),
    }
}

/// Validates an Android application package name to prevent shell injection
/// and malformed dot-separated identifiers.
pub fn validate_android_package_name(package: &str) -> Result<&str, AdbError> {
    let trimmed = package.trim();
    if trimmed.is_empty() || trimmed.len() > 255 {
        return Err(AdbError::Protocol(format!(
            "invalid Android package name '{package}'"
        )));
    }
    let valid = trimmed.split('.').all(|seg| {
        let mut bytes = seg.bytes();
        let Some(first) = bytes.next() else {
            return false;
        };
        first.is_ascii_alphabetic()
            && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    if !valid {
        return Err(AdbError::Protocol(format!(
            "invalid Android package name '{package}'"
        )));
    }
    Ok(trimmed)
}

/// Formats an AOSP `CarShellCommand` `inject-rotary` invocation:
/// `cmd car_service inject-rotary -c <true|false> [-d <display_id>]`.
pub fn format_car_inject_rotary_cmd(clockwise: bool, display_id: Option<i32>) -> String {
    let dir = if clockwise { "true" } else { "false" };
    match display_id.filter(|id| *id >= 0) {
        Some(id) => format!("cmd car_service inject-rotary -c {dir} -d {id}"),
        None => format!("cmd car_service inject-rotary -c {dir}"),
    }
}

impl AdbClient {
    /// Emulates an Android Automotive OS (AAOS) driving state via `cmd car_service`.
    ///
    /// Uses `cmd car_service emulate-driving-state <parked|drive|reverse>` for standard states
    /// and injects `GEAR_SELECTION=8` (Drive) + `PERF_VEHICLE_SPEED=0` for `idling`.
    pub async fn car_emulate_driving_state(
        &self,
        serial: &str,
        state: &str,
    ) -> Result<(), AdbError> {
        let normalized = validate_car_driving_state(state)?;
        if normalized == "idling" {
            self.shell(
                serial,
                "cmd car_service inject-vhal-event 0x11400400 8 && cmd car_service inject-vhal-event 0x11600207 0",
            )
            .await?;
        } else {
            let cmd = format!("cmd car_service emulate-driving-state {normalized}");
            self.shell(serial, &cmd).await?;
        }
        Ok(())
    }

    /// Injects rotary controller clicks via `cmd car_service inject-rotary`.
    ///
    /// Follows AOSP `CarShellCommand.java`: `-c true|false` selects clockwise rotation
    /// and optional `-d <display_id>` targets a specific display (`0` main, `1` cluster).
    pub async fn car_inject_rotary(
        &self,
        serial: &str,
        clockwise: bool,
        steps: u32,
        display_id: Option<i32>,
    ) -> Result<(), AdbError> {
        if steps == 0 || steps > 50 {
            return Err(AdbError::Protocol(format!(
                "invalid rotary step count {steps}; expected 1..=50"
            )));
        }
        let cmd = format_car_inject_rotary_cmd(clockwise, display_id);
        for _ in 0..steps {
            self.shell(serial, &cmd).await?;
        }
        Ok(())
    }

    /// Returns distraction-optimized activity names for `package` on AAOS via
    /// `cmd car_service get-distraction-optimized-activities`.
    pub async fn car_get_distraction_optimized_activities(
        &self,
        serial: &str,
        package: &str,
    ) -> Result<Vec<String>, AdbError> {
        let pkg = validate_android_package_name(package)?;
        let out = self
            .shell(
                serial,
                &format!("cmd car_service get-distraction-optimized-activities {pkg}"),
            )
            .await?;
        let activities = out
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("No "))
            .map(ToOwned::to_owned)
            .collect();
        Ok(activities)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::net::TcpListener;

    use super::*;

    async fn read_adb_cmd(sock: &mut TcpStream) -> String {
        let mut len_hex = [0u8; 4];
        sock.read_exact(&mut len_hex).await.unwrap();
        let len = usize::from_str_radix(std::str::from_utf8(&len_hex).unwrap(), 16).unwrap();
        let mut cmd = vec![0u8; len];
        sock.read_exact(&mut cmd).await.unwrap();
        String::from_utf8(cmd).unwrap()
    }

    #[tokio::test]
    async fn pure_rust_adb_wire_protocol_handshake_and_reverse_tunnel() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            // Connection 1: host:devices-l
            let (mut s1, _) = listener.accept().await.unwrap();
            assert_eq!(read_adb_cmd(&mut s1).await, "host:devices-l");
            let payload =
                "emulator-5554          device product:sdk_gphone64_x86_64 model:Pixel_9_Pro\n";
            let reply = format!("OKAY{:04x}{payload}", payload.len());
            s1.write_all(reply.as_bytes()).await.unwrap();

            // Connection 2: host:transport + reverse:forward
            let (mut s2, _) = listener.accept().await.unwrap();
            assert_eq!(read_adb_cmd(&mut s2).await, "host:transport:emulator-5554");
            s2.write_all(b"OKAY").await.unwrap();

            assert_eq!(
                read_adb_cmd(&mut s2).await,
                "reverse:forward:tcp:19080;tcp:4321"
            );
            s2.write_all(b"OKAY").await.unwrap();
        });

        let client = AdbClient::new(addr);
        let devices = client.list_devices().await.unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].serial, "emulator-5554");
        assert_eq!(devices[0].model.as_deref(), Some("Pixel_9_Pro"));

        client
            .setup_reverse_proxy_tunnel("emulator-5554", 19080, 4321)
            .await
            .unwrap();

        let dex_path = content_addressed_dex_path(b"fake-dex-bytecode");
        assert!(dex_path.starts_with("/data/local/tmp/oxium-agent-"));
        assert!(dex_path.ends_with(".dex"));

        server.await.unwrap();
    }

    #[tokio::test]
    async fn adb_fail_frame_and_multi_device_parser_unit_tests() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = read_adb_cmd(&mut s).await;
            s.write_all(b"FAIL000edevice offline").await.unwrap();
        });

        let client = AdbClient::new(addr);
        let err = client.server_version().await.unwrap_err();
        assert!(matches!(err, AdbError::Fail(msg) if msg == "device offline"));

        let parsed = parse_devices_l(
            "\n\
             emulator-5554 device product:sdk_phone model:Pixel_9\n\
             R58M123456A   unauthorized usb:1-2\n",
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[1].serial, "R58M123456A");
        assert_eq!(parsed[1].state, "unauthorized");
        assert_eq!(parsed[1].model, None);

        let xml = generate_android_network_security_config_xml("oxium_root_ca");
        assert!(xml.contains("@raw/oxium_root_ca"));
        assert!(xml.contains("<debug-overrides>"));
    }

    #[tokio::test]
    async fn adb_sync_stat_send_recv_and_daemon_autospawn_work() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let agent_spawned = Arc::new(AtomicBool::new(false));
        let agent_flag = Arc::clone(&agent_spawned);

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                let flag = Arc::clone(&agent_flag);
                tokio::spawn(async move {
                    let first = read_adb_cmd(&mut s).await;
                    assert_eq!(first, "host:transport:emulator-5554");
                    s.write_all(b"OKAY").await.unwrap();

                    let sub = read_adb_cmd(&mut s).await;
                    if sub.starts_with("localabstract:") {
                        if flag.load(Ordering::Acquire) {
                            s.write_all(b"OKAYPONG").await.unwrap();
                        } else {
                            s.write_all(b"FAIL000dconnectionref").await.unwrap();
                        }
                    } else if sub == "sync:" {
                        s.write_all(b"OKAY").await.unwrap();
                        let mut tag = [0u8; 4];
                        s.read_exact(&mut tag).await.unwrap();
                        let mut len_b = [0u8; 4];
                        s.read_exact(&mut len_b).await.unwrap();
                        let plen = u32::from_le_bytes(len_b) as usize;
                        let mut pbuf = vec![0u8; plen];
                        s.read_exact(&mut pbuf).await.unwrap();

                        match &tag {
                            b"STAT" => {
                                // Report missing file (mode = 0)
                                let mut st = [0u8; 16];
                                st[0..4].copy_from_slice(b"STAT");
                                s.write_all(&st).await.unwrap();
                            }
                            b"SEND" => {
                                let spec_str = String::from_utf8(pbuf).unwrap();
                                assert!(spec_str.contains("/data/local/tmp/oxium-agent-"));
                                let mut data_hdr = [0u8; 8];
                                s.read_exact(&mut data_hdr).await.unwrap();
                                assert_eq!(&data_hdr[0..4], b"DATA");
                                let dlen = u32::from_le_bytes(
                                    data_hdr[4..8].try_into().unwrap(),
                                ) as usize;
                                let mut content = vec![0u8; dlen];
                                s.read_exact(&mut content).await.unwrap();
                                assert_eq!(&content, b"DEX_PAYLOAD_V1");

                                let mut done_hdr = [0u8; 8];
                                s.read_exact(&mut done_hdr).await.unwrap();
                                assert_eq!(&done_hdr[0..4], b"DONE");
                                s.write_all(b"OKAY\0\0\0\0").await.unwrap();
                            }
                            b"RECV" => {
                                s.write_all(b"DATA").await.unwrap();
                                s.write_all(&7u32.to_le_bytes()).await.unwrap();
                                s.write_all(b"MP4DATA").await.unwrap();
                                s.write_all(b"DONE\0\0\0\0").await.unwrap();
                            }
                            _ => unreachable!(),
                        }
                    } else if sub.starts_with("shell:") {
                        s.write_all(b"OKAY").await.unwrap();
                        if sub.contains("app_process") {
                            assert!(
                                sub.contains("setsid env CLASSPATH="),
                                "daemon launch must use setsid env CLASSPATH=..., got: {sub}"
                            );
                            assert!(
                                sub.contains("nohup env CLASSPATH="),
                                "daemon launch must include nohup env fallback, got: {sub}"
                            );
                            assert!(
                                !sub.contains("nohup CLASSPATH="),
                                "daemon launch must never use broken `nohup CLASSPATH=...`, got: {sub}"
                            );
                            assert!(
                                sub.contains("sleep 0.3"),
                                "daemon launch must sleep briefly so legacy ADB shell PTY does not SIGHUP before detach, got: {sub}"
                            );
                            flag.store(true, Ordering::Release);
                        }
                        s.write_all(b"Success\n").await.unwrap();
                    }
                });
            }
        });

        let client = AdbClient::new(addr);
        let mut agent_stream = client
            .ensure_agent_daemon_running(
                "emulator-5554",
                Some(b"DEX_PAYLOAD_V1"),
                "oxium_agent_emulator_5554",
                1_000,
            )
            .await
            .unwrap();
        let mut pong = [0u8; 4];
        agent_stream.read_exact(&mut pong).await.unwrap();
        assert_eq!(&pong, b"PONG");
        assert!(agent_spawned.load(Ordering::Acquire));

        client
            .clear_app_state("emulator-5554", "com.example.shop")
            .await
            .unwrap();
        client
            .open_deep_link(
                "emulator-5554",
                "exp://127.0.0.1:8081/--/dashboard",
                Some("com.example.shop"),
            )
            .await
            .unwrap();

        let pulled = client
            .sync_pull_bytes("emulator-5554", "/data/local/tmp/rec.mp4")
            .await
            .unwrap();
        assert_eq!(&pulled, b"MP4DATA");

        server.abort();
    }

    #[test]
    fn system_ca_script_branches_by_api_34_apex() {
        let api34 = build_system_ca_install_script(34, "/data/local/tmp/ca.pem", "9a5ba575");
        assert!(api34.contains("/apex/com.android.conscrypt/cacerts"));
        assert!(api34.contains("nsenter --mount=/proc/$pid/ns/mnt"));
        assert!(api34.contains("9a5ba575.0"));

        let api33 = build_system_ca_install_script(33, "/data/local/tmp/ca.pem", "9a5ba575.0");
        assert!(api33.contains("/system/etc/security/cacerts"));
        assert!(!api33.contains("/apex/com.android.conscrypt/cacerts"));
        assert!(api33.contains("9a5ba575.0"));
    }

    #[tokio::test]
    async fn device_sdk_int_and_api_floor_validation() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let cmd = read_adb_cmd(&mut s).await;
                    if !cmd.starts_with("host:transport:") {
                        return;
                    }
                    s.write_all(b"OKAY").await.unwrap();
                    let sub = read_adb_cmd(&mut s).await;
                    if sub.starts_with("shell:getprop ro.build.version.sdk") {
                        s.write_all(b"OKAY").await.unwrap();
                        if cmd.ends_with("old-device") {
                            s.write_all(b"27\n").await.unwrap();
                        } else {
                            s.write_all(b"35\n").await.unwrap();
                        }
                    } else if sub == "sync:" {
                        s.write_all(b"OKAY").await.unwrap();
                        let mut id = [0u8; 4];
                        s.read_exact(&mut id).await.unwrap();
                        let mut len_buf = [0u8; 4];
                        s.read_exact(&mut len_buf).await.unwrap();
                        let n = u32::from_le_bytes(len_buf) as usize;
                        let mut path = vec![0u8; n];
                        s.read_exact(&mut path).await.unwrap();
                        loop {
                            let mut tag = [0u8; 4];
                            s.read_exact(&mut tag).await.unwrap();
                            let mut c = [0u8; 4];
                            s.read_exact(&mut c).await.unwrap();
                            if &tag == b"DONE" {
                                break;
                            }
                            let mut data = vec![0u8; u32::from_le_bytes(c) as usize];
                            s.read_exact(&mut data).await.unwrap();
                        }
                        s.write_all(b"OKAY\0\0\0\0").await.unwrap();
                    } else if sub == "shell:id -u" {
                        s.write_all(b"OKAY").await.unwrap();
                        s.write_all(b"0\n").await.unwrap();
                    } else if sub.starts_with("shell:sh -c ") {
                        s.write_all(b"OKAY").await.unwrap();
                        s.write_all(b"").await.unwrap();
                    }
                });
            }
        });

        let client = AdbClient::new(addr);
        assert_eq!(client.device_sdk_int("pixel-9").await.unwrap(), 35);
        assert_eq!(
            client
                .install_system_mitm_ca("pixel-9", b"-----BEGIN CERTIFICATE-----", "9a5ba575")
                .await
                .unwrap(),
            35
        );

        let err = client
            .install_system_mitm_ca("old-device", b"-----BEGIN CERTIFICATE-----", "9a5ba575")
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            AdbError::UnsupportedApiLevel {
                api_level: 27,
                min_supported: 28
            }
        ));

        server.abort();
    }

    #[test]
    fn shell_single_quote_neutralizes_injection() {
        assert_eq!(shell_single_quote("/sdcard/Pictures/a.png"), "'/sdcard/Pictures/a.png'");
        assert_eq!(
            shell_single_quote("foo'; rm -rf /; 'bar"),
            "'foo'\\''; rm -rf /; '\\''bar'"
        );
    }

    #[test]
    fn car_driving_state_validation_and_normalization() {
        assert_eq!(validate_car_driving_state("parked").unwrap(), "parked");
        assert_eq!(validate_car_driving_state("PARKED").unwrap(), "parked");
        assert_eq!(validate_car_driving_state("drive").unwrap(), "drive");
        assert_eq!(validate_car_driving_state("moving").unwrap(), "drive");
        assert_eq!(validate_car_driving_state("reverse").unwrap(), "reverse");
        assert_eq!(validate_car_driving_state("idling").unwrap(), "idling");
        let err = validate_car_driving_state("warp_speed").unwrap_err();
        assert!(err.to_string().contains("invalid AAOS driving state"));
    }

    #[test]
    fn android_package_name_validation() {
        assert_eq!(
            validate_android_package_name("com.example.car_app").unwrap(),
            "com.example.car_app"
        );
        assert!(validate_android_package_name("").is_err());
        assert!(validate_android_package_name(".com.example").is_err());
        assert!(validate_android_package_name("com.example.").is_err());
        assert!(validate_android_package_name("com..example").is_err());
        assert!(validate_android_package_name("com.1bad.app").is_err());
        assert!(validate_android_package_name("com.example;id").is_err());
        assert!(validate_android_package_name("com.example$(whoami)").is_err());
    }

    #[test]
    fn car_inject_rotary_command_matches_aosp_syntax() {
        assert_eq!(
            format_car_inject_rotary_cmd(true, None),
            "cmd car_service inject-rotary -c true"
        );
        assert_eq!(
            format_car_inject_rotary_cmd(false, None),
            "cmd car_service inject-rotary -c false"
        );
        assert_eq!(
            format_car_inject_rotary_cmd(true, Some(1)),
            "cmd car_service inject-rotary -c true -d 1"
        );
        assert_eq!(
            format_car_inject_rotary_cmd(false, Some(-1)),
            "cmd car_service inject-rotary -c false"
        );
    }
}
