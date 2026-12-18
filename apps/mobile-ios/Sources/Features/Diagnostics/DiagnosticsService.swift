import Foundation

/// Typed async service boundary for the M4-C Diagnostics & Cache Health surface.
public protocol DiagnosticsServiceProtocol: Sendable {
    func loadDiagnostics(identity: GoatAppIdentity) async throws -> DiagnosticsBundleSnapshot
    func buildRedactedExport(identity: GoatAppIdentity) async throws -> RedactedDiagnosticsExport
    func clearVolatileCache() async throws -> StorageCacheBreakdown
}

/// Fail-closed default used when M1-INT UniFFI native bindings are not attached.
public struct UnconfiguredDiagnosticsService: DiagnosticsServiceProtocol {
    public init() {}

    public func loadDiagnostics(identity: GoatAppIdentity) async throws -> DiagnosticsBundleSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "loadDiagnostics")
    }

    public func buildRedactedExport(identity: GoatAppIdentity) async throws -> RedactedDiagnosticsExport {
        throw M4CServiceError.coreBindingNotAttached(operation: "buildRedactedExport")
    }

    public func clearVolatileCache() async throws -> StorageCacheBreakdown {
        throw M4CServiceError.coreBindingNotAttached(operation: "clearVolatileCache")
    }
}

/// Enforces `BootstrapCutoverGate` before EVERY Diagnostics operation (fail-closed).
public final class CutoverGatedDiagnosticsService: DiagnosticsServiceProtocol, Sendable {
    private let underlying: any DiagnosticsServiceProtocol
    public let cutoverGate: BootstrapCutoverGate

    public init(underlying: any DiagnosticsServiceProtocol, cutoverGate: BootstrapCutoverGate) {
        self.underlying = underlying
        self.cutoverGate = cutoverGate
    }

    public func loadDiagnostics(identity: GoatAppIdentity) async throws -> DiagnosticsBundleSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "loading diagnostics")
        return try await underlying.loadDiagnostics(identity: identity)
    }

    public func buildRedactedExport(identity: GoatAppIdentity) async throws -> RedactedDiagnosticsExport {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "exporting diagnostics")
        return try await underlying.buildRedactedExport(identity: identity)
    }

    public func clearVolatileCache() async throws -> StorageCacheBreakdown {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "clearing volatile cache")
        return try await underlying.clearVolatileCache()
    }
}

/// Deterministic stateful Diagnostics store with realistic redacted logs for preview & tests.
public final class PreviewDiagnosticsService: DiagnosticsServiceProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var storage: StorageCacheBreakdown
    private var rawLogLines: [(id: String, time: String, subsystem: String, level: DiagnosticsHealthLevel, raw: String)]
    private var isOffline: Bool
    public var forcedError: M4CServiceError?

    public init(
        storage: StorageCacheBreakdown = StorageCacheBreakdown(
            volatileRenderCacheBytes: 18 * 1024 * 1024,
            volatileMediaThumbnailBytes: 9 * 1024 * 1024,
            volatileOfflineThreadsBytes: 4 * 1024 * 1024,
            durableMetadataCount: 14,
            pairedMachineCredentialsCount: 4,
            lastClearedLabel: "2d ago"
        ),
        rawLogLines: [(id: String, time: String, subsystem: String, level: DiagnosticsHealthLevel, raw: String)]? = nil,
        isOffline: Bool = false
    ) {
        self.storage = storage
        self.rawLogLines = rawLogLines ?? [
            (
                id: "log-1",
                time: "03:18:04",
                subsystem: "transport",
                level: .healthy,
                raw: "Connected to mac-studio over Direct LAN (8ms) Authorization: Bearer secret_live_token_abc123456"
            ),
            (
                id: "log-2",
                time: "03:19:12",
                subsystem: "sqlite",
                level: .healthy,
                raw: "WAL quiesce cycle #12 verified 0 open handles; session=raw_cookie_xyz987"
            ),
            (
                id: "log-3",
                time: "03:20:45",
                subsystem: "relay",
                level: .degraded,
                raw: "Fallback probe https://relay.goat.si/ws?token=super_secret_query_token completed in 86ms"
            ),
        ]
        self.isOffline = isOffline
    }

    private func throwIfForced() throws {
        if let err = lock.withLock({ forcedError }) {
            throw err
        }
    }

    public func loadDiagnostics(identity: GoatAppIdentity) async throws -> DiagnosticsBundleSnapshot {
        try throwIfForced()
        return lock.withLock {
            let entries = rawLogLines.map { line in
                DiagnosticsLogEntry(
                    id: line.id,
                    timestampLabel: line.time,
                    subsystem: line.subsystem,
                    level: line.level,
                    message: line.raw
                )
            }
            let runtime = DiagnosticsSnapshot(
                appVersion: "2.0.0",
                buildNumber: "6448",
                flavorLabel: identity.displayName,
                penChannelLabel: identity.penChannel.rawValue,
                bundleIdentifier: identity.bundleIdentifier,
                activeRouteSummary: "Direct LAN · 8ms",
                sqliteSuspensionSummary: "WAL quiesced cleanly (0 leaks)"
            )
            return DiagnosticsBundleSnapshot(
                runtime: runtime,
                connectionHealth: isOffline ? .critical : .healthy,
                activeRouteKind: .directLAN,
                activeLatencyMillis: isOffline ? nil : 8,
                cutoverPhaseLabel: "Completed (Protected Data Ready)",
                storage: storage,
                recentLogs: entries,
                generatedAtLabel: "2026-12-19 03:24 UTC",
                isOffline: isOffline
            )
        }
    }

    public func buildRedactedExport(identity: GoatAppIdentity) async throws -> RedactedDiagnosticsExport {
        let snapshot = try await loadDiagnostics(identity: identity)
        let rawPayload = Self.formatBundle(snapshot: snapshot)
        let redacted = try DiagnosticsRedactor.safeRedactedExport(rawPayload)
        return RedactedDiagnosticsExport(
            filename: "goat2-diagnostics-redacted-\(snapshot.runtime.buildNumber).txt",
            payload: redacted
        )
    }

    public func clearVolatileCache() async throws -> StorageCacheBreakdown {
        try throwIfForced()
        return lock.withLock {
            storage = StorageCacheBreakdown(
                volatileRenderCacheBytes: 0,
                volatileMediaThumbnailBytes: 0,
                volatileOfflineThreadsBytes: 0,
                durableMetadataCount: storage.durableMetadataCount,
                pairedMachineCredentialsCount: storage.pairedMachineCredentialsCount,
                lastClearedLabel: "Just now"
            )
            return storage
        }
    }

    public static func formatBundle(snapshot: DiagnosticsBundleSnapshot) -> String {
        var lines: [String] = [
            "GOAT 2 Native Diagnostics Bundle (Redacted)",
            "generated_at: \(snapshot.generatedAtLabel)",
            "app_version: \(snapshot.runtime.appVersion) (\(snapshot.runtime.buildNumber))",
            "flavor: \(snapshot.runtime.flavorLabel)",
            "bundle_id: \(snapshot.runtime.bundleIdentifier)",
            "pen_channel: \(snapshot.runtime.penChannelLabel)",
            "connection_health: \(snapshot.connectionHealth.rawValue)",
            "active_route: \(snapshot.activeRouteKind.rawValue)",
            "latency_ms: \(snapshot.activeLatencyMillis.map(String.init) ?? "offline")",
            "cutover_phase: \(snapshot.cutoverPhaseLabel)",
            "sqlite_quiesce: \(snapshot.runtime.sqliteSuspensionSummary)",
            "volatile_cache_bytes: \(snapshot.storage.totalVolatileBytes)",
            "durable_metadata_count: \(snapshot.storage.durableMetadataCount)",
            "paired_credentials_count: \(snapshot.storage.pairedMachineCredentialsCount)",
            "recent_logs:",
        ]
        for entry in snapshot.recentLogs {
            lines.append("  [\(entry.timestampLabel)] [\(entry.subsystem)] [\(entry.level.rawValue)] \(entry.message)")
        }
        return lines.joined(separator: "\n")
    }
}
