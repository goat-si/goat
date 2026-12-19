import XCTest
@testable import GoatMobileiOSCore

final class ThreadsTerminalsModelTests: XCTestCase {
    func testClassifyCoversEveryNativeStatusAndNeverNeedsYou() {
        XCTAssertEqual(ThreadsTerminalsModel.classify(session(id: "start", status: .starting)), .running)
        XCTAssertEqual(ThreadsTerminalsModel.classify(session(id: "run", status: .running)), .running)
        XCTAssertEqual(ThreadsTerminalsModel.classify(session(id: "re", status: .reconnecting)), .running)
        XCTAssertEqual(ThreadsTerminalsModel.classify(session(id: "exit", status: .exited)), .exited)
        XCTAssertEqual(ThreadsTerminalsModel.classify(session(id: "err", status: .error)), .exited)
        XCTAssertEqual(ThreadsTerminalsModel.classify(session(id: "closed", status: .closed)), .running, "RN exits only exited, error or a program error (threadsTerminalsModel.ts:24-28)")

        let statuses: [TerminalStatus] = [.starting, .running, .reconnecting, .exited, .closed, .error]
        for status in statuses {
            XCTAssertNotEqual(
                ThreadsTerminalsModel.classify(session(id: status.rawValue, status: status)),
                .needsYou,
                "native sessions have no needsYou or blocked programState"
            )
        }
    }

    func testCountsAndFilterPreserveOrder() {
        let sessions = [
            session(id: "start", status: .starting),
            session(id: "run", status: .running),
            session(id: "re", status: .reconnecting),
            session(id: "exit", status: .exited),
            session(id: "err", status: .error),
            session(id: "closed", status: .closed),
        ]
        let counts = ThreadsTerminalsModel.counts(sessions)
        XCTAssertEqual(counts.all, 6)
        XCTAssertEqual(counts.needsYou, 0)
        XCTAssertEqual(counts.running, 4)
        XCTAssertEqual(counts.exited, 2)

        XCTAssertEqual(ThreadsTerminalsModel.filter(sessions, by: .all).map(\.sessionID), ["start", "run", "re", "exit", "err", "closed"])
        XCTAssertEqual(ThreadsTerminalsModel.filter(sessions, by: .needsYou).map(\.sessionID), [])
        XCTAssertEqual(ThreadsTerminalsModel.filter(sessions, by: .running).map(\.sessionID), ["start", "run", "re", "closed"])
        XCTAssertEqual(ThreadsTerminalsModel.filter(sessions, by: .exited).map(\.sessionID), ["exit", "err"])
    }

    func testBadgeLabelsReadyUnlessExitedOrError() {
        XCTAssertEqual(badge(session(id: "start", status: .starting)).kind, .running)
        XCTAssertEqual(badge(session(id: "start", status: .starting)).label, "Ready")
        XCTAssertEqual(badge(session(id: "run", status: .running)).label, "Ready")
        XCTAssertEqual(badge(session(id: "re", status: .reconnecting)).label, "Ready")
        XCTAssertEqual(badge(session(id: "exit", status: .exited)).kind, .exited)
        XCTAssertEqual(badge(session(id: "exit", status: .exited)).label, "Exited")
        XCTAssertEqual(badge(session(id: "closed", status: .closed)).label, "Ready")
        XCTAssertEqual(badge(session(id: "err", status: .error)).kind, .exited)
        XCTAssertEqual(badge(session(id: "err", status: .error)).label, "Error")
    }

    func testChipCountIsRunningPlusStartingOnly() {
        let sessions = [
            session(id: "start", status: .starting),
            session(id: "run", status: .running),
            session(id: "re", status: .reconnecting),
            session(id: "exit", status: .exited),
            session(id: "err", status: .error),
            session(id: "closed", status: .closed),
        ]
        XCTAssertEqual(ThreadsTerminalsModel.chipCount(sessions), 2)
        XCTAssertEqual(ThreadsTerminalsModel.chipCount([]), 0)
    }

    func testConnectedSummaryCopy() {
        XCTAssertEqual(ThreadsTerminalsModel.connectedSummary(machineNames: []), "No machines connected")
        XCTAssertEqual(ThreadsTerminalsModel.connectedSummary(machineNames: ["Studio"]), "Studio connected")
        XCTAssertEqual(
            ThreadsTerminalsModel.connectedSummary(machineNames: ["Studio", "Mini"]),
            "2 machines connected"
        )
        XCTAssertEqual(
            ThreadsTerminalsModel.connectedSummary(machineNames: ["Studio", "Mini", "Pen"]),
            "3 machines connected"
        )
    }

    func testGroupingFollowsMachineOrderAndDropsUnmatched() {
        let machines = [machine(id: "b", name: "Mini"), machine(id: "a", name: "Studio"), machine(id: "c", name: "Empty")]
        let sessions = [
            session(id: "a2", environmentID: "a", status: .running),
            session(id: "b1", environmentID: "b", status: .exited),
            session(id: "a1", environmentID: "a", status: .starting),
            session(id: "orphan", environmentID: "missing", status: .running),
        ]
        let groups = ThreadsTerminalsModel.grouped(sessions, machines: machines)
        XCTAssertEqual(groups.map(\.machine.id), ["b", "a"])
        XCTAssertEqual(groups.map(\.machine.name), ["Mini", "Studio"])
        XCTAssertEqual(groups.map { $0.sessions.map(\.sessionID) }, [["b1"], ["a2", "a1"]])
    }

    func testHeadlineUsesThreadTitleNotMetadataAndDetailIsBasename() {
        let titled = session(id: "t", threadID: "thr-1", cwd: "/Users/dev/goat/", status: .running, metadataTitle: "DO NOT USE")
        XCTAssertEqual(
            ThreadsTerminalsModel.headline(for: titled, threadTitles: ["thr-1": "Ship the roster"]),
            "Ship the roster"
        )
        XCTAssertEqual(ThreadsTerminalsModel.headline(for: titled, threadTitles: [:]), "Thread")
        XCTAssertEqual(ThreadsTerminalsModel.detail(for: titled), "goat")
        XCTAssertEqual(
            ThreadsTerminalsModel.rowAccessibilityLabel(headline: "Ship the roster", folder: "goat"),
            "Ship the roster, terminal in goat"
        )
    }

    func testFolderNameMatchesRNBasename() {
        let backslash = "\\"
        XCTAssertEqual(ThreadsTerminalsModel.folderName(cwd: "/Users/dev/goat"), "goat")
        XCTAssertEqual(ThreadsTerminalsModel.folderName(cwd: "/Users/dev/goat/"), "goat")
        XCTAssertEqual(ThreadsTerminalsModel.folderName(cwd: "/"), "/")
        XCTAssertEqual(ThreadsTerminalsModel.folderName(cwd: ""), "")
        XCTAssertEqual(ThreadsTerminalsModel.folderName(cwd: "goat"), "goat")
        XCTAssertEqual(ThreadsTerminalsModel.folderName(cwd: "foo" + backslash + "bar"), "foo" + backslash + "bar")
        XCTAssertEqual(ThreadsTerminalsModel.folderName(cwd: "/tmp/foo" + backslash + "bar/"), "foo" + backslash + "bar")
        let windows = "C:" + backslash + "Users" + backslash + "dev" + backslash + "goat" + backslash
        XCTAssertEqual(ThreadsTerminalsModel.folderName(cwd: windows), "goat")
        XCTAssertEqual(ThreadsTerminalsModel.folderName(cwd: "C:/Users/dev/goat"), "goat")
        let unc = backslash + backslash + "server" + backslash + "share" + backslash + "folder"
        XCTAssertEqual(ThreadsTerminalsModel.folderName(cwd: unc), "folder")
        XCTAssertEqual(ThreadsTerminalsModel.folderName(cwd: "~"), "~")
    }

    func testVisibleCopyMatchesRN() {
        XCTAssertEqual(ThreadsTerminalsModel.screenTitle, "Terminals")
        XCTAssertEqual(ThreadsTerminalsModel.newTerminalTitle, "New terminal")
        XCTAssertEqual(ThreadsTerminalsModel.emptyTitle, "No terminals")
        XCTAssertEqual(
            ThreadsTerminalsModel.emptyDetail,
            "Terminals run on your machines. Pick a machine and a folder to open one."
        )
        XCTAssertEqual(ThreadsTerminalsModel.openNewTerminalTitle, "Open new terminal")
        XCTAssertEqual(ThreadsTerminalsModel.filterEmptyMessage, "No terminals match this filter.")
        XCTAssertEqual(ThreadsTerminalsModel.showAllTerminalsTitle, "Show all terminals")
        XCTAssertEqual(ThreadsTerminalsModel.fallbackThreadTitle, "Thread")
        XCTAssertEqual(ThreadsTerminalsModel.readyBadge, "Ready")
        XCTAssertEqual(ThreadsTerminalsModel.exitedBadge, "Exited")
        XCTAssertEqual(ThreadsTerminalsModel.errorBadge, "Error")
    }

    func testFilterChipLabelsMatchRN() {
        XCTAssertEqual(ThreadsTerminalsModel.filterLabel(.all), "All")
        XCTAssertEqual(ThreadsTerminalsModel.filterLabel(.needsYou), "Needs you")
        XCTAssertEqual(ThreadsTerminalsModel.filterLabel(.running), "Running")
        XCTAssertEqual(ThreadsTerminalsModel.filterLabel(.exited), "Exited")
        XCTAssertEqual(ThreadsTerminalStatusFilter.allCases.map(\.rawValue), ["all", "needsYou", "running", "exited"])
    }

    private func badge(_ session: TerminalSessionItem) -> (kind: ThreadsTerminalRowKind, label: String) {
        ThreadsTerminalsModel.badge(for: session)
    }

    private func session(
        id: String,
        environmentID: String = "mac",
        threadID: String = "thr",
        cwd: String = "/Users/dev/goat",
        status: TerminalStatus,
        metadataTitle: String = "zsh"
    ) -> TerminalSessionItem {
        TerminalSessionItem(
            sessionID: id,
            environmentID: environmentID,
            threadID: threadID,
            cwd: cwd,
            status: status,
            metadata: TerminalMetadata(title: metadataTitle, scrollbackLines: 0)
        )
    }

    private func machine(id: String, name: String) -> MachineSummary {
        MachineSummary(
            id: id,
            name: name,
            transportLabel: "Direct LAN",
            status: .online,
            activeThreadCount: 0
        )
    }
}
