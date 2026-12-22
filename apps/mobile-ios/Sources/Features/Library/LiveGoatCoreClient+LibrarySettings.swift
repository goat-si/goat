import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Ring-buffer redacted diagnostics collector backed by Rust `DiagnosticsCollectorHandle` (`MIG-17`).
public final class GoatDiagnosticsRustCollector: @unchecked Sendable {
    public enum Severity: String, Sendable {
        case debug, info, warn, error
    }

    public static let shared = GoatDiagnosticsRustCollector()

    private let lock = NSLock()
    private var fallbackEntries: [[String: Any]] = []
    #if canImport(GoatClientCore)
    private let handle: GoatClientCore.DiagnosticsCollectorHandle
    #endif

    public init(capacity: UInt32 = 256) {
        #if canImport(GoatClientCore)
        self.handle = GoatClientCore.DiagnosticsCollectorHandle.withCapacity(maxEntries: capacity)
        #endif
    }

    public func record(
        severity: Severity,
        component: String,
        message: String,
        fields: [String: String] = [:],
        timestampMs: UInt64 = UInt64(max(0, Int64(Date().timeIntervalSince1970 * 1000)))
    ) {
        #if canImport(GoatClientCore)
        let ffiSeverity: GoatClientCore.FfiDiagnosticSeverity = switch severity {
        case .debug: .debug
        case .info: .info
        case .warn: .warn
        case .error: .error
        }
        let ffiFields = fields.map { GoatClientCore.FfiDiagnosticField(key: $0.key, value: $0.value) }
        _ = try? handle.record(
            timestampMs: timestampMs,
            severity: ffiSeverity,
            component: component,
            message: message,
            fields: ffiFields
        )
        #else
        let scrubbed = sanitizeCloudAccountError(message, fallback: "[redacted]")
        lock.withLock {
            fallbackEntries.append([
                "timestampMs": timestampMs,
                "severity": severity.rawValue,
                "component": component,
                "message": scrubbed,
                "fields": fields,
            ])
            if fallbackEntries.count > 256 {
                fallbackEntries.removeFirst(fallbackEntries.count - 256)
            }
        }
        #endif
    }

    public func recordStartupMetric(
        phase: String,
        elapsedMs: UInt64,
        recordedAtMs: UInt64 = UInt64(max(0, Int64(Date().timeIntervalSince1970 * 1000)))
    ) {
        #if canImport(GoatClientCore)
        try? handle.recordStartupMetric(phase: phase, elapsedMs: elapsedMs, recordedAtMs: recordedAtMs)
        #else
        record(severity: .info, component: "startup", message: "\(phase): \(elapsedMs)ms", timestampMs: recordedAtMs)
        #endif
    }

    public func exportSupportBundleJSON(
        appVersion: String,
        platform: String,
        exportedAtMs: UInt64 = UInt64(max(0, Int64(Date().timeIntervalSince1970 * 1000)))
    ) -> String {
        #if canImport(GoatClientCore)
        if let json = try? handle.exportSupportBundleJson(
            appVersion: appVersion,
            platform: platform,
            exportedAtMs: exportedAtMs
        ) {
            return json
        }
        #endif
        let entries = lock.withLock { fallbackEntries }
        let payload: [String: Any] = [
            "appVersion": appVersion,
            "platform": platform,
            "exportedAtMs": exportedAtMs,
            "entries": entries,
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: payload, options: []),
              let json = String(data: data, encoding: .utf8) else {
            return "{}"
        }
        return json
    }

    public func clear() {
        #if canImport(GoatClientCore)
        try? handle.clear()
        #endif
        lock.withLock { fallbackEntries.removeAll() }
    }
}

extension LiveGoatCoreClient {
    // MARK: - Library & Settings

    public func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        let metrics = bridge.metricsSnapshot()
        let (privacy, appearance, cleared, machineCount) = lock.withLock {
            (notificationPrivacy, appearancePreference, lastClearedLabel, machineOrder.count)
        }
        let routeSummary = "FFI batches=\(metrics.ffiDrainBatchesTotal) events=\(metrics.rustInternalEventsTotal) rpc=\(metrics.rpcRequestsSentTotal)/\(metrics.rpcResponsesReceivedTotal)"
        let sqliteSummary = "open=\(metrics.activeOpenConnections) quiesces=\(metrics.quiesceCount) surface=\(metrics.activeSurface)"
        GoatDiagnosticsRustCollector.shared.record(
            severity: .info,
            component: "library.settings",
            message: routeSummary,
            fields: ["sqlite": sqliteSummary, "channel": identity.penChannel.rawValue]
        )
        let storage = StorageCacheBreakdown(
            volatileRenderCacheBytes: Int64(metrics.ffiDrainBytesTotal),
            volatileMediaThumbnailBytes: 0,
            volatileOfflineThreadsBytes: 0,
            durableMetadataCount: machineCount,
            pairedMachineCredentialsCount: machineCount,
            lastClearedLabel: cleared
        )
        let diagnostics = DiagnosticsSnapshot(
            appVersion: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "1.0.0",
            buildNumber: Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "1",
            flavorLabel: identity.displayName,
            penChannelLabel: identity.penChannel.rawValue,
            bundleIdentifier: identity.bundleIdentifier,
            activeRouteSummary: routeSummary,
            sqliteSuspensionSummary: sqliteSummary
        )
        return LibrarySettingsSnapshot(
            notificationPrivacy: privacy,
            appearance: appearance,
            storage: storage,
            diagnostics: diagnostics
        )
    }

    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        lock.withLock { notificationPrivacy = mode }
        sealedPush.setPrivacy(mode)
        return mode
    }

    public func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        lock.withLock { appearancePreference = preference }
        return preference
    }

    public func clearVolatileCache() async throws -> StorageCacheBreakdown {
        _ = bridge.trimMemory()
        trimVolatileCaches()
        ThreadInlineMarkdownRenderer.trimMemory()
        InlineMarkdownParser.trimMemory()
        MarkdownBlockParser.trimMemory()
        BotStatusLinePlainLineCache.clear()
        GoatDiagnosticsRustCollector.shared.clear()
        let count = lock.withLock { () -> Int in
            lastClearedLabel = "Just now"
            return machineOrder.count
        }
        return StorageCacheBreakdown(
            volatileRenderCacheBytes: 0,
            volatileMediaThumbnailBytes: 0,
            volatileOfflineThreadsBytes: 0,
            durableMetadataCount: count,
            pairedMachineCredentialsCount: count,
            lastClearedLabel: "Just now"
        )
    }
}
