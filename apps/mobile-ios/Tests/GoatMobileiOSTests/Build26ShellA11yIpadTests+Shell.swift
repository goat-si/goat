import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

extension Build26ShellA11yIpadTests {

    // MARK: - TH-11 quick actions

    func testQuickActionLinksGoThroughTheDeepLinkMatcherAndNothingElsePasses() {
        XCTAssertEqual(GoatQuickActions.link(href: "/new"), .route(.newTaskProject(defaultMachine: false)))
        let spaced = GoatRecentThread(environmentID: "env 1", threadID: "env 1::thread/2", title: "Spaced")
        let href = GoatQuickActions.actions(recents: [spaced], locale: Locale(identifier: "en")).last?.href ?? ""
        XCTAssertEqual(href, "/threads/env%201/env%201%3A%3Athread%2F2")
        XCTAssertEqual(
            GoatQuickActions.link(href: href),
            .detail(.thread(.existing(GoatThreadRef(environmentId: "env 1", threadId: "env 1::thread/2"))))
        )
        for bad in ["https://evil.example", "//evil.example", "/settings", "/threads/one", "/threads/a/b/c", "/threads//x",
                    "/threads/a/b?prompt=x", "/threads/a/b#f", "/new/extra", "/new?prompt=hi", "", "/approve/x"] {
            XCTAssertNil(GoatQuickActions.link(href: bad), bad)
        }
    }

    private static func text(_ path: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8)
    }

    // MARK: - DM-05 Subscription usage widget

    private static let now = Date(timeIntervalSince1970: 1_797_000_000)

    private func account(
        _ id: String, _ provider: UsageProviderKind = .codex, session: Double, weekly: Double,
        status: UsageLimitStatus = .ready, age: TimeInterval = 60, resetIn: TimeInterval = 3_600
    ) -> UsageLimitAccount {
        UsageLimitAccount(
            id: id, provider: provider, name: "person@example.com", email: "person@example.com", status: status,
            windows: [
                UsageLimitWindow(id: "s", label: "Session", usedPercent: session, resetsAt: Self.now.addingTimeInterval(resetIn), kind: "session"),
                UsageLimitWindow(id: "w", label: "Weekly", usedPercent: weekly, resetsAt: Self.now.addingTimeInterval(90_000), kind: "weekly"),
            ],
            checkedAt: Self.now.addingTimeInterval(-age)
        )
    }

    private func environment(_ limits: [UsageLimitAccount]) -> [UsageEnvironmentRecord] {
        [UsageEnvironmentRecord(id: "studio", label: "Mac Studio", enabled: true, connected: true, limits: limits)]
    }

    func testWidgetSnapshotPoolsAccountsAndHoldsNoNames() throws {
        let environments = environment([
            account("a", session: 20, weekly: 90), account("b", session: 40, weekly: 70),
            account("paused", session: 100, weekly: 100, status: .paused), account("c", .claude, session: 5, weekly: 10),
            account("g", .grok, session: 5, weekly: 10),
        ])
        let snapshot = try XCTUnwrap(UsageWidgetSnapshot.make(environments: environments, now: Self.now))
        XCTAssertEqual(snapshot.providers.map(\.name), ["Codex", "Claude"])
        XCTAssertEqual(snapshot.providers[0].accountCount, 2)
        XCTAssertEqual(snapshot.providers[0].windows.map(\.label), ["Weekly", "Session"], "the tightest limit comes first")
        XCTAssertEqual(snapshot.providers[0].windows.map(\.remaining), [20, 70])
        XCTAssertEqual(snapshot.checkedAt, Self.now.addingTimeInterval(-60))
        XCTAssertEqual(snapshot.providers[0].expiresAt, Self.now.addingTimeInterval(-60 + 900))
        XCTAssertFalse(String(decoding: try snapshot.encoded(), as: UTF8.self).contains("person"))
    }

    func testThePublisherWritesTheFileTheWidgetReadsOnlyWhenItChanged() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b26-widget-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let reloads = Build26CallLog()
        let publisher = AppGroupUsageWidgetPublisher(directory: folder) { reloads.append("reload", "") }
        let environments = environment([account("a", session: 20, weekly: 30)])
        publisher.publish(environments: environments, now: Self.now)
        publisher.publish(environments: environments, now: Self.now)
        publisher.publish(environments: environment([]), now: Self.now)
        XCTAssertEqual(reloads.methods.count, 1)

        let file = folder.appendingPathComponent("subscription-usage-widget.json")
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
        let provider = try XCTUnwrap((json["providers"] as? [[String: Any]])?.first)
        let window = try XCTUnwrap((provider["windows"] as? [[String: Any]])?.first)

        // The extension cannot be linked here, so its own fields are read from its source.
        let widget = try Self.text("Extensions/Widget/WidgetSubscriptionUsage.swift")
        for key in Set(json.keys).union(provider.keys).union(window.keys) {
            XCTAssertTrue(widget.contains("var \(key): "), "the widget does not read \(key)")
        }
        XCTAssertTrue(widget.contains("\"subscription-usage-widget.json\""))
        XCTAssertTrue(widget.contains("static let kind = \"\(AppGroupUsageWidgetPublisher.widgetKind)\""))
        XCTAssertTrue(try Self.text("Extensions/Widget/GOAT2NativeWidgetBundle.swift").contains("GoatSubscriptionUsageWidget()"))

        publisher.clear()
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
    }

    // MARK: - PL-03 device name

    func testAnIPadPairsAsAnIPad() throws {
        XCTAssertEqual(LiveGoatCoreClientPairing.genericDeviceName(isPad: true), "iPad")
        XCTAssertEqual(LiveGoatCoreClientPairing.genericDeviceName(isPad: false), "iPhone")
        XCTAssertEqual(LiveGoatCoreClientPairing.sanitizedDeviceName("\u{0001}", isPad: true), "GOAT iPad")
        XCTAssertEqual(LiveGoatCoreClientPairing.sanitizedDeviceName("\u{0001}", isPad: false), "GOAT iPhone")
        XCTAssertEqual(LiveGoatCoreClientPairing.sanitizedDeviceName("Desk iPad", isPad: true), "Desk iPad")
    }
}
