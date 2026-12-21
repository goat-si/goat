#if DEBUG
import Foundation

public enum SettingsDiagnosticsPreviewFixtures {
    @MainActor
    public static func populated() -> SettingsDiagnosticsViewModel {
        let record = StartupCrashRecord(
            timestamp: Date(timeIntervalSince1970: 1_700_000_000),
            description: "FatalError (SIGTRAP): Unexpected nil state in thread feed",
            frames: [
                "0  GoatMobileiOSCore  ThreadFeedViewModel.applyDelta(_:) + 148",
                "1  GoatMobileiOSCore  LiveGoatCoreClient.drainChanges() + 92",
            ],
            detail: "Title: FatalError\nSignal: SIGTRAP\nMessage: Unexpected nil state in thread feed"
        )
        let streamBlock = """
        Thread thr_519119e35ede42d69c7e3f793bc7acf6 (environment f42ae25a-ef21-4616-8161-135aa70276b1), closed 01:39:48 UTC
          status: live
          subscriptions: 1, last 01:39:14 UTC, started by up to date
          events: 0 replayed, 1 live, 0 unclear, 0 unknown types; last #7 turn-item.updated at 01:39:14 UTC
          snapshots: 0
          latest reply: none received while open
          recent: opened 01:39:14 UTC, live 01:39:14 UTC, subscribe after #6 01:39:14 UTC, synchronized 01:39:14 UTC, closed 01:39:48 UTC
        """
        return SettingsDiagnosticsViewModel(
            crashes: FixedCrashes(CrashLogSnapshot(records: [record], startupLog: .kept, recordedLog: true)),
            streams: FixedStreams(report: streamBlock, rows: [streamBlock]),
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
