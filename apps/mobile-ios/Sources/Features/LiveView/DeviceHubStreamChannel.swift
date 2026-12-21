import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - Device Hub WebSocket Channel & Wire Codec

/// Events emitted by an open simulator/emulator device-hub WebSocket channel.
public enum DeviceHubSocketEvent: Sendable, Equatable {
    case opened
    case text(String)
    case binary(Data)
    case closed(code: UInt16, reason: String)
}

/// Wire framing mode negotiated for a simulator/emulator WebSocket channel:
/// - `iosServeSimBinary`: `serve-sim` tagged binary JSON (`0x03`/`0x04`/`0x06`/`0x07`, `0x82`/`0x83`);
///   requires a binary-capable transport (post-`R-19D` `PenTransportManager` or direct hub bridge).
/// - `androidServeEmuText`: `serve-emu` UTF-8 JSON text (`touch`/`home`/`back`/`recents`/`key`/`text`).
/// - `unifiedJsonText`: UTF-8 JSON text protocol for `/ws/device-stream` — works on `PenTransportManager`
///   text frames today without tripping the speech-only binary-frame guard (`manager.rs:633`, `client.rs:2525`).
public enum DeviceHubWireEncoding: Sendable, Equatable {
    case iosServeSimBinary
    case androidServeEmuText
    case unifiedJsonText

    public static func forPath(_ wsPath: String, platform: DevicePreviewPlatform) -> DeviceHubWireEncoding {
        if wsPath.hasPrefix("/ws/device-stream") {
            return .unifiedJsonText
        }
        return platform == .ios ? .iosServeSimBinary : .androidServeEmuText
    }
}

/// Transport seam for a live simulator/emulator device-hub WebSocket (`/ws/device-stream`,
/// `/api/device-hub/vendor/serve-sim/helper/ws`, or `/api/device-hub/vendor/serve-emu/ws`).
public protocol DeviceHubSocketChannel: AnyObject, Sendable {
    var events: AsyncStream<DeviceHubSocketEvent> { get }
    func sendText(_ text: String) async throws
    func sendBinary(_ data: Data) async throws
    func close(reason: String) async
}

/// Screen geometry and orientation reported by `serve-sim` (`0x82`) or a stream control frame.
public struct DeviceHubScreenConfig: Sendable, Equatable {
    public let width: Double
    public let height: Double
    public let orientation: String
    public let inputUnavailable: Bool

    public init(width: Double, height: Double, orientation: String, inputUnavailable: Bool = false) {
        self.width = width
        self.height = height
        self.orientation = orientation
        self.inputUnavailable = inputUnavailable
    }

    /// Exact port of `packages/client-runtime/src/device/stream.ts:1525-1540` `rawPoint(x, y)`.
    /// `serve-sim` streams the raw portrait framebuffer; rotated iOS simulators remap normalized frame
    /// coordinates back into raw framebuffer space.
    public func rawPoint(_ point: DeviceNormalizedPoint, platform: DevicePreviewPlatform) -> DeviceNormalizedPoint {
        let clampedX = min(1, max(0, point.x))
        let clampedY = min(1, max(0, point.y))
        guard platform == .ios, width <= height else {
            return DeviceNormalizedPoint(x: clampedX, y: clampedY)
        }
        switch orientation {
        case "landscape_left":
            return DeviceNormalizedPoint(x: clampedY, y: 1 - clampedX)
        case "landscape_right":
            return DeviceNormalizedPoint(x: 1 - clampedY, y: clampedX)
        case "portrait_upside_down":
            return DeviceNormalizedPoint(x: 1 - clampedX, y: 1 - clampedY)
        default:
            return DeviceNormalizedPoint(x: clampedX, y: clampedY)
        }
    }
}

/// Encoded outbound WebSocket frame for a hub socket.
public enum DeviceHubWireFrame: Sendable, Equatable {
    case text(String)
    case binary(Data)
}

/// Decoded inbound hub WebSocket event.
public enum DeviceHubInboundEvent: Sendable, Equatable {
    case screenConfig(DeviceHubScreenConfig)
    case inputAdmitted
    case inputConnected(Bool)
    case status(DeviceStreamStatus)
    case rawFrame(width: Int, height: Int, data: Data)
    case unauthorized
}

/// Pure wire codec matching `packages/client-runtime/src/device/stream.ts` (`device-stream.browser.ts`)
/// and `crates/goat2-host-device/src/device/{hub_human_input.rs,phone_relay.rs}`.
public enum DeviceHubStreamCodec {
    public static let iosMsgTouch: UInt8 = 0x03
    public static let iosMsgButton: UInt8 = 0x04
    public static let iosMsgKey: UInt8 = 0x06
    public static let iosMsgOrientation: UInt8 = 0x07
    public static let iosTagScreenConfig: UInt8 = 0x82
    public static let iosTagInputAdmitted: UInt8 = 0x83
    /// `stream.ts:152-154`: `serve-emu` limits text packets to 300 UTF-8 bytes and 64 chunks.
    public static let androidMaxTextBytes = 300
    public static let androidMaxTextChunks = 64

    /// Builds a `serve-sim` tagged binary JSON frame (`[tag] + UTF8(JSON)`).
    public static func taggedJSON(tag: UInt8, payload: [String: Any]) -> Data? {
        guard JSONSerialization.isValidJSONObject(payload),
              let json = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys]) else {
            return nil
        }
        var out = Data(capacity: 1 + json.count)
        out.append(tag)
        out.append(json)
        return out
    }

    private static func jsonText(_ payload: [String: Any]) -> String? {
        guard JSONSerialization.isValidJSONObject(payload),
              let json = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys]) else {
            return nil
        }
        return String(decoding: json, as: UTF8.self)
    }

    /// Splits Android emulator text input into <= 300 UTF-8 byte chunks (capped at 64 chunks),
    /// matching `packages/client-runtime/src/device/stream.ts:1601-1617`.
    public static func androidTextChunks(_ text: String) -> [String] {
        guard !text.isEmpty else { return [] }
        var chunks: [String] = []
        var current = ""
        var currentBytes = 0
        for scalar in text.unicodeScalars {
            let scalarStr = String(scalar)
            let scalarBytes = scalarStr.utf8.count
            if currentBytes > 0 && currentBytes + scalarBytes > androidMaxTextBytes {
                chunks.append(current)
                if chunks.count >= androidMaxTextChunks { return chunks }
                current = ""
                currentBytes = 0
            }
            current.append(scalarStr)
            currentBytes += scalarBytes
        }
        if !current.isEmpty, chunks.count < androidMaxTextChunks {
            chunks.append(current)
        }
        return chunks
    }

    /// Encodes one `DeviceInputCommand` into outbound hub WebSocket frame(s) matching RN `stream.ts`.
    public static func encodeOutbound(
        _ command: DeviceInputCommand,
        platform: DevicePreviewPlatform,
        encoding: DeviceHubWireEncoding? = nil,
        screen: DeviceHubScreenConfig? = nil,
        nextOrientation: String? = nil
    ) -> [DeviceHubWireFrame] {
        let resolvedEncoding = encoding ?? (platform == .ios ? .iosServeSimBinary : .androidServeEmuText)
        func mapped(_ pt: DeviceNormalizedPoint) -> DeviceNormalizedPoint {
            screen?.rawPoint(pt, platform: platform)
                ?? DeviceNormalizedPoint(x: min(1, max(0, pt.x)), y: min(1, max(0, pt.y)))
        }

        if resolvedEncoding == .unifiedJsonText {
            return encodeUnifiedJsonText(command, platform: platform, mapped: mapped, nextOrientation: nextOrientation)
        }

        func touchFrame(_ phase: DeviceTouchPhase, _ pt: DeviceNormalizedPoint) -> DeviceHubWireFrame? {
            let p = mapped(pt)
            switch DeviceHubWire.touchMessage(phase, p, platform: platform) {
            case let .iosTouch(type, x, y):
                return taggedJSON(tag: iosMsgTouch, payload: ["type": type, "x": x, "y": y]).map(DeviceHubWireFrame.binary)
            case let .androidTouch(action, x, y):
                return jsonText(["type": "touch", "action": action, "x": x, "y": y]).map(DeviceHubWireFrame.text)
            default:
                return nil
            }
        }

        switch command {
        case let .touch(phase, pt):
            return touchFrame(phase, pt).map { [$0] } ?? []

        case let .tap(pt):
            return [touchFrame(.begin, pt), touchFrame(.end, pt)].compactMap { $0 }

        case let .swipe(from, to, durationMs):
            let steps = max(2, min(12, durationMs / 25))
            var frames: [DeviceHubWireFrame] = []
            frames.reserveCapacity(steps + 2)
            if let begin = touchFrame(.begin, from) { frames.append(begin) }
            for step in 1...steps {
                let t = Double(step) / Double(steps)
                let mid = DeviceNormalizedPoint(x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t)
                if let move = touchFrame(.move, mid) { frames.append(move) }
            }
            if let end = touchFrame(.end, to) { frames.append(end) }
            return frames

        case let .button(button):
            if button == .rotate {
                guard platform == .ios,
                      let orientation = nextOrientation, !orientation.isEmpty,
                      let data = taggedJSON(tag: iosMsgOrientation, payload: ["orientation": orientation]) else {
                    return []
                }
                return [.binary(data)]
            }
            guard let name = DeviceHubWire.buttonMessage(button, platform: platform) else { return [] }
            switch platform {
            case .ios:
                return taggedJSON(tag: iosMsgButton, payload: ["button": name]).map { [.binary($0)] } ?? []
            case .android:
                return jsonText(["type": name]).map { [.text($0)] } ?? []
            }

        case let .key(press, isDown):
            guard let wire = DeviceHubWire.keyMessage(press, isDown: isDown, platform: platform) else { return [] }
            switch wire {
            case let .iosKey(type, usage):
                return taggedJSON(tag: iosMsgKey, payload: ["type": type, "usage": usage]).map { [.binary($0)] } ?? []
            case .androidBack:
                return jsonText(["type": "back"]).map { [.text($0)] } ?? []
            case let .androidKey(keycode):
                return jsonText(["type": "key", "keycode": keycode]).map { [.text($0)] } ?? []
            case let .androidText(text):
                return androidTextChunks(text).compactMap { chunk in
                    jsonText(["type": "text", "text": chunk]).map(DeviceHubWireFrame.text)
                }
            case .iosTouch, .androidTouch:
                return []
            }
        }
    }

    private static func encodeUnifiedJsonText(
        _ command: DeviceInputCommand,
        platform: DevicePreviewPlatform,
        mapped: (DeviceNormalizedPoint) -> DeviceNormalizedPoint,
        nextOrientation: String?
    ) -> [DeviceHubWireFrame] {
        func touchJSON(_ phase: DeviceTouchPhase, _ pt: DeviceNormalizedPoint) -> DeviceHubWireFrame? {
            let p = mapped(pt)
            return jsonText(["type": "touch", "phase": phase.rawValue, "x": p.x, "y": p.y]).map(DeviceHubWireFrame.text)
        }
        switch command {
        case let .touch(phase, pt):
            return touchJSON(phase, pt).map { [$0] } ?? []
        case let .tap(pt):
            let p = mapped(pt)
            return jsonText(["type": "tap", "x": p.x, "y": p.y]).map { [.text($0)] } ?? []
        case let .swipe(from, to, durationMs):
            let p1 = mapped(from)
            let p2 = mapped(to)
            let clampedMs = min(5_000, max(50, durationMs))
            return jsonText([
                "type": "swipe",
                "x1": p1.x,
                "y1": p1.y,
                "x2": p2.x,
                "y2": p2.y,
                "durationMs": clampedMs,
            ]).map { [.text($0)] } ?? []
        case let .button(button):
            if button == .rotate {
                guard platform == .ios, let orientation = nextOrientation, !orientation.isEmpty else { return [] }
                return jsonText(["type": "orientation", "orientation": orientation]).map { [.text($0)] } ?? []
            }
            guard let name = DeviceHubWire.buttonMessage(button, platform: platform) else { return [] }
            return jsonText(["type": "button", "button": name]).map { [.text($0)] } ?? []
        case let .key(press, isDown):
            guard let wire = DeviceHubWire.keyMessage(press, isDown: isDown, platform: platform) else { return [] }
            switch wire {
            case let .iosKey(type, usage):
                return jsonText(["type": "key", "phase": type, "usage": usage]).map { [.text($0)] } ?? []
            case .androidBack:
                return jsonText(["type": "button", "button": "back"]).map { [.text($0)] } ?? []
            case let .androidKey(keycode):
                return jsonText(["type": "key", "keycode": keycode]).map { [.text($0)] } ?? []
            case let .androidText(text):
                return androidTextChunks(text).compactMap { chunk in
                    jsonText(["type": "text", "text": chunk]).map(DeviceHubWireFrame.text)
                }
            case .iosTouch, .androidTouch:
                return []
            }
        }
    }

    /// Decodes an inbound binary frame from `serve-sim` (`0x82`/`0x83`) or a raw PNG/JPEG frame packet.
    public static func decodeInboundBinary(_ data: Data, platform: DevicePreviewPlatform) -> DeviceHubInboundEvent? {
        guard !data.isEmpty else { return nil }
        if platform == .ios, let first = data.first {
            if first == iosTagInputAdmitted {
                return .inputAdmitted
            }
            if first == iosTagScreenConfig {
                let payload = data.dropFirst()
                guard let obj = (try? JSONSerialization.jsonObject(with: payload)) as? [String: Any],
                      let config = parseScreenConfig(obj) else {
                    return nil
                }
                return .screenConfig(config)
            }
        }
        if let dims = PhysicalIosDeviceEndpoints.imageDimensions(data) {
            return .rawFrame(width: dims.width, height: dims.height, data: data)
        }
        return nil
    }

    /// Decodes an inbound text JSON frame from `serve-emu` or `/ws/device-stream`.
    public static func decodeInboundText(_ text: String) -> DeviceHubInboundEvent? {
        guard let data = text.data(using: .utf8),
              let obj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let type = (obj["type"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() else {
            return nil
        }
        switch type {
        case "unauthorized":
            return .unauthorized
        case "input":
            guard let connected = strictBool(obj["connected"]) else { return nil }
            return .inputConnected(connected)
        case "status":
            guard let status = (obj["status"] as? String)?.lowercased() else { return nil }
            switch status {
            case "connecting": return .status(.connecting)
            case "streaming": return .status(.streaming)
            case "error":
                let detail = (obj["detail"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                return .status(.error((detail?.isEmpty == false ? detail! : nil) ?? "Device stream failed."))
            default:
                return nil
            }
        case "screen", "config":
            return parseScreenConfig(obj).map(DeviceHubInboundEvent.screenConfig)
        case "frame":
            guard let b64 = obj["data"] as? String,
                  let imageData = Data(base64Encoded: b64), !imageData.isEmpty else {
                return nil
            }
            let dims = PhysicalIosDeviceEndpoints.imageDimensions(imageData)
            let width = strictInt(obj["width"]) ?? dims?.width ?? 390
            let height = strictInt(obj["height"]) ?? dims?.height ?? 844
            return .rawFrame(width: max(1, width), height: max(1, height), data: imageData)
        default:
            return nil
        }
    }

    private static func strictBool(_ raw: Any?) -> Bool? {
        guard let num = raw as? NSNumber, CFGetTypeID(num) == CFBooleanGetTypeID() else { return nil }
        return num.boolValue
    }

    private static func strictDouble(_ raw: Any?) -> Double? {
        guard let num = raw as? NSNumber, CFGetTypeID(num) != CFBooleanGetTypeID() else { return nil }
        let value = num.doubleValue
        return value.isFinite ? value : nil
    }

    private static func strictInt(_ raw: Any?) -> Int? {
        guard let num = raw as? NSNumber, CFGetTypeID(num) != CFBooleanGetTypeID() else { return nil }
        return num.intValue
    }

    private static func parseScreenConfig(_ obj: [String: Any]) -> DeviceHubScreenConfig? {
        guard let width = strictDouble(obj["width"]), width > 0,
              let height = strictDouble(obj["height"]), height > 0,
              let orientation = obj["orientation"] as? String, !orientation.isEmpty else {
            return nil
        }
        let inputUnavailable = strictBool(obj["inputUnavailable"]) ?? false
        return DeviceHubScreenConfig(width: width, height: height, orientation: orientation, inputUnavailable: inputUnavailable)
    }
}

// MARK: - Active Hub Session

/// Live hub WebSocket session tracked by `LivePreviewRelayBroker` for one `(environmentID, deviceKey)`.
final class DeviceHubActiveSession: @unchecked Sendable {
    let id = UUID()
    let platform: DevicePreviewPlatform
    let encoding: DeviceHubWireEncoding
    private let channel: any DeviceHubSocketChannel
    private let lock = NSLock()
    private var open = true
    private var iosInputAdmitted = false
    private var screenConfig: DeviceHubScreenConfig?
    private var wsFramesFlowing = false
    private var lastReportedInputConnected: Bool?

    init(
        platform: DevicePreviewPlatform,
        encoding: DeviceHubWireEncoding,
        channel: any DeviceHubSocketChannel
    ) {
        self.platform = platform
        self.encoding = encoding
        self.channel = channel
    }

    var isOpen: Bool { lock.withLock { open } }
    var hasLiveVideoFrames: Bool { lock.withLock { open && wsFramesFlowing } }
    var currentScreen: DeviceHubScreenConfig? { lock.withLock { screenConfig } }

    private var requiresIosBinaryAdmission: Bool {
        platform == .ios && encoding == .iosServeSimBinary
    }

    var isInputReady: Bool {
        lock.withLock {
            guard open else { return false }
            if requiresIosBinaryAdmission {
                return iosInputAdmitted && !(screenConfig?.inputUnavailable ?? false)
            }
            return !(screenConfig?.inputUnavailable ?? false)
        }
    }

    var hasExplicitInputRestriction: Bool {
        lock.withLock { screenConfig?.inputUnavailable == true }
    }

    func markClosed() {
        lock.withLock {
            open = false
            wsFramesFlowing = false
        }
    }

    func markWsFramesActive() {
        lock.withLock { wsFramesFlowing = true }
    }

    /// Updates screen config and returns `.inputConnected(...)` ONLY on real state transitions
    /// (avoiding a spurious `false` flicker when `0x82` arrives before `0x83` with `inputUnavailable == false`).
    func applyScreenConfig(_ config: DeviceHubScreenConfig) -> Bool? {
        lock.withLock {
            screenConfig = config
            if config.inputUnavailable {
                if lastReportedInputConnected == false { return nil }
                lastReportedInputConnected = false
                return false
            }
            // Wait for `0x83` before reporting `true` on binary `serve-sim`, without flickering `false`.
            if requiresIosBinaryAdmission && !iosInputAdmitted {
                return nil
            }
            return recomputeInputConnectedLocked()
        }
    }

    /// Marks `serve-sim` input admitted (`0x83`) and returns whether `.inputConnected(...)` changed.
    func applyIosInputAdmitted() -> Bool? {
        lock.withLock {
            iosInputAdmitted = true
            return recomputeInputConnectedLocked()
        }
    }

    /// Records explicit `.inputConnected` from the server and returns the value if it changed.
    func applyExplicitInputConnected(_ connected: Bool) -> Bool? {
        lock.withLock {
            if requiresIosBinaryAdmission { iosInputAdmitted = connected }
            if lastReportedInputConnected == connected { return nil }
            lastReportedInputConnected = connected
            return connected
        }
    }

    private func recomputeInputConnectedLocked() -> Bool? {
        let ready: Bool
        if !open {
            ready = false
        } else if requiresIosBinaryAdmission {
            ready = iosInputAdmitted && !(screenConfig?.inputUnavailable ?? false)
        } else {
            ready = !(screenConfig?.inputUnavailable ?? false)
        }
        if lastReportedInputConnected == ready { return nil }
        lastReportedInputConnected = ready
        return ready
    }

    /// Sends `command` over this hub socket. Returns `true` when the command was handled (including
    /// platform no-ops like iOS `.back` or Android key-up), or `false` if this session is not open/ready.
    func send(_ command: DeviceInputCommand, nextOrientation: String?) async throws -> Bool {
        let (ready, screen): (Bool, DeviceHubScreenConfig?) = lock.withLock {
            guard open else { return (false, nil) }
            let isReady = requiresIosBinaryAdmission
                ? (iosInputAdmitted && !(screenConfig?.inputUnavailable ?? false))
                : !(screenConfig?.inputUnavailable ?? false)
            return (isReady, screenConfig)
        }
        guard ready else { return false }

        let frames = DeviceHubStreamCodec.encodeOutbound(
            command,
            platform: platform,
            encoding: encoding,
            screen: screen,
            nextOrientation: nextOrientation
        )
        if frames.isEmpty {
            return true
        }
        let stepDelayMs: Int
        if case let .swipe(_, _, durationMs) = command, frames.count > 2 {
            stepDelayMs = min(20, max(1, durationMs / (frames.count - 1)))
        } else {
            stepDelayMs = 0
        }
        for (idx, frame) in frames.enumerated() {
            switch frame {
            case .text(let text):
                try await channel.sendText(text)
            case .binary(let data):
                try await channel.sendBinary(data)
            }
            if stepDelayMs > 0, idx + 1 < frames.count {
                try? await Task.sleep(for: .milliseconds(stepDelayMs))
            }
        }
        return true
    }

    func close(reason: String) async {
        markClosed()
        await channel.close(reason: reason)
    }
}

#if canImport(GoatClientCore)
/// Dedicated Pen 2 WebSocket channel for simulator/emulator device-hub streams backed by
/// `GoatClientCore.PenTransportManager`. Mirrors `PenLiveVoiceSocketChannel` lifecycle guarantees:
/// atomic manager detachment + off-thread `shutdown()` so no retain cycle or Tokio runtime leaks.
final class PenDeviceHubSocketChannel: DeviceHubSocketChannel, PenSocketListener, @unchecked Sendable {
    private let socketID: String
    private let lock = NSLock()
    private var transport: PenTransportManager?
    private var isOpen = false
    private var closed = false
    private var openFailure: (any Error)?
    private var openContinuation: CheckedContinuation<Void, any Error>?
    private let streamPair: (stream: AsyncStream<DeviceHubSocketEvent>, continuation: AsyncStream<DeviceHubSocketEvent>.Continuation)

    var events: AsyncStream<DeviceHubSocketEvent> { streamPair.stream }

    init(transport: PenTransportManager, socketID: String) {
        self.transport = transport
        self.socketID = socketID
        var cont: AsyncStream<DeviceHubSocketEvent>.Continuation!
        let stream = AsyncStream<DeviceHubSocketEvent>(bufferingPolicy: .bufferingNewest(64)) { continuation in
            cont = continuation
        }
        self.streamPair = (stream, cont)
    }

    func waitUntilOpen() async throws {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                let immediate: Result<Void, any Error>? = lock.withLock {
                    if isOpen { return .success(()) }
                    if closed {
                        return .failure(openFailure ?? DevicePreviewError.transport("Device hub stream closed before opening."))
                    }
                    openContinuation = continuation
                    return nil
                }
                if let immediate { continuation.resume(with: immediate) }
            }
        } onCancel: {
            Task { await self.close(reason: "open_cancelled") }
        }
    }

    func onOpen(socketId: String, generation: UInt64, path: PenPathKind) throws {
        let pending = lock.withLock { () -> CheckedContinuation<Void, any Error>? in
            guard !closed else { return nil }
            isOpen = true
            let cont = openContinuation
            openContinuation = nil
            return cont
        }
        pending?.resume(returning: ())
        streamPair.continuation.yield(.opened)
    }

    func onTextFrame(socketId: String, generation: UInt64, text: String) throws {
        streamPair.continuation.yield(.text(text))
    }

    func onBinaryFrame(socketId: String, generation: UInt64, data: Data) throws {
        streamPair.continuation.yield(.binary(data))
    }

    func onClose(event: PenCloseEvent) throws {
        let error: DevicePreviewError
        if event.code == 1008 || event.code == 4401 {
            error = .unauthorized
        } else {
            error = .transport(
                event.reason.isEmpty ? "Device hub stream closed (\(event.code))." : event.reason
            )
        }
        let (shouldFinish, pending, manager) = lock.withLock { () -> (Bool, CheckedContinuation<Void, any Error>?, PenTransportManager?) in
            guard !closed else { return (false, nil, nil) }
            closed = true
            openFailure = error
            let cont = openContinuation
            openContinuation = nil
            let detached = transport
            transport = nil
            return (true, cont, detached)
        }
        pending?.resume(throwing: error)
        if shouldFinish {
            streamPair.continuation.yield(.closed(code: event.code, reason: event.reason))
            streamPair.continuation.finish()
        }
        if let manager {
            DispatchQueue.global(qos: .utility).async { manager.shutdown() }
        }
    }

    func sendText(_ text: String) async throws {
        guard let manager = lock.withLock({ closed ? nil : transport }) else {
            throw DevicePreviewError.transport("Device hub stream is closed.")
        }
        try manager.sendText(socketId: socketID, text: text)
    }

    func sendBinary(_ data: Data) async throws {
        guard let manager = lock.withLock({ closed ? nil : transport }) else {
            throw DevicePreviewError.transport("Device hub stream is closed.")
        }
        try manager.sendBinary(socketId: socketID, data: data)
    }

    func close(reason: String) async {
        let error = DevicePreviewError.transport("Device hub stream closed (\(reason)).")
        let (shouldClose, pending, manager) = lock.withLock { () -> (Bool, CheckedContinuation<Void, any Error>?, PenTransportManager?) in
            guard !closed else { return (false, nil, nil) }
            closed = true
            openFailure = error
            let cont = openContinuation
            openContinuation = nil
            let detached = transport
            transport = nil
            return (true, cont, detached)
        }
        pending?.resume(throwing: error)
        guard shouldClose else { return }
        if let manager {
            _ = try? manager.closeSocket(socketId: socketID, code: 1000, reason: reason)
            DispatchQueue.global(qos: .utility).async { manager.shutdown() }
        }
        streamPair.continuation.finish()
    }
}
#endif
