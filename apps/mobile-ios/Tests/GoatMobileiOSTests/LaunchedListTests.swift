import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Coordinator lines and job rows in the thread list, and the first screen.
@MainActor
final class LaunchedListTests: XCTestCase {
    private typealias F = ThreadListFixtures
    private let en = Locale(identifier: "en"), ko = Locale(identifier: "ko")

    private func coordinator(_ id: String, _ counts: LaunchedGroupCounts, runState: ThreadRunState = .idle) -> ThreadSummary {
        var children = ThreadChildCounts()
        children.group = counts
        return F.thread(id, runState: runState).copying(childCounts: children)
    }

    private func job(_ id: String, _ status: FfiJobStatus, needsYou: UInt64 = 0, updatedAt: String = "", on machine: String = "mac-studio") -> ExternalJobItem {
        ExternalJobItem(environmentID: machine, job: FfiExternalJob(
            jobId: id, title: "Job \(id)", clientLabel: "Client A", clientKind: "other", repo: nil, branch: nil, updatedAt: updatedAt,
            status: status, counts: FfiGroupCounts(total: 4, running: 1, needsYou: needsYou, unread: 0), failed: 0, unavailable: 0
        ))
    }

    func testTheLineSaysHowManyThreadsRunAndAreUnread() {
        let counts = LaunchedGroupCounts(total: 1_475, running: 13, unread: 42)
        XCTAssertEqual(LaunchedText.summary(counts, en), "1,475 threads · 13 running · 42 unread")
        XCTAssertEqual(LaunchedText.summary(counts, ko), "스레드 1,475개 · 13개 실행 중 · 42개 읽지 않음")
        XCTAssertEqual(LaunchedText.summary(LaunchedGroupCounts(total: 1), en), "1 thread")
        XCTAssertEqual(LaunchedText.summary(LaunchedGroupCounts(total: 4, needsYou: 1), isJob: true, en), "4 threads · 1 needs you · Job")
        XCTAssertEqual(LaunchedText.summary(LaunchedGroupCounts(total: 4), isJob: true, ko), "스레드 4개 · 작업")
    }

    func testALineBreaksBetweenItsCounts() {
        XCTAssertEqual(LineThatOpens.withWholeCounts("8 threads · 1 needs you"), "8\u{00A0}threads · 1\u{00A0}needs\u{00A0}you")
    }

    func testTheLabelOfAPullRequestSaysItsStateAndTitle() {
        func label(_ state: String, isDraft: Bool = false, _ locale: Locale) -> String {
            LaunchedText.pullRequest(FfiJobPullRequest(number: 1482, url: "", state: state, title: "Spring release", isDraft: isDraft), locale)
        }
        XCTAssertEqual(label("open", en), "Pull request #1482, Open, Spring release")
        XCTAssertEqual(label("MERGED", en), "Pull request #1482, Merged, Spring release")
        XCTAssertEqual(label("open", isDraft: true, en), "Pull request #1482, Draft, Spring release")
        XCTAssertEqual(label("closed", ko), "풀 리퀘스트 #1482, 닫힘, Spring release")
    }

    func testTheThreadsOfACoordinatorAreOneLineAndNotRows() {
        let lead = coordinator("lead", LaunchedGroupCounts(total: 1_475, running: 13, unread: 42))
        let layout = ThreadListPartition.build(ThreadListPartitionInput(threads: [lead, F.thread("plain")]))
        XCTAssertEqual(layout.rows.map(\.id), ["lead", "plain"])
        let lines = layout.items.compactMap { if case .launchGroup(let group) = $0 { group } else { nil } }
        XCTAssertEqual(lines.map(\.parentID), ["lead"])
        XCTAssertEqual(lines.first?.counts, lead.childCounts.group)
        XCTAssertEqual(layout.priorityThreadIDs, ["lead"], "work the phone does not hold still brings the coordinator to Priority")
    }

    func testTheSheetOfAnOlderHostHasTheNumbersOfItsLine() async throws {
        let lead = F.thread("lead").copying(childCounts: ThreadChildCounts(running: 2, total: 10))
        let children = (0..<4).map { index in
            ThreadSummary(
                id: "c\(index)", title: "C", projectName: "goat", machineName: "Studio", previewText: "", runState: index == 0 ? .running : .idle,
                unreadCount: index == 3 ? 1 : 0, isPinned: false, machineID: "mac-studio", status: index == 0 ? .working : .ready,
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "lead", via: "thread_launch")
            )
        }
        let line = try XCTUnwrap(ThreadListPartition.build(ThreadListPartitionInput(threads: [lead] + children)).items.compactMap {
            if case .launchGroup(let group) = $0 { group.counts } else { nil }
        }.first)
        XCTAssertEqual(line, LaunchedGroupCounts(total: 10, running: 2, unread: 1))
        let viewModel = F.viewModel(), client = PreviewGoatCoreClient()
        viewModel.noteWorkspaceThreads([lead] + children)
        let model = GroupSheetModel(thread: lead, counts: line, client: nil)
        await viewModel.syncGroupSheet(model, client: client)
        XCTAssertEqual(model.counts, line)
        model.filter = .all
        XCTAssertEqual(model.threads.count, 4)
    }

    func testJobsStandAmongTheCoordinatorsInPriority() {
        let items = ThreadListPartition.build(ThreadListPartitionInput(threads: [
            F.thread("asks", runState: .needsApproval), coordinator("works", LaunchedGroupCounts(total: 2, running: 1), runState: .running),
            F.thread("news", unread: 1), F.thread("quiet"),
        ])).items
        let shown = ThreadsListDisplayItems.build(items: items, pending: [], jobs: [job("j1", .needsYou, needsYou: 1), job("j2", .running)])
        XCTAssertEqual(shown.map(\.id), [
            "priority-header", "row:asks", "job:mac-studio::j1", "row:works", "launch-group:works", "job:mac-studio::j2", "row:news",
            "threads-divider", "row:quiet",
        ])
        XCTAssertEqual(shown.first, .priorityHeader(count: 5))
    }

    func testJobsAndThreadsOfOneUrgencyAreOrderedByTime() throws {
        func at(_ time: String) throws -> Date { try XCTUnwrap(ISO8601DateFormatter().date(from: "2026-12-24T\(time):00Z")) }
        func thread(_ id: String, _ status: ThreadListStatus, _ time: String, group: LaunchedGroupCounts? = nil) throws -> ThreadSummary {
            var children = ThreadChildCounts()
            children.group = group
            return ThreadSummary(
                id: id, title: id, projectName: "goat", machineName: "Studio", previewText: "", runState: status.runState, unreadCount: 0, isPinned: false,
                machineID: "mac-studio", status: status, updatedAt: try at("23:00"), lastPromptAt: try at(time), childCounts: children
            )
        }
        let items = ThreadListPartition.build(ThreadListPartitionInput(threads: [
            try thread("asks", .approval, "08:00"), try thread("w12", .working, "12:00", group: LaunchedGroupCounts(total: 2, running: 1)),
            try thread("w10", .working, "10:00"),
        ])).items
        // The jobs of one host after those of another.
        let shown = ThreadsListDisplayItems.build(items: items, pending: [], jobs: [
            job("r11", .running, updatedAt: "2026-12-24T11:00:00Z"), job("r09", .running, updatedAt: "2026-12-24T09:00:00Z"),
            job("n07", .needsYou, updatedAt: "2026-12-24T07:00:00Z", on: "mini"), job("r13", .running, updatedAt: "2026-12-24T13:00:00Z", on: "mini"),
        ])
        XCTAssertEqual(shown.map(\.id), [
            "priority-header", "row:asks", "job:mini::n07", "job:mini::r13", "row:w12", "launch-group:w12", "job:mac-studio::r11", "row:w10",
            "job:mac-studio::r09",
        ])
    }

    func testAJobAloneStillOpensPriority() {
        XCTAssertEqual(
            ThreadsListDisplayItems.build(items: [.row(ThreadListRowModel(
                thread: F.thread("quiet"), lifecycle: ThreadListLifecycle(), variant: .card, snoozed: false, pinned: false, canMoveUp: false, canMoveDown: false
            ))], pending: [], jobs: [job("j", .running)]).map(\.id),
            ["priority-header", "job:mac-studio::j", "threads-divider", "row:quiet"]
        )
    }

    // MARK: First screen

    private func savedScreen(_ threads: [ThreadSummary]) -> NativeHotShellSnapshot {
        NativeHotShellSnapshot.build(from: F2.snapshot(threads))
    }

    private enum F2 {
        static func snapshot(_ threads: [ThreadSummary]) -> WorkspaceSnapshot {
            let machine = MachineSummary(id: "mac-studio", name: "스튜디오", transportLabel: "Pen", status: .online, activeThreadCount: threads.count)
            return WorkspaceSnapshot(accountInitials: "J", activeMachine: machine, machines: [machine], bots: [], threads: threads,
                                     inboxItems: [], librarySections: [])
        }
    }

    private func koreanThreads(_ count: Int) -> [ThreadSummary] {
        (0..<count).map { index in
            var children = ThreadChildCounts(running: 3, total: 1_475)
            children.group = LaunchedGroupCounts(total: 1_475, running: 13, unread: 42)
            return ThreadSummary(
                id: "mac-studio::thr_\(UUID().uuidString)", title: String(repeating: "긴 한국어 제목 ", count: 20),
                projectName: String(repeating: "프로젝트", count: 20),
                machineName: "스튜디오", previewText: String(repeating: "마지막 답변의 내용입니다. ", count: 30), runState: .idle, unreadCount: 0,
                isPinned: false, machineID: "mac-studio", updatedAt: Date(timeIntervalSince1970: Double(1_800_000_000 - index)), childCounts: children
            )
        }
    }

    func testTheFirstScreenShowsTwoHundredThreadsWithKoreanText() throws {
        let saved = try XCTUnwrap(savedScreen(koreanThreads(260)).compactedData())
        XCTAssertLessThanOrEqual(saved.data.count, NativeHotShellSnapshot.maxBytes)
        XCTAssertEqual(saved.snapshot.cards.count, 200)
        XCTAssertNotNil(saved.snapshot.cards.last?.preview, "nothing was cut to fit")
    }

    func testTheFirstScreenKeepsCoordinatorLinesAndFoldsTheirThreads() throws {
        let lead = coordinator("mac-studio::lead", LaunchedGroupCounts(total: 1_475, running: 13, unread: 42))
        let children = (0..<300).map { index in
            ThreadSummary(
                id: "mac-studio::c\(index)", title: "C", projectName: "goat", machineName: "Studio", previewText: "", runState: .running,
                unreadCount: 0, isPinned: false, machineID: "mac-studio", status: .working,
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "lead", via: "thread_launch")
            )
        }
        let threads = try XCTUnwrap(savedScreen(children + [lead]).toColdWorkspaceSnapshot()).threads
        XCTAssertEqual(threads.count, 200)
        let layout = ThreadListPartition.build(ThreadListPartitionInput(threads: threads))
        XCTAssertEqual(layout.rows.map(\.id), [lead.id])
        XCTAssertTrue(layout.items.contains { if case .launchGroup(let group) = $0 { group.counts.total == 1_475 } else { false } })
    }

    func testTheFirstScreenIsReadyWithinTwoHundredMilliseconds() throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("first-screen-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: file) }
        try XCTUnwrap(savedScreen(koreanThreads(200)).compactedData()).data.write(to: file)
        // The fastest of five, so other work on the machine does not decide the result.
        let fastest = try (0..<5).map { _ in
            let start = ContinuousClock.now
            let threads = try XCTUnwrap(NativeHotShellSnapshotStore(fileURL: file).readSync()?.toColdWorkspaceSnapshot()).threads
            let layout = ThreadListPartition.build(ThreadListPartitionInput(threads: threads))
            XCTAssertFalse(ThreadsListDisplayItems.build(items: layout.items, pending: []).isEmpty)
            XCTAssertEqual(threads.count, 200)
            return ContinuousClock.now - start
        }.min()
        XCTAssertLessThan(try XCTUnwrap(fastest), .milliseconds(200))
    }
}
