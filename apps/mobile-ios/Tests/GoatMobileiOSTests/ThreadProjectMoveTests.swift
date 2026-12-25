import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Moving a thread to a project (#7315): when it is offered, and what the host gets.
@MainActor
final class ThreadProjectMoveTests: XCTestCase {
    private typealias Host = LaunchedHost
    private static let english = Locale(identifier: "en"), korean = Locale(identifier: "ko")

    private func shown(_ host: Host, _ id: String) throws -> ThreadSummary {
        try XCTUnwrap(host.client.frames.liveThreads().first { HostScopedThreadID.rawThreadID(from: $0.id) == id })
    }

    private func sent(_ host: Host) -> [NSDictionary] {
        host.fake.recordedRPCs.filter { $0.method == "set_thread_project" }
            .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) as NSDictionary? }
    }

    func testOnlyAHostThatAnnouncedItIsAsked() async throws {
        let older = try await Host.connect(capabilities: Host.newHost)
        await older.emit(["type": "card_changed", "card": Host.card("one")])
        XCTAssertFalse(older.client.offersProjectMove(threadID: Host.scoped("one")))
        await older.sayHello(Host.newHost + [ThreadProjectMove.capability])
        XCTAssertTrue(older.client.offersProjectMove(threadID: Host.scoped("one")))
    }

    func testAThreadMovesOnItsOwnComputerAndOnALinkedOne() async throws {
        let host = try await Host.connect(capabilities: [ThreadProjectMove.capability])
        host.fake.rpcResponder = { _, _ in (true, "{}", nil) }
        await host.emit(["type": "cards_changed", "cards": [Host.card("here"), Host.card("there", node: "node-mini")]])
        let there = try shown(host, "there")
        XCTAssertTrue(host.client.offersProjectMove(threadID: there.id))

        try await host.client.setThreadProject(threadID: Host.scoped("here"), projectID: "p1")
        try await host.client.setThreadProject(threadID: there.id, projectID: nil)
        XCTAssertEqual(sent(host), [
            ["threadId": "here", "projectId": "p1"],
            ["threadId": "there", "projectId": NSNull(), "machine": ["nodeId": "node-mini", "name": "node-mini"]],
        ])
    }

    func testARefusalKeepsTheWordsOfTheHost() async throws {
        let host = try await Host.connect(capabilities: [ThreadProjectMove.capability])
        host.fake.rpcResponder = { _, _ in (false, nil, "Stop the thread before moving it to another project.") }
        do {
            try await host.client.setThreadProject(threadID: Host.scoped("one"), projectID: "p1")
            XCTFail("the host refused")
        } catch {
            XCTAssertTrue(GoatCoreError.userFacingMessage(for: error, fallback: "").contains("Stop the thread before moving it"))
        }
    }

    func testTheImportFramesStayOnTheComputer() {
        for method in ["list_codex_threads", "import_codex_threads"] {
            XCTAssertFalse(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod(method, paramsJSON: "{}"), method)
        }
        XCTAssertTrue(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod("set_thread_project", paramsJSON: #"{"threadId":"t","projectId":null}"#))
        XCTAssertFalse(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod("set_thread_project", paramsJSON: "{}"), "a move names its thread")
    }

    func testRunningThreadsAndWorktreesSayWhyTheyStay() async throws {
        let host = try await Host.connect(capabilities: [ThreadProjectMove.capability])
        var worktree = Host.card("tree"), preparing = Host.card("preparing"), folder = Host.card("folder")
        worktree["workspace"] = ["mode": "worktree", "root": "/repo", "worktreePath": "/repo/.w/a"]
        preparing["workspace"] = ["mode": "worktree", "root": "/repo"]
        folder["workspace"] = ["mode": "local", "root": "/repo"]
        await host.emit(["type": "cards_changed", "cards": [worktree, preparing, folder, Host.card("busy", running: true)]])
        func reason(_ id: String, _ locale: Locale) throws -> String? { ThreadProjectMove.blockedReason(try shown(host, id), locale) }
        XCTAssertEqual(try reason("tree", Self.english), "This thread works in a worktree of its project. Switch it to the project folder first.")
        XCTAssertNotNil(try reason("preparing", Self.english))
        XCTAssertEqual(try reason("busy", Self.korean), "이동하려면 먼저 스레드를 중지해 주세요.")
        XCTAssertNil(try reason("folder", Self.english))

        var waits = Host.card("waits"), queued = Host.card("queued"), background = Host.card("background")
        (waits["status"], waits["activeRunId"], queued["status"]) = ("waiting", "run-1", "queued")
        background["activeBackgroundTasks"] = [["kind": "subagent", "mode": "completion"]]
        await host.emit(["type": "cards_changed", "cards": [waits, queued, background]])
        XCTAssertNotNil(try reason("waits", Self.english), "a run that waits for another thread")
        XCTAssertNotNil(try reason("queued", Self.english))
        XCTAssertNil(try reason("background", Self.english), "the card does not say whether it holds the thread, so the computer decides")
    }

    func testTheMenuOffersItOnlyWhereTheThreadCanMove() {
        func menu(canMove: Bool, locale: Locale) -> [ThreadRowMenuEntry] {
            let thread = ThreadSummary(
                id: "studio::a", title: "a", projectName: "", machineName: "studio", previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "studio"
            )
            var context = ThreadRowActionContext(
                row: ThreadListRowModel(thread: thread, lifecycle: ThreadListLifecycle(), variant: .card, snoozed: false, pinned: false, canMoveUp: false, canMoveDown: false), capabilities: .baseline, calls: []
            )
            context.canMoveToProject = canMove
            context.locale = locale
            return ThreadRowActionResolver.menu(context)
        }
        XCTAssertEqual(menu(canMove: true, locale: Self.korean).first { $0.action == .moveToProject }?.title, "프로젝트로 이동…")
        XCTAssertFalse(menu(canMove: false, locale: Self.english).contains { $0.action == .moveToProject })
    }

    func testBotsSubagentsSideChatsAndArchivedThreadsStay() {
        func movable(bot: Bool? = nil, parent: String? = nil, side: String? = nil, archived: Bool = false) -> Bool {
            ThreadProjectMove.isMovable(ThreadSummary(
                id: "studio::a", title: "a", projectName: "", machineName: "studio", previewText: "", runState: .idle, unreadCount: 0, isPinned: false, isArchived: archived,
                machineID: "studio", botSession: bot, sideChatOfThreadID: side, parentThreadID: parent
            ))
        }
        XCTAssertTrue(movable())
        XCTAssertFalse(movable(bot: true) || movable(parent: "b") || movable(side: "b") || movable(archived: true))
    }

    func testTheListHoldsLiveProjectsByNameAndSearchesFolders() {
        func project(_ id: String, _ title: String, _ root: String, archived: Bool = false) -> NewTaskProjectOption {
            NewTaskProjectOption(id: id, environmentId: "studio", title: title, workspaceRoot: root, isArchived: archived)
        }
        let projects = [project("1", "web", "/code/site"), project("2", "App", "/code/app"), project("3", "Old", "/old", archived: true)]
        XCTAssertEqual(ThreadProjectMove.targets(in: projects, query: "").map(\.id), ["2", "1"])
        XCTAssertEqual(ThreadProjectMove.targets(in: projects, query: " SITE ").map(\.id), ["1"])
        XCTAssertTrue(ThreadProjectMove.targets(in: projects, query: "old").isEmpty)
    }
}
