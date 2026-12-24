import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in PNGs (`TEST_RUNNER_GOAT_SNAPSHOT_DIR=<dir>` on an iOS Simulator run) of the thread list with a coordinator line and a
/// job row, the thread sheet and the job sheet. The data comes through the live client from a scripted host.
@MainActor
final class LaunchedSheetSnapshotTests: XCTestCase {
    private typealias Host = LaunchedHost

    #if canImport(UIKit)
    private func iso(_ minutesAgo: Double) -> String { ISO8601DateFormatter().string(from: Date(timeIntervalSinceNow: -minutesAgo * 60)) }

    private func card(_ id: String, _ title: String, running: Bool = false, unread: Bool = false, asks: Bool = false, minutesAgo: Double,
                      launcher: String? = nil) -> [String: Any] {
        var card = Host.card(id, running: running, unread: unread, launcher: launcher)
        card["title"] = title
        card["updatedAt"] = iso(minutesAgo)
        card["projectId"] = "p1"
        if running { card["activeRunId"] = "run-\(id)" }
        if asks { card["openAsks"] = 1; card["needsYou"] = "approval"; card["status"] = "needs_you" }
        return card
    }

    private static let work = [
        "Check the coupon rounding", "Move the address form to the new fields", "Find slow queries in the order list", "Write the refund test",
        "Compare tax rules for Canada", "Remove the old banner", "Read the error report from Friday", "Update the size chart",
    ]

    private var job: [String: Any] {
        ["jobId": "job-1", "jobKey": "job-1", "grouping": "session", "title": "Prepare the spring release", "active": true,
         "originClient": ["key": "k", "label": "Desk Assistant", "kind": "other", "transport": "mcp"], "createdAt": iso(240), "updatedAt": iso(2),
         "totalThreads": 48, "runningThreads": 3, "needsYouThreads": 1, "doneThreads": 44, "failedThreads": 0, "unreadThreads": 2,
         "prCount": 2, "artifactCount": 1]
    }

    private func jobDetail() -> String {
        let active = [
            card("j-ask", "Publish the release branch", asks: true, minutesAgo: 2), card("j-run1", "Run the checkout tests", running: true, minutesAgo: 1),
            card("j-run2", "Translate the release notes", running: true, minutesAgo: 4),
        ]
        let detail: [String: Any] = [
            "job": job, "activeThreads": active, "activeTruncated": false,
            "completedThreads": Self.work.enumerated().map { card("j-done\($0)", $1, minutesAgo: Double(20 + $0 * 9)) }, "completedNextCursor": "p2",
            "pullRequests": [
                ["threadId": "j-run1", "pullRequest": ["number": 482, "url": "https://example.com/pull/482", "state": "open", "title": "Spring release"]],
                ["threadId": "j-run2", "pullRequest": ["number": 479, "url": "https://example.com/pull/479", "state": "merged", "title": "New size chart"]],
            ],
            "artifacts": [["artifactId": "a1", "title": "Release checklist", "kind": "markdown", "threadId": "j-run1"]],
        ]
        return LiveGoatCoreClientProjections.encodeJSON(["externalJobDetail": detail])
    }

    private func render(_ view: some View, scheme: ColorScheme, locale: Locale, name: String, height: CGFloat = 844,
                        to directory: URL) async throws {
        GoatL10n.setActiveLocale(locale)
        let palette = GoatColorPalette.resolved(for: scheme), size = CGSize(width: 390, height: height)
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let controller = UIHostingController(rootView: view
            .environment(\.goatPalette, palette).environment(\.colorScheme, scheme).environment(\.locale, locale).environment(\.scenePhase, .active))
        controller.safeAreaRegions = []
        window.rootViewController = controller
        window.makeKeyAndVisible()
        defer { window.isHidden = true; window.rootViewController = nil }
        // discipline-allow: test-fixed-sleep layout settles before a render; no child process or deadline
        try await Task.sleep(for: .milliseconds(1_200))
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        let image = UIGraphicsImageRenderer(size: size, format: format).image { window.layer.render(in: $0.cgContext) }
        try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("\(name)-\(scheme == .dark ? "dark" : "light").png"))
    }

    func testWriteListAndSheets() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { GoatL10n.setActiveLocale(Locale(identifier: "en")) }
        let host = try await Host.connect(capabilities: Host.newHost)
        let detail = jobDetail()
        host.fake.rpcStructuredResponder = { method, _ in (true, method == "external_job_detail" ? detail : "{}", nil, nil) }
        await host.emit(["type": "projects", "projects": [["id": "p1", "title": "storefront"]]])
        await host.emit(["type": "cards_changed", "cards": [
            card("lead", "Rebuild the storefront", running: true, minutesAgo: 1), card("docs", "Help pages for returns", unread: true, minutesAgo: 34),
            card("idle1", "Ideas for the summer sale", minutesAgo: 190), card("idle2", "Photo sizes on the product page", minutesAgo: 400),
        ] + (0..<18).map { card("c\($0)", Self.work[$0 % 8], running: $0 < 13, unread: $0 > 14, minutesAgo: Double($0 * 3 + 1), launcher: "lead") }])
        await host.emit(Host.rollups("lead", total: 1_475, running: 13, unread: 42))
        await host.emit(["type": "host_status", "externalJobs": true])
        await host.emit(["type": "external_jobs", "subId": "j", "active": [job], "activeTotal": 1, "pastTotal": 0, "changedJobIds": []])

        let suite = "launched-snapshot-\(UUID().uuidString)", defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(client: host.client, identity: .preview, fleetUI: FleetUIStore(defaults: defaults))
        await workspace.refresh()
        let viewModel = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: defaults), tabFilter: ThreadsTabFilterStore(),
            appPreferences: SettingsPreferences(storage: MemoryPreferenceStorage()), effects: ThreadsPlatformEffects(copy: { _ in }, lightImpact: {})
        )
        viewModel.noteWorkspaceThreads(workspace.threads)
        await viewModel.loadLifecycle(threads: workspace.threads, client: host.client)
        await viewModel.syncLaunched(client: host.client)
        let looks: [(ColorScheme, Locale, String)] = [
            (.light, Locale(identifier: "en"), "en"), (.dark, Locale(identifier: "en"), "en"), (.light, Locale(identifier: "ko"), "ko"),
        ]
        for (scheme, locale, language) in looks {
            try await render(ThreadsTabView(workspace: workspace, viewModel: viewModel), scheme: scheme, locale: locale, name: "list-\(language)", to: directory)
        }

        func content(_ sheet: LaunchedSheetsStore.Sheet) -> some View {
            LaunchedSheetContent(sheet: sheet, viewModel: viewModel, workspace: workspace, destinations: .workspaceDefaults(workspace, viewModel: viewModel),
                                 refresh: {}, onOpenThread: { _ in })
        }
        let lead = try XCTUnwrap(workspace.threads.first { $0.id == Host.scoped("lead") })
        viewModel.openGroupSheet(lead, counts: LaunchedGroupCounts(total: 1_475, running: 13, unread: 42), client: host.client)
        guard case .group(let group)? = viewModel.launchedSheets.open else { return XCTFail("no thread sheet") }
        let request = try await host.sheetRequest()
        try await host.answer(request, cards: (0..<17).map { card("p\($0)", Self.work[$0 % 8], minutesAgo: Double(60 + $0 * 11), launcher: "lead") },
                              before: "next", remaining: 1_450)
        for filter in ["running", "all"] {
            group.filter = filter == "all" ? .all : .running
            for (scheme, locale, language) in looks {
                // Tall enough for running, unread and finished threads.
                try await render(content(.group(group)), scheme: scheme, locale: locale, name: "threads-\(filter)-\(language)",
                                 height: filter == "all" ? 1_700 : 844, to: directory)
            }
        }

        let item = try XCTUnwrap(viewModel.launchedSheets.jobs.first)
        workspace.inboxItems = [InboxDecisionItem(
            id: "ask", threadID: Host.scoped("j-ask"), kind: .approval, title: "Push release/spring?", summary: "git push origin release/spring",
            requiresBiometricApproval: false, machineID: Host.env, threadTitle: "Publish the release branch",
            approval: InboxApprovalRequest(detail: "git push origin release/spring", reason: "The branch is ready for review.")
        )]
        let model = JobSheetModel(item: item, client: host.client)
        await model.refresh()
        XCTAssertFalse(model.needsYou.isEmpty)
        for (scheme, locale, language) in looks {
            try await render(content(.job(model)), scheme: scheme, locale: locale, name: "job-\(language)", to: directory)
        }
    }
    #endif
}
