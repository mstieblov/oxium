import Foundation
#if canImport(Network)
import Network
#endif
#if canImport(XCTest) && os(iOS)
import XCTest
import UIKit
#endif

/// Oxium iOS XCTest Micro-Daemon Binary Protocol Server.
///
/// Embedded inside the prebuilt `OxiumRunner.xctest` bundle for iOS Simulator and physical iOS devices.
/// Speaks the exact same 16-byte Little-Endian `FrameHeader` (`0x4F58` "OX"), LZ4 size-prepended framing,
/// and 48-byte `FlatUiNode` (`OXUI`) binary wire protocol as the Rust host (`oxium-protocol`) and Android daemon.
public final class OxiumDaemonServer: @unchecked Sendable {
    public static let magic: UInt16 = 0x4F58
    public static let protocolVersion: UInt8 = 1
    public static let maxFramePayloadBytes: Int = 16 * 1024 * 1024

    public static let flagResponse: UInt8 = 1 << 0
    public static let flagError: UInt8 = 1 << 1
    public static let flagStreamEvent: UInt8 = 1 << 2
    public static let flagLz4Compressed: UInt8 = 1 << 3

    public static let opPing: UInt16 = 0x0001
    public static let opDeviceInfo: UInt16 = 0x0002
    public static let opCaptureArena: UInt16 = 0x0010
    public static let opCaptureScreenshot: UInt16 = 0x0011
    public static let opExecuteAction: UInt16 = 0x0020
    public static let opGlobalAction: UInt16 = 0x0021
    public static let opFindFocus: UInt16 = 0x0023
    public static let opSetRotation: UInt16 = 0x0026
    public static let opListDisplays: UInt16 = 0x0029
    public static let opGetRotation: UInt16 = 0x002A
    public static let opGetAppState: UInt16 = 0x002B
    public static let opSetAppearance: UInt16 = 0x002C
    public static let opResetPermission: UInt16 = 0x002D
    public static let opSetRecordMode: UInt16 = 0x0030
    public static let opEventTouchCaptured: UInt16 = 0x0100

    public static let noneIdx: UInt32 = UInt32.max

    public let port: UInt16
    public let targetBundleId: String?
    private let epochUptime: TimeInterval = ProcessInfo.processInfo.systemUptime
    private var recordMode: Bool = false

    #if canImport(Network)
    private var listener: NWListener?
    private var activeConnections: [ObjectIdentifier: NWConnection] = [:]
    private var recordTimer: DispatchSourceTimer?
    private var lastRecordedHash: UInt64?
    private var lastRecordedTexts: [String: String] = [:]
    private let queue = DispatchQueue(label: "dev.oxium.ios.daemon", qos: .userInteractive)
    #endif

    public init(port: UInt16? = nil, targetBundleId: String? = nil) {
        if let explicit = port {
            self.port = explicit
        } else if let envPort = ProcessInfo.processInfo.environment["OXIUM_DAEMON_PORT"],
                  let parsed = UInt16(envPort) {
            self.port = parsed
        } else {
            self.port = 27951
        }
        self.targetBundleId = targetBundleId
            ?? ProcessInfo.processInfo.environment["OXIUM_TARGET_BUNDLE_ID"]
    }

    #if canImport(Network)
    /// Starts the persistent `NWListener` binary RPC loop on `127.0.0.1:<port>`.
    public func start() throws {
        guard let nwPort = NWEndpoint.Port(rawValue: port) else {
            throw NSError(domain: "OxiumIOSDaemon", code: 1, userInfo: [NSLocalizedDescriptionKey: "Invalid TCP port \(port)"])
        }
        let params = NWParameters.tcp
        params.allowLocalEndpointReuse = true
        if let tcpOpts = params.defaultProtocolStack.transportProtocol as? NWProtocolTCP.Options {
            tcpOpts.noDelay = true
        }
        let nwListener = try NWListener(using: params, on: nwPort)
        nwListener.stateUpdateHandler = { state in
            if case .failed(let err) = state {
                NSLog("[OxiumIOSDaemon] NWListener failed on port %u: %@", self.port, err.localizedDescription)
            }
        }
        nwListener.newConnectionHandler = { [weak self] conn in
            self?.handleConnection(conn)
        }
        nwListener.start(queue: queue)
        self.listener = nwListener
    }

    public func stop() {
        stopRecordPoller()
        for (_, conn) in activeConnections {
            conn.cancel()
        }
        activeConnections.removeAll()
        listener?.cancel()
        listener = nil
    }

    private func handleConnection(_ conn: NWConnection) {
        let connId = ObjectIdentifier(conn)
        activeConnections[connId] = conn
        conn.stateUpdateHandler = { [weak self] state in
            if case .cancelled = state {
                self?.activeConnections.removeValue(forKey: connId)
            } else if case .failed(_) = state {
                self?.activeConnections.removeValue(forKey: connId)
            }
        }
        conn.start(queue: queue)
        readNextFrame(on: conn)
    }

    private func readNextFrame(on conn: NWConnection) {
        conn.receive(minimumIncompleteLength: 16, maximumLength: 16) { [weak self] data, _, isComplete, error in
            guard let self = self, error == nil, let hdrData = data, hdrData.count == 16 else {
                if isComplete || error != nil { conn.cancel() }
                return
            }
            guard let header = Self.decodeHeader(hdrData) else {
                conn.cancel()
                return
            }
            let payloadLen = Int(header.payloadLen)
            if payloadLen == 0 {
                self.dispatchFrame(header: header, wirePayload: Data(), on: conn)
                return
            }
            conn.receive(minimumIncompleteLength: payloadLen, maximumLength: payloadLen) { body, _, _, bodyErr in
                guard bodyErr == nil, let wireBody = body, wireBody.count == payloadLen else {
                    conn.cancel()
                    return
                }
                self.dispatchFrame(header: header, wirePayload: wireBody, on: conn)
            }
        }
    }

    private func dispatchFrame(header: DecodedHeader, wirePayload: Data, on conn: NWConnection) {
        let responseFrame: Data
        do {
            let payload: Data
            if (header.flags & Self.flagLz4Compressed) != 0 {
                payload = try Self.decompressLz4SizePrepended(wirePayload)
            } else {
                payload = wirePayload
            }
            let replyPayload = try executeOpcode(header.opcode, payload: payload)
            responseFrame = Self.encodeFrame(
                opcode: header.opcode,
                requestId: header.requestId,
                flags: Self.flagResponse,
                payload: replyPayload
            )
        } catch {
            let msg = Data(error.localizedDescription.utf8)
            responseFrame = Self.encodeFrame(
                opcode: header.opcode,
                requestId: header.requestId,
                flags: Self.flagResponse | Self.flagError,
                payload: msg
            )
        }

        conn.send(content: responseFrame, completion: .contentProcessed { [weak self] sendErr in
            guard sendErr == nil else {
                conn.cancel()
                return
            }
            self?.readNextFrame(on: conn)
        })
    }
    #endif

    public struct DecodedHeader: Sendable {
        public let flags: UInt8
        public let requestId: UInt32
        public let opcode: UInt16
        public let payloadLen: UInt32
    }

    public static func decodeHeader(_ data: Data) -> DecodedHeader? {
        guard data.count == 16 else { return nil }
        let b = [UInt8](data)
        let magicVal = UInt16(b[0]) | (UInt16(b[1]) << 8)
        guard magicVal == magic, b[2] == protocolVersion else { return nil }
        let flags = b[3]
        let reqId = UInt32(b[4]) | (UInt32(b[5]) << 8) | (UInt32(b[6]) << 16) | (UInt32(b[7]) << 24)
        let opcode = UInt16(b[8]) | (UInt16(b[9]) << 8)
        let len = UInt32(b[12]) | (UInt32(b[13]) << 8) | (UInt32(b[14]) << 16) | (UInt32(b[15]) << 24)
        guard Int(len) <= maxFramePayloadBytes else { return nil }
        return DecodedHeader(flags: flags, requestId: reqId, opcode: opcode, payloadLen: len)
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

    /// Pure-Swift decoder for `lz4_flex::compress_prepend_size` (4-byte LE uncompressed length + raw LZ4 block).
    public static func decompressLz4SizePrepended(_ srcData: Data) throws -> Data {
        let src = [UInt8](srcData)
        guard src.count >= 4 else {
            throw NSError(domain: "OxiumLZ4", code: 1, userInfo: [NSLocalizedDescriptionKey: "Truncated LZ4 header"])
        }
        let expectedLen = Int(UInt32(src[0]) | (UInt32(src[1]) << 8) | (UInt32(src[2]) << 16) | (UInt32(src[3]) << 24))
        guard expectedLen >= 0 && expectedLen <= maxFramePayloadBytes else {
            throw NSError(domain: "OxiumLZ4", code: 2, userInfo: [NSLocalizedDescriptionKey: "LZ4 size exceeds limit"])
        }
        if expectedLen == 0 {
            return Data()
        }
        var dst = [UInt8](repeating: 0, count: expectedLen)
        var s = 4
        var d = 0
        while s < src.count && d < expectedLen {
            let token = Int(src[s])
            s += 1
            var literalLen = token >> 4
            if literalLen == 15 {
                while s < src.count {
                    let extra = Int(src[s])
                    s += 1
                    literalLen += extra
                    if extra != 255 { break }
                }
            }
            guard literalLen >= 0, s + literalLen <= src.count, d + literalLen <= expectedLen else {
                throw NSError(domain: "OxiumLZ4", code: 4, userInfo: [NSLocalizedDescriptionKey: "Truncated or overflowing LZ4 literals"])
            }
            for _ in 0..<literalLen {
                dst[d] = src[s]
                s += 1
                d += 1
            }
            if s >= src.count || d >= expectedLen { break }

            guard s + 2 <= src.count else {
                throw NSError(domain: "OxiumLZ4", code: 5, userInfo: [NSLocalizedDescriptionKey: "Truncated LZ4 match offset"])
            }
            let offset = Int(src[s]) | (Int(src[s + 1]) << 8)
            s += 2
            guard offset > 0 && offset <= d else {
                throw NSError(domain: "OxiumLZ4", code: 3, userInfo: [NSLocalizedDescriptionKey: "Invalid LZ4 offset"])
            }
            var matchLen = (token & 0x0F) + 4
            if matchLen == 19 {
                while s < src.count {
                    let extra = Int(src[s])
                    s += 1
                    matchLen += extra
                    if extra != 255 { break }
                }
            }
            guard d + matchLen <= expectedLen else {
                throw NSError(domain: "OxiumLZ4", code: 6, userInfo: [NSLocalizedDescriptionKey: "LZ4 match exceeds declared uncompressed length"])
            }
            var matchPos = d - offset
            for _ in 0..<matchLen {
                dst[d] = dst[matchPos]
                d += 1
                matchPos += 1
            }
        }
        guard d == expectedLen else {
            throw NSError(domain: "OxiumLZ4", code: 7, userInfo: [NSLocalizedDescriptionKey: "Truncated LZ4 stream: decoded \(d) of \(expectedLen) bytes"])
        }
        return Data(dst)
    }

    private func executeOpcode(_ opcode: UInt16, payload: Data) throws -> Data {
        switch opcode {
        case Self.opPing:
            return Data("PONG".utf8)
        case Self.opDeviceInfo:
            return try buildDeviceInfoJson()
        case Self.opCaptureArena:
            return try captureArenaOnMainThread().wireBytes
        case Self.opCaptureScreenshot:
            return try capturePngScreenshotOnMainThread()
        case Self.opExecuteAction:
            return try executeAtomicActionJson(payload)
        case Self.opGlobalAction:
            return try executeGlobalActionRpc(payload)
        case Self.opFindFocus:
            return try executeFindFocusRpc()
        case Self.opSetRotation:
            return try executeSetRotationRpc(payload)
        case Self.opListDisplays:
            return try executeListDisplaysRpc()
        case Self.opGetRotation:
            return try executeGetRotationRpc()
        case Self.opGetAppState:
            return try executeGetAppStateRpc(payload)
        case Self.opSetAppearance:
            return try executeSetAppearanceRpc(payload)
        case Self.opResetPermission:
            return try executeResetPermissionRpc(payload)
        case Self.opSetRecordMode:
            recordMode = !(payload.first == 0 || payload.isEmpty)
            #if canImport(Network)
            if recordMode {
                startRecordPoller()
            } else {
                stopRecordPoller()
            }
            #endif
            return Data([recordMode ? 1 : 0])
        default:
            throw NSError(domain: "OxiumIOSDaemon", code: 404, userInfo: [NSLocalizedDescriptionKey: "Unsupported opcode \(opcode)"])
        }
    }

    private func onMainThreadSync<T: Sendable>(_ block: @MainActor () -> T) -> T {
        if Thread.isMainThread {
            return MainActor.assumeIsolated(block)
        }
        return DispatchQueue.main.sync {
            MainActor.assumeIsolated(block)
        }
    }

    @MainActor
    private func resolveMainScreenSize() -> (width: Int, height: Int) {
        #if canImport(XCTest) && os(iOS)
        if let scene = UIApplication.shared.connectedScenes
            .compactMap({ $0 as? UIWindowScene })
            .first(where: { $0.activationState == .foregroundActive })
            ?? UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first {
            let bounds = scene.screen.bounds
            return (Int(bounds.width), Int(bounds.height))
        }
        let bounds = UIScreen.main.bounds
        return (Int(bounds.width), Int(bounds.height))
        #else
        return (393, 852)
        #endif
    }

    private func buildDeviceInfoJson() throws -> Data {
        #if canImport(XCTest) && os(iOS)
        let (w, h, deviceName, systemVer) = onMainThreadSync {
            let size = self.resolveMainScreenSize()
            return (size.width, size.height, UIDevice.current.name, UIDevice.current.systemVersion)
        }
        #else
        let deviceName = "iPhone 16 Simulator"
        let systemVer = "18.2"
        let (w, h) = onMainThreadSync { self.resolveMainScreenSize() }
        #endif
        let dict: [String: Any] = [
            "platform": "ios",
            "device_id": deviceName,
            "os_version": "iOS \(systemVer)",
            "screen_width": w,
            "screen_height": h,
            "agent_version": "0.3.0"
        ]
        return try JSONSerialization.data(withJSONObject: dict)
    }

    private func executeGlobalActionRpc(_ payload: Data) throws -> Data {
        let obj = (try? JSONSerialization.jsonObject(with: payload) as? [String: Any]) ?? [:]
        let action = ((obj["action"] as? String) ?? "").lowercased()
        let ok = performIosGlobalAction(action)
        return try JSONSerialization.data(withJSONObject: ["ok": ok, "action": action])
    }

    private func executeFindFocusRpc() throws -> Data {
        let snap = try captureArenaOnMainThread()
        if let n = snap.nodes.first(where: { $0.isVisible && $0.isFocused }) {
            let dict: [String: Any] = [
                "found": true,
                "test_id": n.testId as Any? ?? NSNull(),
                "label": n.label as Any? ?? NSNull(),
                "text": n.text as Any? ?? NSNull(),
                "role": Self.roleSnakeName(n.role),
                "bounds": ["x": n.x, "y": n.y, "w": n.w, "h": n.h],
                "window_id": NSNull()
            ]
            return try JSONSerialization.data(withJSONObject: dict)
        }
        let empty: [String: Any] = [
            "found": false,
            "test_id": NSNull(),
            "label": NSNull(),
            "text": NSNull(),
            "role": NSNull(),
            "bounds": NSNull(),
            "window_id": NSNull()
        ]
        return try JSONSerialization.data(withJSONObject: empty)
    }

    private func executeSetRotationRpc(_ payload: Data) throws -> Data {
        let obj = (try? JSONSerialization.jsonObject(with: payload) as? [String: Any]) ?? [:]
        let rotation = ((obj["rotation"] as? String) ?? "").lowercased()
        #if canImport(XCTest) && os(iOS)
        let ok: Bool = onMainThreadSync {
            switch rotation {
            case "freeze_0", "0", "portrait":
                XCUIDevice.shared.orientation = .portrait
                return true
            case "freeze_90", "90", "landscape", "landscape_left":
                XCUIDevice.shared.orientation = .landscapeLeft
                return true
            case "freeze_180", "180", "portrait_upside_down", "reverse_portrait":
                XCUIDevice.shared.orientation = .portraitUpsideDown
                return true
            case "freeze_270", "270", "landscape_right", "reverse_landscape":
                XCUIDevice.shared.orientation = .landscapeRight
                return true
            default:
                return false
            }
        }
        #else
        let ok = false
        #endif
        return try JSONSerialization.data(withJSONObject: ["ok": ok, "rotation": rotation])
    }

    private func executeListDisplaysRpc() throws -> Data {
        #if canImport(XCTest) && os(iOS)
        let displays: [[String: Any]] = onMainThreadSync {
            let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
            let bundle = targetBundleId ?? ""
            var out: [[String: Any]] = []
            for (idx, screen) in XCUIScreen.screens.enumerated() {
                let bounds = screen.screenshot().image.size
                let win: [String: Any] = [
                    "window_id": idx + 1,
                    "window_type": "application",
                    "layer": 0,
                    "title": idx == 0 ? "MainScreen" : "ExternalScreen\(idx)",
                    "package_name": bundle.isEmpty ? NSNull() : bundle,
                    "bounds": [
                        "x": 0,
                        "y": 0,
                        "w": Int(max(0, min(32767, bounds.width))),
                        "h": Int(max(0, min(32767, bounds.height)))
                    ],
                    "focused": idx == 0,
                    "active": idx == 0 && app.state == .runningForeground
                ]
                out.append(["display_id": idx, "windows": [win]])
            }
            return out
        }
        return try JSONSerialization.data(withJSONObject: displays)
        #else
        return try JSONSerialization.data(withJSONObject: [])
        #endif
    }

    private func executeGetRotationRpc() throws -> Data {
        #if canImport(XCTest) && os(iOS)
        let orientation: String = onMainThreadSync {
            switch XCUIDevice.shared.orientation {
            case .portrait: return "portrait"
            case .landscapeLeft: return "landscape_left"
            case .portraitUpsideDown: return "portrait_upside_down"
            case .landscapeRight: return "landscape_right"
            default: return "portrait"
            }
        }
        #else
        let orientation = "portrait"
        #endif
        return try JSONSerialization.data(withJSONObject: ["orientation": orientation])
    }

    private func executeGetAppStateRpc(_ payload: Data) throws -> Data {
        let obj = (try? JSONSerialization.jsonObject(with: payload) as? [String: Any]) ?? [:]
        let requestedId = (obj["app_id"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let bundleId = requestedId ?? targetBundleId
        #if canImport(XCTest) && os(iOS)
        let stateStr: String = onMainThreadSync {
            let app = bundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
            switch app.state {
            case .runningForeground: return "running_in_foreground"
            case .runningBackground, .runningBackgroundSuspended: return "running_in_background"
            case .notRunning: return "not_running"
            default: return "not_running"
            }
        }
        #else
        let stateStr = "not_running"
        #endif
        return try JSONSerialization.data(withJSONObject: ["state": stateStr])
    }

    private func executeSetAppearanceRpc(_ payload: Data) throws -> Data {
        let obj = (try? JSONSerialization.jsonObject(with: payload) as? [String: Any]) ?? [:]
        let dark = (obj["dark"] as? Bool) ?? false
        #if canImport(XCTest) && os(iOS)
        let ok: Bool = onMainThreadSync {
            if #available(iOS 15.0, *) {
                XCUIDevice.shared.appearance = dark ? .dark : .light
                return true
            }
            return false
        }
        #else
        let ok = false
        #endif
        return try JSONSerialization.data(withJSONObject: ["ok": ok])
    }

    private func executeResetPermissionRpc(_ payload: Data) throws -> Data {
        let obj = (try? JSONSerialization.jsonObject(with: payload) as? [String: Any]) ?? [:]
        let service = ((obj["service"] as? String) ?? "").lowercased()
        #if canImport(XCTest) && os(iOS)
        let ok: Bool = onMainThreadSync {
            let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
            let resource: XCUIProtectedResource?
            switch service {
            case "camera": resource = .camera
            case "photos", "media": resource = .photos
            case "location", "location_when_in_use", "location-always", "location_always": resource = .location
            case "microphone", "audio": resource = .microphone
            case "contacts": resource = .contacts
            case "calendar": resource = .calendar
            case "reminders": resource = .reminders
            case "bluetooth": resource = .bluetooth
            case "health": resource = .health
            case "media_library": resource = .mediaLibrary
            default: resource = nil
            }
            guard let res = resource else { return false }
            app.resetAuthorizationStatus(for: res)
            return true
        }
        #else
        let ok = false
        #endif
        return try JSONSerialization.data(withJSONObject: ["ok": ok, "service": service])
    }

    private func performIosGlobalAction(_ action: String) -> Bool {
        #if canImport(XCTest) && os(iOS)
        switch action {
        case "home":
            onMainThreadSync { XCUIDevice.shared.press(.home) }
            return true
        case "back":
            let size = onMainThreadSync { self.resolveMainScreenSize() }
            performIosBack(screenWidth: Double(size.width), screenHeight: Double(size.height))
            return true
        default:
            return false
        }
        #else
        return false
        #endif
    }

    private func performIosDeviceKey(_ key: String) -> Bool {
        #if canImport(XCTest) && os(iOS)
        switch key.lowercased() {
        case "home":
            onMainThreadSync { XCUIDevice.shared.press(.home) }
            return true
        case "volume_up":
            onMainThreadSync { XCUIDevice.shared.press(.volumeUp) }
            return true
        case "volume_down":
            onMainThreadSync { XCUIDevice.shared.press(.volumeDown) }
            return true
        case "back":
            let size = onMainThreadSync { self.resolveMainScreenSize() }
            performIosBack(screenWidth: Double(size.width), screenHeight: Double(size.height))
            return true
        case "enter":
            onMainThreadSync {
                let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
                app.typeText("\n")
            }
            return true
        default:
            return false
        }
        #else
        return false
        #endif
    }

    private struct CapturedIosNode {
        let idx: Int
        let parentIdx: Int
        let flags: UInt32
        let role: UInt16
        let layer: UInt8
        let x: Int16
        let y: Int16
        let w: Int16
        let h: Int16
        let testId: String?
        let label: String?
        let text: String?
        let editableValue: String?
        let placeholder: String?
        let className: String

        var isVisible: Bool { (flags & 1) != 0 && w > 0 && h > 0 }
        var isEnabled: Bool { (flags & 2) != 0 }
        var isFocused: Bool { (flags & 16) != 0 }
        var isChecked: Bool { (flags & 32) != 0 }
    }

    private struct LiveIosSnapshot {
        let screenWidth: Int16
        let screenHeight: Int16
        let nodes: [CapturedIosNode]
        let wireBytes: Data
        let structuralHash: UInt64
    }

    private func captureArenaOnMainThread() throws -> LiveIosSnapshot {
        let monoMs = UInt64(max(0, (ProcessInfo.processInfo.systemUptime - epochUptime) * 1000.0))

        #if canImport(XCTest) && os(iOS)
        return onMainThreadSync {
            var stringMap: [String: UInt32] = [:]
            var endOffsets: [UInt32] = []
            var stringBytes = Data()

            func intern(_ s: String?) -> UInt32 {
                guard let s = s, !s.isEmpty else { return Self.noneIdx }
                if let existing = stringMap[s] { return existing }
                stringBytes.append(contentsOf: s.utf8)
                let id = UInt32(endOffsets.count)
                endOffsets.append(UInt32(stringBytes.count))
                stringMap[s] = id
                return id
            }

            var captured: [CapturedIosNode] = []
            var rawRecords: [Data] = []
            var hash: UInt64 = 14695981039346656037
            func mix(_ v: UInt64) { hash = (hash ^ v) &* 1099511628211 }

            let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
            let screenSize = self.resolveMainScreenSize()
            let sw = Int16(clamping: screenSize.width)
            let sh = Int16(clamping: screenSize.height)
            let pkgId = intern(targetBundleId ?? "ios.foreground.app")
            let deadline = Date().addingTimeInterval(1.5) // Bounded traversal guard against continuous Lottie/SwiftUI animations

            mix(UInt64(max(0, sw)))
            mix(UInt64(max(0, sh)))
            if let rootSnap = try? app.snapshot() {
                func visit(_ snap: XCUIElementSnapshot, parent: Int, inheritedLayer: UInt8, depth: Int) -> Int {
                    if depth > 80 || rawRecords.count >= 16384 || Date() > deadline { return -1 }
                    let myIdx = rawRecords.count
                    rawRecords.append(Data(count: 48))

                    let frame = snap.frame
                    let x = Int16(clamping: Int(frame.origin.x))
                    let y = Int16(clamping: Int(frame.origin.y))
                    let w = Int16(clamping: max(0, Int(frame.size.width)))
                    let h = Int16(clamping: max(0, Int(frame.size.height)))

                    var flags: UInt32 = 0
                    if w > 0 && h > 0 { flags |= (1 << 0) }
                    if snap.isEnabled { flags |= (1 << 1) }
                    let role = Self.mapElementType(snap.elementType)
                    if role == 3 || role == 5 || role == 8 || role == 9 || role == 11 { flags |= (1 << 2) }
                    if role == 7 || role == 10 { flags |= (1 << 3) }
                    if snap.hasFocus { flags |= (1 << 4) }
                    if snap.isSelected { flags |= (1 << 5) }
                    if role == 5 { flags |= (1 << 6) }
                    if snap.elementType == .activityIndicator || snap.elementType == .progressIndicator {
                        flags |= (1 << 8) // BUSY_LOADING
                    }
                    if snap.elementType == .webView {
                        flags |= (1 << 9) // WEB_CONTENT
                    }

                    let tid = snap.identifier.isEmpty ? nil : snap.identifier
                    let lbl = snap.label.isEmpty ? nil : snap.label
                    let ph = snap.placeholderValue.flatMap { $0.isEmpty ? nil : $0 }
                    let rawVal = (snap.value as? String).flatMap { $0.isEmpty ? nil : $0 }
                    let editableVal = (rawVal != nil && rawVal != ph) ? rawVal : nil
                    let valStr = editableVal ?? lbl
                    let cls = "XCUIElementType(\(snap.elementType.rawValue))"
                    let localLayer: UInt8 = snap.elementType == .alert ? 2 : (snap.elementType == .keyboard ? 3 : 0)
                    let layer = max(inheritedLayer, localLayer)

                    captured.append(CapturedIosNode(
                        idx: myIdx, parentIdx: parent, flags: flags, role: role, layer: layer,
                        x: x, y: y, w: w, h: h, testId: tid, label: lbl, text: valStr, editableValue: editableVal, placeholder: ph, className: cls
                    ))

                    if w > 0 && h > 0 {
                        mix(UInt64(role))
                        mix(UInt64(layer))
                        mix(UInt64(flags))
                        mix(UInt64(bitPattern: Int64(x)))
                        mix(UInt64(bitPattern: Int64(y)))
                        mix(UInt64(bitPattern: Int64(w)))
                        mix(UInt64(bitPattern: Int64(h)))
                        if let t = tid { for b in t.utf8 { mix(UInt64(b)) } }
                        if let l = lbl { for b in l.utf8 { mix(UInt64(b)) } }
                        if let v = valStr { for b in v.utf8 { mix(UInt64(b)) } }
                        if let rv = rawVal { for b in rv.utf8 { mix(UInt64(b)) } }
                    }

                    var firstChild: UInt32 = Self.noneIdx
                    var prevChildIdx: Int? = nil
                    for child in snap.children {
                        let cIdx = visit(child, parent: myIdx, inheritedLayer: layer, depth: depth + 1)
                        if cIdx >= 0 {
                            if firstChild == Self.noneIdx { firstChild = UInt32(cIdx) }
                            if let prev = prevChildIdx {
                                Self.patchU32(&rawRecords[prev], offset: 8, value: UInt32(cIdx))
                            }
                            prevChildIdx = cIdx
                        }
                    }

                    rawRecords[myIdx] = Self.packFlatNode(
                        parent: parent < 0 ? Self.noneIdx : UInt32(parent),
                        firstChild: firstChild,
                        nextSibling: Self.noneIdx,
                        flags: flags,
                        role: role,
                        layer: layer,
                        x: x, y: y, w: w, h: h,
                        testId: intern(tid),
                        label: intern(lbl),
                        text: intern(valStr),
                        placeholder: intern(ph),
                        className: intern(cls)
                    )
                    return myIdx
                }
                _ = visit(rootSnap, parent: -1, inheritedLayer: 0, depth: 0)
            }

            let wire = Self.packArenaHeaderAndPools(
                monoMs: monoMs, width: UInt16(max(1, sw)), height: UInt16(max(1, sh)),
                pkgId: pkgId, records: rawRecords, endOffsets: endOffsets, stringBytes: stringBytes
            )
            return LiveIosSnapshot(screenWidth: sw, screenHeight: sh, nodes: captured, wireBytes: wire, structuralHash: hash)
        }
        #else
        var stringMap: [String: UInt32] = [:]
        var endOffsets: [UInt32] = []
        var stringBytes = Data()

        func intern(_ s: String?) -> UInt32 {
            guard let s = s, !s.isEmpty else { return Self.noneIdx }
            if let existing = stringMap[s] { return existing }
            stringBytes.append(contentsOf: s.utf8)
            let id = UInt32(endOffsets.count)
            endOffsets.append(UInt32(stringBytes.count))
            stringMap[s] = id
            return id
        }

        let captured: [CapturedIosNode] = []
        let rawRecords: [Data] = []
        let hash: UInt64 = 14695981039346656037
        let pkgId = intern(targetBundleId ?? "com.example.ios")
        let wire = Self.packArenaHeaderAndPools(
            monoMs: monoMs, width: 393, height: 852,
            pkgId: pkgId, records: rawRecords, endOffsets: endOffsets, stringBytes: stringBytes
        )
        return LiveIosSnapshot(screenWidth: 393, screenHeight: 852, nodes: captured, wireBytes: wire, structuralHash: hash)
        #endif
    }

    private func capturePngScreenshotOnMainThread() throws -> Data {
        #if canImport(XCTest) && os(iOS)
        return onMainThreadSync {
            XCUIScreen.main.screenshot().pngRepresentation
        }
        #else
        return Data()
        #endif
    }

    private func executeAtomicActionJson(_ payload: Data) throws -> Data {
        guard let req = try JSONSerialization.jsonObject(with: payload) as? [String: Any],
              let selectorObj = req["selector"] as? [String: Any],
              let actionObj = req["action"] as? [String: Any],
              let op = actionObj["op"] as? String else {
            throw NSError(domain: "OxiumIOSDaemon", code: 400, userInfo: [NSLocalizedDescriptionKey: "Invalid ActionRequest JSON"])
        }

        let timeoutMs = max(50, (req["timeout_ms"] as? Int) ?? 5000)
        let requiredStable = max(1, (req["quiescence_frames"] as? Int) ?? 3)
        let quiescenceMode = (req["quiescence_mode"] as? String) ?? "hybrid"
        let visualCapMs = max(0, (req["visual_settle_cap_ms"] as? Int) ?? 500)
        let busyCapMs = min(visualCapMs, timeoutMs / 3, 600)
        let enforceOcclusion = (op == "tap" || op == "double_tap" || op == "long_press" || op == "swipe" || op == "type_text")
        let started = ProcessInfo.processInfo.systemUptime

        var stableStreak = 0
        var prevHash: UInt64? = nil
        var prevBounds: (Int16, Int16, Int16, Int16)? = nil
        var swipesPerformed = 0
        var lastReason: String? = nil
        var busyWaitStarted: TimeInterval? = nil
        var roiSamplePrev: [UInt8]? = nil
        var roiSamplePrevTime: TimeInterval = 0

        while true {
            let snap = try captureArenaOnMainThread()
            let matches = resolveSelector(snap: snap, sel: selectorObj)

            if op == "scroll_until_visible" && matches.isEmpty {
                let maxSwipes = (actionObj["max_swipes"] as? Int) ?? 5
                if swipesPerformed < maxSwipes {
                    swipesPerformed += 1
                    let dx = (actionObj["dx"] as? Int) ?? 0
                    let dy = (actionObj["dy"] as? Int) ?? -320
                    let dur = (actionObj["duration_ms"] as? Int) ?? 260
                    performIosSwipe(
                        x0: Double(snap.screenWidth) / 2.0,
                        y0: Double(snap.screenHeight) * 0.65,
                        x1: Double(snap.screenWidth) / 2.0 + Double(dx),
                        y1: max(40.0, min(Double(snap.screenHeight) - 40.0, Double(snap.screenHeight) * 0.65 + Double(dy))),
                        durationMs: dur
                    )
                    stableStreak = 0
                    prevHash = nil
                    prevBounds = nil
                    busyWaitStarted = nil
                    roiSamplePrev = nil
                    Thread.sleep(forTimeInterval: 0.045)
                    continue
                }
            }

            let eval = evaluateCandidate(snap: snap, matches: matches, actionObj: actionObj)
            if eval.satisfiedNoElement {
                if prevHash == snap.structuralHash { stableStreak += 1 }
                else {
                    stableStreak = 1
                    prevHash = snap.structuralHash
                    roiSamplePrev = nil
                }
                let runTier2 = shouldRunTier2(mode: quiescenceMode, op: op, isWebContent: false) && visualCapMs > 0
                let roi = runTier2 ? computeRoiBounds(target: nil, screenW: Int(snap.screenWidth), screenH: Int(snap.screenHeight), isWebContent: false) : nil
                if runTier2, let r = roi, stableStreak == max(1, requiredStable - 1), roiSamplePrev == nil {
                    roiSamplePrev = sampleRoiLuma16x16(roi: r, screenW: Int(snap.screenWidth), screenH: Int(snap.screenHeight))
                    roiSamplePrevTime = ProcessInfo.processInfo.systemUptime
                }
                if stableStreak >= requiredStable {
                    let visualSettled: Bool?
                    if !runTier2 {
                        visualSettled = nil
                    } else if let r = roi {
                        let remainingMs = max(0, timeoutMs - Int((ProcessInfo.processInfo.systemUptime - started) * 1000.0))
                        let expectedHash = snap.structuralHash
                        guard let res = runTier2VisualSettle(
                            roi: r,
                            screenW: Int(snap.screenWidth),
                            screenH: Int(snap.screenHeight),
                            isTextInput: false,
                            initialSample: roiSamplePrev,
                            initialTime: roiSamplePrevTime,
                            visualCapMs: visualCapMs,
                            remainingTimeoutMs: remainingMs,
                            tier1StillValid: {
                                guard let reSnap = try? self.captureArenaOnMainThread() else { return false }
                                return reSnap.structuralHash == expectedHash
                            }
                        ) else {
                            stableStreak = 0
                            prevHash = nil
                            prevBounds = nil
                            roiSamplePrev = nil
                            continue
                        }
                        visualSettled = res
                    } else {
                        visualSettled = false
                    }
                    if op == "press_back" {
                        performIosBack(screenWidth: Double(snap.screenWidth), screenHeight: Double(snap.screenHeight))
                    } else if op == "global_action" {
                        let name = (actionObj["action"] as? String) ?? ""
                        let ok = performIosGlobalAction(name)
                        if !ok {
                            let elapsed = Int((ProcessInfo.processInfo.systemUptime - started) * 1000.0)
                            return try encodeActionResponse(ok: false, settled: stableStreak, elapsedMs: elapsed, node: nil, diagnostic: "global_action '\(name)' is not supported by XCTest/XCUIDevice on iOS", visualSettled: visualSettled)
                        }
                    } else if op == "press_key" {
                        let keyName = (actionObj["key"] as? String) ?? ""
                        let ok = performIosDeviceKey(keyName)
                        if !ok {
                            let elapsed = Int((ProcessInfo.processInfo.systemUptime - started) * 1000.0)
                            return try encodeActionResponse(ok: false, settled: stableStreak, elapsedMs: elapsed, node: nil, diagnostic: "press_key '\(keyName)' is not supported by XCTest/XCUIDevice on iOS", visualSettled: visualSettled)
                        }
                    } else if op == "press_key_combo" {
                        #if canImport(XCTest) && os(iOS)
                        let keyName = ((actionObj["key"] as? String) ?? "").lowercased()
                        let metaState = (actionObj["meta_state"] as? Int) ?? 0
                        onMainThreadSync {
                            let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
                            var mods: XCUIElement.KeyModifierFlags = []
                            if (metaState & 4096) != 0 { mods.insert(.control) }   // META_CTRL_ON
                            if (metaState & 1) != 0 { mods.insert(.shift) }        // META_SHIFT_ON
                            if (metaState & 2) != 0 { mods.insert(.option) }       // META_ALT_ON
                            if (metaState & 65536) != 0 { mods.insert(.command) }  // META_META_ON
                            let mapped: String = keyName == "enter" ? XCUIKeyboardKey.return.rawValue : keyName
                            app.typeKey(mapped, modifierFlags: mods)
                        }
                        #endif
                    } else if op == "hide_keyboard" {
                        #if canImport(XCTest) && os(iOS)
                        onMainThreadSync {
                            let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
                            if app.keyboards.count > 0 {
                                for label in ["Done", "return", "Search", "Go", "Send", "Next", "Dismiss", "Hide keyboard"] {
                                    let btn = app.keyboards.buttons[label]
                                    if btn.exists && btn.isHittable {
                                        btn.tap()
                                        return
                                    }
                                }
                            }
                        }
                        #endif
                    } else if op == "tap_at" {
                        #if canImport(XCTest) && os(iOS)
                        let x = Double((actionObj["x"] as? Int) ?? 0)
                        let y = Double((actionObj["y"] as? Int) ?? 0)
                        onMainThreadSync {
                            let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
                            app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y)).tap()
                        }
                        #endif
                    } else if op == "long_press_at" {
                        #if canImport(XCTest) && os(iOS)
                        let x = Double((actionObj["x"] as? Int) ?? 0)
                        let y = Double((actionObj["y"] as? Int) ?? 0)
                        let dur = Double((actionObj["duration_ms"] as? Int) ?? 600) / 1000.0
                        onMainThreadSync {
                            let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
                            app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y)).press(forDuration: max(0.1, dur))
                        }
                        #endif
                    } else if op == "swipe_at" {
                        #if canImport(XCTest) && os(iOS)
                        let x1 = Double((actionObj["x1"] as? Int) ?? 0)
                        let y1 = Double((actionObj["y1"] as? Int) ?? 0)
                        let x2 = Double((actionObj["x2"] as? Int) ?? 0)
                        let y2 = Double((actionObj["y2"] as? Int) ?? 0)
                        onMainThreadSync {
                            let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
                            let origin = app.coordinate(withNormalizedOffset: .zero)
                            origin.withOffset(CGVector(dx: x1, dy: y1))
                                .press(forDuration: 0.02, thenDragTo: origin.withOffset(CGVector(dx: x2, dy: y2)))
                        }
                        #endif
                    }
                    let elapsed = Int((ProcessInfo.processInfo.systemUptime - started) * 1000.0)
                    return try encodeActionResponse(ok: true, settled: stableStreak, elapsedMs: elapsed, node: nil, diagnostic: nil, visualSettled: visualSettled)
                }
            } else if let target = eval.matchedNode {
                if enforceOcclusion, let occIdx = isTargetOccluded(snap: snap, targetIdx: target.idx) {
                    let occ = snap.nodes[occIdx]
                    let desc = occ.testId ?? occ.label ?? Self.roleSnakeName(occ.role)
                    let cx = Int(target.x) + Int(target.w) / 2
                    let cy = Int(target.y) + Int(target.h) / 2
                    stableStreak = 0
                    prevHash = nil
                    prevBounds = nil
                    busyWaitStarted = nil
                    roiSamplePrev = nil
                    lastReason = "target center (\(cx), \(cy)) occluded by layer \(occ.layer) overlay (\(desc))"
                } else if hasBusyLoadingInActiveLayers(snap: snap), {
                    let now = ProcessInfo.processInfo.systemUptime
                    if busyWaitStarted == nil { busyWaitStarted = now }
                    return Int((now - (busyWaitStarted ?? now)) * 1000.0) < busyCapMs
                }() {
                    stableStreak = 0
                    prevHash = nil
                    prevBounds = nil
                    roiSamplePrev = nil
                    lastReason = "waiting for BUSY_LOADING indicator to settle"
                } else {
                    let b = (target.x, target.y, target.w, target.h)
                    if prevHash == snap.structuralHash, let pb = prevBounds, pb == b {
                        stableStreak += 1
                    } else {
                        stableStreak = 1
                        prevHash = snap.structuralHash
                        prevBounds = b
                        roiSamplePrev = nil
                    }
                    let isWeb = hasWebContentAncestorOrSelf(snap: snap, nodeIdx: target.idx)
                    let isTextInput = target.role == 5
                    let runTier2 = shouldRunTier2(mode: quiescenceMode, op: op, isWebContent: isWeb) && visualCapMs > 0
                    let targetRect = (Int(target.x), Int(target.y), Int(target.w), Int(target.h))
                    let roi = runTier2 ? computeRoiBounds(target: targetRect, screenW: Int(snap.screenWidth), screenH: Int(snap.screenHeight), isWebContent: isWeb) : nil
                    if runTier2, let r = roi, stableStreak == max(1, requiredStable - 1), roiSamplePrev == nil {
                        roiSamplePrev = sampleRoiLuma16x16(roi: r, screenW: Int(snap.screenWidth), screenH: Int(snap.screenHeight))
                        roiSamplePrevTime = ProcessInfo.processInfo.systemUptime
                    }
                    if stableStreak >= requiredStable {
                        let visualSettled: Bool?
                        if !runTier2 {
                            visualSettled = nil
                        } else if let r = roi {
                            let remainingMs = max(0, timeoutMs - Int((ProcessInfo.processInfo.systemUptime - started) * 1000.0))
                            let expectedHash = snap.structuralHash
                            let expectedBounds = b
                            guard let res = runTier2VisualSettle(
                                roi: r,
                                screenW: Int(snap.screenWidth),
                                screenH: Int(snap.screenHeight),
                                isTextInput: isTextInput,
                                initialSample: roiSamplePrev,
                                initialTime: roiSamplePrevTime,
                                visualCapMs: visualCapMs,
                                remainingTimeoutMs: remainingMs,
                                tier1StillValid: {
                                    guard let reSnap = try? self.captureArenaOnMainThread(),
                                          reSnap.structuralHash == expectedHash else { return false }
                                    let reMatches = self.resolveSelector(snap: reSnap, sel: selectorObj)
                                    let reEval = self.evaluateCandidate(snap: reSnap, matches: reMatches, actionObj: actionObj)
                                    guard let reTarget = reEval.matchedNode else { return false }
                                    let reBounds = (reTarget.x, reTarget.y, reTarget.w, reTarget.h)
                                    return reBounds == expectedBounds && (!enforceOcclusion || self.isTargetOccluded(snap: reSnap, targetIdx: reTarget.idx) == nil)
                                }
                            ) else {
                                stableStreak = 0
                                prevHash = nil
                                prevBounds = nil
                                roiSamplePrev = nil
                                continue
                            }
                            visualSettled = res
                        } else {
                            visualSettled = false
                        }
                        if op != "assert_visible" && op != "expect" && op != "scroll_until_visible" {
                            performIosGesture(on: target, actionObj: actionObj)
                        }
                        let elapsed = Int((ProcessInfo.processInfo.systemUptime - started) * 1000.0)
                        return try encodeActionResponse(ok: true, settled: stableStreak, elapsedMs: elapsed, node: target, diagnostic: nil, visualSettled: visualSettled)
                    }
                }
            } else {
                stableStreak = 0
                prevHash = nil
                prevBounds = nil
                busyWaitStarted = nil
                roiSamplePrev = nil
                lastReason = eval.mismatchReason
            }

            let elapsedMs = Int((ProcessInfo.processInfo.systemUptime - started) * 1000.0)
            if elapsedMs >= timeoutMs {
                let ids = snap.nodes.compactMap { $0.testId }.prefix(20)
                let detail: String
                if let lastReason {
                    detail = lastReason
                } else if matches.isEmpty {
                    detail = "selector matched 0 nodes (not found)"
                } else if matches.count == 1 {
                    detail = "selector matched 1 node, timed out waiting for quiescence/actionable state"
                } else {
                    detail = "selector matched \(matches.count) nodes (ambiguous; narrow your selector)"
                }
                return try encodeActionResponse(
                    ok: false,
                    settled: stableStreak,
                    elapsedMs: elapsedMs,
                    node: nil,
                    diagnostic: "\(detail) after \(elapsedMs)ms (visible identifiers: \(Array(ids)))",
                    visualSettled: nil
                )
            }
            Thread.sleep(forTimeInterval: 0.016)
        }
    }

    private func shouldRunTier2(mode: String, op: String, isWebContent: Bool) -> Bool {
        switch mode {
        case "structural": return false
        case "visual": return true
        default:
            switch op {
            case "assert_visible", "assert_not_visible", "expect": return isWebContent
            case "scroll_until_visible": return false
            default: return true
            }
        }
    }

    private func isTargetOccluded(snap: LiveIosSnapshot, targetIdx: Int) -> Int? {
        guard targetIdx >= 0 && targetIdx < snap.nodes.count else { return nil }
        let target = snap.nodes[targetIdx]
        let cx = Int(target.x) + Int(target.w) / 2
        let cy = Int(target.y) + Int(target.h) / 2
        var sameLayerBlocker: Int? = nil
        for node in snap.nodes {
            if node.idx == targetIdx || !node.isVisible { continue }
            let contains = cx >= Int(node.x) && cx < Int(node.x) + Int(node.w)
                && cy >= Int(node.y) && cy < Int(node.y) + Int(node.h)
            if !contains { continue }
            if node.layer > target.layer && !isAncestor(snap: snap, ancestor: node.idx, nodeIdx: targetIdx) { return node.idx }
            if node.layer == target.layer && node.idx > targetIdx &&
                !isAncestor(snap: snap, ancestor: targetIdx, nodeIdx: node.idx) &&
                !isAncestor(snap: snap, ancestor: node.idx, nodeIdx: targetIdx) {
                let isClickable = (node.flags & (1 << 2)) != 0
                let isBusy = (node.flags & (1 << 8)) != 0
                let isDialogOrAlert = node.role == 12 || node.role == 13
                if isClickable || isDialogOrAlert || isBusy {
                    sameLayerBlocker = node.idx
                }
            }
        }
        return sameLayerBlocker
    }

    private func hasBusyLoadingInActiveLayers(snap: LiveIosSnapshot) -> Bool {
        return snap.nodes.contains { $0.isVisible && $0.layer <= 1 && ($0.flags & (1 << 8)) != 0 }
    }

    private func hasWebContentAncestorOrSelf(snap: LiveIosSnapshot, nodeIdx: Int) -> Bool {
        var cur = nodeIdx
        var hops = 0
        while hops <= snap.nodes.count {
            guard cur >= 0 && cur < snap.nodes.count else { return false }
            let n = snap.nodes[cur]
            if (n.flags & (1 << 9)) != 0 { return true }
            if n.parentIdx < 0 { return false }
            cur = n.parentIdx
            hops += 1
        }
        return false
    }

    private func computeRoiBounds(target: (Int, Int, Int, Int)?, screenW: Int, screenH: Int, isWebContent: Bool) -> (Int, Int, Int, Int)? {
        guard screenW > 0 && screenH > 0 else { return nil }
        let x0, y0, x1, y1: Int
        if let t = target {
            let margin = isWebContent ? 48 : 24
            x0 = max(0, min(screenW, t.0 - margin))
            y0 = max(0, min(screenH, t.1 - margin))
            x1 = max(0, min(screenW, t.0 + max(0, t.2) + margin))
            y1 = max(0, min(screenH, t.1 + max(0, t.3) + margin))
        } else {
            x0 = 0
            y0 = (screenH * 8) / 100
            x1 = screenW
            y1 = (screenH * 92) / 100
        }
        return (x1 > x0 && y1 > y0) ? (x0, y0, x1 - x0, y1 - y0) : nil
    }

    private func sampleRoiLuma16x16(roi: (Int, Int, Int, Int), screenW: Int, screenH: Int) -> [UInt8]? {
        #if canImport(XCTest) && os(iOS)
        return onMainThreadSync {
            guard let cg = XCUIScreen.main.screenshot().image.cgImage,
                  screenW > 0, screenH > 0 else { return nil }
            let scaleX = CGFloat(cg.width) / CGFloat(screenW)
            let scaleY = CGFloat(cg.height) / CGFloat(screenH)
            let cropRect = CGRect(
                x: max(0, CGFloat(roi.0) * scaleX),
                y: max(0, CGFloat(roi.1) * scaleY),
                width: max(1, CGFloat(roi.2) * scaleX),
                height: max(1, CGFloat(roi.3) * scaleY)
            ).intersection(CGRect(x: 0, y: 0, width: cg.width, height: cg.height))
            guard !cropRect.isNull, cropRect.width >= 1, cropRect.height >= 1,
                  let cropped = cg.cropping(to: cropRect) else { return nil }
            var pixels = [UInt8](repeating: 0, count: 256)
            let colorSpace = CGColorSpaceCreateDeviceGray()
            let ok = pixels.withUnsafeMutableBytes { buf -> Bool in
                guard let base = buf.baseAddress,
                      let ctx = CGContext(
                          data: base,
                          width: 16,
                          height: 16,
                          bitsPerComponent: 8,
                          bytesPerRow: 16,
                          space: colorSpace,
                          bitmapInfo: CGImageAlphaInfo.none.rawValue
                      ) else { return false }
                ctx.interpolationQuality = .low
                ctx.draw(cropped, in: CGRect(x: 0, y: 0, width: 16, height: 16))
                return true
            }
            return ok ? pixels : nil
        }
        #else
        return nil
        #endif
    }

    private func isRoiLumaSettled(prev: [UInt8], curr: [UInt8], isTextInput: Bool) -> Bool {
        guard prev.count == 256 && curr.count == 256 else { return false }
        var stableCells = 0
        for i in 0..<256 {
            let diff = abs(Int(prev[i]) - Int(curr[i]))
            if diff <= 6 {
                stableCells += 1
            } else if !isTextInput && diff > 32 {
                return false
            }
        }
        return stableCells >= 252
    }

    private func runTier2VisualSettle(
        roi: (Int, Int, Int, Int),
        screenW: Int,
        screenH: Int,
        isTextInput: Bool,
        initialSample: [UInt8]?,
        initialTime: TimeInterval,
        visualCapMs: Int,
        remainingTimeoutMs: Int,
        tier1StillValid: () -> Bool
    ) -> Bool? {
        let minGapSec: TimeInterval = 0.024
        let capSec = TimeInterval(min(visualCapMs, remainingTimeoutMs)) / 1000.0
        let visualStarted = ProcessInfo.processInfo.systemUptime

        var prev: [UInt8]
        if let first = initialSample {
            let elapsed = ProcessInfo.processInfo.systemUptime - initialTime
            if elapsed < minGapSec { Thread.sleep(forTimeInterval: minGapSec - elapsed) }
            prev = first
        } else {
            guard let first = sampleRoiLuma16x16(roi: roi, screenW: screenW, screenH: screenH) else { return false }
            Thread.sleep(forTimeInterval: minGapSec)
            prev = first
        }

        while true {
            if !tier1StillValid() { return nil }
            guard let curr = sampleRoiLuma16x16(roi: roi, screenW: screenW, screenH: screenH) else { return false }
            if isRoiLumaSettled(prev: prev, curr: curr, isTextInput: isTextInput) { return true }
            if ProcessInfo.processInfo.systemUptime - visualStarted >= capSec { return false }
            prev = curr
            Thread.sleep(forTimeInterval: minGapSec)
        }
    }

    private func resolveSelector(snap: LiveIosSnapshot, sel: [String: Any]) -> [Int] {
        guard let kind = sel["kind"] as? String else { return [] }
        if kind == "within", let val = sel["value"] as? [String: Any],
           let ancSel = val["ancestor"] as? [String: Any],
           let tgtSel = val["target"] as? [String: Any] {
            let ancestors = resolveSelector(snap: snap, sel: ancSel)
            if ancestors.isEmpty { return [] }
            return resolveSelector(snap: snap, sel: tgtSel).filter { idx in
                ancestors.contains { anc in isAncestor(snap: snap, ancestor: anc, nodeIdx: idx) }
            }
        }
        return snap.nodes.filter { $0.isVisible && matchesSingle(snap: snap, node: $0, sel: sel) }.map { $0.idx }
    }

    private func isAncestor(snap: LiveIosSnapshot, ancestor: Int, nodeIdx: Int) -> Bool {
        var cur = nodeIdx
        var hops = 0
        while hops <= snap.nodes.count {
            guard cur >= 0 && cur < snap.nodes.count else { return false }
            let p = snap.nodes[cur].parentIdx
            if p < 0 { return false }
            if p == ancestor { return true }
            cur = p
            hops += 1
        }
        return false
    }

    private func matchesSingle(snap: LiveIosSnapshot, node: CapturedIosNode, sel: [String: Any]) -> Bool {
        guard let kind = sel["kind"] as? String else { return false }
        switch kind {
        case "test_id":
            guard let exp = sel["value"] as? String, let tid = node.testId else { return false }
            return tid == exp || tid.hasSuffix(":id/\(exp)")
        case "text":
            return node.text == (sel["value"] as? String)
        case "text_contains":
            guard let sub = sel["value"] as? String, let t = node.text else { return false }
            return t.contains(sub)
        case "label":
            return node.label == (sel["value"] as? String)
        case "placeholder":
            return node.placeholder == (sel["value"] as? String)
        case "role":
            return Self.roleSnakeName(node.role) == (sel["value"] as? String)
        case "all":
            guard let arr = sel["value"] as? [[String: Any]] else { return false }
            return arr.allSatisfy { matchesSingle(snap: snap, node: node, sel: $0) }
        case "within":
            guard let val = sel["value"] as? [String: Any],
                  let ancSel = val["ancestor"] as? [String: Any],
                  let tgtSel = val["target"] as? [String: Any] else { return false }
            guard matchesSingle(snap: snap, node: node, sel: tgtSel) else { return false }
            let ancestors = resolveSelector(snap: snap, sel: ancSel)
            return ancestors.contains { anc in isAncestor(snap: snap, ancestor: anc, nodeIdx: node.idx) }
        default:
            return false
        }
    }

    private func evaluateCandidate(
        snap: LiveIosSnapshot,
        matches: [Int],
        actionObj: [String: Any]
    ) -> (satisfiedNoElement: Bool, matchedNode: CapturedIosNode?, mismatchReason: String?) {
        let op = (actionObj["op"] as? String) ?? "tap"
        if op == "press_back" || op == "press_key" || op == "press_key_combo" || op == "global_action" ||
            op == "hide_keyboard" || op == "tap_at" || op == "long_press_at" || op == "swipe_at" { return (true, nil, nil) }
        if op == "assert_not_visible" || (op == "expect" && (actionObj["condition"] as? String) == "not_to_be_visible") {
            return matches.isEmpty ? (true, nil, nil) : (false, nil, "expected element not to be visible")
        }
        if op == "expect", let cond = actionObj["condition"] as? String {
            if cond == "to_have_count", let expCount = actionObj["count"] as? Int {
                if matches.count == expCount {
                    return matches.count == 1 ? (false, snap.nodes[matches[0]], nil) : (true, nil, nil)
                }
                return (false, nil, "expected count \(expCount), actual \(matches.count)")
            }
            guard matches.count == 1 else {
                return (false, nil, "expected 1 matching visible element for \(cond), got \(matches.count)")
            }
            let n = snap.nodes[matches[0]]
            let txt = n.text ?? ""
            switch cond {
            case "to_be_visible": return (false, n, nil)
            case "to_be_enabled": return n.isEnabled ? (false, n, nil) : (false, nil, "element is disabled")
            case "to_be_disabled": return !n.isEnabled ? (false, n, nil) : (false, nil, "element is enabled")
            case "to_be_checked": return n.isChecked ? (false, n, nil) : (false, nil, "element is unchecked")
            case "not_to_be_checked": return !n.isChecked ? (false, n, nil) : (false, nil, "element is checked")
            case "to_be_focused": return n.isFocused ? (false, n, nil) : (false, nil, "element is not focused")
            case "to_have_text":
                let exp = (actionObj["expected"] as? String) ?? ""
                return txt == exp ? (false, n, nil) : (false, nil, "expected '\(exp)', got '\(txt)'")
            case "to_contain_text":
                let sub = (actionObj["substring"] as? String) ?? ""
                return txt.contains(sub) ? (false, n, nil) : (false, nil, "expected substring '\(sub)', got '\(txt)'")
            case "to_match_text":
                let pat = (actionObj["pattern"] as? String) ?? ""
                if txt.range(of: pat, options: .regularExpression) != nil { return (false, n, nil) }
                return (false, nil, "text '\(txt)' did not match /\(pat)/")
            default:
                return (false, nil, "unsupported condition \(cond)")
            }
        }
        return matches.count == 1 ? (false, snap.nodes[matches[0]], nil) : (false, nil, "expected unique element, matched \(matches.count)")
    }

    private func performIosGesture(on target: CapturedIosNode, actionObj: [String: Any]) {
        #if canImport(XCTest) && os(iOS)
        let cx = Double(target.x) + Double(target.w) / 2.0
        let cy = Double(target.y) + Double(target.h) / 2.0
        let op = (actionObj["op"] as? String) ?? "tap"
        let durationMs = (actionObj["duration_ms"] as? Int) ?? 600
        let dx = Double((actionObj["dx"] as? Int) ?? 0)
        let dy = Double((actionObj["dy"] as? Int) ?? -320)
        let scalePct = Double((actionObj["scale_percent"] as? Int) ?? 150)
        let setValueStr = (actionObj["value"] as? String) ?? ""
        let textInput = (actionObj["text"] as? String) ?? ""
        let clearFirst = (actionObj["clear_first"] as? Bool) ?? true
        let imeAction = actionObj["ime_action"] as? String
        let clipboardKind = (actionObj["action"] as? String) ?? ""
        let targetQueryKey = target.testId ?? target.label ?? ""
        // Resolve `drag_to` destination BEFORE entering `@MainActor` closure so `actionObj` is never sent across isolation boundaries (Swift 6 safe).
        var dragDst: (x: Double, y: Double)? = nil
        if op == "drag_to",
           let dstSel = actionObj["target"] as? [String: Any],
           let snap = try? captureArenaOnMainThread(),
           let dstIdx = resolveSelector(snap: snap, sel: dstSel).first {
            let dstNode = snap.nodes[dstIdx]
            dragDst = (Double(dstNode.x) + Double(dstNode.w) / 2.0, Double(dstNode.y) + Double(dstNode.h) / 2.0)
        }
        let resolvedDragDst = dragDst
        onMainThreadSync {
            let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
            let origin = app.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0))
            let pt = origin.withOffset(CGVector(dx: cx, dy: cy))
            switch op {
            case "tap":
                pt.tap()
            case "double_tap":
                pt.doubleTap()
            case "long_press":
                let dur = Double(durationMs) / 1000.0
                pt.press(forDuration: max(0.1, dur))
            case "swipe":
                let dst = origin.withOffset(CGVector(dx: cx + dx, dy: cy + dy))
                pt.press(forDuration: 0.02, thenDragTo: dst)
            case "pinch":
                let scale = max(0.1, min(5.0, scalePct / 100.0))
                let el = app.descendants(matching: .any).matching(NSPredicate(format: "identifier == %@", targetQueryKey)).firstMatch
                if el.exists {
                    el.pinch(withScale: CGFloat(scale), velocity: scale >= 1.0 ? 1.0 : -1.0)
                }
            case "drag_to":
                if let d = resolvedDragDst {
                    let dst = origin.withOffset(CGVector(dx: d.x, dy: d.y))
                    let holdSec = max(0.05, min(2.0, Double(durationMs) / 1000.0 * 0.25))
                    pt.press(forDuration: holdSec, thenDragTo: dst)
                }
            case "set_value":
                if let pos = Double(setValueStr) {
                    let slider = !targetQueryKey.isEmpty
                        ? app.sliders.matching(NSPredicate(format: "identifier == %@ OR label == %@", targetQueryKey, targetQueryKey)).firstMatch
                        : app.sliders.firstMatch
                    let targetSlider = slider.exists ? slider : app.sliders.firstMatch
                    if targetSlider.exists {
                        targetSlider.adjust(toNormalizedSliderPosition: CGFloat(max(0.0, min(1.0, pos))))
                    }
                } else if !setValueStr.isEmpty {
                    let wheel = !targetQueryKey.isEmpty
                        ? app.pickerWheels.matching(NSPredicate(format: "identifier == %@ OR label == %@", targetQueryKey, targetQueryKey)).firstMatch
                        : app.pickerWheels.firstMatch
                    let targetWheel = wheel.exists ? wheel : app.pickerWheels.firstMatch
                    if targetWheel.exists {
                        targetWheel.adjust(toPickerWheelValue: setValueStr)
                    }
                }
            case "clipboard_action":
                pt.tap()
                let menuLabel: String
                switch clipboardKind {
                case "copy": menuLabel = "Copy"
                case "cut": menuLabel = "Cut"
                case "paste": menuLabel = "Paste"
                default: return
                }
                let menuItem = app.menuItems[menuLabel]
                if menuItem.exists && menuItem.isHittable {
                    menuItem.tap()
                    return
                }
                switch clipboardKind {
                case "copy":
                    app.typeKey("c", modifierFlags: .command)
                case "cut":
                    app.typeKey("x", modifierFlags: .command)
                case "paste":
                    if let clip = UIPasteboard.general.string, !clip.isEmpty {
                        app.typeText(clip)
                    }
                default:
                    break
                }
            case "type_text":
                if clearFirst, let existing = target.editableValue, !existing.isEmpty {
                    let tailX = min(cx + Double(target.w) * 0.4, Double(target.x + target.w) - 4.0)
                    let tailPt = origin.withOffset(CGVector(dx: max(Double(target.x) + 2.0, tailX), dy: cy))
                    tailPt.tap()
                    let deletes = String(repeating: XCUIKeyboardKey.delete.rawValue, count: existing.count)
                    app.typeText(deletes)
                } else {
                    pt.tap()
                }
                app.typeText(textInput)
                if let ime = imeAction, !ime.isEmpty {
                    app.typeText("\n")
                }
            case "clear_text":
                if let existing = target.editableValue, !existing.isEmpty {
                    let tailX = min(cx + Double(target.w) * 0.4, Double(target.x + target.w) - 4.0)
                    let tailPt = origin.withOffset(CGVector(dx: max(Double(target.x) + 2.0, tailX), dy: cy))
                    tailPt.tap()
                    let deletes = String(repeating: XCUIKeyboardKey.delete.rawValue, count: existing.count)
                    app.typeText(deletes)
                } else {
                    pt.tap()
                }
            default:
                break
            }
        }
        #endif
    }

    private func performIosBack(screenWidth: Double, screenHeight: Double) {
        #if canImport(XCTest) && os(iOS)
        onMainThreadSync {
            let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
            let navBack = app.navigationBars.buttons.element(boundBy: 0)
            if navBack.exists && navBack.isHittable {
                navBack.tap()
                return
            }
            // Fallback to iOS interactive left-edge pop gesture
            let origin = app.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0))
            let start = origin.withOffset(CGVector(dx: 8.0, dy: screenHeight * 0.5))
            let end = origin.withOffset(CGVector(dx: max(120.0, screenWidth * 0.75), dy: screenHeight * 0.5))
            start.press(forDuration: 0.02, thenDragTo: end)
        }
        #endif
    }

    #if canImport(Network)
    private func startRecordPoller() {
        stopRecordPoller()
        lastRecordedHash = nil
        lastRecordedTexts.removeAll()
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + .milliseconds(120), repeating: .milliseconds(180))
        timer.setEventHandler { [weak self] in
            self?.pollAndEmitRecordedEvent()
        }
        timer.resume()
        recordTimer = timer
    }

    private func stopRecordPoller() {
        recordTimer?.cancel()
        recordTimer = nil
    }

    private func pollAndEmitRecordedEvent() {
        guard recordMode, !activeConnections.isEmpty else { return }
        guard let snap = try? captureArenaOnMainThread() else { return }
        if lastRecordedTexts.count > 4096 {
            lastRecordedTexts.removeAll(keepingCapacity: true)
        }
        defer { lastRecordedHash = snap.structuralHash }
        guard let prev = lastRecordedHash, prev != snap.structuralHash else {
            for n in snap.nodes where n.isVisible {
                if let key = n.testId ?? n.label, let txt = n.text {
                    lastRecordedTexts[key] = txt
                }
            }
            return
        }

        // Detect text edits or newly focused interactive elements and stream OP_EVENT_TOUCH_CAPTURED
        var emittedNode: CapturedIosNode?
        var actionObj: [String: Any] = ["op": "tap"]

        for n in snap.nodes where n.isVisible {
            let key = n.testId ?? n.label ?? "node_\(n.idx)"
            if let txt = n.text, let oldTxt = lastRecordedTexts[key], oldTxt != txt, n.role == 5 {
                emittedNode = n
                actionObj = ["op": "type_text", "text": txt, "clear_first": true]
                lastRecordedTexts[key] = txt
                break
            }
            if let txt = n.text {
                lastRecordedTexts[key] = txt
            }
            if emittedNode == nil && n.isFocused {
                emittedNode = n
            }
        }

        guard let node = emittedNode else { return }
        let selectorObj: [String: Any]
        if let tid = node.testId, !tid.isEmpty {
            selectorObj = ["kind": "test_id", "value": tid]
        } else if let lbl = node.label, !lbl.isEmpty {
            selectorObj = ["kind": "label", "value": lbl]
        } else if let txt = node.text, !txt.isEmpty {
            selectorObj = ["kind": "text", "value": txt]
        } else {
            selectorObj = ["kind": "role", "value": Self.roleSnakeName(node.role)]
        }

        let monoMs = UInt64(max(0, (ProcessInfo.processInfo.systemUptime - epochUptime) * 1000.0))
        let evDict: [String: Any] = [
            "mono_ms": monoMs,
            "x": Int(node.x) + Int(node.w) / 2,
            "y": Int(node.y) + Int(node.h) / 2,
            "action": actionObj,
            "selector": selectorObj,
            "post_landmark": NSNull()
        ]
        guard let payload = try? JSONSerialization.data(withJSONObject: evDict) else { return }
        let frame = Self.encodeFrame(
            opcode: Self.opEventTouchCaptured,
            requestId: 0,
            flags: Self.flagStreamEvent,
            payload: payload
        )
        for (_, conn) in activeConnections {
            conn.send(content: frame, completion: .idempotent)
        }
    }
    #endif

    private func performIosSwipe(x0: Double, y0: Double, x1: Double, y1: Double, durationMs: Int) {
        #if canImport(XCTest) && os(iOS)
        let _ = durationMs
        onMainThreadSync {
            let app = targetBundleId.map { XCUIApplication(bundleIdentifier: $0) } ?? XCUIApplication()
            let origin = app.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0))
            let start = origin.withOffset(CGVector(dx: x0, dy: y0))
            let end = origin.withOffset(CGVector(dx: x1, dy: y1))
            start.press(forDuration: 0.02, thenDragTo: end)
        }
        #endif
    }

    private func encodeActionResponse(
        ok: Bool,
        settled: Int,
        elapsedMs: Int,
        node: CapturedIosNode?,
        diagnostic: String?,
        visualSettled: Bool? = nil
    ) throws -> Data {
        var dict: [String: Any] = [
            "ok": ok,
            "settled_frames": settled,
            "elapsed_ms": max(0, elapsedMs),
            "matched_text": node?.text as Any? ?? NSNull(),
            "diagnostic": diagnostic as Any? ?? NSNull(),
            "visual_settled": visualSettled as Any? ?? NSNull()
        ]
        if let n = node {
            dict["matched_bounds"] = ["x": n.x, "y": n.y, "w": n.w, "h": n.h]
        } else {
            dict["matched_bounds"] = NSNull()
        }
        return try JSONSerialization.data(withJSONObject: dict)
    }

    private static func roleSnakeName(_ role: UInt16) -> String {
        switch role {
        case 1: return "window"
        case 2: return "view"
        case 3: return "button"
        case 4: return "text"
        case 5: return "text_input"
        case 6: return "image"
        case 7: return "scroll_view"
        case 8: return "switch"
        case 9: return "checkbox"
        case 10: return "list"
        case 11: return "list_item"
        case 12: return "dialog"
        case 13: return "alert"
        case 14: return "keyboard"
        default: return "unknown"
        }
    }

    #if canImport(XCTest) && os(iOS)
    private static func mapElementType(_ t: XCUIElement.ElementType) -> UInt16 {
        switch t {
        case .window: return 1
        case .button: return 3
        case .staticText: return 4
        case .textField, .secureTextField, .textView, .searchField: return 5
        case .image: return 6
        case .scrollView, .collectionView: return 7
        case .switch, .toggle: return 8
        case .checkBox: return 9
        case .table: return 10
        case .cell: return 11
        case .sheet: return 12
        case .alert: return 13
        case .keyboard: return 14
        default: return 2
        }
    }
    #endif

    private static func patchU32(_ buf: inout Data, offset: Int, value: UInt32) {
        var le = value.littleEndian
        withUnsafeBytes(of: &le) { bytes in
            buf.replaceSubrange(offset..<(offset + 4), with: bytes)
        }
    }

    private static func packFlatNode(
        parent: UInt32, firstChild: UInt32, nextSibling: UInt32, flags: UInt32,
        role: UInt16, layer: UInt8, x: Int16, y: Int16, w: Int16, h: Int16,
        testId: UInt32, label: UInt32, text: UInt32, placeholder: UInt32, className: UInt32
    ) -> Data {
        var d = Data(capacity: 48)
        func put32(_ v: UInt32) { var le = v.littleEndian; withUnsafeBytes(of: &le) { d.append(contentsOf: $0) } }
        func put16(_ v: UInt16) { var le = v.littleEndian; withUnsafeBytes(of: &le) { d.append(contentsOf: $0) } }
        func putI16(_ v: Int16) { var le = v.littleEndian; withUnsafeBytes(of: &le) { d.append(contentsOf: $0) } }

        put32(parent)
        put32(firstChild)
        put32(nextSibling)
        put32(flags)
        put16(role)
        d.append(layer)
        d.append(255)
        putI16(x)
        putI16(y)
        putI16(w)
        putI16(h)
        put32(testId)
        put32(label)
        put32(text)
        put32(placeholder)
        put32(className)
        return d
    }

    private static func packArenaHeaderAndPools(
        monoMs: UInt64, width: UInt16, height: UInt16, pkgId: UInt32,
        records: [Data], endOffsets: [UInt32], stringBytes: Data
    ) -> Data {
        var out = Data(capacity: 32 + records.count * 48 + endOffsets.count * 4 + stringBytes.count)
        out.append(contentsOf: "OXUI".utf8)
        func put64(_ v: UInt64) { var le = v.littleEndian; withUnsafeBytes(of: &le) { out.append(contentsOf: $0) } }
        func put32(_ v: UInt32) { var le = v.littleEndian; withUnsafeBytes(of: &le) { out.append(contentsOf: $0) } }
        func put16(_ v: UInt16) { var le = v.littleEndian; withUnsafeBytes(of: &le) { out.append(contentsOf: $0) } }

        put64(monoMs)
        put16(width)
        put16(height)
        put32(pkgId)
        put32(UInt32(records.count))
        put32(UInt32(endOffsets.count))
        put32(UInt32(stringBytes.count))
        for rec in records { out.append(rec) }
        for off in endOffsets { put32(off) }
        out.append(stringBytes)
        return out
    }
}
