import Foundation
import Observation

public struct SettingsCrashRow: Equatable, Sendable, Identifiable {
    public var id: String
    public var timestamp: Date
    public var message: String
    public var frames: [String]
}

public enum SettingsCrashSection: Equatable, Sendable {
    case loading
    case unavailable(title: String, detail: String)
    case empty(title: String, detail: String)
    case records([SettingsCrashRow])
}

/// Diagnostics. RN features/diagnostics/SettingsDiagnosticsRouteScreen.tsx.
/// A nil crash source is the unavailable state: nothing is attached that can receive crash payloads.
/// A nil stream source hides Thread streams in isolated unit tests; production wires `LiveStreamDiagnosticsStore.shared`.
@Observable
@MainActor
public final class SettingsDiagnosticsViewModel {
    public let crashTitle = "Crashes"
    public let loadingText = CrashLogCopy.loading
    public let footer = CrashLogCopy.footer
    public let threadStreamTitle = CrashLogCopy.threadStreamTitle
    public let threadStreamEmptyText = CrashLogCopy.threadStreamEmpty
    public private(set) var crashSection: SettingsCrashSection
    public private(set) var crashCopied = false
    public private(set) var streamCopied = false
    public private(set) var isCrashExportOptedIn = false

    @ObservationIgnored private let crashes: (any CrashLogSource)?
    @ObservationIgnored private let streams: (any StreamDiagnosticsSource)?
    @ObservationIgnored private let copier: any SettingsReportCopying
    @ObservationIgnored private let version: String
    @ObservationIgnored private let build: String
    @ObservationIgnored private let copiedAt: @MainActor () -> Date
    @ObservationIgnored private var records: [StartupCrashRecord] = []
    @ObservationIgnored private var ready: Bool
    @ObservationIgnored private var lastStartupStatus: StartupCrashLogStatus = .kept
    @ObservationIgnored private var lastRecordedLog = true

    public init(
        crashes: (any CrashLogSource)?,
        streams: (any StreamDiagnosticsSource)? = nil,
        copier: any SettingsReportCopying,
        version: String = "1.0.0",
        build: String = "1",
        copiedAt: @escaping @MainActor () -> Date = { Date(timeIntervalSince1970: 0) }
    ) {
        self.crashes = crashes
        self.streams = streams
        self.copier = copier
        self.version = version
        self.build = build
        self.copiedAt = copiedAt
        self.isCrashExportOptedIn = (crashes as? any CrashCaptureOptInControlling)?.isCrashExportOptedIn() ?? false
        if crashes == nil {
            crashSection = .unavailable(title: CrashLogCopy.unavailableTitle, detail: CrashLogCopy.unavailableDetail)
            ready = true
        } else {
            crashSection = .loading
            ready = false
        }
    }

    public var supportsCrashExportOptIn: Bool { crashes is any CrashCaptureOptInControlling }
    public var canClearCrashReports: Bool { supportsCrashExportOptIn && !records.isEmpty }
    public var crashCopyEnabled: Bool { ready }
    public var crashCopyTitle: String { crashCopied ? "Copied" : "Copy crash report" }
    public var crashCopySymbol: String { crashCopied ? "checkmark" : "doc.on.doc" }
    public var showsThreadStreams: Bool { streams != nil }
    public var showsStreamCopy: Bool { streams != nil }
    public var streamCopyTitle: String { streamCopied ? "Copied" : "Copy stream report" }
    public var streamCopySymbol: String { streamCopied ? "checkmark" : "doc.on.doc" }
    public var threadStreamLines: [String] { streams?.lines() ?? [] }

    public func crashSection(locale: Locale) -> SettingsCrashSection {
        switch crashSection {
        case .loading:
            return .loading
        case .unavailable:
            return .unavailable(
                title: CrashLogCopy.unavailableTitle(locale: locale),
                detail: CrashLogCopy.unavailableDetail(locale: locale)
            )
        case .empty:
            return .empty(
                title: CrashLogCopy.emptyTitle(locale: locale),
                detail: CrashLogCopy.emptyDetail(lastStartupStatus, locale: locale)
            )
        case .records(let rows):
            return .records(rows)
        }
    }

    public func load() async {
        guard let crashes else { return }
        if let optIn = crashes as? any CrashCaptureOptInControlling {
            isCrashExportOptedIn = optIn.isCrashExportOptedIn()
        }
        let snapshot = await crashes.load()
        lastStartupStatus = snapshot.startupLog
        lastRecordedLog = snapshot.recordedLog
        // RN SettingsDiagnosticsRouteScreen.tsx:73 redacts displayed & copied crash records.
        let redacted = snapshot.records.map { record in
            StartupCrashRecord(
                reportID: record.reportID,
                timestamp: record.timestamp,
                description: DiagnosticsRedactor.redact(record.description),
                frames: record.frames.map { DiagnosticsRedactor.redact($0) },
                detail: DiagnosticsRedactor.redact(record.detail)
            )
        }
        records = redacted
        if redacted.isEmpty && !snapshot.recordedLog {
            crashSection = .unavailable(title: CrashLogCopy.unavailableTitle, detail: CrashLogCopy.unavailableDetail)
        } else if redacted.isEmpty {
            crashSection = .empty(title: CrashLogCopy.emptyTitle, detail: CrashLogCopy.emptyDetail(snapshot.startupLog))
        } else {
            crashSection = .records(redacted.enumerated().map { idx, record in
                SettingsCrashRow(
                    id: record.reportID ?? "\(CrashReportText.iso8601(record.timestamp))-\(idx)-\(record.description)",
                    timestamp: record.timestamp,
                    message: record.description,
                    frames: Array(record.frames.prefix(4))
                )
            })
        }
        ready = true
    }

    public func setCrashExportOptIn(_ enabled: Bool) async {
        guard let optIn = crashes as? any CrashCaptureOptInControlling else { return }
        optIn.setCrashExportOptIn(enabled)
        isCrashExportOptedIn = optIn.isCrashExportOptedIn()
        crashCopied = false
        await load()
    }

    public func clearCrashReports() async {
        guard let optIn = crashes as? any CrashCaptureOptInControlling else { return }
        _ = optIn.clearAllCrashReports()
        crashCopied = false
        await load()
    }

    public func perform(_ id: String) async {
        switch id {
        case "copy-crash":
            guard ready else { return }
            let raw = CrashReportText.format(records: records, version: version, build: build)
            let bounded = Self.boundExportPayload(raw)
            guard let text = try? DiagnosticsRedactor.safeRedactedExport(bounded) else { return }
            if copier.copy(text) { crashCopied = true }
        case "copy-stream":
            guard let streams else { return }
            let raw = "GOAT \(version) (\(build)), copied \(CrashReportText.iso8601(copiedAt()))\n\n\(streams.currentReport())"
            let bounded = Self.boundExportPayload(raw)
            guard let text = try? DiagnosticsRedactor.safeRedactedExport(bounded) else { return }
            if copier.copy(text) { streamCopied = true }
        case "clear-crashes":
            await clearCrashReports()
        default:
            break
        }
    }

    /// Deterministically bounds oversized combined crash exports (e.g. 5 x 64 KiB = 320 KiB)
    /// to fit within `DiagnosticsRedactor.maxDiagnosticsUTF8Bytes` (256 KiB) without splitting UTF-8 scalars.
    private static func boundExportPayload(_ raw: String) -> String {
        let limit = DiagnosticsRedactor.maxDiagnosticsUTF8Bytes
        guard raw.utf8.count > limit else { return raw }
        let suffix = "\n...[truncated]"
        let budget = max(0, limit - suffix.utf8.count)
        return CrashRedactor.truncateUTF8Safely(raw, maxBytes: budget) + suffix
    }
}
