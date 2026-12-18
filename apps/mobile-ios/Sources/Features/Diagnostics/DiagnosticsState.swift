import Foundation

public enum DiagnosticsHealthLevel: String, Sendable, Equatable, Codable {
    case healthy = "Healthy"
    case degraded = "Degraded"
    case critical = "Critical"
}

public struct DiagnosticsLogEntry: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let timestampLabel: String
    public let subsystem: String
    public let level: DiagnosticsHealthLevel
    public let message: String

    public init(
        id: String,
        timestampLabel: String,
        subsystem: String,
        level: DiagnosticsHealthLevel,
        message: String
    ) {
        self.id = id
        self.timestampLabel = timestampLabel
        self.subsystem = subsystem
        self.level = level
        self.message = DiagnosticsRedactor.redact(message)
    }
}

public struct DiagnosticsBundleSnapshot: Sendable, Equatable {
    public let runtime: DiagnosticsSnapshot
    public let connectionHealth: DiagnosticsHealthLevel
    public let activeRouteKind: ConnectionRouteKind
    public let activeLatencyMillis: Int?
    public let cutoverPhaseLabel: String
    public let storage: StorageCacheBreakdown
    public let recentLogs: [DiagnosticsLogEntry]
    public let generatedAtLabel: String
    public let isOffline: Bool

    public init(
        runtime: DiagnosticsSnapshot,
        connectionHealth: DiagnosticsHealthLevel,
        activeRouteKind: ConnectionRouteKind,
        activeLatencyMillis: Int?,
        cutoverPhaseLabel: String,
        storage: StorageCacheBreakdown,
        recentLogs: [DiagnosticsLogEntry],
        generatedAtLabel: String,
        isOffline: Bool = false
    ) {
        self.runtime = runtime
        self.connectionHealth = connectionHealth
        self.activeRouteKind = activeRouteKind
        self.activeLatencyMillis = activeLatencyMillis
        self.cutoverPhaseLabel = cutoverPhaseLabel
        self.storage = storage
        self.recentLogs = recentLogs
        self.generatedAtLabel = generatedAtLabel
        self.isOffline = isOffline
    }

    public func updatingStorage(_ nextStorage: StorageCacheBreakdown) -> DiagnosticsBundleSnapshot {
        DiagnosticsBundleSnapshot(
            runtime: runtime,
            connectionHealth: connectionHealth,
            activeRouteKind: activeRouteKind,
            activeLatencyMillis: activeLatencyMillis,
            cutoverPhaseLabel: cutoverPhaseLabel,
            storage: nextStorage,
            recentLogs: recentLogs,
            generatedAtLabel: generatedAtLabel,
            isOffline: isOffline
        )
    }
}

public struct RedactedDiagnosticsExport: Sendable, Equatable {
    public let filename: String
    public let payload: String
    public let lineCount: Int

    public init(filename: String, payload: String) {
        self.filename = filename
        self.payload = payload
        self.lineCount = payload.split(separator: "\n", omittingEmptySubsequences: false).count
    }
}

public enum DiagnosticsLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(DiagnosticsBundleSnapshot)
    case failed(String)
}

public enum PendingDiagnosticsConfirmation: Identifiable, Sendable, Equatable {
    case clearVolatileCache(volatileFormattedSize: String, preservedCredentialsCount: Int)

    public var id: String { "clear-volatile-cache" }

    public var title: String {
        "Clear volatile cache?"
    }

    public var message: String {
        switch self {
        case .clearVolatileCache(let size, let credsCount):
            return "Deletes \(size) of render caches, thumbnails, and offline thread snapshots. Preserves \(credsCount) paired host credential(s) and durable metadata."
        }
    }

    public var confirmButtonTitle: String {
        "Clear Cache"
    }
}
