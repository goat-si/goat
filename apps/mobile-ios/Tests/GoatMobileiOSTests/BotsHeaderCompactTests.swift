import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The Bots tab header: one row with a short machine pill, search, Connect Apps and New bot.
@MainActor
final class BotsHeaderCompactTests: XCTestCase {
    private func machine(_ id: String, _ name: String, _ status: MachineConnectionStatus = .online) -> MachineSummary {
        MachineSummary(id: id, name: name, transportLabel: "", status: status, activeThreadCount: 0)
    }

    private var fleet: [MachineSummary] { (1...21).map { machine("m\($0)", "Machine \($0)", $0 == 21 ? .offline : .online) } }

    private func pill(_ machines: [MachineSummary], picked: String? = nil, needsYou: Int = 0) -> WorkspaceMachinePill {
        WorkspaceMachinePill(
            machine: nil, machines: machines, selectedMachineName: picked, needsYouCount: needsYou, isActive: picked != nil, style: .compact
        ) {}
    }

    func testAllMachinesShowTheCountAlone() {
        let pill = pill(fleet)
        XCTAssertEqual(pill.displayLabel, "20/21")
        XCTAssertEqual(pill.accessibilityLabel(locale: Locale(identifier: "ko")), "전체 기기, 21대 중 20대 연결됨")
        XCTAssertEqual(pill.accessibilityLabel(locale: Locale(identifier: "en")), "All machines, 20 of 21 connected")
        XCTAssertEqual(pill.dot, .online)
    }

    func testOnePickedMachineShowsItsShortName() {
        let machines = [machine("a", "Minji’s MacBook Pro"), machine("b", "studio.local", .offline), machine("c", "민지의 맥 스튜디오")]
        XCTAssertEqual(pill(machines, picked: "Minji’s MacBook Pro").displayLabel, "MacBook Pro")
        XCTAssertEqual(pill(machines, picked: "studio.local").displayLabel, "studio")
        XCTAssertEqual(pill(machines, picked: "민지의 맥 스튜디오").displayLabel, "맥 스튜디오")
        XCTAssertEqual(pill(machines, picked: "studio.local").dot, .muted, "the picked machine is off, whatever the others are")
        XCTAssertEqual(pill(machines, picked: "studio.local").accessibilityLabel(locale: Locale(identifier: "en")), "studio.local, not connected")
        XCTAssertEqual(pill(machines, picked: "Minji’s MacBook Pro").accessibilityLabel(locale: Locale(identifier: "ko")), "Minji’s MacBook Pro, 연결됨")
    }

    func testTwoMachinesWithTheSameShortNameKeepTheirFullNames() {
        let machines = [machine("a", "Minji’s MacBook Pro"), machine("b", "Jun’s MacBook Pro")]
        XCTAssertEqual(pill(machines, picked: "Jun’s MacBook Pro").displayLabel, "Jun’s MacBook Pro")
    }

    func testMachinesThatShareANameAreToldApart() {
        let machines = [machine("a", "Studio", .offline), machine("b", "Studio")]
        func picked(_ id: String) -> WorkspaceMachinePill {
            WorkspaceMachinePill(machine: nil, machines: machines, selectedMachineName: "Studio", selectedMachineID: id, isActive: true, style: .compact) {}
        }
        XCTAssertEqual(picked("a").dot, .muted)
        XCTAssertEqual(picked("b").dot, .online)
        XCTAssertEqual(picked("b").accessibilityLabel(locale: Locale(identifier: "en")), "Studio, connected")
    }

    func testTheDotIsReadAgainOnlyAfterAPause() {
        var clock = BotsConnectAppsClock()
        let now = Date(timeIntervalSince1970: 1_000)
        XCTAssertTrue(clock.isDue("a", now: now))
        clock.markRead("a", now: now)
        XCTAssertFalse(clock.isDue("a", now: now.addingTimeInterval(299)))
        XCTAssertTrue(clock.isDue("a", now: now.addingTimeInterval(300)))
        XCTAssertTrue(clock.isDue("b", now: now), "another computer")
    }

    #if os(macOS)
    private func labels(_ client: PreviewGoatCoreClient) async -> [String] {
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()
        let screen = Build25Screen(BotsTabView(workspace: workspace), size: CGSize(width: 393, height: 852))
        defer { screen.close() }
        return screen.labels
    }

    func testTheHeaderEndsWithTheMenuAndNewBot() async throws {
        let shown = await labels(PreviewGoatCoreClient())
        let more = try XCTUnwrap(shown.firstIndex(of: "More actions"), "\(shown)")
        XCTAssertEqual(shown[more + 1], "New bot")
        XCTAssertFalse(shown.contains("Search bots") || shown.contains("Connect apps"), "\(shown)")
    }

    private static let entrySubtitle = "Choose the apps your bots can use"
    private static let needsSignIn = ConnectAppsText.needsSignInHint.string(Locale(identifier: "en"))

    /// With one bot there is no search, so Connect apps does not share a menu.
    private func tab(_ connectors: [SettingsBotConnector], bots: Int = .max) async -> Build25Screen {
        let client = PreviewGoatCoreClient()
        client.previewConnectors = connectors
        let all = client.snapshot
        client.snapshot = WorkspaceSnapshot(
            accountInitials: all.accountInitials, activeMachine: all.activeMachine, machines: all.machines, bots: Array(all.bots.prefix(bots)),
            threads: all.threads, inboxItems: all.inboxItems, librarySections: all.librarySections
        )
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()
        return Build25Screen(BotsTabView(workspace: workspace), size: CGSize(width: 393, height: 1600))
    }

    func testConnectAppsOpensFromTheHeaderAndHasNoCardUnderTheBots() async throws {
        let screen = await tab([ConnectAppsFixtures.connector("linear")], bots: 1)
        defer { screen.close() }
        let shown = screen.settled().labels
        XCTAssertTrue(shown.contains { $0.hasPrefix("Open GOAT") }, "the bots are on screen: \(shown)")
        XCTAssertFalse(shown.contains { $0.contains(Self.entrySubtitle) }, "a card under the bots: \(shown)")
        let plug = screen.frames("Connect apps")
        XCTAssertEqual(plug.count, 1, "\(shown)")
        XCTAssertLessThan(try XCTUnwrap(plug.first).maxY, 53, "inside the header")
        XCTAssertTrue(screen.sheetLabels.isEmpty)
        XCTAssertTrue(screen.press("Connect apps"))
        XCTAssertTrue(screen.sheetLabels.contains("Connect apps"), "\(screen.sheetLabels)")
    }

    func testAnAppThatNeedsASignInMarksTheHeaderAndAddsNoCard() async throws {
        let screen = await tab([ConnectAppsFixtures.connector("linear", accounts: [ConnectAppsFixtures.account(needsSignIn: true)])])
        defer { screen.close() }
        var shown = screen.settled().labels
        // The tab reads its apps in a task of its own, so this lets go of the main actor until they are in.
        for _ in 0..<100 where !shown.contains(where: { $0.contains(Self.needsSignIn) }) {
            try await Task.sleep(for: .milliseconds(50)) // discipline-allow: test-fixed-sleep one tick of a bounded 5 s poll
            shown = screen.settled().labels
        }
        XCTAssertEqual(shown.filter { $0.contains(Self.needsSignIn) }.count, 1, "the menu alone says so: \(shown)")
    }

    func testSettingsKeepsItsConnectAppsRow() async {
        let model = SettingsBotConnectorsModel(
            load: { ConnectAppsFixtures.snapshot([ConnectAppsFixtures.connector("linear")]) }, canOpen: { _ in true }, onOpen: { _ in }
        )
        await model.refresh()
        let screen = Build25Screen(SettingsBotConnectorsPage(model: model), size: CGSize(width: 393, height: 852))
        defer { screen.close() }
        let shown = screen.settled().labels
        XCTAssertTrue(shown.contains { $0.contains(Self.entrySubtitle) }, "\(shown)")
    }
    #endif
}
