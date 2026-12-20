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
/// A nil stream source hides Thread streams (ThreadStreamsSection.tsx always renders; native has no store).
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

    @ObservationIgnored private let crashes: (any CrashLogSource)?
    @ObservationIgnored private let streams: (any StreamDiagnosticsSource)?
    @ObservationIgnored private let copier: any SettingsReportCopying
    @ObservationIgnored private let version: String
    @ObservationIgnored private let build: String
    @ObservationIgnored private let copiedAt: @MainActor () -> Date
    @ObservationIgnored private var records: [StartupCrashRecord] = []
    @ObservationIgnored private var ready: Bool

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
        if crashes == nil {
            crashSection = .unavailable(title: CrashLogCopy.unavailableTitle, detail: CrashLogCopy.unavailableDetail)
            ready = true
        } else {
            crashSection = .loading
            ready = false
        }
    }

    public var crashCopyEnabled: Bool { ready }
    public var crashCopyTitle: String { crashCopied ? "Copied" : "Copy crash report" }
    public var crashCopySymbol: String { crashCopied ? "checkmark" : "doc.on.doc" }
    public var showsThreadStreams: Bool { streams != nil }
    public var showsStreamCopy: Bool { streams != nil }
    public var streamCopyTitle: String { streamCopied ? "Copied" : "Copy stream report" }
    public var streamCopySymbol: String { streamCopied ? "checkmark" : "doc.on.doc" }
    public var threadStreamLines: [String] { streams?.lines() ?? [] }

    public func load() async {
        guard let crashes else { return }
        let snapshot = await crashes.load()
        // RN SettingsDiagnosticsRouteScreen.tsx:73 redacts displayed & copied crash records.
        let redacted = snapshot.records.map { record in
            StartupCrashRecord(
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
            crashSection = .records(redacted.map { record in
                SettingsCrashRow(
                    id: CrashReportText.iso8601(record.timestamp) + record.description,
                    timestamp: record.timestamp,
                    message: record.description,
                    frames: Array(record.frames.prefix(4))
                )
            })
        }
        ready = true
    }

    public func perform(_ id: String) async {
        switch id {
        case "copy-crash":
            guard ready else { return }
            let raw = CrashReportText.format(records: records, version: version, build: build)
            let text = (try? DiagnosticsRedactor.safeRedactedExport(raw)) ?? DiagnosticsRedactor.redact(raw)
            if copier.copy(text) { crashCopied = true }
        case "copy-stream":
            guard let streams else { return }
            let raw = "GOAT \(version) (\(build)), copied \(CrashReportText.iso8601(copiedAt()))\n\n\(streams.currentReport())"
            let text = (try? DiagnosticsRedactor.safeRedactedExport(raw)) ?? DiagnosticsRedactor.redact(raw)
            if copier.copy(text) { streamCopied = true }
        default:
            break
        }
    }
}
