use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const OXIUM_MAGIC: u16 = 0x4F58; // "OX" in ASCII
pub const PROTOCOL_VERSION: u8 = 1;
pub const MAX_FRAME_PAYLOAD_BYTES: u32 = 16 * 1024 * 1024; // 16 MiB hard safety cap
pub const LZ4_COMPRESSION_THRESHOLD: usize = 512;

pub mod flags {
    pub const RESPONSE: u8 = 1 << 0;
    pub const ERROR: u8 = 1 << 1;
    pub const STREAM_EVENT: u8 = 1 << 2;
    pub const LZ4_COMPRESSED: u8 = 1 << 3;
}

#[repr(u16)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Opcode {
    Ping = 0x0001,
    DeviceInfo = 0x0002,
    CaptureArena = 0x0010,
    CaptureScreenshot = 0x0011,
    ExecuteAction = 0x0020,
    GlobalAction = 0x0021,
    ClearCache = 0x0022,
    FindFocus = 0x0023,
    SetServiceConfig = 0x0024,
    WaitForIdle = 0x0025,
    SetRotation = 0x0026,
    FrameStats = 0x0027,
    ExecuteAndWaitEvent = 0x0028,
    ListDisplays = 0x0029,
    GetRotation = 0x002A,
    GetAppState = 0x002B,
    SetAppearance = 0x002C,
    ResetPermission = 0x002D,
    SetClipboard = 0x002E,
    GetClipboard = 0x002F,
    SetRecordMode = 0x0030,
    // Unsolicited telemetry / recording events (request_id == 0, STREAM_EVENT flag set)
    EventTouchCaptured = 0x0100,
    EventViewSettled = 0x0101,
    EventAppCrash = 0x0102,
    EventAccessibility = 0x0103,
}

impl Opcode {
    pub fn from_u16(v: u16) -> Result<Self, ProtocolError> {
        match v {
            0x0001 => Ok(Self::Ping),
            0x0002 => Ok(Self::DeviceInfo),
            0x0010 => Ok(Self::CaptureArena),
            0x0011 => Ok(Self::CaptureScreenshot),
            0x0020 => Ok(Self::ExecuteAction),
            0x0021 => Ok(Self::GlobalAction),
            0x0022 => Ok(Self::ClearCache),
            0x0023 => Ok(Self::FindFocus),
            0x0024 => Ok(Self::SetServiceConfig),
            0x0025 => Ok(Self::WaitForIdle),
            0x0026 => Ok(Self::SetRotation),
            0x0027 => Ok(Self::FrameStats),
            0x0028 => Ok(Self::ExecuteAndWaitEvent),
            0x0029 => Ok(Self::ListDisplays),
            0x002A => Ok(Self::GetRotation),
            0x002B => Ok(Self::GetAppState),
            0x002C => Ok(Self::SetAppearance),
            0x002D => Ok(Self::ResetPermission),
            0x002E => Ok(Self::SetClipboard),
            0x002F => Ok(Self::GetClipboard),
            0x0030 => Ok(Self::SetRecordMode),
            0x0100 => Ok(Self::EventTouchCaptured),
            0x0101 => Ok(Self::EventViewSettled),
            0x0102 => Ok(Self::EventAppCrash),
            0x0103 => Ok(Self::EventAccessibility),
            other => Err(ProtocolError::UnknownOpcode(other)),
        }
    }
}

#[derive(Error, Debug)]
pub enum ProtocolError {
    #[error("invalid frame magic: expected 0x{OXIUM_MAGIC:04X}, got 0x{0:04X}")]
    InvalidMagic(u16),
    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u8),
    #[error("frame payload length {0} exceeds limit {MAX_FRAME_PAYLOAD_BYTES}")]
    PayloadTooLarge(u32),
    #[error("unknown opcode: 0x{0:04X}")]
    UnknownOpcode(u16),
    #[error("lz4 decompression failed: {0}")]
    Lz4Decompress(String),
    #[error("corrupt ui arena snapshot: {0}")]
    CorruptArena(String),
    #[error("serialization error: {0}")]
    Serialization(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Fixed 16-byte wire header over multiplexed TCP / Unix domain stream.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    pub magic: u16,
    pub version: u8,
    pub flags: u8,
    pub request_id: u32,
    pub opcode: u16,
    pub reserved: u16,
    pub payload_len: u32,
}

const _: () = assert!(core::mem::size_of::<FrameHeader>() == FrameHeader::WIRE_SIZE);

impl FrameHeader {
    pub const WIRE_SIZE: usize = 16;

    pub fn new(opcode: Opcode, request_id: u32, flags: u8, payload_len: u32) -> Self {
        Self {
            magic: OXIUM_MAGIC,
            version: PROTOCOL_VERSION,
            flags,
            request_id,
            opcode: opcode as u16,
            reserved: 0,
            payload_len,
        }
    }

    pub fn to_le_bytes(self) -> [u8; Self::WIRE_SIZE] {
        let mut buf = [0u8; Self::WIRE_SIZE];
        buf[0..2].copy_from_slice(&self.magic.to_le_bytes());
        buf[2] = self.version;
        buf[3] = self.flags;
        buf[4..8].copy_from_slice(&self.request_id.to_le_bytes());
        buf[8..10].copy_from_slice(&self.opcode.to_le_bytes());
        buf[10..12].copy_from_slice(&self.reserved.to_le_bytes());
        buf[12..16].copy_from_slice(&self.payload_len.to_le_bytes());
        buf
    }

    pub fn from_le_bytes(buf: [u8; Self::WIRE_SIZE]) -> Result<Self, ProtocolError> {
        let magic = u16::from_le_bytes([buf[0], buf[1]]);
        if magic != OXIUM_MAGIC {
            return Err(ProtocolError::InvalidMagic(magic));
        }
        let version = buf[2];
        if version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(version));
        }
        let flags = buf[3];
        let request_id = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
        let opcode = u16::from_le_bytes([buf[8], buf[9]]);
        let _ = Opcode::from_u16(opcode)?;
        let reserved = u16::from_le_bytes([buf[10], buf[11]]);
        let payload_len = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
        if payload_len > MAX_FRAME_PAYLOAD_BYTES {
            return Err(ProtocolError::PayloadTooLarge(payload_len));
        }
        Ok(Self {
            magic,
            version,
            flags,
            request_id,
            opcode,
            reserved,
            payload_len,
        })
    }

    pub fn opcode_enum(&self) -> Result<Opcode, ProtocolError> {
        Opcode::from_u16(self.opcode)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireFrame {
    pub header: FrameHeader,
    pub payload: Vec<u8>,
}

impl WireFrame {
    pub fn encode(
        opcode: Opcode,
        request_id: u32,
        mut frame_flags: u8,
        raw_payload: &[u8],
    ) -> Result<Self, ProtocolError> {
        let payload = if raw_payload.len() >= LZ4_COMPRESSION_THRESHOLD {
            let compressed = lz4_flex::block::compress_prepend_size(raw_payload);
            if compressed.len() < raw_payload.len() {
                frame_flags |= flags::LZ4_COMPRESSED;
                compressed
            } else {
                raw_payload.to_vec()
            }
        } else {
            raw_payload.to_vec()
        };

        let len_u32 = u32::try_from(payload.len())
            .map_err(|_| ProtocolError::PayloadTooLarge(u32::MAX))?;
        if len_u32 > MAX_FRAME_PAYLOAD_BYTES {
            return Err(ProtocolError::PayloadTooLarge(len_u32));
        }
        Ok(Self {
            header: FrameHeader::new(opcode, request_id, frame_flags, len_u32),
            payload,
        })
    }

    pub fn decode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        if (self.header.flags & flags::LZ4_COMPRESSED) != 0 {
            if self.payload.len() >= 4 {
                let uncompressed_len = u32::from_le_bytes([
                    self.payload[0],
                    self.payload[1],
                    self.payload[2],
                    self.payload[3],
                ]);
                if uncompressed_len > MAX_FRAME_PAYLOAD_BYTES {
                    return Err(ProtocolError::PayloadTooLarge(uncompressed_len));
                }
            }
            lz4_flex::block::decompress_size_prepended(&self.payload)
                .map_err(|e| ProtocolError::Lz4Decompress(e.to_string()))
        } else {
            Ok(self.payload.clone())
        }
    }
}

pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
) -> Result<(), ProtocolError> {
    writer.write_all(&frame.header.to_le_bytes()).await?;
    if !frame.payload.is_empty() {
        writer.write_all(&frame.payload).await?;
    }
    writer.flush().await?;
    Ok(())
}

pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<WireFrame, ProtocolError> {
    let mut hdr_buf = [0u8; FrameHeader::WIRE_SIZE];
    reader.read_exact(&mut hdr_buf).await?;
    let header = FrameHeader::from_le_bytes(hdr_buf)?;
    let mut payload = vec![0u8; header.payload_len as usize];
    if !payload.is_empty() {
        reader.read_exact(&mut payload).await?;
    }
    Ok(WireFrame { header, payload })
}
