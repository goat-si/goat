import Foundation

/// Classification of a locally captured native iOS diagnostic or crash report.
///
/// Uses explicit stable wire strings for forward/backward compatibility across JSON storage
/// and opt-in diagnostic exports.
public enum CrashKind: String, Sendable, Equatable, Codable, CaseIterable {
    case metricKitCrash = "metric_kit_crash"
    case metricKitHang = "metric_kit_hang"
    case metricKitCPUException = "metric_kit_cpu_exception"
    case metricKitDiskWriteException = "metric_kit_disk_write_exception"
    case uncaughtDiagnostic = "uncaught_diagnostic"
}

/// Bounded resource budgets for zero-SDK crash capture and atomic local storage.
public struct CrashCaptureConfig: Sendable, Equatable {
    public static let defaultMaxReports: Int = 5
    public static let defaultMaxReportBytes: Int = 64 * 1024
    public static let defaultMaxRawMessageChars: Int = 32 * 1024
    public static let defaultMaxRawStackChars: Int = 48 * 1024
    public static let defaultMaxDirScanEntries: Int = 128
    public static let defaultMaxDiagnosticsPerDelivery: Int = 20

    public let maxReports: Int
    public let maxReportBytes: Int
    public let maxRawMessageChars: Int
    public let maxRawStackChars: Int
    public let maxDirScanEntries: Int
    public let maxDiagnosticsPerDelivery: Int

    public init(
        maxReports: Int = defaultMaxReports,
        maxReportBytes: Int = defaultMaxReportBytes,
        maxRawMessageChars: Int = defaultMaxRawMessageChars,
        maxRawStackChars: Int = defaultMaxRawStackChars,
        maxDirScanEntries: Int = defaultMaxDirScanEntries,
        maxDiagnosticsPerDelivery: Int = defaultMaxDiagnosticsPerDelivery
    ) {
        self.maxReports = min(max(maxReports, 1), 25)
        self.maxReportBytes = min(max(maxReportBytes, 2048), 256 * 1024)
        self.maxRawMessageChars = max(maxRawMessageChars, 256)
        self.maxRawStackChars = max(maxRawStackChars, 512)
        self.maxDirScanEntries = max(maxDirScanEntries, 16)
        self.maxDiagnosticsPerDelivery = max(maxDiagnosticsPerDelivery, 1)
    }
}

/// Metadata-only summary returned by `CrashCaptureManager.listPendingReports()` so callers can
/// inspect pending local diagnostics without bypassing the opt-in gate for full crash payloads.
public struct CrashReportSummary: Sendable, Equatable, Codable {
    public let id: String
    public let timestampMs: Int64
    public let kind: CrashKind
    public let title: String
    public let appVersion: String
    public let appBuild: String
    public let signalName: String?
    public let truncated: Bool

    public init(
        id: String,
        timestampMs: Int64,
        kind: CrashKind,
        title: String,
        appVersion: String,
        appBuild: String,
        signalName: String? = nil,
        truncated: Bool = false
    ) {
        self.id = id
        self.timestampMs = timestampMs
        self.kind = kind
        self.title = title
        self.appVersion = appVersion
        self.appBuild = appBuild
        self.signalName = signalName
        self.truncated = truncated
    }
}

/// Redacted, bounded crash or MetricKit diagnostic report persisted atomically as UTF-8 JSON
/// inside iCloud-excluded local storage (`Library/Caches/CrashReports`).
public struct CrashReport: Sendable, Equatable, Codable {
    public static let currentSchemaVersion: Int = 1

    public let schemaVersion: Int
    public let id: String
    public let timestampMs: Int64
    public let kind: CrashKind
    public let title: String
    public let message: String
    public let stackTrace: String
    public let appVersion: String
    public let appBuild: String
    public let osVersion: String
    public let deviceType: String
    public let signalName: String?
    public let truncated: Bool

    public init(
        schemaVersion: Int = currentSchemaVersion,
        id: String,
        timestampMs: Int64,
        kind: CrashKind,
        title: String,
        message: String,
        stackTrace: String,
        appVersion: String,
        appBuild: String,
        osVersion: String = "",
        deviceType: String = "",
        signalName: String? = nil,
        truncated: Bool = false
    ) {
        self.schemaVersion = schemaVersion
        self.id = id
        self.timestampMs = timestampMs
        self.kind = kind
        self.title = title
        self.message = message
        self.stackTrace = stackTrace
        self.appVersion = appVersion
        self.appBuild = appBuild
        self.osVersion = osVersion
        self.deviceType = deviceType
        self.signalName = signalName
        self.truncated = truncated
    }

    public func toSummary() -> CrashReportSummary {
        CrashReportSummary(
            id: id,
            timestampMs: timestampMs,
            kind: kind,
            title: title,
            appVersion: appVersion,
            appBuild: appBuild,
            signalName: signalName,
            truncated: truncated
        )
    }

    /// Returns a copy with updated fields while preserving immutability.
    public func updating(
        title: String? = nil,
        message: String? = nil,
        stackTrace: String? = nil,
        appVersion: String? = nil,
        appBuild: String? = nil,
        osVersion: String? = nil,
        deviceType: String? = nil,
        signalName: String?? = nil,
        truncated: Bool? = nil
    ) -> CrashReport {
        CrashReport(
            schemaVersion: schemaVersion,
            id: id,
            timestampMs: timestampMs,
            kind: kind,
            title: title ?? self.title,
            message: message ?? self.message,
            stackTrace: stackTrace ?? self.stackTrace,
            appVersion: appVersion ?? self.appVersion,
            appBuild: appBuild ?? self.appBuild,
            osVersion: osVersion ?? self.osVersion,
            deviceType: deviceType ?? self.deviceType,
            signalName: signalName ?? self.signalName,
            truncated: truncated ?? self.truncated
        )
    }

    /// Strict ASCII allowlist (`^[A-Za-z0-9_-]{1,64}$`) preventing path traversal, dotfiles,
    /// directory separators, and null bytes in report identifiers.
    public static func isValidReportId(_ id: String) -> Bool {
        let utf8 = id.utf8
        guard !utf8.isEmpty, utf8.count <= 64 else { return false }
        for byte in utf8 {
            let isUpper = byte >= 0x41 && byte <= 0x5A
            let isLower = byte >= 0x61 && byte <= 0x7A
            let isDigit = byte >= 0x30 && byte <= 0x39
            let isAllowedPunct = byte == 0x5F || byte == 0x2D // '_' or '-'
            if !(isUpper || isLower || isDigit || isAllowedPunct) {
                return false
            }
        }
        return true
    }

    /// Deterministic UTF-8 JSON encoding with sorted keys and unescaped forward slashes.
    public func encodeJSONData() -> Data? {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return try? encoder.encode(self)
    }

    /// Strictly decodes and validates a persisted UTF-8 JSON report payload.
    public static func decodeJSONData(_ data: Data) -> CrashReport? {
        guard !data.isEmpty else { return nil }
        guard let decoded = try? JSONDecoder().decode(CrashReport.self, from: data) else {
            return nil
        }
        guard decoded.schemaVersion == currentSchemaVersion,
              isValidReportId(decoded.id),
              !decoded.title.isEmpty else {
            return nil
        }
        return decoded
    }

    /// Ensures the serialized UTF-8 JSON representation fits strictly within `maxBytes`,
    /// deterministically truncating `stackTrace`, then `message`, then long metadata fields
    /// without splitting UTF-8 code points, and setting `truncated = true`.
    public static func enforceByteBudget(
        _ report: CrashReport,
        maxBytes: Int
    ) -> (report: CrashReport, data: Data)? {
        guard maxBytes >= 256 else { return nil }
        var current = report
        guard var data = current.encodeJSONData() else { return nil }
        if data.count <= maxBytes {
            return (current, data)
        }

        current = current.updating(truncated: true)
        guard let markedData = current.encodeJSONData() else { return nil }
        data = markedData
        if data.count <= maxBytes {
            return (current, data)
        }

        // 1. Shrink stackTrace via binary search over UTF-8 byte budget so JSON escaping is accounted for.
        if !current.stackTrace.isEmpty {
            let withoutStack = current.updating(stackTrace: "")
            let baseSize = withoutStack.encodeJSONData()?.count ?? maxBytes
            if baseSize >= maxBytes {
                current = withoutStack
            } else {
                let fittedStack = fitStringFieldToBudget(
                    value: current.stackTrace,
                    suffix: "\n...[truncated]",
                    maxTotalBytes: maxBytes
                ) { candidate in
                    current.updating(stackTrace: candidate).encodeJSONData()?.count ?? (maxBytes + 1)
                }
                current = current.updating(stackTrace: fittedStack)
            }
            guard let nextData = current.encodeJSONData() else { return nil }
            data = nextData
            if data.count <= maxBytes {
                return (current, data)
            }
        }

        // 2. Shrink message if still over budget.
        if !current.message.isEmpty {
            let withoutMessage = current.updating(message: "")
            let baseSize = withoutMessage.encodeJSONData()?.count ?? maxBytes
            if baseSize >= maxBytes {
                current = withoutMessage
            } else {
                let fittedMessage = fitStringFieldToBudget(
                    value: current.message,
                    suffix: "...[truncated]",
                    maxTotalBytes: maxBytes
                ) { candidate in
                    current.updating(message: candidate).encodeJSONData()?.count ?? (maxBytes + 1)
                }
                current = current.updating(message: fittedMessage)
            }
            guard let nextData = current.encodeJSONData() else { return nil }
            data = nextData
            if data.count <= maxBytes {
                return (current, data)
            }
        }

        // 3. Final fallback: bound long metadata fields.
        let boundedTitle = CrashRedactor.truncateUTF8Safely(current.title, maxBytes: 256)
        current = current.updating(
            title: boundedTitle.isEmpty ? "diagnostic" : boundedTitle,
            appVersion: CrashRedactor.truncateUTF8Safely(current.appVersion, maxBytes: 64),
            appBuild: CrashRedactor.truncateUTF8Safely(current.appBuild, maxBytes: 64),
            osVersion: CrashRedactor.truncateUTF8Safely(current.osVersion, maxBytes: 64),
            deviceType: CrashRedactor.truncateUTF8Safely(current.deviceType, maxBytes: 64),
            signalName: .some(current.signalName.map { CrashRedactor.truncateUTF8Safely($0, maxBytes: 64) })
        )
        guard let finalData = current.encodeJSONData(), finalData.count <= maxBytes else {
            return nil
        }
        return (current, finalData)
    }

    private static func fitStringFieldToBudget(
        value: String,
        suffix: String,
        maxTotalBytes: Int,
        measureTotalBytes: (String) -> Int
    ) -> String {
        let rawBytes = value.utf8.count
        var low = 0
        var high = rawBytes
        var best = ""
        while low <= high {
            let mid = low + ((high - low) / 2)
            let candidate: String
            if mid == 0 {
                candidate = ""
            } else {
                candidate = CrashRedactor.truncateUTF8Safely(value, maxBytes: mid) + suffix
            }
            if measureTotalBytes(candidate) <= maxTotalBytes {
                best = candidate
                low = mid + 1
            } else {
                high = mid - 1
            }
        }
        return best
    }
}

/// Explicit outcome of `CrashCaptureManager.exportRedactedReport(id:)`.
public enum CrashExportResult: Sendable, Equatable {
    /// Crash report export is disabled until the user explicitly opts in.
    case optInRequired
    /// Requested report ID does not exist or failed strict ID validation.
    case notFound
    /// Opt-in verified and report re-redacted for safe external export.
    case exported(report: CrashReport, redactedJSON: String)
}

/// Pure-Swift `Sendable` diagnostic payload normalized from MetricKit (`MXDiagnosticPayload`)
/// or synthetic unit-test fixtures so ingestion never crosses actor/queue boundaries with
/// non-`Sendable` Objective-C MetricKit objects.
public struct MetricKitDiagnosticEvent: Sendable, Equatable {
    public let kind: CrashKind
    public let timestampMs: Int64
    public let title: String
    public let message: String
    public let callStackTree: String
    public let appVersion: String
    public let appBuild: String
    public let osVersion: String
    public let deviceType: String
    public let signalName: String?

    public init(
        kind: CrashKind,
        timestampMs: Int64,
        title: String,
        message: String,
        callStackTree: String,
        appVersion: String,
        appBuild: String,
        osVersion: String = "",
        deviceType: String = "",
        signalName: String? = nil
    ) {
        self.kind = kind
        self.timestampMs = timestampMs
        self.title = title
        self.message = message
        self.callStackTree = callStackTree
        self.appVersion = appVersion
        self.appBuild = appBuild
        self.osVersion = osVersion
        self.deviceType = deviceType
        self.signalName = signalName
    }
}
