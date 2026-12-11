import Foundation
#if canImport(Network)
import Network
#endif

/// Oxium iOS XCTest Micro-Daemon Binary Protocol Server.
///
/// Embedded inside the prebuilt `OxiumRunner.xctest` bundle for iOS Simulator and physical iOS devices.
/// Speaks the exact same 16-byte Little-Endian `FrameHeader` (`0x4F58` "OX") and 48-byte `FlatUiNode`
/// (`OXUI`) binary wire protocol as the Rust host (`oxium-protocol`) and Android daemon.
public final class OxiumDaemonServer: @unchecked Sendable {
    public static let magic: UInt16 = 0x4F58
    public static let protocolVersion: UInt8 = 1
    public static let flagResponse: UInt8 = 1 << 0
    public static let flagError: UInt8 = 1 << 1

    public let port: UInt16

    public init(port: UInt16 = 27951) {
        self.port = port
    }

    /// Encodes a 16-byte Little-Endian `FrameHeader` + payload matching `oxium_protocol::FrameHeader`.
    public static func encodeFrame(
        opcode: UInt16,
        requestId: UInt32,
        flags: UInt8,
        payload: Data
    ) -> Data {
        var out = Data(capacity: 16 + payload.count)
        var leMagic = magic.littleEndian
        var leReqId = requestId.littleEndian
        var leOpcode = opcode.littleEndian
        var leReserved: UInt16 = 0
        var leLen = UInt32(payload.count).littleEndian

        withUnsafeBytes(of: &leMagic) { out.append(contentsOf: $0) }
        out.append(protocolVersion)
        out.append(flags)
        withUnsafeBytes(of: &leReqId) { out.append(contentsOf: $0) }
        withUnsafeBytes(of: &leOpcode) { out.append(contentsOf: $0) }
        withUnsafeBytes(of: &leReserved) { out.append(contentsOf: $0) }
        withUnsafeBytes(of: &leLen) { out.append(contentsOf: $0) }
        out.append(payload)
        return out
    }
}
