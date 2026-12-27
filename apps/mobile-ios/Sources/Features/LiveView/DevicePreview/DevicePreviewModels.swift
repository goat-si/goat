import CoreGraphics
import Foundation

// Native port of origin/goat2 apps/mobile/src/features/devices (threadDevicePreviews.ts, DevicePreviewRouteScreen.tsx,
// DeviceStreamWebView.tsx, PhysicalIosDevicePreview.tsx, shakeDetector.ts), the device contracts in
// packages/contracts/src/device.ts and the tool version text in packages/client-runtime/src/state/device.ts.

/// Operating system of a previewed device ("DevicePlatform" in the contracts).
public enum DevicePreviewPlatform: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case ios, android
}

/// The four preview kinds of threadDevicePreviews.ts ("devicePreviewKind").
public enum DevicePreviewKind: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case iosPhysical = "ios-physical"
    case iosSimulator = "ios-simulator"
    case androidPhysical = "android-physical"
    case androidEmulator = "android-emulator"

    public init(platform: DevicePreviewPlatform, physical: Bool) {
        switch platform {
        case .ios: self = physical ? .iosPhysical : .iosSimulator
        case .android: self = physical ? .androidPhysical : .androidEmulator
        }
    }

    /// Name used when the host reports no device name ("defaultDeviceName").
    public var defaultName: String {
        switch self {
        case .iosPhysical: "iPhone"
        case .iosSimulator: GoatL10n.sourceText("iOS Simulator")
        case .androidPhysical: GoatL10n.sourceText("Android Device")
        case .androidEmulator: GoatL10n.sourceText("Android Emulator")
        }
    }

    /// RN "devicePreviewCapabilities".
    public var capabilities: DevicePreviewCapabilities {
        switch self {
        case .iosSimulator:
            DevicePreviewCapabilities(canRotate: true, canShutdown: true, canBack: false, supportsHubWebView: true, isPhysicalIos: false)
        case .iosPhysical:
            DevicePreviewCapabilities(canRotate: false, canShutdown: false, canBack: false, supportsHubWebView: false, isPhysicalIos: true)
        case .androidEmulator:
            DevicePreviewCapabilities(canRotate: false, canShutdown: true, canBack: true, supportsHubWebView: true, isPhysicalIos: false)
        case .androidPhysical:
            DevicePreviewCapabilities(canRotate: false, canShutdown: false, canBack: true, supportsHubWebView: true, isPhysicalIos: false)
        }
    }
}

public struct DevicePreviewCapabilities: Sendable, Equatable, Hashable {
    public var canRotate: Bool
    public var canShutdown: Bool
    public var canBack: Bool
    public var supportsHubWebView: Bool
    public var isPhysicalIos: Bool

    public init(canRotate: Bool, canShutdown: Bool, canBack: Bool, supportsHubWebView: Bool, isPhysicalIos: Bool) {
        self.canRotate = canRotate
        self.canShutdown = canShutdown
        self.canBack = canBack
        self.supportsHubWebView = supportsHubWebView
        self.isPhysicalIos = isPhysicalIos
    }
}

// MARK: - Contract mirrors (packages/contracts/src/device.ts)

/// "DeviceToolVersion".
public struct DeviceToolVersion: Sendable, Equatable, Hashable {
    public let requiredVersion: String
    public let installedVersions: [String]
    public let runningVersion: String?

    public init(requiredVersion: String, installedVersions: [String], runningVersion: String?) {
        self.requiredVersion = requiredVersion
        self.installedVersions = installedVersions
        self.runningVersion = runningVersion
    }
}

/// "DeviceToolVersions".
public struct DeviceToolVersions: Sendable, Equatable, Hashable {
    public let hub: DeviceToolVersion
    public let agent: DeviceToolVersion

    public init(hub: DeviceToolVersion, agent: DeviceToolVersion) {
        self.hub = hub
        self.agent = agent
    }
}

/// The parts of "DeviceHostSummary" the preview reads.
public struct DeviceHostRecord: Sendable, Equatable, Hashable, Identifiable {
    public let id: String
    public let label: String
    public let tools: DeviceToolVersions?
    public let toolInspectionError: String?

    public init(id: String, label: String, tools: DeviceToolVersions? = nil, toolInspectionError: String? = nil) {
        self.id = id
        self.label = label
        self.tools = tools
        self.toolInspectionError = toolInspectionError
    }
}

/// "DeviceHostStatus".
public enum DeviceHostStatus: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case disabled, idle, installing, starting, ready, failed
}

public struct DeviceHostStatusRecord: Sendable, Equatable, Hashable {
    public let status: DeviceHostStatus
    public let detail: String?

    public init(status: DeviceHostStatus, detail: String? = nil) {
        self.status = status
        self.detail = detail
    }
}

/// "DeviceSummary".
public struct DeviceSummaryRecord: Sendable, Equatable, Hashable {
    public let hostId: String
    public let id: String
    public let platform: DevicePreviewPlatform
    public let name: String
    public let version: String
    public let booted: Bool
    public let physical: Bool

    public init(
        hostId: String, id: String, platform: DevicePreviewPlatform, name: String, version: String,
        booted: Bool, physical: Bool
    ) {
        self.hostId = hostId
        self.id = id
        self.platform = platform
        self.name = name
        self.version = version
        self.booted = booted
        self.physical = physical
    }
}

/// "DeviceSession": a device opened by one thread.
public struct DeviceSessionRecord: Sendable, Equatable, Hashable {
    public let threadId: String
    public let hostId: String
    public let deviceId: String
    public let platform: DevicePreviewPlatform
    public let openedAt: String

    public init(threadId: String, hostId: String, deviceId: String, platform: DevicePreviewPlatform, openedAt: String) {
        self.threadId = threadId
        self.hostId = hostId
        self.deviceId = deviceId
        self.platform = platform
        self.openedAt = openedAt
    }
}

/// The parts of "DeviceServiceState" the preview reads.
public struct DeviceServiceSnapshot: Sendable, Equatable, Hashable {
    public var hosts: [DeviceHostRecord]
    public var hostStatuses: [String: DeviceHostStatusRecord]
    public var devices: [DeviceSummaryRecord]
    public var sessions: [DeviceSessionRecord]
    public var supportsHostRetry: Bool
    public var supportsToolInspection: Bool

    public init(
        hosts: [DeviceHostRecord], hostStatuses: [String: DeviceHostStatusRecord] = [:],
        devices: [DeviceSummaryRecord], sessions: [DeviceSessionRecord],
        supportsHostRetry: Bool = false, supportsToolInspection: Bool = false
    ) {
        self.hosts = hosts
        self.hostStatuses = hostStatuses
        self.devices = devices
        self.sessions = sessions
        self.supportsHostRetry = supportsHostRetry
        self.supportsToolInspection = supportsToolInspection
    }

    /// Hosts the options menu offers to retry (supportsHostRetry and status "failed").
    public var retryableHosts: [DeviceHostRecord] {
        guard supportsHostRetry else { return [] }
        return hosts.filter { hostStatuses[$0.id]?.status == .failed }
    }
}

// MARK: - Thread previews (threadDevicePreviews.ts)

public struct ThreadDevicePreview: Sendable, Equatable, Hashable, Identifiable {
    public var id: String { key }
    /// JSON.stringify([hostId, deviceId]): host identity is part of the key because Android serials repeat across hosts.
    public let key: String
    public let session: DeviceSessionRecord
    public let physical: Bool
    public let kind: DevicePreviewKind
    public let capabilities: DevicePreviewCapabilities
    public let name: String
    /// OS version and host label joined by " · " (the menu subtitle).
    public let description: String
}

public enum ThreadDevicePreviews {
    /// Byte-identical to RN JSON.stringify([hostId, deviceId]).
    public static func key(hostId: String, deviceId: String) -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.withoutEscapingSlashes]
        guard let data = try? encoder.encode([hostId, deviceId]), let text = String(data: data, encoding: .utf8) else {
            return "[\"\(hostId)\",\"\(deviceId)\"]"
        }
        return text
    }

    public static func previews(snapshot: DeviceServiceSnapshot?, threadId: String) -> [ThreadDevicePreview] {
        guard let snapshot else { return [] }
        return snapshot.sessions.filter { $0.threadId == threadId }.map { session in
            let device = snapshot.devices.first { $0.hostId == session.hostId && $0.id == session.deviceId }
            let host = snapshot.hosts.first { $0.id == session.hostId }
            let physical = device?.physical == true
            let kind = DevicePreviewKind(platform: session.platform, physical: physical)
            var capabilities = kind.capabilities
            if device == nil { capabilities.canShutdown = false }
            let hasName = !(device?.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
            return ThreadDevicePreview(
                key: key(hostId: session.hostId, deviceId: session.deviceId),
                session: session,
                physical: physical,
                kind: kind,
                capabilities: capabilities,
                name: hasName ? (device?.name ?? kind.defaultName) : kind.defaultName,
                description: [device?.version ?? "", host?.label ?? ""].filter { !$0.isEmpty }.joined(separator: " · ")
            )
        }
    }

    /// RN "selectedThreadDevicePreview": the chosen key, else the first preview.
    public static func selected(_ previews: [ThreadDevicePreview], key: String?) -> ThreadDevicePreview? {
        previews.first { $0.key == key } ?? previews.first
    }
}

// MARK: - Device tool versions (packages/client-runtime/src/state/device.ts)

public enum DeviceToolVersionText {
    public static var ownership: String {
        GoatL10n.sourceText("This environment's GOAT server chooses device tool versions for itself and its SSH hosts. Update that server to receive newer tool versions; updating only your browser or mobile app does not update a remote server.")
    }

    public static func labels(_ tools: DeviceToolVersions?) -> [String] {
        guard let tools else { return [GoatL10n.sourceText("Device tool versions have not been checked.")] }
        var entries: [(String, DeviceToolVersion)] = [(GoatL10n.sourceText("Device hub"), tools.hub)]
        let hasAgent = !tools.agent.requiredVersion.isEmpty || !tools.agent.installedVersions.isEmpty
            || tools.agent.runningVersion != nil
        if hasAgent { entries.append((GoatL10n.sourceText("Agent tools"), tools.agent)) }
        return entries.map { name, tool in
            let installed = tool.installedVersions.isEmpty ? GoatL10n.sourceTextInContext("versions", "none") : tool.installedVersions.joined(separator: ", ")
            let required = tool.requiredVersion
            guard let running = tool.runningVersion, !running.isEmpty else {
                return GoatL10n.sourceText("\(name): installed \(installed); required \(required).")
            }
            return GoatL10n.sourceText("\(name): installed \(installed); required \(required); running \(running).")
        }
    }

    public static func policy(_ tools: DeviceToolVersions?) -> String {
        guard let tools else { return GoatL10n.sourceText("Versions have not been checked. Reconnect the host and check versions.") }
        let outdated = [tools.hub, tools.agent].contains { tool in
            !tool.requiredVersion.isEmpty && !tool.installedVersions.isEmpty
                && !tool.installedVersions.contains(tool.requiredVersion)
        }
        return GoatL10n.sourceText(outdated
            ? "Update pending. Required tools will install automatically when next used. The host needs network access; an older install is not used as a fallback."
            : "Required tools are installed automatically when needed. Checking versions does not install or start anything.")
    }

    /// The "Device tool versions" alert body for the selected device's host (DevicePreviewRouteScreen.tsx).
    public static func dialogMessage(snapshot: DeviceServiceSnapshot?, hostId: String?) -> String {
        let host = snapshot?.hosts.first { $0.id == hostId }
        let detail = host?.toolInspectionError ?? snapshot?.hostStatuses[hostId ?? ""]?.detail ?? ""
        return ownership + "\n\n" + policy(host?.tools) + "\n\n" + labels(host?.tools).joined(separator: "\n") + "\n" + detail
    }
}

// MARK: - Remote live access (remoteLiveAccess.logic.ts)

public enum DeviceLiveAccessMode: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case off, view, control
}

/// What the phone could read of the paired host's live access setting.
public enum DeviceLiveAccessReading: Sendable, Equatable, Hashable {
    case loading, unsupported, unavailable, outdated
    case supported(DeviceLiveAccessMode)
}

/// RN "LiveAccessPreviewGate" for the devices surface.
public struct DeviceLiveAccessGate: Sendable, Equatable, Hashable {
    /// The paired host shares no devices, so the preview must not open.
    public let isBlocked: Bool
    /// The paired host lets this phone watch but not control.
    public let viewOnly: Bool

    public static let open = DeviceLiveAccessGate(isBlocked: false, viewOnly: false)

    public init(isBlocked: Bool, viewOnly: Bool) {
        self.isBlocked = isBlocked
        self.viewOnly = viewOnly
    }

    /// A thread on another machine follows that machine's own setting, which the phone cannot read, and hosts
    /// that do not enforce the setting stay open too.
    public static func gate(reading: DeviceLiveAccessReading, remoteThread: Bool) -> DeviceLiveAccessGate {
        guard !remoteThread, case .supported(let mode) = reading else { return .open }
        switch mode {
        case .off: return DeviceLiveAccessGate(isBlocked: true, viewOnly: false)
        case .view: return DeviceLiveAccessGate(isBlocked: false, viewOnly: true)
        case .control: return .open
        }
    }

    public static var offMessage: String {
        GoatL10n.sourceText("This machine does not share its phones and simulators with other devices.")
    }
    public static var viewOnlyMessage: String {
        GoatL10n.sourceText("View only. This machine lets other devices watch its phones and simulators but not control them.")
    }
}

// MARK: - Input

/// The keys of DeviceStreamRef: Home sits on the control bar, the others in the options menu.
public enum DeviceHardwareButton: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case home, back, appSwitcher, rotate
}

/// A point on the device screen, 0...1 on both axes from the top-left corner.
public struct DeviceNormalizedPoint: Sendable, Equatable, Hashable {
    public let x: Double
    public let y: Double

    public init(x: Double, y: Double) {
        self.x = x
        self.y = y
    }
}

public enum DeviceInputCommand: Sendable, Equatable, Hashable {
    case tap(DeviceNormalizedPoint)
    case swipe(from: DeviceNormalizedPoint, to: DeviceNormalizedPoint, durationMs: Int)
    case button(DeviceHardwareButton)
    /// Hub only: one pointer phase as it happens (DevicePreviewLiveInput.swift).
    case touch(DeviceTouchPhase, DeviceNormalizedPoint)
    /// Hub only: a hardware key going down or up.
    case key(DeviceKeyPress, isDown: Bool)
}

// MARK: - Geometry (liveViewCoords.ts containImageRect, PhysicalIosDevicePreview.tsx mapPhysicalIosTap)

public enum DevicePreviewGeometry {
    /// Finger travel below this many points is a tap.
    public static let tapSlop: CGFloat = 10
    public static let minSwipeDurationMs = 50
    public static let maxSwipeDurationMs = 5_000

    /// Rectangle an aspect-fit frame of the media size occupies inside the container; the whole container when
    /// the media size is unknown, nil for an empty container.
    public static func containRect(container: CGSize, media: CGSize?) -> CGRect? {
        guard container.width.isFinite, container.height.isFinite, container.width > 0, container.height > 0 else {
            return nil
        }
        guard let media, media.width.isFinite, media.height.isFinite, media.width > 0, media.height > 0 else {
            return CGRect(origin: .zero, size: container)
        }
        let containerAspect = container.width / container.height
        let mediaAspect = media.width / media.height
        if mediaAspect > containerAspect {
            let height = container.width / mediaAspect
            return CGRect(x: 0, y: (container.height - height) / 2, width: container.width, height: height)
        }
        let width = container.height * mediaAspect
        return CGRect(x: (container.width - width) / 2, y: 0, width: width, height: container.height)
    }

    /// A touch in the viewport mapped onto the device screen, clamped to 0...1 and rounded to 4 places like
    /// mapPhysicalIosTap; nil only for a non-finite touch or an empty viewport.
    public static func normalizedPoint(_ location: CGPoint, container: CGSize, media: CGSize?) -> DeviceNormalizedPoint? {
        guard location.x.isFinite, location.y.isFinite,
              let rect = containRect(container: container, media: media), rect.width > 0, rect.height > 0
        else { return nil }
        let rawX = Double((location.x - rect.minX) / rect.width)
        let rawY = Double((location.y - rect.minY) / rect.height)
        return DeviceNormalizedPoint(x: round4(min(1, max(0, rawX))), y: round4(min(1, max(0, rawY))))
    }

    /// One finger gesture as a tap, or as a swipe when swipes are allowed (the hub stream forwards whole touches;
    /// the physical iOS preview takes taps only).
    public static func command(
        start: CGPoint, end: CGPoint, durationSeconds: Double, container: CGSize, media: CGSize?, allowsSwipe: Bool
    ) -> DeviceInputCommand? {
        let travel = hypot(end.x - start.x, end.y - start.y)
        if travel < tapSlop {
            return normalizedPoint(start, container: container, media: media).map { .tap($0) }
        }
        guard allowsSwipe,
              let from = normalizedPoint(start, container: container, media: media),
              let to = normalizedPoint(end, container: container, media: media)
        else { return nil }
        let rawMs = durationSeconds.isFinite ? Int((durationSeconds * 1_000).rounded()) : minSwipeDurationMs
        return .swipe(from: from, to: to, durationMs: min(maxSwipeDurationMs, max(minSwipeDurationMs, rawMs)))
    }

    /// RN Number(value.toFixed(4)).
    public static func round4(_ value: Double) -> Double {
        (value * 10_000).rounded() / 10_000
    }
}

// MARK: - Shake (shakeDetector.ts)

/// Two jolts above 1.8 g within 600 ms are a shake; then 1 s of cooldown.
public struct DeviceShakeDetector: Sendable, Equatable {
    public let threshold: Double
    public let windowMs: Double
    public let cooldownMs: Double
    private var jolts: [Double] = []
    private var lastShake = -Double.infinity

    public init(threshold: Double = 1.8, windowMs: Double = 600, cooldownMs: Double = 1_000) {
        self.threshold = threshold
        self.windowMs = windowMs
        self.cooldownMs = cooldownMs
    }

    /// Acceleration per axis in g, gravity included; timestamp in milliseconds.
    public mutating func isShake(x: Double, y: Double, z: Double, timestampMs: Double) -> Bool {
        if timestampMs - lastShake < cooldownMs { return false }
        if (x * x + y * y + z * z).squareRoot() < threshold { return false }
        jolts = jolts.filter { timestampMs - $0 <= windowMs } + [timestampMs]
        if jolts.count < 2 { return false }
        jolts = []
        lastShake = timestampMs
        return true
    }
}

// MARK: - Stream

/// RN "DeviceStreamStatus", plus idle before a stream opens.
public enum DeviceStreamStatus: Sendable, Equatable, Hashable {
    case idle, connecting, streaming
    case error(String)

    public var isStreaming: Bool { self == .streaming }
}

/// One encoded frame (PNG or JPEG) of the device screen.
public struct DevicePreviewFrame: Sendable, Equatable, Hashable {
    public let seq: UInt64
    public let width: Int
    public let height: Int
    public let imageData: Data

    public init(seq: UInt64, width: Int, height: Int, imageData: Data) {
        self.seq = seq
        self.width = width
        self.height = height
        self.imageData = imageData
    }

    public var size: CGSize { CGSize(width: width, height: height) }
}

/// What a device stream reports (the WebView's status/input/unauthorized messages and the physical iOS poll).
public enum DeviceStreamEvent: Sendable, Equatable {
    case status(DeviceStreamStatus)
    case frame(DevicePreviewFrame)
    case inputConnected(Bool)
    case unauthorized
    /// The viewer asked to be reopened (device-stream-document "retry").
    case retry
    /// Physical iOS: a poll failed while a picture is on screen (nil when polling recovers).
    case stalled(String?)
}

/// Failures a client reports. Only a host message is ever shown to the person (RN shows the host error text);
/// the other cases drive behavior and have no sentence of their own.
public enum DevicePreviewError: Error, Sendable, Equatable, LocalizedError {
    case deviceNotFound(key: String)
    case unauthorized
    /// The computer's GOAT does not have this action for phones.
    case unsupported
    case transport(String)

    public var errorDescription: String? {
        switch self {
        case .transport(let message): message
        case .unsupported: DevicePreviewL10n.string(.removeUnsupported)
        case .deviceNotFound, .unauthorized: nil
        }
    }
}
