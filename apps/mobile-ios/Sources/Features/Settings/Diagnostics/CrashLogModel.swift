import Foundation

/// One crash the diagnostics screen can show. Field names follow crash-log-model.ts StartupCrashRecord.
public struct StartupCrashRecord: Equatable, Sendable, Identifiable {
    public var reportID: String?
    public var timestamp: Date
    public var description: String
    public var frames: [String]
    public var detail: String
    public var id: String { reportID ?? "\(timestamp.timeIntervalSince1970)-\(description)" }

    public init(reportID: String? = nil, timestamp: Date, description: String, frames: [String], detail: String) {
        self.reportID = reportID
        self.timestamp = timestamp
        self.description = description
        self.frames = frames
        self.detail = detail
    }
}

public enum StartupCrashLogStatus: Equatable, Sendable {
    case kept
    case disabled
    case unreadable
}

public struct CrashLogSnapshot: Equatable, Sendable {
    public var records: [StartupCrashRecord]
    public var startupLog: StartupCrashLogStatus
    public var recordedLog: Bool

    public init(records: [StartupCrashRecord], startupLog: StartupCrashLogStatus, recordedLog: Bool) {
        self.records = records
        self.startupLog = startupLog
        self.recordedLog = recordedLog
    }
}

/// Where crash records come from.
@MainActor
public protocol CrashLogSource: AnyObject {
    func load() async -> CrashLogSnapshot
}

/// Optional opt-in and clear controls exposed by `CrashCaptureManager`-backed crash sources.
@MainActor
public protocol CrashCaptureOptInControlling: AnyObject {
    func isCrashExportOptedIn() -> Bool
    func setCrashExportOptIn(_ enabled: Bool)
    @discardableResult
    func clearAllCrashReports() -> Int
}

/// Reads real persisted `CrashCaptureManager` reports (`Library/Caches/CrashReports`) plus
/// backward-compatible reads of legacy `goat2-fatal-errors.json` if present (`B18-DIAG-01`).
@MainActor
public final class LocalCrashLogSource: CrashLogSource, CrashCaptureOptInControlling {
    private let crashCaptureManager: CrashCaptureManager?
    private let fileURL: URL?

    /// Default production initializer reads real `CrashCaptureManager.makeDefault()` reports
    /// plus legacy `goat2-fatal-errors.json` if present. Passing an explicit `fileURL` isolates
    /// legacy-file unit tests from the host's live `Library/Caches/CrashReports` directory.
    public init(fileURL: URL? = nil) {
        if let fileURL {
            self.crashCaptureManager = nil
            self.fileURL = fileURL
        } else {
            self.crashCaptureManager = CrashCaptureManager.makeDefault()
            let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            self.fileURL = base?.appendingPathComponent("goat2-fatal-errors.json")
        }
    }

    /// Explicit initializer wiring a `CrashCaptureManager` instance (production or test double)
    /// with an optional backward-compatible legacy `goat2-fatal-errors.json` path.
    public init(
        crashCaptureManager: CrashCaptureManager,
        legacyFileURL: URL? = nil
    ) {
        self.crashCaptureManager = crashCaptureManager
        self.fileURL = legacyFileURL
    }

    public func isCrashExportOptedIn() -> Bool {
        crashCaptureManager?.isOptedIn() ?? false
    }

    public func setCrashExportOptIn(_ enabled: Bool) {
        crashCaptureManager?.setOptIn(enabled)
    }

    @discardableResult
    public func clearAllCrashReports() -> Int {
        var cleared = crashCaptureManager?.clearAllReports() ?? 0
        if let fileURL, FileManager.default.fileExists(atPath: fileURL.path) {
            if (try? FileManager.default.removeItem(at: fileURL)) != nil {
                cleared += 1
            }
        }
        return cleared
    }

    public func load() async -> CrashLogSnapshot {
        let manager = self.crashCaptureManager
        let legacyURL = self.fileURL
        return await Task.detached(priority: .utility) {
            var combinedRecords: [StartupCrashRecord] = []

            if let manager {
                let optedIn = manager.isOptedIn()
                for summary in manager.listPendingReports() {
                    if optedIn, case .exported(let report, _) = manager.exportRedactedReport(id: summary.id) {
                        combinedRecords.append(Self.mapExportedReport(report))
                    } else {
                        combinedRecords.append(Self.mapSummaryReport(summary))
                    }
                }
            }

            let legacyResult = Self.loadLegacyFatalErrors(from: legacyURL)
            combinedRecords.append(contentsOf: legacyResult.records)
            // Sort newest-first using raw epoch comparison (safe across iOS 27 / macOS 27.2 Date thunks).
            combinedRecords.sort { $0.timestamp.timeIntervalSince1970 > $1.timestamp.timeIntervalSince1970 }

            let status: StartupCrashLogStatus = combinedRecords.isEmpty ? legacyResult.status : .kept
            return CrashLogSnapshot(records: combinedRecords, startupLog: status, recordedLog: true)
        }.value
    }

    private nonisolated static func loadLegacyFatalErrors(
        from fileURL: URL?
    ) -> (records: [StartupCrashRecord], status: StartupCrashLogStatus) {
        guard let fileURL else {
            return ([], .kept)
        }
        guard FileManager.default.fileExists(atPath: fileURL.path) else {
            return ([], .kept)
        }
        guard let data = try? Data(contentsOf: fileURL),
              let raw = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else {
            return ([], .unreadable)
        }
        let cutoff = Date().addingTimeInterval(-7 * 24 * 60 * 60)
        let records: [StartupCrashRecord] = raw.compactMap { entry in
            guard let description = entry["description"] as? String else { return nil }
            let tsSeconds = (entry["timestampMs"] as? Double).map { $0 / 1000.0 }
                ?? (entry["timestamp"] as? Double)
                ?? Date().timeIntervalSince1970
            let date = Date(timeIntervalSince1970: tsSeconds)
            // Use `!(date < cutoff)` instead of `>=` to avoid iOS 27 / macOS 27.2 Date.>= thunk crash (TrunkDateComparisonTests).
            guard !(date < cutoff) else { return nil }
            let frames = (entry["frames"] as? [String]) ?? []
            let detail = (entry["detail"] as? String) ?? description
            return StartupCrashRecord(timestamp: date, description: description, frames: frames, detail: detail)
        }
        return (records, .kept)
    }

    private nonisolated static func mapSummaryReport(_ summary: CrashReportSummary) -> StartupCrashRecord {
        let timestamp = Date(timeIntervalSince1970: Double(summary.timestampMs) / 1000.0)
        let signalSuffix = summary.signalName.map { " (\($0))" } ?? ""
        let header = "\(summary.title)\(signalSuffix)"
        let detailLines = [
            "Report ID: \(summary.id)",
            "Kind: \(summary.kind.rawValue)",
            "App: \(summary.appVersion) (\(summary.appBuild))",
            summary.signalName.map { "Signal: \($0)" },
            "Details: Enable crash detail opt-in to inspect redacted stack traces.",
        ].compactMap { $0 }
        return StartupCrashRecord(
            reportID: summary.id,
            timestamp: timestamp,
            description: header,
            frames: [],
            detail: detailLines.joined(separator: "\n")
        )
    }

    private nonisolated static func mapExportedReport(_ report: CrashReport) -> StartupCrashRecord {
        let timestamp = Date(timeIntervalSince1970: Double(report.timestampMs) / 1000.0)
        let summaryHeader: String
        if report.message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            summaryHeader = report.title
        } else {
            summaryHeader = "\(report.title): \(report.message)"
        }
        let frames = report.stackTrace
            .split(whereSeparator: \.isNewline)
            .map { String($0).trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        var detailLines = [
            "Report ID: \(report.id)",
            "Kind: \(report.kind.rawValue)",
            "Title: \(report.title)",
            "App: \(report.appVersion) (\(report.appBuild))",
        ]
        if !report.osVersion.isEmpty { detailLines.append("OS: \(report.osVersion)") }
        if !report.deviceType.isEmpty { detailLines.append("Device: \(report.deviceType)") }
        if let signal = report.signalName, !signal.isEmpty { detailLines.append("Signal: \(signal)") }
        if !report.message.isEmpty { detailLines.append("Message: \(report.message)") }
        if !report.stackTrace.isEmpty { detailLines.append("Stack:\n\(report.stackTrace)") }
        return StartupCrashRecord(
            reportID: report.id,
            timestamp: timestamp,
            description: summaryHeader,
            frames: frames,
            detail: detailLines.joined(separator: "\n")
        )
    }
}

/// Thread-stream lines. Nil source hides the section in isolated unit tests; production wires LiveStreamDiagnosticsStore.
@MainActor
public protocol StreamDiagnosticsSource: AnyObject {
    func currentReport() -> String
    func lines() -> [String]
}

/// Observable live thread-stream diagnostics store (RN threadStreamDiagnostics.ts).
@Observable
@MainActor
public final class LiveStreamDiagnosticsStore: StreamDiagnosticsSource {
    public static let shared = LiveStreamDiagnosticsStore()
    public private(set) var entries: [String] = []

    public init(entries: [String] = []) {
        self.entries = entries
    }

    public func record(_ formattedBlock: String) {
        let trimmed = formattedBlock.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        entries.insert(DiagnosticsRedactor.redact(trimmed), at: 0)
        if entries.count > 20 { entries.removeLast(entries.count - 20) }
    }

    public func currentReport() -> String {
        entries.isEmpty ? CrashLogCopy.threadStreamEmpty : entries.joined(separator: "\n\n")
    }

    public func lines() -> [String] {
        entries
    }
}

@MainActor
public protocol SettingsReportCopying: AnyObject {
    func copy(_ text: String) -> Bool
}

public enum CrashReportText {
    /// formatStartupCrashReport (crash-log-model.ts:72-84).
    public static func format(records: [StartupCrashRecord], version: String, build: String) -> String {
        let header = "GOAT \(version) (\(build))"
        if records.isEmpty { return "\(header)\nNo startup crashes recorded." }
        let body = records.map { record in
            "\n--- \(iso8601(record.timestamp)) ---\n\(record.detail)"
        }.joined(separator: "\n")
        return "\(header)\n\(body)"
    }

    public static func iso8601(_ date: Date) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = TimeZone(secondsFromGMT: 0)
        formatter.dateFormat = "yyyy-MM-dd'T'HH:mm:ss.SSS'Z'"
        return formatter.string(from: date)
    }
}

public enum CrashLogCopy {
    public static let unavailableTitle = "Crash log unavailable"
    public static let unavailableDetail = "The app's crash log could not be read."
    public static let emptyTitle = "No crashes recorded"
    public static let loading = "Reading crash log\u{2026}"
    public static let footer = "Paste the report into a GitHub issue. It contains the app version, the JavaScript error message, and the component stack. Error messages can quote values from the app, so read it over before sharing. The stream report holds only ids, counts, reply lengths and times, never message text, and stays on this device until you paste it."
    public static let threadStreamTitle = "Thread streams"
    public static let threadStreamEmpty = "Open a thread to see how its live updates arrive."

    public static func emptyDetail(_ status: StartupCrashLogStatus) -> String {
        switch status {
        case .disabled:
            "No JavaScript error has closed the app in the last 7 days. Errors during launch are kept only in store and TestFlight builds."
        case .unreadable:
            "No JavaScript error has closed the app in the last 7 days. The launch crash log could not be read."
        case .kept:
            "No JavaScript error has closed the app in the last 7 days."
        }
    }

    public static func crashTitle(locale: Locale? = nil) -> String {
        SettingsL10n.string("diagnostics_crashes_title", en: "Crashes", ko: "크래시", locale: locale)
    }

    public static func unavailableTitle(locale: Locale? = nil) -> String {
        GoatL10n.string(.diagnosticsCrashLogUnavailable, locale: locale)
    }

    public static func unavailableDetail(locale: Locale? = nil) -> String {
        SettingsL10n.pair(en: unavailableDetail, ko: "앱의 크래시 로그를 읽을 수 없습니다.", locale: locale)
    }

    public static func emptyTitle(locale: Locale? = nil) -> String {
        SettingsL10n.string("diagnostics_empty_title", en: emptyTitle, ko: "기록된 크래시 없음", locale: locale)
    }

    public static func emptyDetail(_ status: StartupCrashLogStatus, locale: Locale? = nil) -> String {
        let effective = locale ?? GoatL10n.activeLocale
        guard GoatL10n.isKoreanLocale(effective) else { return emptyDetail(status) }
        switch status {
        case .disabled:
            return "최근 기록된 앱 크래시가 없습니다. 실행 중 오류는 스토어 및 TestFlight 빌드에만 보관됩니다."
        case .unreadable:
            return "최근 기록된 앱 크래시가 없습니다. 시작 크래시 로그를 읽지 못했습니다."
        case .kept:
            return "최근 기록된 앱 크래시가 없습니다."
        }
    }

    public static func loading(locale: Locale? = nil) -> String {
        SettingsL10n.pair(en: loading, ko: "크래시 로그를 읽는 중\u{2026}", locale: locale)
    }

    public static func footer(locale: Locale? = nil) -> String {
        SettingsL10n.pair(
            en: footer,
            ko: "보고서를 GitHub 이슈에 붙여넣어 공유할 수 있습니다. 앱 버전과 개인정보가 제거된 크래시 요약 및 스택 정보가 포함되므로 공유 전 내용을 확인하세요. 스트림 보고서에는 ID, 횟수, 응답 길이와 시간만 포함되며 메시지 본문은 포함되지 않습니다.",
            locale: locale
        )
    }

    public static func threadStreamTitle(locale: Locale? = nil) -> String {
        SettingsL10n.string("diagnostics_thread_streams_title", en: threadStreamTitle, ko: "스레드 스트림", locale: locale)
    }

    public static func threadStreamEmpty(locale: Locale? = nil) -> String {
        SettingsL10n.pair(en: threadStreamEmpty, ko: "스레드를 열면 실시간 업데이트 수신 내역이 여기에 표시됩니다.", locale: locale)
    }

    public static func copyCrashTitle(copied: Bool, locale: Locale? = nil) -> String {
        copied
            ? SettingsL10n.pair(en: "Copied", ko: "복사됨", locale: locale)
            : SettingsL10n.string("diagnostics_copy_crash_report", en: "Copy crash report", ko: "크래시 보고서 복사", locale: locale)
    }

    public static func copyStreamTitle(copied: Bool, locale: Locale? = nil) -> String {
        copied
            ? SettingsL10n.pair(en: "Copied", ko: "복사됨", locale: locale)
            : SettingsL10n.string("diagnostics_copy_stream_report", en: "Copy stream report", ko: "스트림 보고서 복사", locale: locale)
    }

    public static func optInToggleTitle(locale: Locale? = nil) -> String {
        SettingsL10n.string("diagnostics_include_crash_details_title", en: "Include crash details in export", ko: "내보내기에 크래시 상세 정보 포함", locale: locale)
    }

    public static func optInToggleSubtitle(locale: Locale? = nil) -> String {
        SettingsL10n.string(
            "diagnostics_include_crash_details_subtitle",
            en: "Unlocks redacted stack traces from local CrashCapture reports for inspection and copy.",
            ko: "로컬 CrashCapture 보고서의 개인정보 제거 스택 트레이스를 확인하고 복사할 수 있도록 허용합니다.",
            locale: locale
        )
    }

    public static func clearReportsTitle(locale: Locale? = nil) -> String {
        SettingsL10n.string("diagnostics_clear_reports_title", en: "Clear crash reports", ko: "크래시 보고서 지우기", locale: locale)
    }
}
