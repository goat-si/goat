import Foundation

// MARK: - Client contract

/// Async seam to the paired host's device service. The core bridge (M1-INT / M2-A) supplies the live client; until
/// it does, the device preview routes are not registered (LiveSurfaceDestinations), so no entry point shows.
public protocol DevicePreviewClientProtocol: Sendable {
    func loadSnapshot(threadId: String) async throws -> DeviceServiceSnapshot
    func liveAccess() async -> DeviceLiveAccessReading
    /// The live stream of one device (hub stream, or the physical iOS screenshot poll).
    func openStream(deviceKey: String) async throws -> AsyncStream<DeviceStreamEvent>
    func send(_ command: DeviceInputCommand, deviceKey: String) async throws
    func shutdown(deviceKey: String) async throws
    /// Whether the computer lets a phone take a device out of a thread. Older ones do not.
    func canRemoveDevices() async -> Bool
    /// Ends the thread's session with the device and leaves the device running.
    func removeFromThread(threadId: String, deviceKey: String) async throws
    /// RN deviceEnvironment.list({ retryHostId }).
    func retryHost(hostId: String) async throws
    /// RN deviceEnvironment.list({ inspectOnly: true }).
    func inspectTools() async throws
}

public extension DevicePreviewClientProtocol {
    func canRemoveDevices() async -> Bool { false }
    func removeFromThread(threadId: String, deviceKey: String) async throws { throw DevicePreviewError.unsupported }
}

// MARK: - Deterministic in-memory client (tests and explicit Preview mode)

/// In-memory device service that records every call. Tests push stream events with emit(_:deviceKey:) and can
/// hold a send open or make calls fail.
public actor PreviewDevicePreviewClient: DevicePreviewClientProtocol {
    public enum Call: Sendable, Equatable {
        case openStream(String)
        case send(DeviceInputCommand, deviceKey: String)
        case shutdown(String)
        case remove(String, threadId: String)
        case retryHost(String)
        case inspectTools
    }

    private var snapshot: DeviceServiceSnapshot
    private var reading: DeviceLiveAccessReading
    private var continuations: [String: AsyncStream<DeviceStreamEvent>.Continuation] = [:]
    private var holdSend = false
    private var heldSend: CheckedContinuation<Void, Never>?
    private var holdLoad = false
    private var heldLoad: CheckedContinuation<Void, Never>?
    private var initialStatus: DeviceStreamStatus? = .connecting
    private var loadFailure: DevicePreviewError?
    private var streamFailure: DevicePreviewError?
    private var actionFailure: DevicePreviewError?
    private var removesDevices = true
    public private(set) var loadCount = 0
    public private(set) var calls: [Call] = []

    private let followsRequestedThread: Bool
    private let demoStreams: Bool
    private var demoSeq: UInt64 = 0

    /// followsRequestedThread: every session belongs to the thread that asks (Preview mode opens any thread).
    /// demoStreams: a new stream streams at once with a drawn demo frame and input connected.
    public init(
        snapshot: DeviceServiceSnapshot = .preview, liveAccess: DeviceLiveAccessReading = .supported(.control),
        followsRequestedThread: Bool = false, demoStreams: Bool = false
    ) {
        self.snapshot = snapshot
        self.reading = liveAccess
        self.followsRequestedThread = followsRequestedThread
        self.demoStreams = demoStreams
    }

    // Test hooks.
    public func setSnapshot(_ snapshot: DeviceServiceSnapshot) { self.snapshot = snapshot }
    public func setLiveAccess(_ reading: DeviceLiveAccessReading) { self.reading = reading }
    public func setLoadFailure(_ error: DevicePreviewError?) { loadFailure = error }
    public func setStreamFailure(_ error: DevicePreviewError?) { streamFailure = error }
    public func setActionFailure(_ error: DevicePreviewError?) { actionFailure = error }
    public func setRemovesDevices(_ removes: Bool) { removesDevices = removes }
    public func holdNextSend() { holdSend = true }
    public var isSendHeld: Bool { heldSend != nil }
    public func holdNextLoad() { holdLoad = true }
    public var isLoadHeld: Bool { heldLoad != nil }
    /// The status a new stream reports first (nil: a viewer that never reports, for the bootstrap timeout).
    public func setInitialStatus(_ status: DeviceStreamStatus?) { initialStatus = status }
    public var openStreamKeys: [String] { continuations.keys.sorted() }

    public func resumeHeldSend() {
        heldSend?.resume()
        heldSend = nil
    }

    public func resumeHeldLoad() {
        heldLoad?.resume()
        heldLoad = nil
    }

    /// Pushes an event to the viewer of the device.
    public func emit(_ event: DeviceStreamEvent, deviceKey: String) {
        continuations[deviceKey]?.yield(event)
    }

    /// Ends the device's stream the way a crashed viewer process would.
    public func finishStream(deviceKey: String) {
        continuations.removeValue(forKey: deviceKey)?.finish()
    }

    public func loadSnapshot(threadId: String) async throws -> DeviceServiceSnapshot {
        loadCount += 1
        // A held list tells what was there when it was asked for.
        let snapshot = snapshot
        if holdLoad {
            holdLoad = false
            await withCheckedContinuation { heldLoad = $0 }
        }
        if let loadFailure { throw loadFailure }
        guard followsRequestedThread else { return snapshot }
        var followed = snapshot
        followed.sessions = snapshot.sessions.map {
            DeviceSessionRecord(threadId: threadId, hostId: $0.hostId, deviceId: $0.deviceId, platform: $0.platform, openedAt: $0.openedAt)
        }
        return followed
    }

    public func liveAccess() async -> DeviceLiveAccessReading { reading }

    public func openStream(deviceKey: String) async throws -> AsyncStream<DeviceStreamEvent> {
        calls.append(.openStream(deviceKey))
        if let streamFailure { throw streamFailure }
        let known = snapshot.sessions.contains {
            ThreadDevicePreviews.key(hostId: $0.hostId, deviceId: $0.deviceId) == deviceKey
        }
        guard known else { throw DevicePreviewError.deviceNotFound(key: deviceKey) }
        continuations.removeValue(forKey: deviceKey)?.finish()
        let (stream, continuation) = AsyncStream<DeviceStreamEvent>.makeStream(bufferingPolicy: .bufferingNewest(64))
        continuations[deviceKey] = continuation
        if let initialStatus { continuation.yield(.status(initialStatus)) }
        if demoStreams {
            demoSeq &+= 1
            continuation.yield(.status(.streaming))
            continuation.yield(.frame(DevicePreviewDemoFrames.frame(seq: demoSeq)))
            continuation.yield(.inputConnected(true))
        }
        return stream
    }

    public func send(_ command: DeviceInputCommand, deviceKey: String) async throws {
        calls.append(.send(command, deviceKey: deviceKey))
        if holdSend {
            holdSend = false
            await withCheckedContinuation { heldSend = $0 }
        }
        if let actionFailure { throw actionFailure }
    }

    public func shutdown(deviceKey: String) async throws {
        calls.append(.shutdown(deviceKey))
        if let actionFailure { throw actionFailure }
        // Like the host: the device's sessions end and its stream closes.
        snapshot.sessions.removeAll { ThreadDevicePreviews.key(hostId: $0.hostId, deviceId: $0.deviceId) == deviceKey }
        continuations.removeValue(forKey: deviceKey)?.finish()
    }

    public func canRemoveDevices() async -> Bool { removesDevices }

    public func removeFromThread(threadId: String, deviceKey: String) async throws {
        calls.append(.remove(deviceKey, threadId: threadId))
        if let actionFailure { throw actionFailure }
        snapshot.sessions.removeAll {
            (followsRequestedThread || $0.threadId == threadId)
                && ThreadDevicePreviews.key(hostId: $0.hostId, deviceId: $0.deviceId) == deviceKey
        }
        continuations.removeValue(forKey: deviceKey)?.finish()
    }

    public func retryHost(hostId: String) async throws {
        calls.append(.retryHost(hostId))
        if let actionFailure { throw actionFailure }
    }

    public func inspectTools() async throws {
        calls.append(.inspectTools)
        if let actionFailure { throw actionFailure }
    }
}

public extension DeviceServiceSnapshot {
    static let previewThreadId = "thr-device-preview"

    /// Preview fleet: an iOS simulator on this machine, an Android emulator on an SSH host, a physical iPhone.
    static let preview = DeviceServiceSnapshot(
        hosts: [
            DeviceHostRecord(
                id: "local", label: "mac-studio",
                tools: DeviceToolVersions(
                    hub: DeviceToolVersion(requiredVersion: "0.9.4", installedVersions: ["0.9.4"], runningVersion: "0.9.4"),
                    agent: DeviceToolVersion(requiredVersion: "", installedVersions: [], runningVersion: nil)
                )
            ),
            DeviceHostRecord(id: "mbp", label: "MacBook Pro"),
        ],
        hostStatuses: ["local": DeviceHostStatusRecord(status: .ready), "mbp": DeviceHostStatusRecord(status: .ready)],
        devices: [
            DeviceSummaryRecord(
                hostId: "local", id: "A1B2-SIM", platform: .ios, name: "iPhone 17 Pro", version: "26.1",
                booted: true, physical: false
            ),
            DeviceSummaryRecord(
                hostId: "mbp", id: "emulator-5554", platform: .android, name: "Pixel 9", version: "16",
                booted: true, physical: false
            ),
            DeviceSummaryRecord(
                hostId: "local", id: "00008140-IPHONE", platform: .ios, name: "Jun's iPhone", version: "26.0",
                booted: true, physical: true
            ),
        ],
        sessions: [
            DeviceSessionRecord(
                threadId: previewThreadId, hostId: "local", deviceId: "A1B2-SIM", platform: .ios,
                openedAt: "2026-12-19T09:00:00Z"
            ),
            DeviceSessionRecord(
                threadId: previewThreadId, hostId: "mbp", deviceId: "emulator-5554", platform: .android,
                openedAt: "2026-12-19T09:01:00Z"
            ),
            DeviceSessionRecord(
                threadId: previewThreadId, hostId: "local", deviceId: "00008140-IPHONE", platform: .ios,
                openedAt: "2026-12-19T09:02:00Z"
            ),
        ],
        supportsHostRetry: true,
        supportsToolInspection: true
    )
}

// MARK: - Hub stream wire (packages/client-runtime/src/device/stream.ts pressButton and rotate)

public enum DeviceHubWire {
    /// stream.ts IOS_ORIENTATIONS: Rotate steps through these in order.
    public static let iosOrientations = ["portrait", "landscape_left", "portrait_upside_down", "landscape_right"]

    /// The button the hub stream sends for a key, or nil when that platform drops it (Rotate is an orientation
    /// change, not a button).
    public static func buttonMessage(_ button: DeviceHardwareButton, platform: DevicePreviewPlatform) -> String? {
        switch (platform, button) {
        case (.ios, .home), (.android, .home): "home"
        case (.ios, .appSwitcher): "app_switcher"
        case (.android, .back): "back"
        case (.android, .appSwitcher): "recents"
        case (.ios, .back), (.ios, .rotate), (.android, .rotate): nil
        }
    }

    /// The orientation Rotate asks an iOS simulator for next.
    public static func nextOrientation(after current: String) -> String {
        guard let index = iosOrientations.firstIndex(of: current) else { return iosOrientations[1] }
        return iosOrientations[(index + 1) % iosOrientations.count]
    }
}

/// deviceHomeButton.ts doubleTapHome: on the hub stream a second Home within 400 ms opens the app switcher instead.
public struct HomeDoubleTapDetector: Sendable, Equatable {
    public static let windowMs: UInt64 = 400
    private var lastHomePressMs: UInt64?

    public init() {}

    public mutating func resolve(_ button: DeviceHardwareButton, nowMs: UInt64) -> DeviceHardwareButton {
        var isDouble = false
        if button == .home, let last = lastHomePressMs, nowMs >= last, nowMs - last < Self.windowMs { isDouble = true }
        lastHomePressMs = (button == .home && !isDouble) ? nowMs : nil
        return isDouble ? .appSwitcher : button
    }
}

// MARK: - Physical iOS endpoints (PhysicalIosDevicePreview.tsx)

/// Body of POST /api/device/physical-ios/<id>/act: {"command": {...}}.
public enum PhysicalIosActCommand: Sendable, Equatable, Hashable, Encodable {
    case tap(x: Double, y: Double)
    case home
    case swipe(x1: Double, y1: Double, x2: Double, y2: Double, durationMs: Int)

    /// RN app switcher on a physical iPhone: swipe up from the home indicator.
    public static let appSwitcherSwipe = PhysicalIosActCommand.swipe(x1: 0.5, y1: 0.98, x2: 0.5, y2: 0.55, durationMs: 450)

    /// The act endpoint's form of a command; nil for Back and Rotate, which RN leaves as no-ops on a physical iPhone.
    public init?(_ command: DeviceInputCommand) {
        switch command {
        case .tap(let point): self = .tap(x: point.x, y: point.y)
        case .swipe(let from, let to, let durationMs):
            self = .swipe(x1: from.x, y1: from.y, x2: to.x, y2: to.y, durationMs: durationMs)
        case .button(.home): self = .home
        case .button(.appSwitcher): self = PhysicalIosActCommand.appSwitcherSwipe
        case .button(.back), .button(.rotate), .touch, .key: return nil
        }
    }

    private enum Keys: String, CodingKey { case type, x, y, name, x1, y1, x2, y2, durationMs }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: Keys.self)
        switch self {
        case .tap(let x, let y):
            try container.encode("tap", forKey: .type)
            try container.encode(x, forKey: .x)
            try container.encode(y, forKey: .y)
        case .home:
            try container.encode("button", forKey: .type)
            try container.encode("home", forKey: .name)
        case .swipe(let x1, let y1, let x2, let y2, let durationMs):
            try container.encode("swipe", forKey: .type)
            try container.encode(x1, forKey: .x1)
            try container.encode(y1, forKey: .y1)
            try container.encode(x2, forKey: .x2)
            try container.encode(y2, forKey: .y2)
            try container.encode(durationMs, forKey: .durationMs)
        }
    }
}

public enum PhysicalIosDeviceEndpoints {
    public static let pollIntervalMs = 600
    public static let screenshotTimeoutMs = 10_000
    private static let baseRetryBackoffMs = 1_000
    private static let maxRetryBackoffMs = 10_000

    /// RN nextPhysicalIosRetryDelayMs: 1 s doubling per consecutive error, capped at 10 s.
    public static func retryDelayMs(consecutiveErrors: Int) -> Int {
        let step = max(0, consecutiveErrors - 1)
        guard step < 16 else { return maxRetryBackoffMs }
        return min(maxRetryBackoffMs, baseRetryBackoffMs * (1 << step))
    }

    /// The host origin of a device hub base (trailing slashes and "/api/device-hub" removed).
    public static func hostOrigin(httpBase: String) -> String {
        var trimmed = httpBase.trimmingCharacters(in: .whitespacesAndNewlines)
        while trimmed.hasSuffix("/") { trimmed.removeLast() }
        let suffix = "/api/device-hub"
        if trimmed.lowercased().hasSuffix(suffix) { trimmed.removeLast(suffix.count) }
        return trimmed
    }

    public static func screenshotURL(httpBase: String, deviceId: String, query: [(String, String)] = []) -> String {
        endpoint(httpBase: httpBase, deviceId: deviceId, action: "screenshot", query: query)
    }

    public static func actURL(httpBase: String, deviceId: String, query: [(String, String)] = []) -> String {
        endpoint(httpBase: httpBase, deviceId: deviceId, action: "act", query: query)
    }

    /// POST request for one act command, with the bearer token when there is one.
    public static func actRequest(url: URL, command: PhysicalIosActCommand, authToken: String?) throws -> URLRequest {
        struct Body: Encodable { let command: PhysicalIosActCommand }
        var request = URLRequest(url: url, timeoutInterval: Double(screenshotTimeoutMs) / 1_000)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "content-type")
        if let authToken, !authToken.isEmpty { request.setValue("Bearer \(authToken)", forHTTPHeaderField: "authorization") }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        request.httpBody = try encoder.encode(Body(command: command))
        return request
    }

    /// Natural size from a PNG IHDR or JPEG SOF header (RN parsePhysicalIosImageDimensions).
    public static func imageDimensions(_ data: Data) -> (width: Int, height: Int)? {
        let bytes = [UInt8](data)
        func u16(_ offset: Int) -> Int { offset + 1 < bytes.count ? Int(bytes[offset]) << 8 | Int(bytes[offset + 1]) : 0 }
        func u32(_ offset: Int) -> Int { (u16(offset) << 16) | u16(offset + 2) }
        if bytes.count >= 24, bytes[0] == 0x89, bytes[1] == 0x50, bytes[2] == 0x4E, bytes[3] == 0x47,
           bytes[12] == 0x49, bytes[13] == 0x48, bytes[14] == 0x44, bytes[15] == 0x52 {
            let width = u32(16)
            let height = u32(20)
            return width > 0 && height > 0 ? (width, height) : nil
        }
        guard bytes.count >= 4, bytes[0] == 0xFF, bytes[1] == 0xD8 else { return nil }
        var offset = 2
        while offset + 4 <= bytes.count {
            if bytes[offset] != 0xFF {
                offset += 1
                continue
            }
            let marker = bytes[offset + 1]
            if marker == 0xD9 || marker == 0xDA { break }
            if marker == 0x00 || marker == 0x01 || (0xD0...0xD8).contains(marker) {
                offset += 2
                continue
            }
            let length = u16(offset + 2)
            if length < 2 || offset + 2 + length > bytes.count { break }
            let isStartOfFrame = (0xC0...0xC3).contains(marker) || (0xC5...0xC7).contains(marker)
                || (0xC9...0xCB).contains(marker) || (0xCD...0xCF).contains(marker)
            if isStartOfFrame {
                guard length >= 7 else { break }
                let height = u16(offset + 5)
                let width = u16(offset + 7)
                return width > 0 && height > 0 ? (width, height) : nil
            }
            offset += 2 + length
        }
        return nil
    }

    private static func endpoint(httpBase: String, deviceId: String, action: String, query: [(String, String)]) -> String {
        let url = "\(hostOrigin(httpBase: httpBase))/api/device/physical-ios/\(encodeURIComponent(deviceId))/\(action)"
        let pairs = query.filter { !$0.1.isEmpty }
        guard !pairs.isEmpty else { return url }
        let search = pairs.map { "\(formEncode($0.0))=\(formEncode($0.1))" }.joined(separator: "&")
        return url + (url.contains("?") ? "&" : "?") + search
    }

    /// JavaScript encodeURIComponent.
    static func encodeURIComponent(_ value: String) -> String {
        var allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789")
        allowed.insert(charactersIn: "-_.!~*'()")
        return value.addingPercentEncoding(withAllowedCharacters: allowed) ?? value
    }

    /// URLSearchParams serialization (application/x-www-form-urlencoded).
    static func formEncode(_ value: String) -> String {
        var allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789")
        allowed.insert(charactersIn: "*-._ ")
        let encoded = value.addingPercentEncoding(withAllowedCharacters: allowed) ?? value
        return encoded.replacingOccurrences(of: " ", with: "+")
    }
}

/// Allowlisted `/api/device-hub/*`, `/api/device/action`, and `/api/device/input` endpoints served by
/// `crates/goat2-host-device/src/device/hub_proxy.rs` and `proxy.rs` (`P0-18`, Build 19 `P0-C7`).
public enum DeviceHubProxyEndpoints {
    public static let actionPath = "/api/device/action"
    public static let inputPath = "/api/device/input"
    /// Snappier frame poll cadence for simulator/emulator screenshot fallback when WS video is not flowing.
    public static let hubScreenshotPollIntervalMs = 250

    public static func screenshotPath(
        platform: DevicePreviewPlatform,
        deviceId: String,
        hostId: String? = nil
    ) -> String {
        let vendorPath = platform == .ios
            ? "/api/device-hub/vendor/serve-sim/api/screenshot"
            : "/api/device-hub/vendor/serve-emu/api/screenshot"
        return appendQuery(path: vendorPath, deviceId: deviceId, hostId: hostId, extra: [])
    }

    /// Hub WebSocket path for live simulator/emulator input & stream control matching
    /// `crates/goat2-host-device/src/device/{hub_proxy.rs,phone_relay.rs}` and `stream.ts`.
    public static func hubWebSocketPath(
        platform: DevicePreviewPlatform,
        deviceId: String,
        hostId: String? = nil
    ) -> String {
        switch platform {
        case .ios:
            return appendQuery(
                path: "/api/device-hub/vendor/serve-sim/helper/ws",
                deviceId: deviceId,
                hostId: hostId,
                extra: []
            )
        case .android:
            return appendQuery(
                path: "/api/device-hub/vendor/serve-emu/ws",
                deviceId: deviceId,
                hostId: hostId,
                extra: [("video", "0")]
            )
        }
    }

    /// Unified text-JSON device-stream WebSocket path (`/ws/device-stream`) compatible with
    /// `PenTransportManager.sendText` / `onTextFrame` on non-speech sockets (no raw binary frames).
    public static func unifiedDeviceStreamWebSocketPath(
        platform: DevicePreviewPlatform,
        deviceId: String,
        hostId: String? = nil
    ) -> String {
        appendQuery(
            path: "/ws/device-stream",
            deviceId: deviceId,
            hostId: hostId,
            extra: [("platform", platform.rawValue)]
        )
    }

    public static func phoneRelayInputBody(
        hostId: String?,
        deviceId: String,
        platform: DevicePreviewPlatform,
        input: [String: Any]
    ) -> [String: Any] {
        var payload: [String: Any] = [
            "deviceId": deviceId,
            "platform": platform.rawValue,
            "input": input,
        ]
        if let hostId {
            let trimmed = hostId.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty {
                payload["hostId"] = trimmed
            }
        }
        return payload
    }

    public static func setOrientationBody(
        hostId: String?,
        deviceId: String,
        orientation: String
    ) -> [String: Any] {
        var payload: [String: Any] = [
            "type": "setOrientation",
            "deviceId": deviceId,
            "value": orientation,
        ]
        if let hostId {
            let trimmed = hostId.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty {
                payload["hostId"] = trimmed
            }
        }
        return payload
    }

    private static func appendQuery(
        path: String,
        deviceId: String,
        hostId: String?,
        extra: [(String, String)]
    ) -> String {
        var pairs: [(String, String)] = [("device", deviceId)]
        if let hostId {
            let trimmed = hostId.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty {
                pairs.append(("hostId", trimmed))
            }
        }
        pairs.append(contentsOf: extra)
        let search = pairs.map {
            "\(PhysicalIosDeviceEndpoints.formEncode($0.0))=\(PhysicalIosDeviceEndpoints.formEncode($0.1))"
        }.joined(separator: "&")
        return "\(path)?\(search)"
    }
}
