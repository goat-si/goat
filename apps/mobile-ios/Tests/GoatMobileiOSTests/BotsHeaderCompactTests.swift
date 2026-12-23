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

    func testTheOtherTabsKeepTheirPill() {
        XCTAssertEqual(WorkspaceMachinePill(machine: nil, machines: fleet) {}.displayLabel, "All machines · 20/21")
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

    func testTheHeaderHoldsSearchConnectAppsAndNewBotInThatOrder() async throws {
        let shown = await labels(PreviewGoatCoreClient())
        let search = try XCTUnwrap(shown.firstIndex(of: "Search bots"), "\(shown)")
        let plug = try XCTUnwrap(shown.firstIndex(of: "Connect apps"), "\(shown)")
        let plus = try XCTUnwrap(shown.firstIndex(of: "New bot"), "\(shown)")
        XCTAssertLessThan(search, plug)
        XCTAssertLessThan(plug, plus)
        XCTAssertEqual(shown.filter { $0 == "Search bots" }.count, 1, "the field stays away until the button is tapped")
        XCTAssertGreaterThan(shown.filter { $0.hasPrefix("Connect apps") }.count, 1, "a second way in under the bots: \(shown)")
    }
    #endif
}
