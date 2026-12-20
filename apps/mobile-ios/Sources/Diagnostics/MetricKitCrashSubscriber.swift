import Foundation
#if canImport(MetricKit)
import MetricKit
#endif

/// Injectable ingestion boundary receiving normalized `MetricKitDiagnosticEvent` values so
/// unit tests can deterministically exercise MetricKit payload ingestion without waiting for
/// OS-scheduled `MXMetricManager` deliveries.
public protocol CrashDiagnosticIngesting: Sendable {
    @discardableResult
    func ingestDiagnostics(_ events: [MetricKitDiagnosticEvent]) -> Int
}

/// Opaque handle representing an active MetricKit diagnostic registration.
public protocol MetricKitSubscriptionToken: Sendable {}

/// Pure-Swift registration seam around MetricKit subscriber registration so public APIs and
/// unit tests stay decoupled from legacy Objective-C `MXMetricManagerSubscriber` types.
public protocol MetricKitRegistrationBackend: Sendable {
    func register(
        onDiagnostics: @escaping @Sendable ([MetricKitDiagnosticEvent]) -> Void
    ) -> any MetricKitSubscriptionToken
    func unregister(_ token: any MetricKitSubscriptionToken)
}

#if canImport(MetricKit)
/// Private non-deprecated protocol isolating legacy `MX*` MetricKit witness methods so
/// iOS 18-26 / macOS 15-26 compatibility compiles with zero deprecation warnings on
/// Xcode 27.2 under `-warnings-as-errors`.
private protocol LegacyMetricKitBridge: Sendable {
    func addSubscriber(
        onDiagnostics: @escaping @Sendable ([MetricKitDiagnosticEvent]) -> Void
    ) -> any MetricKitSubscriptionToken
    func removeSubscriber(_ token: any MetricKitSubscriptionToken)
}

@available(*, deprecated, message: "Legacy MetricKit diagnostic subscriber token for iOS 18-26 / macOS 15-26")
private final class LegacyMetricKitToken: MetricKitSubscriptionToken, @unchecked Sendable {
    let proxy: MetricKitSubscriberProxy

    init(proxy: MetricKitSubscriberProxy) {
        self.proxy = proxy
    }
}

/// Internal Objective-C `NSObject` delegate proxy owned by `LegacyMetricKitToken`.
///
/// Using a dedicated proxy avoids passing `MetricKitCrashSubscriber` itself to Objective-C
/// `MXMetricManager.shared.remove(_:)` inside `deinit`, preventing Obj-C self-resurrection crashes.
@available(*, deprecated, message: "Legacy MetricKit diagnostic subscriber proxy for iOS 18-26 / macOS 15-26")
private final class MetricKitSubscriberProxy: NSObject, MXMetricManagerSubscriber, @unchecked Sendable {
    private let lock = NSLock()
    private var handler: (@Sendable ([MetricKitDiagnosticEvent]) -> Void)?

    init(handler: @escaping @Sendable ([MetricKitDiagnosticEvent]) -> Void) {
        self.handler = handler
        super.init()
    }

    func invalidate() {
        lock.withLock { handler = nil }
    }

    /// MetricKit invokes `didReceive(_ payloads: [MXDiagnosticPayload])` on a background queue.
    /// Synchronously extracts pure-Swift `Sendable` `MetricKitDiagnosticEvent` values here so
    /// non-`Sendable` Objective-C MetricKit objects never cross Swift 6 concurrency boundaries.
    ///
    /// Intentionally omits `didReceive(_ payloads: [MXMetricPayload])` (`API_UNAVAILABLE(macos)`).
    func didReceive(_ payloads: [MXDiagnosticPayload]) {
        let activeHandler = lock.withLock { handler }
        guard let activeHandler else { return }
        let events = LegacyMetricKitPayloadNormalizer.normalize(payloads)
        guard !events.isEmpty else { return }
        activeHandler(events)
    }
}

/// Extracts pure-Swift `Sendable` `MetricKitDiagnosticEvent` records from Apple `MXDiagnosticPayload`
/// batches (`crashDiagnostics`, `hangDiagnostics`, `cpuExceptionDiagnostics`,
/// `diskWriteExceptionDiagnostics`).
@available(*, deprecated, message: "Legacy MetricKit diagnostic payload normalizer for iOS 18-26 / macOS 15-26")
private enum LegacyMetricKitPayloadNormalizer {
    static func normalize(
        _ payloads: [MXDiagnosticPayload],
        maxEvents: Int = CrashCaptureConfig.defaultMaxDiagnosticsPerDelivery
    ) -> [MetricKitDiagnosticEvent] {
        guard maxEvents > 0 else { return [] }
        var events: [MetricKitDiagnosticEvent] = []

        for payload in payloads {
            guard events.count < maxEvents else { break }
            let timestampMs = epochMilliseconds(from: payload.timeStampEnd)

            if let crashes = payload.crashDiagnostics {
                for crash in crashes {
                    guard events.count < maxEvents else { break }
                    events.append(makeCrashEvent(crash, timestampMs: timestampMs))
                }
            }

            if let hangs = payload.hangDiagnostics {
                for hang in hangs {
                    guard events.count < maxEvents else { break }
                    events.append(makeHangEvent(hang, timestampMs: timestampMs))
                }
            }

            if let cpuExceptions = payload.cpuExceptionDiagnostics {
                for cpuException in cpuExceptions {
                    guard events.count < maxEvents else { break }
                    events.append(makeCPUExceptionEvent(cpuException, timestampMs: timestampMs))
                }
            }

            if let diskWriteExceptions = payload.diskWriteExceptionDiagnostics {
                for diskException in diskWriteExceptions {
                    guard events.count < maxEvents else { break }
                    events.append(makeDiskWriteExceptionEvent(diskException, timestampMs: timestampMs))
                }
            }
        }
        return events
    }

    private static func makeCrashEvent(
        _ diagnostic: MXCrashDiagnostic,
        timestampMs: Int64
    ) -> MetricKitDiagnosticEvent {
        let meta = diagnostic.metaData
        let signalName = diagnostic.signal.map { "SIG(\($0.intValue))" }
        var detailParts: [String] = []
        if let reason = diagnostic.terminationReason, !reason.isEmpty {
            detailParts.append("terminationReason=\(reason)")
        }
        if let exceptionType = diagnostic.exceptionType {
            detailParts.append("exceptionType=\(exceptionType.intValue)")
        }
        if let exceptionCode = diagnostic.exceptionCode {
            detailParts.append("exceptionCode=\(exceptionCode.intValue)")
        }
        if let signal = diagnostic.signal {
            detailParts.append("signal=\(signal.intValue)")
        }
        if let vmInfo = diagnostic.virtualMemoryRegionInfo, !vmInfo.isEmpty {
            detailParts.append("vmRegion=\(vmInfo)")
        }
        let message = detailParts.isEmpty ? "MetricKit crash diagnostic" : detailParts.joined(separator: "; ")
        let title = signalName.map { "Crash \($0)" } ?? "MetricKit Crash"
        return MetricKitDiagnosticEvent(
            kind: .metricKitCrash,
            timestampMs: timestampMs,
            title: title,
            message: message,
            callStackTree: callStackJSONString(diagnostic.callStackTree),
            appVersion: diagnostic.applicationVersion,
            appBuild: meta.applicationBuildVersion,
            osVersion: meta.osVersion,
            deviceType: meta.deviceType,
            signalName: signalName
        )
    }

    private static func makeHangEvent(
        _ diagnostic: MXHangDiagnostic,
        timestampMs: Int64
    ) -> MetricKitDiagnosticEvent {
        let meta = diagnostic.metaData
        let durationSeconds = diagnostic.hangDuration.converted(to: .seconds).value
        let formattedDuration = String(format: "%.3fs", durationSeconds)
        return MetricKitDiagnosticEvent(
            kind: .metricKitHang,
            timestampMs: timestampMs,
            title: "Main Thread Hang (\(formattedDuration))",
            message: "hangDuration=\(formattedDuration)",
            callStackTree: callStackJSONString(diagnostic.callStackTree),
            appVersion: diagnostic.applicationVersion,
            appBuild: meta.applicationBuildVersion,
            osVersion: meta.osVersion,
            deviceType: meta.deviceType,
            signalName: nil
        )
    }

    private static func makeCPUExceptionEvent(
        _ diagnostic: MXCPUExceptionDiagnostic,
        timestampMs: Int64
    ) -> MetricKitDiagnosticEvent {
        let meta = diagnostic.metaData
        let cpuSeconds = diagnostic.totalCPUTime.converted(to: .seconds).value
        let sampledSeconds = diagnostic.totalSampledTime.converted(to: .seconds).value
        let message = String(
            format: "totalCPUTime=%.3fs; totalSampledTime=%.3fs",
            cpuSeconds,
            sampledSeconds
        )
        return MetricKitDiagnosticEvent(
            kind: .metricKitCPUException,
            timestampMs: timestampMs,
            title: "CPU Exception",
            message: message,
            callStackTree: callStackJSONString(diagnostic.callStackTree),
            appVersion: diagnostic.applicationVersion,
            appBuild: meta.applicationBuildVersion,
            osVersion: meta.osVersion,
            deviceType: meta.deviceType,
            signalName: nil
        )
    }

    private static func makeDiskWriteExceptionEvent(
        _ diagnostic: MXDiskWriteExceptionDiagnostic,
        timestampMs: Int64
    ) -> MetricKitDiagnosticEvent {
        let meta = diagnostic.metaData
        let totalBytes = diagnostic.totalWritesCaused.converted(to: .bytes).value
        let message = String(format: "totalWritesCaused=%.0fB", totalBytes)
        return MetricKitDiagnosticEvent(
            kind: .metricKitDiskWriteException,
            timestampMs: timestampMs,
            title: "Disk Write Exception",
            message: message,
            callStackTree: callStackJSONString(diagnostic.callStackTree),
            appVersion: diagnostic.applicationVersion,
            appBuild: meta.applicationBuildVersion,
            osVersion: meta.osVersion,
            deviceType: meta.deviceType,
            signalName: nil
        )
    }

    private static func callStackJSONString(_ tree: MXCallStackTree) -> String {
        let data = tree.jsonRepresentation()
        return String(decoding: data, as: UTF8.self)
    }

    private static func epochMilliseconds(from date: Date) -> Int64 {
        let ms = date.timeIntervalSince1970 * 1000.0
        guard ms.isFinite else { return 0 }
        return Int64(ms.rounded())
    }
}

private struct LiveLegacyMetricKitBridge: LegacyMetricKitBridge, Sendable {
    @available(*, deprecated, message: "Legacy MetricKit diagnostic subscriber for iOS 18-26 / macOS 15-26")
    func addSubscriber(
        onDiagnostics: @escaping @Sendable ([MetricKitDiagnosticEvent]) -> Void
    ) -> any MetricKitSubscriptionToken {
        let proxy = MetricKitSubscriberProxy(handler: onDiagnostics)
        MXMetricManager.shared.add(proxy)
        return LegacyMetricKitToken(proxy: proxy)
    }

    @available(*, deprecated, message: "Legacy MetricKit diagnostic subscriber for iOS 18-26 / macOS 15-26")
    func removeSubscriber(_ token: any MetricKitSubscriptionToken) {
        guard let legacyToken = token as? LegacyMetricKitToken else { return }
        legacyToken.proxy.invalidate()
        MXMetricManager.shared.remove(legacyToken.proxy)
    }
}

/// Production `MetricKitRegistrationBackend` delegating to `MXMetricManager.shared` through a
/// deprecation-isolated witness bridge.
public struct LiveMetricKitRegistrationBackend: MetricKitRegistrationBackend, Sendable {
    private let bridge: any LegacyMetricKitBridge

    public init() {
        self.bridge = LiveLegacyMetricKitBridge()
    }

    public func register(
        onDiagnostics: @escaping @Sendable ([MetricKitDiagnosticEvent]) -> Void
    ) -> any MetricKitSubscriptionToken {
        bridge.addSubscriber(onDiagnostics: onDiagnostics)
    }

    public func unregister(_ token: any MetricKitSubscriptionToken) {
        bridge.removeSubscriber(token)
    }
}
#else
private struct NoOpMetricKitSubscriptionToken: MetricKitSubscriptionToken, Sendable {}

/// Fallback `MetricKitRegistrationBackend` for platforms where Apple's `MetricKit` framework
/// is unavailable.
public struct LiveMetricKitRegistrationBackend: MetricKitRegistrationBackend, Sendable {
    public init() {}

    public func register(
        onDiagnostics: @escaping @Sendable ([MetricKitDiagnosticEvent]) -> Void
    ) -> any MetricKitSubscriptionToken {
        NoOpMetricKitSubscriptionToken()
    }

    public func unregister(_ token: any MetricKitSubscriptionToken) {}
}
#endif

/// Zero-SDK MetricKit diagnostic subscriber managing idempotent registration and forwarding
/// normalized `MetricKitDiagnosticEvent` batches into an injectable `CrashDiagnosticIngesting` sink.
///
/// Kept strictly nonisolated so MetricKit background delivery callbacks run safely off the main
/// thread under Swift 6 strict concurrency.
public final class MetricKitCrashSubscriber: @unchecked Sendable {
    private let lock = NSLock()
    private let backend: any MetricKitRegistrationBackend
    private let ingester: any CrashDiagnosticIngesting
    private var activeToken: (any MetricKitSubscriptionToken)?

    public init(
        ingester: any CrashDiagnosticIngesting,
        backend: any MetricKitRegistrationBackend = LiveMetricKitRegistrationBackend()
    ) {
        self.ingester = ingester
        self.backend = backend
    }

    deinit {
        stop()
    }

    public var isRegistered: Bool {
        lock.withLock { activeToken != nil }
    }

    /// Registers a diagnostic subscriber idempotently (zero disk I/O).
    @discardableResult
    public func start() -> Bool {
        let shouldRegister = lock.withLock { activeToken == nil }
        guard shouldRegister else { return true }

        let ingester = self.ingester
        let token = backend.register { events in
            _ = ingester.ingestDiagnostics(events)
        }
        let duplicateToken: (any MetricKitSubscriptionToken)? = lock.withLock {
            if activeToken == nil {
                activeToken = token
                return nil
            }
            return token
        }
        if let duplicateToken {
            backend.unregister(duplicateToken)
        }
        return true
    }

    /// Unregisters the active diagnostic subscriber idempotently. Safe to call repeatedly or re-start later.
    public func stop() {
        let tokenToUnregister: (any MetricKitSubscriptionToken)? = lock.withLock {
            let current = activeToken
            activeToken = nil
            return current
        }
        if let tokenToUnregister {
            backend.unregister(tokenToUnregister)
        }
    }

    /// Direct synthetic event injection entry point for deterministic unit tests and
    /// non-MetricKit diagnostic bridges.
    @discardableResult
    public func deliverSyntheticEvents(_ events: [MetricKitDiagnosticEvent]) -> Int {
        guard !events.isEmpty else { return 0 }
        return ingester.ingestDiagnostics(events)
    }
}
