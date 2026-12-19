#if DEBUG
import Foundation

public enum SettingsDiagnosticsPreviewFixtures {
    @MainActor
    public static func populated() -> SettingsDiagnosticsViewModel {
        let record = StartupCrashRecord(
            timestamp: Date(timeIntervalSince1970: 1_700_000_000),
            description: "Unhandled JS Exception: boom",
            frames: ["start (main.js)", "render (App.js)"],
            detail: "Description: Unhandled JS Exception: boom"
        )
        return SettingsDiagnosticsViewModel(
            crashes: FixedCrashes(CrashLogSnapshot(records: [record], startupLog: .kept, recordedLog: true)),
            streams: FixedStreams(report: "env:studio thread:1 replies=2", rows: ["env:studio thread:1 replies=2"]),
            copier: IgnoringCopier(), version: "1.2.3", build: "9"
        )
    }

    @MainActor
    public static func unavailable() -> SettingsDiagnosticsViewModel {
        SettingsDiagnosticsViewModel(crashes: nil, streams: nil, copier: IgnoringCopier(), version: "1.2.3", build: "9")
    }

    @MainActor
    private final class FixedCrashes: CrashLogSource {
        let snapshot: CrashLogSnapshot
        init(_ snapshot: CrashLogSnapshot) { self.snapshot = snapshot }
        func load() async -> CrashLogSnapshot { snapshot }
    }

    @MainActor
    private final class FixedStreams: StreamDiagnosticsSource {
        let report: String
        let rows: [String]
        init(report: String, rows: [String]) { self.report = report; self.rows = rows }
        func currentReport() -> String { report }
        func lines() -> [String] { rows }
    }

    @MainActor
    private final class IgnoringCopier: SettingsReportCopying {
        func copy(_ text: String) -> Bool { true }
    }
}
#endif
