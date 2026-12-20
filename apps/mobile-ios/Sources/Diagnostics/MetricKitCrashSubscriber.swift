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

#if canImport(MetricKit)
/// Injectable registration seam around `MXMetricManager.shared.add(_:)` / `remove(_:)` so unit
/// tests can verify idempotent registration, teardown, and failure isolation deterministically.
public protocol MetricKitRegistrationBackend: Sendable {
    func register(_ subscriber: any MXMetricManagerSubscriber)
    func unregister(_ subscriber: any MXMetricManagerSubscriber)
}

/// Production `MetricKitRegistrationBackend` delegating to `MXMetricManager.shared`.
public struct LiveMetricKitRegistrationBackend: MetricKitRegistrationBackend, Sendable {
    public init() {}

    public func register(_ subscriber: any MXMetricManagerSubscriber) {
        MXMetricManager.shared.add(subscriber)
    }

    public func unregister(_ subscriber: any MXMetricManagerSubscriber) {
        MXMetricManager.shared.remove(subscriber)
    }
}

/// Internal Objective-C `NSObject` delegate proxy owned by `MetricKitCrashSubscriber`.
///
/// Using a separate proxy avoids passing `self` to Objective-C `MXMetricManager.shared.remove(_:)`
/// inside `MetricKitCrashSubscriber.deinit`, preventing Obj-C weak/retain resurrection crashes.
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
    /// Synchronously extracts pure-Swift `Sendable` `MetricKitDiagnosticEvent` structs here so
    /// non-`Sendable` Objective-C MetricKit objects never cross Swift 6 concurrency boundaries.
    ///
    /// Intentionally omits `didReceive(_ payloads: [MXMetricPayload])` (`API_UNAVAILABLE(macos)`).
    func didReceive(_ payloads: [MXDiagnosticPayload]) {
        let activeHandler = lock.withLock { handler }
        guard let activeHandler else { return }
        let events = MetricKitPayloadNormalizer.normalize(payloads)
        guard !events.isEmpty else { return }
        activeHandler(events)
    }
}

/// Extracts pure-Swift `Sendable` `MetricKitDiagnosticEvent` records from Apple `MXDiagnosticPayload`
/// batches (`crashDiagnostics`, `hangDiagnostics`, `cpuExceptionDiagnostics`,
/// `diskWriteExceptionDiagnostics`).
///
/// MetricKit diagnostic APIs require iOS 14.0+ / macOS 12.0+ (satisfied by `Package.swift`
/// deployment targets iOS 18.0 / macOS 15.0).
public enum MetricKitPayloadNormalizer {
    public static func normalize(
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

/// Zero-SDK MetricKit diagnostic subscriber managing idempotent registration and forwarding
/// normalized `MetricKitDiagnosticEvent` batches into an injectable `CrashDiagnosticIngesting` sink.
///
/// Kept strictly nonisolated so Objective-C `MXMetricManagerSubscriber` delivery callbacks run
/// safely off the main thread under Swift 6 concurrency.
public final class MetricKitCrashSubscriber: @unchecked Sendable {
    private let lock = NSLock()
    private let backend: any MetricKitRegistrationBackend
    private let ingester: any CrashDiagnosticIngesting
    private var activeProxy: MetricKitSubscriberProxy?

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
        lock.withLock { activeProxy != nil }
    }

    /// Registers an internal delegate proxy with `MXMetricManager` idempotently (zero disk I/O).
    @discardableResult
    public func start() -> Bool {
        let proxyToRegister: MetricKitSubscriberProxy? = lock.withLock {
            guard activeProxy == nil else { return nil }
            let ingester = self.ingester
            let created = MetricKitSubscriberProxy { events in
                _ = ingester.ingestDiagnostics(events)
            }
            activeProxy = created
            return created
        }
        if let proxyToRegister {
            backend.register(proxyToRegister)
        }
        return true
    }

    /// Unregisters the active delegate proxy idempotently. Safe to call repeatedly or re-start later.
    public func stop() {
        let proxyToUnregister: MetricKitSubscriberProxy? = lock.withLock {
            let current = activeProxy
            activeProxy = nil
            return current
        }
        guard let proxyToUnregister else { return }
        proxyToUnregister.invalidate()
        backend.unregister(proxyToUnregister)
    }

    /// Direct synthetic event injection entry point for deterministic unit tests and
    /// non-MetricKit diagnostic bridges.
    @discardableResult
    public func deliverSyntheticEvents(_ events: [MetricKitDiagnosticEvent]) -> Int {
        guard !events.isEmpty else { return 0 }
        return ingester.ingestDiagnostics(events)
    }
}
#else
/// Fallback subscriber shim for platforms where Apple's `MetricKit` framework is unavailable.
public final class MetricKitCrashSubscriber: @unchecked Sendable {
    private let lock = NSLock()
    private let ingester: any CrashDiagnosticIngesting
    private var registered = false

    public init(ingester: any CrashDiagnosticIngesting) {
        self.ingester = ingester
    }

    public var isRegistered: Bool {
        lock.withLock { registered }
    }

    @discardableResult
    public func start() -> Bool {
        lock.withLock { registered = true }
        return true
    }

    public func stop() {
        lock.withLock { registered = false }
    }

    @discardableResult
    public func deliverSyntheticEvents(_ events: [MetricKitDiagnosticEvent]) -> Int {
        guard !events.isEmpty else { return 0 }
        return ingester.ingestDiagnostics(events)
    }
}
#endif
