import Foundation

/// Zero-SDK native iOS crash & MetricKit diagnostic capture coordinator.
///
/// Responsibilities:
/// 1. Failure-isolated, idempotent MetricKit diagnostic subscriber registration (`start()` / `stop()`)
///    performing zero main-thread disk I/O during cold start.
/// 2. Redaction-first normalization and atomic bounded persistence (`<= 5` reports, `<= 64 KiB`
///    UTF-8 JSON each, excluded from iCloud backups) via `AtomicBoundedCrashStore`.
/// 3. Strict opt-in export gate (`optIn = false` by default) with metadata-only
///    `listPendingReports()`, opt-in-gated re-redacting `exportRedactedReport(id:)`, and
///    `clearAllReports()` reverse state.
public final class CrashCaptureManager: CrashDiagnosticIngesting, @unchecked Sendable {
    private let store: AtomicBoundedCrashStore
    private let optInStore: any CrashOptInStore
    private let appVersion: String
    private let appBuild: String
    private let clock: @Sendable () -> Int64
    private let ioQueue: DispatchQueue
    private let stateLock = NSLock()
    private var idSequence: UInt64 = 0
    private var subscriber: MetricKitCrashSubscriber?

    #if canImport(MetricKit)
    private let registrationBackend: any MetricKitRegistrationBackend

    public init(
        store: AtomicBoundedCrashStore,
        optInStore: any CrashOptInStore,
        appVersion: String,
        appBuild: String,
        clock: @escaping @Sendable () -> Int64 = {
            Int64((Date().timeIntervalSince1970 * 1000.0).rounded())
        },
        registrationBackend: any MetricKitRegistrationBackend = LiveMetricKitRegistrationBackend()
    ) {
        self.store = store
        self.optInStore = optInStore
        self.appVersion = appVersion
        self.appBuild = appBuild
        self.clock = clock
        self.registrationBackend = registrationBackend
        self.ioQueue = DispatchQueue(
            label: "si.goat.mobile.crash-capture.io",
            qos: .utility
        )
    }
    #else
    public init(
        store: AtomicBoundedCrashStore,
        optInStore: any CrashOptInStore,
        appVersion: String,
        appBuild: String,
        clock: @escaping @Sendable () -> Int64 = {
            Int64((Date().timeIntervalSince1970 * 1000.0).rounded())
        }
    ) {
        self.store = store
        self.optInStore = optInStore
        self.appVersion = appVersion
        self.appBuild = appBuild
        self.clock = clock
        self.ioQueue = DispatchQueue(
            label: "si.goat.mobile.crash-capture.io",
            qos: .utility
        )
    }
    #endif

    /// Creates a production `CrashCaptureManager` lazily targeting `Library/Caches/CrashReports`
    /// and lazy `UserDefaults` opt-in storage (zero disk I/O during construction).
    public static func makeDefault(
        infoDictionary: [String: Any]? = Bundle.main.infoDictionary,
        config: CrashCaptureConfig = CrashCaptureConfig()
    ) -> CrashCaptureManager {
        let version = (infoDictionary?["CFBundleShortVersionString"] as? String)
            .flatMap { $0.isEmpty ? nil : $0 } ?? "0.0.0"
        let build = (infoDictionary?["CFBundleVersion"] as? String)
            .flatMap { $0.isEmpty ? nil : $0 } ?? "0"
        return CrashCaptureManager(
            store: AtomicBoundedCrashStore.makeDefault(config: config),
            optInStore: UserDefaultsCrashOptInStore(),
            appVersion: version,
            appBuild: build
        )
    }

    private final class WeakIngesterBridge: CrashDiagnosticIngesting, @unchecked Sendable {
        private weak var owner: CrashCaptureManager?

        init(owner: CrashCaptureManager) {
            self.owner = owner
        }

        @discardableResult
        func ingestDiagnostics(_ events: [MetricKitDiagnosticEvent]) -> Int {
            owner?.ingestDiagnostics(events) ?? 0
        }
    }

    deinit {
        stop()
    }

    public var isStarted: Bool {
        stateLock.withLock { subscriber?.isRegistered ?? false }
    }

    /// Registers the MetricKit diagnostic subscriber idempotently with zero main-thread disk I/O.
    @discardableResult
    public func start() -> Bool {
        let activeSubscriber: MetricKitCrashSubscriber = stateLock.withLock {
            if let existing = subscriber {
                return existing
            }
            let bridge = WeakIngesterBridge(owner: self)
            #if canImport(MetricKit)
            let created = MetricKitCrashSubscriber(
                ingester: bridge,
                backend: registrationBackend
            )
            #else
            let created = MetricKitCrashSubscriber(ingester: bridge)
            #endif
            subscriber = created
            return created
        }
        return activeSubscriber.start()
    }

    /// Unregisters the MetricKit diagnostic subscriber idempotently.
    public func stop() {
        let existing: MetricKitCrashSubscriber? = stateLock.withLock {
            let current = subscriber
            subscriber = nil
            return current
        }
        existing?.stop()
    }

    /// Returns whether the user has explicitly opted in to crash report export (`false` by default).
    public func isOptedIn() -> Bool {
        optInStore.isOptedIn()
    }

    /// Updates the explicit crash export opt-in state.
    public func setOptIn(_ enabled: Bool) {
        optInStore.setOptIn(enabled)
    }

    /// Returns metadata-only summaries of all valid pending local crash reports, newest first.
    /// Never exposes raw crash messages or stack traces.
    public func listPendingReports() -> [CrashReportSummary] {
        store.listReports().map { $0.toSummary() }
    }

    /// Exports a re-redacted crash report JSON payload strictly behind the opt-in gate.
    ///
    /// - Returns `.optInRequired` whenever `isOptedIn()` is `false`.
    /// - If `id` is `nil`, exports the newest pending report.
    /// - Invalid or unknown `id` values return `.notFound`.
    public func exportRedactedReport(id reportId: String? = nil) -> CrashExportResult {
        guard isOptedIn() else {
            return .optInRequired
        }
        let rawReport: CrashReport?
        if let reportId {
            guard CrashReport.isValidReportId(reportId) else {
                return .notFound
            }
            rawReport = store.readReport(id: reportId)
        } else {
            rawReport = store.listReports().first
        }
        guard let rawReport else {
            return .notFound
        }

        let reRedacted = CrashRedactor.redactReport(rawReport)
        guard let (bounded, data) = CrashReport.enforceByteBudget(
            reRedacted,
            maxBytes: store.config.maxReportBytes
        ) else {
            return .notFound
        }
        return .exported(
            report: bounded,
            redactedJSON: String(decoding: data, as: UTF8.self)
        )
    }

    /// Full reverse state: deletes all pending crash reports, corrupt files, and stale temp files.
    @discardableResult
    public func clearAllReports() -> Int {
        store.clearAll()
    }

    /// Dispatches diagnostic ingestion off the calling thread onto a dedicated `.utility` serial queue
    /// so UI/main-thread callers never perform disk I/O.
    public func ingestDiagnosticsAsync(
        _ events: [MetricKitDiagnosticEvent],
        completion: (@Sendable (Int) -> Void)? = nil
    ) {
        guard !events.isEmpty else {
            completion?(0)
            return
        }
        ioQueue.async { [weak self] in
            let savedCount = self?.ingestDiagnostics(events) ?? 0
            completion?(savedCount)
        }
    }

    /// Synchronously redacts, bounds, and atomically persists normalized diagnostic events.
    /// Called by `MetricKitCrashSubscriber` on MetricKit's background callback queue and directly
    /// in deterministic unit tests.
    @discardableResult
    public func ingestDiagnostics(_ events: [MetricKitDiagnosticEvent]) -> Int {
        guard !events.isEmpty else { return 0 }
        let limit = store.config.maxDiagnosticsPerDelivery
        var persistedCount = 0

        for event in events.prefix(limit) {
            let report = buildRedactedReport(from: event)
            if store.save(report) != nil {
                persistedCount += 1
            }
        }
        return persistedCount
    }

    // MARK: - Redaction-First Report Assembly

    private func buildRedactedReport(from event: MetricKitDiagnosticEvent) -> CrashReport {
        let timestampMs = event.timestampMs > 0 ? event.timestampMs : max(0, clock())
        let seq = nextSequence()
        let prefix = idPrefix(for: event.kind)
        let paddedSeq = String(format: "%06llu", seq)
        let reportId = "\(prefix)-\(timestampMs)-\(paddedSeq)"

        var truncated = false
        let cappedMessage: String
        if event.message.utf8.count > store.config.maxRawMessageChars {
            truncated = true
            cappedMessage = CrashRedactor.truncateUTF8Safely(
                event.message,
                maxBytes: store.config.maxRawMessageChars
            )
        } else {
            cappedMessage = event.message
        }

        let cappedStack: String
        if event.callStackTree.utf8.count > store.config.maxRawStackChars {
            truncated = true
            cappedStack = CrashRedactor.truncateUTF8Safely(
                event.callStackTree,
                maxBytes: store.config.maxRawStackChars
            )
        } else {
            cappedStack = event.callStackTree
        }

        let scrubbedTitle = CrashRedactor.redactText(event.title)
        let finalTitle = scrubbedTitle.isEmpty ? "diagnostic" : scrubbedTitle
        let resolvedVersion = event.appVersion.isEmpty ? appVersion : event.appVersion
        let resolvedBuild = event.appBuild.isEmpty ? appBuild : event.appBuild

        return CrashReport(
            id: reportId,
            timestampMs: timestampMs,
            kind: event.kind,
            title: finalTitle,
            message: CrashRedactor.redactText(cappedMessage),
            stackTrace: CrashRedactor.redactText(cappedStack),
            appVersion: resolvedVersion,
            appBuild: resolvedBuild,
            osVersion: CrashRedactor.redactText(event.osVersion),
            deviceType: CrashRedactor.redactText(event.deviceType),
            signalName: event.signalName.map(CrashRedactor.redactText),
            truncated: truncated
        )
    }

    private func nextSequence() -> UInt64 {
        stateLock.withLock {
            idSequence &+= 1
            return idSequence
        }
    }

    private func idPrefix(for kind: CrashKind) -> String {
        switch kind {
        case .metricKitCrash: return "mxcrash"
        case .metricKitHang: return "mxhang"
        case .metricKitCPUException: return "mxcpu"
        case .metricKitDiskWriteException: return "mxdisk"
        case .uncaughtDiagnostic: return "diag"
        }
    }
}
