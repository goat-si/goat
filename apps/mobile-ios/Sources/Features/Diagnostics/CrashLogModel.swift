import Foundation

/// One crash the diagnostics screen can show. Field names follow crash-log-model.ts StartupCrashRecord.
public struct StartupCrashRecord: Equatable, Sendable, Identifiable {
    public var timestamp: Date
    public var description: String
    public var frames: [String]
    public var detail: String
    public var id: String { "\(timestamp.timeIntervalSince1970)-\(description)" }

    public init(timestamp: Date, description: String, frames: [String], detail: String) {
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

/// Where crash records come from. Production passes nil until an app hook can receive them.
@MainActor
public protocol CrashLogSource: AnyObject {
    func load() async -> CrashLogSnapshot
}

/// Thread-stream lines. Nil source hides the section (there is no native stream store).
@MainActor
public protocol StreamDiagnosticsSource: AnyObject {
    func currentReport() -> String
    func lines() -> [String]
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
}
