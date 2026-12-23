import XCTest
@testable import GoatMobileiOSCore

/// Build 28 (audit P1-4): auto-merge and a merge queue cannot name a commit, so the pull request is read again before they start.
@MainActor
final class Build28MergeGuardTests: XCTestCase {
    private let target = GoatPullRequestTarget(environmentId: "env-1", projectId: "proj-goat", repository: "goat-si/goat", number: 77, host: "github.com")

    /// What the computer says about the pull request, and what it was asked.
    private final class Forge: @unchecked Sendable {
        private let lock = NSLock()
        private var _head: String?, _queue: Bool, _refused: Set<String> = [], _calls: [(method: String, params: [String: Any])] = []
        init(head: String?, queue: Bool) { _head = head; _queue = queue }
        var calls: [(method: String, params: [String: Any])] { lock.withLock { _calls } }
        var actions: [[String: Any]] { calls.filter { $0.method == "pull_request_run_action" }.compactMap { $0.params["input"] as? [String: Any] } }
        func push(_ head: String?) { lock.withLock { _head = head } }
        func turnOffTheQueue() { lock.withLock { _queue = false } }
        func refuse(_ methods: Set<String>) { lock.withLock { _refused = methods; _calls = [] } }

        func answer(_ method: String, _ raw: String) -> (Bool, String?, String?) {
            lock.withLock {
                _calls.append((method, LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]))
                if _refused.contains(method) { return (false, nil, "The forge did not answer.") }
                guard method == "pull_request_get" else { return (true, "{}", nil) }
                var detail: [String: Any] = [
                    "summary": [
                        "repository": "goat-si/goat", "number": 77, "host": "github.com", "title": "Build 28", "url": "https://github.com/goat-si/goat/pull/77",
                        "state": "open", "headBranch": "b28", "baseBranch": "goat2", "author": ["login": "jun"],
                    ] as [String: Any],
                    "body": "Body", "checks": [], "reviewers": [],
                ]
                detail["headSha"] = _head
                if _queue { detail["mergeQueue"] = ["enabled": true, "autoMergeAllowed": false, "entryState": NSNull()] as [String: Any] }
                return (true, LiveGoatCoreClientProjections.encodeJSON(["pullRequestDetail": detail]), nil)
            }
        }
    }

    private func screen(head: String? = "aaaaaaa1", queue: Bool) async throws -> (PullRequestDetailViewModel, Forge) {
        let (client, bridge, socket) = try await Build22GitWorktreesFilesTests.makeClient()
        bridge.emitInboundFrame(environmentID: "env-1", socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "projects", "projects": [[
                "id": "proj-goat", "title": "goat", "workspaceRoot": "/work/goat", "isGitRepository": true, "repositoryIdentity": "github.com/goat-si/goat",
            ] as [String: Any]],
        ]))
        await client.waitForDrainIdle()
        let forge = Forge(head: head, queue: queue)
        bridge.rpcResponder = { forge.answer($0, $1) }
        let model = PullRequestDetailViewModel(target: target, coordinator: PullRequestCoordinatorStore(client: client))
        await model.loadAll()
        XCTAssertNotNil(model.detail)
        return (model, forge)
    }

    /// The two ways a merge starts without a commit.
    private let cases: [(action: PullRequestMutationAction, queue: Bool)] = [(.enableAutoMerge(method: .squash), false), (.merge(method: .squash), true)]

    func testNewCommitsStopTheMergeAndShow() async throws {
        for (action, queue) in cases {
            let (model, forge) = try await screen(queue: queue)
            model.requestConfirmation(for: action)
            forge.push("bbbbbbb2")
            await model.confirmPendingAction()
            XCTAssertTrue(forge.actions.isEmpty, "\(action): nobody has seen the new commit")
            XCTAssertTrue(model.feedbackIsError)
            XCTAssertEqual(model.feedbackMessage, ForgeText.headChanged.string())
            XCTAssertEqual(model.detail?.entry.headSha, "bbbbbbb2", "the new commit shows")
            XCTAssertFalse(model.isPerformingAction)
            // The person has seen it now.
            model.requestConfirmation(for: action)
            await model.confirmPendingAction()
            XCTAssertEqual(forge.actions.count, 1)
            XCTAssertNil(forge.actions.first?["headSha"])
        }
    }

    /// The page read the new commit by itself while the question was open.
    func testTheQuestionIsAboutTheCommitItWasAskedFor() async throws {
        for (action, queue) in cases {
            let (model, forge) = try await screen(queue: queue)
            model.requestConfirmation(for: action)
            forge.push("bbbbbbb2")
            await model.loadAll()
            XCTAssertEqual(model.detail?.entry.headSha, "bbbbbbb2")
            await model.confirmPendingAction()
            XCTAssertTrue(forge.actions.isEmpty, "\(action)")
            XCTAssertEqual(model.feedbackMessage, ForgeText.headChanged.string())
        }
    }

    func testTheSameCommitGoesOnAfterAFreshRead() async throws {
        for (action, queue) in cases {
            let (model, forge) = try await screen(queue: queue)
            forge.refuse([])
            await model.runAction(action)
            XCTAssertEqual(forge.actions.count, 1, "\(action)")
            XCTAssertFalse(model.feedbackIsError)
            let sent = try XCTUnwrap(forge.calls.firstIndex { $0.method == "pull_request_run_action" })
            let reads = forge.calls[..<sent].filter { $0.method == "pull_request_get" }
            XCTAssertEqual(reads.map { $0.params["refresh"] as? Bool }, [true], "the computer may answer from what it kept")
        }
    }

    func testAnUnansweredReadSendsNothing() async throws {
        for (action, queue) in cases {
            let (model, forge) = try await screen(queue: queue)
            forge.refuse(["pull_request_get"])
            await model.runAction(action)
            XCTAssertTrue(forge.actions.isEmpty, "\(action)")
            XCTAssertTrue(model.feedbackIsError)
            XCTAssertNotNil(model.feedbackMessage)
        }
    }

    func testAForgeThatNamesNoCommitIsNotStopped() async throws {
        let (model, forge) = try await screen(head: nil, queue: false)
        await model.runAction(.enableAutoMerge(method: .squash))
        XCTAssertEqual(forge.actions.count, 1)
    }

    /// Without the queue the same button merges at once, so the commit goes along again.
    func testAQueueThatWasTurnedOffMeanwhileTiesTheMergeToTheCommit() async throws {
        let (model, forge) = try await screen(queue: true)
        model.requestConfirmation(for: .merge(method: .squash))
        forge.turnOffTheQueue()
        await model.confirmPendingAction()
        XCTAssertEqual(forge.actions.first?["headSha"] as? String, "aaaaaaa1")
    }

    /// Both at once: the merge would name the new commit, which the question was not about.
    func testAQueueThatWasTurnedOffDoesNotTieTheMergeToANewCommit() async throws {
        let (model, forge) = try await screen(queue: true)
        model.requestConfirmation(for: .merge(method: .squash))
        forge.turnOffTheQueue()
        forge.push("bbbbbbb2")
        await model.loadAll()
        await model.confirmPendingAction()
        XCTAssertTrue(forge.actions.isEmpty)
        XCTAssertEqual(model.feedbackMessage, ForgeText.headChanged.string())
        XCTAssertFalse(model.isPerformingAction)
        model.requestConfirmation(for: .merge(method: .squash))
        await model.confirmPendingAction()
        XCTAssertEqual(forge.actions.compactMap { $0["headSha"] as? String }, ["bbbbbbb2"])
    }

    /// A computer behind another one answers only a call that names a thread there.
    func testAPullRequestOnAPeerIsReadThroughItsThread() async throws {
        let (client, bridge, socket) = try await Build22GitWorktreesFilesTests.makeClient()
        let machine = ["nodeId": "peernode28b28ident", "name": "Peer Mac"]
        let frames: [[String: Any]] = [
            ["type": "fleet", "machines": [[
                "penNodeId": "peernode28b28ident",
                "status": ["machine": machine, "state": "online", "enabled": true, "hidden": false, "link": ["direct": false]] as [String: Any],
            ] as [String: Any]]],
            ["type": "projects", "machine": machine, "projects": [
                ["id": "proj-far", "title": "far", "workspaceRoot": "/work/far", "isGitRepository": true] as [String: Any],
            ]],
            ["type": "card_changed", "card": [
                "id": "thr-far", "title": "Far", "projectId": "proj-far", "appliedSeq": 1, "updatedAt": "2026-12-24T00:00:00Z",
                "machine": machine, "workspace": ["root": "/work/far", "branch": "f"],
            ] as [String: Any]],
        ]
        for frame in frames {
            bridge.emitInboundFrame(environmentID: "env-1", socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame))
        }
        await client.waitForDrainIdle()
        let forge = Forge(head: "aaaaaaa1", queue: false)
        bridge.rpcResponder = { method, raw in
            let call = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            if call["machine"] != nil, call["threadId"] == nil { return (false, nil, "remote panel request requires threadId") }
            return forge.answer(method, raw)
        }
        let model = PullRequestDetailViewModel(
            target: GoatPullRequestTarget(
                environmentId: "peernode28b28ident", projectId: "proj-far", repository: "goat-si/goat", number: 77, host: "github.com",
                threadId: HostScopedThreadID.format(environmentID: "peernode28b28ident", threadID: "thr-far")
            ),
            coordinator: PullRequestCoordinatorStore(client: client)
        )
        await model.loadAll()
        await model.runAction(.enableAutoMerge(method: .squash))
        XCTAssertEqual(forge.actions.count, 1, model.feedbackMessage ?? "")
        forge.push("bbbbbbb2")
        await model.runAction(.enableAutoMerge(method: .squash))
        XCTAssertEqual(forge.actions.count, 1)
        XCTAssertEqual(model.feedbackMessage, ForgeText.headChanged.string())
    }

    func testOtherActionsAreNotReadTwice() async throws {
        let (model, forge) = try await screen(queue: false)
        forge.refuse([])
        await model.runAction(.disableAutoMerge)
        XCTAssertEqual(forge.calls.first?.method, "pull_request_run_action")
    }
}
