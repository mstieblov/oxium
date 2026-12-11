use std::net::SocketAddr;

use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const DEFAULT_ADBD_ADDR: &str = "127.0.0.1:5037";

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

/// Pure-Rust async client speaking the ADB smart-socket wire protocol (`127.0.0.1:5037`).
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

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn pure_rust_adb_wire_protocol_handshake_and_reverse_tunnel() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            // Connection 1: host:devices-l
            let (mut s1, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 18];
            s1.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"000ehost:devices-l");
            let payload =
                "emulator-5554          device product:sdk_gphone64_x86_64 model:Pixel_9_Pro\n";
            let reply = format!("OKAY{:04x}{payload}", payload.len());
            s1.write_all(reply.as_bytes()).await.unwrap();

            // Connection 2: host:transport + reverse:forward
            let (mut s2, _) = listener.accept().await.unwrap();
            let mut tbuf = [0u8; 32];
            let n = s2.read(&mut tbuf).await.unwrap();
            assert_eq!(&tbuf[..n], b"001chost:transport:emulator-5554");
            s2.write_all(b"OKAY").await.unwrap();

            let mut rbuf = [0u8; 64];
            let n2 = s2.read(&mut rbuf).await.unwrap();
            assert_eq!(
                &rbuf[..n2],
                b"0022reverse:forward:tcp:19080;tcp:4321"
            );
            s2.write_all(b"OKAYOKAY").await.unwrap();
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
            let mut req = [0u8; 16];
            let _ = s.read_exact(&mut req).await.unwrap();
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

        assert_ne!(
            content_addressed_dex_path(b"dex-v1"),
            content_addressed_dex_path(b"dex-v2")
        );
        let cmd = build_app_process_launch_cmd("/data/local/tmp/a.dex", "oxium_agent");
        assert_eq!(
            cmd,
            "CLASSPATH=/data/local/tmp/a.dex app_process / dev.oxium.agent.Main --socket oxium_agent"
        );
    }
}
