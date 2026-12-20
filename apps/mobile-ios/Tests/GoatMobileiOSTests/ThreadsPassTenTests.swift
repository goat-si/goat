import XCTest
@testable import GoatMobileiOSCore

/// iOS parity pass 10 rows on the Threads tab.
@MainActor
final class ThreadsPassTenTests: XCTestCase {
    private let uuid = "0b9a3f1e-7c2d-4e8a-9f10-2b3c4d5e6f70"

    /// P10T2-01: a persisted or machine-switched project key (`<machine>:<project id>`) with no listed thread never
    /// prints. Pass 12 (P12O2-07) makes it read as all projects, as RN's `findHomeProjectScope` does.
    func testAStaleProjectKeyNeverPrintsAnID() {
        let vm = ThreadListFixtures.viewModel()
        vm.selectProject("mac-studio:\(uuid)")
        let label = vm.selectedProjectLabel(in: [])
        XCTAssertNil(label)
        XCTAssertFalse(label?.contains(uuid) ?? false)
        vm.selectProject("mac-studio:pen-node")
        XCTAssertNil(vm.selectedProjectLabel(in: []))
        vm.selectProject("pen-node")
        XCTAssertNil(vm.selectedProjectLabel(in: []), "an older name key no listed thread carries reads as all projects")
    }

    /// RN `threadMachineLabel` (`threadMachine.ts:32-37`, `HomeScreen.tsx:701-706`): a remote thread shows its remote
    /// machine; otherwise the machine shows only when more than one machine is connected.
    func testTheMachineLabelShowsOnlyWithSeveralMachinesOrARemoteOne() {
        let thread = ThreadSummary(id: "t", title: "T", projectName: "goat", machineName: "mac-studio", previewText: "",
                                   runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-studio")
        XCTAssertEqual(ThreadRowOrigin.meta(for: thread, remoteMachineName: nil, showsMachine: false).environment, "")
        XCTAssertEqual(ThreadRowOrigin.meta(for: thread, remoteMachineName: nil, showsMachine: true).environment,
                       "mac-studio")
        XCTAssertEqual(ThreadRowOrigin.meta(for: thread, remoteMachineName: "macbookpro2", showsMachine: false).environment,
                       "macbookpro2", "the remote machine replaces the paired label")
    }

    /// P10T2-02: RN's row is one accessible element; "VoiceOver cannot focus buttons inside the accessible row", so the
    /// pull request badge is the row's `openPullRequests` action named with the badge's action label
    /// (`thread-list-v2-items.tsx:588-595,1286-1297`). The row is not a Button around the badge's Button.
    func testThePullRequestBadgeIsARowActionForVoiceOver() throws {
        let link = ThreadLinkedPullRequestRecord(environmentId: "mac-studio", projectId: "p", repository: "goat-si/goat",
                                                 number: 12, url: "https://github.com/goat-si/goat/pull/12", state: .open)
        let badge = try XCTUnwrap(ThreadPullRequestBadge.resolve([link]))
        XCTAssertEqual(ThreadRowAccessibility.actionNames(pullRequest: badge), ["Open #12 pull request open"])
        XCTAssertEqual(ThreadRowAccessibility.actionNames(pullRequest: nil), [])

        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/Features/Threads/List/ThreadRowView.swift")
        let source = try String(contentsOf: root, encoding: .utf8)
        XCTAssertFalse(source.contains("Button(action: onOpen)"), "the row opens on tap, so the badge's Button is not nested")
        XCTAssertTrue(source.contains("accessibilityAction(named:"))
    }
}
