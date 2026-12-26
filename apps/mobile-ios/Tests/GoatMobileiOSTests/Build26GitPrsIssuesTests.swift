import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I2: Git, pull requests and issues.
@MainActor
final class Build26GitPrsIssuesTests: XCTestCase {
    /// The shared fake bridge plus the time limit each call was given.
    private final class TimeoutRecordingBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        let base = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _recorded: [(method: String, paramsJSON: String, timeoutMs: UInt64?)] = []

        var recorded: [(method: String, paramsJSON: String, timeoutMs: UInt64?)] {
            lock.withLock { _recorded }
        }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try base.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { base.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { base.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { base.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { base.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { base.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try base.openManagedSocket(environmentID: environmentID, request: request) }
        func closeManagedSocket(socketID: String, reason: String) { base.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try base.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(
            socketID: String,
            environmentID: String,
            method: String,
            paramsJSON: String,
            clientRequestID: String?,
            timeoutMs: UInt64?
        ) throws -> String {
            lock.withLock { _recorded.append((method, paramsJSON, timeoutMs)) }
            return try base.sendRpcRequest(
                socketID: socketID,
                environmentID: environmentID,
                method: method,
                paramsJSON: paramsJSON,
                clientRequestID: clientRequestID,
                timeoutMs: timeoutMs
            )
        }
        func cancelRpcRequest(requestID: String) { base.cancelRpcRequest(requestID: requestID) }
        func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
            try base.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try base.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try base.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try base.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try base.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { base.pairClose(handleID: handleID) }
        func shellSummary() -> NativeShellSummaryRecord? { base.shellSummary() }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { try base.queryShellCards(environmentID: environmentID, limit: limit) }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try base.listActivityItems(environmentID: environmentID) }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { base.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID) }
        func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
            try base.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try base.listOutbox(environmentID: environmentID, scopeID: scopeID) }
        func ackOutboxDelivered(clientRequestID: String) throws { try base.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try base.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try base.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { base.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try base.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
        func willEnterForeground() -> NativeLifecycleReport { base.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { base.didBecomeActive() }
        func trimMemory() -> NativeTrimReport { base.trimMemory() }
        func compiledRelays() -> [String] { base.compiledRelays() }
        func setInboundFrameHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ rawJSON: String) -> Void)?) { base.setInboundFrameHandler(handler) }
        func setSocketCloseDetailHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ code: UInt16, _ reason: String, _ refusalReason: String?) -> Void)?) { base.setSocketCloseDetailHandler(handler) }
    }

    // MARK: - Harness

    private static let hubEnvID = "env-b26-hub"
    private static let threadID = "thr-b26-1"

    private struct Harness {
        let client: LiveGoatCoreClient
        let bridge: TimeoutRecordingBridge
    }

    private static func json(_ object: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(object) }
    private static func object(_ raw: String) -> [String: Any] { LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:] }

    private func makeHarness(projects: [String] = ["goat"]) async throws -> Harness {
        let bridge = TimeoutRecordingBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID, nodeID: "node-b26-hub", displayName: "Build26 Hub",
                remoteNoisePubB64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = bridge.base.openedSockets.first(where: { $0.nodeID == "node-b26-hub" })?.socketID ?? "sock-\(Self.hubEnvID)"
        bridge.base.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnvID, socketID: socket, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        let frames: [[String: Any]] = [
            [
                "type": "phone_hello", "host": ["id": "node-b26-hub", "name": "Build26 Hub"],
                "scopes": ["orchestration:read", "orchestration:operate", "source-control:write"],
            ],
            [
                "type": "projects",
                "projects": projects.map { name -> [String: Any] in
                    [
                        "id": "proj-\(name)", "title": name, "workspaceRoot": "/Users/dev/\(name)",
                        "isGitRepository": true, "repositoryIdentity": "github.com/goat-si/\(name)",
                    ]
                },
            ],
            [
                "type": "card_changed",
                "card": [
                    "id": Self.threadID, "projectId": "proj-goat", "title": "Build 26", "workspaceRoot": "/Users/dev/goat",
                    "currentBranch": "feature/b26", "status": "idle", "updatedAt": "2026-12-23T00:00:00Z",
                ] as [String: Any],
            ],
        ]
        for frame in frames {
            bridge.base.emitInboundFrame(environmentID: Self.hubEnvID, socketID: socket, rawJSON: Self.json(frame))
        }
        await client.waitForDrainIdle()
        bridge.base.rpcResponder = { _, _ in (true, "{}", nil) }
        return Harness(client: client, bridge: bridge)
    }

    private var thread: GoatThreadRef { GoatThreadRef(environmentId: Self.hubEnvID, threadId: Self.threadID) }
    private var prTarget: GoatPullRequestTarget {
        GoatPullRequestTarget(
            environmentId: Self.hubEnvID, projectId: "proj-goat", repository: "goat-si/goat", number: 77, host: "github.com"
        )
    }

    private nonisolated static func detailJSON(head: String, mergeQueue: [String: Any]? = nil) -> String {
        var detail: [String: Any] = [
            "summary": [
                "repository": "goat-si/goat", "number": 77, "host": "github.com", "title": "Build 26",
                "url": "https://github.com/goat-si/goat/pull/77", "state": "open",
                "headBranch": "feature/b26", "baseBranch": "goat2", "author": ["login": "jun"],
            ] as [String: Any],
            "headSha": head, "body": "Body", "checks": [], "reviewers": [],
        ]
        if let mergeQueue { detail["mergeQueue"] = mergeQueue }
        return LiveGoatCoreClientProjections.encodeJSON(["pullRequestDetail": detail])
    }

    /// The inputs of every pull_request_run_action the phone sent.
    private func actionInputs(_ bridge: TimeoutRecordingBridge) -> [[String: Any]] {
        bridge.recorded.filter { $0.method == "pull_request_run_action" }
            .compactMap { Self.object($0.paramsJSON)["input"] as? [String: Any] }
    }

    private func loadedDetail(_ harness: Harness, head: String, mergeQueue: [String: Any]? = nil) async -> PullRequestDetailViewModel {
        let answer = Self.detailJSON(head: head, mergeQueue: mergeQueue)
        harness.bridge.base.rpcResponder = { method, _ in (true, method == "pull_request_get" ? answer : "{}", nil) }
        let model = PullRequestDetailViewModel(target: prTarget, coordinator: PullRequestCoordinatorStore(client: harness.client))
        await model.loadAll()
        return model
    }

    // MARK: - D4-NEW-09: merge is tied to the commit on screen

    func testMergeSendsTheHeadOnScreen() async throws {
        let harness = try await makeHarness()
        let model = await loadedDetail(harness, head: "aaaaaaa1")
        XCTAssertEqual(model.detail?.entry.headSha, "aaaaaaa1")
        model.requestConfirmation(for: .merge(method: .squash))
        await model.confirmPendingAction()
        let input = try XCTUnwrap(actionInputs(harness.bridge).first)
        XCTAssertEqual(input["action"] as? String, "merge")
        XCTAssertEqual(input["headSha"] as? String, "aaaaaaa1")
    }

    func testMergeKeepsTheHeadThePersonWasAskedAbout() async throws {
        let harness = try await makeHarness()
        let model = await loadedDetail(harness, head: "aaaaaaa1")
        model.requestConfirmation(for: .merge(method: .squash))
        // A commit arrives while the question is open.
        let newer = Self.detailJSON(head: "bbbbbbb2")
        harness.bridge.base.rpcResponder = { method, _ in (true, method == "pull_request_get" ? newer : "{}", nil) }
        await model.loadAll()
        XCTAssertEqual(model.detail?.entry.headSha, "bbbbbbb2")
        await model.confirmPendingAction()
        XCTAssertEqual(try XCTUnwrap(actionInputs(harness.bridge).first)["headSha"] as? String, "aaaaaaa1")
    }

    func testAutoMergeNeverSendsAHead() async throws {
        let harness = try await makeHarness()
        let model = await loadedDetail(harness, head: "aaaaaaa1")
        await model.runAction(.enableAutoMerge(method: .squash))
        let input = try XCTUnwrap(actionInputs(harness.bridge).first)
        XCTAssertEqual(input["action"] as? String, "enable-auto-merge")
        XCTAssertNil(input["headSha"])
    }

    func testMergeSendsNoHeadWhereAMergeQueueIsOn() async throws {
        let harness = try await makeHarness()
        let model = await loadedDetail(
            harness, head: "aaaaaaa1", mergeQueue: ["enabled": true, "autoMergeAllowed": false, "entryState": NSNull()]
        )
        await model.runAction(.merge(method: .squash))
        let input = try XCTUnwrap(actionInputs(harness.bridge).first)
        XCTAssertEqual(input["action"] as? String, "merge")
        XCTAssertNil(input["headSha"])
    }

    /// Bitbucket names no method and GitLab leaves out rebase. The host refuses a merge that names a head there.
    private func loadedDetail(_ harness: Harness, head: String, headMethods: [String]?) async -> PullRequestDetailViewModel {
        let answer = Self.detailJSON(head: head)
        var capabilities: [String: Any] = [
            "diff": true, "comment": true, "actions": ["merge", "close"], "mergeMethods": ["merge", "squash", "rebase"],
        ]
        capabilities["expectedHeadMergeMethods"] = headMethods
        let permissions = Self.json(["pullRequestCapabilities": [
            "capabilities": capabilities, "viewerPermissions": ["actions": ["merge", "close"], "comment": true],
        ] as [String: Any]])
        harness.bridge.base.rpcResponder = { method, _ in
            (true, method == "pull_request_get" ? answer : method == "pull_request_capabilities" ? permissions : "{}", nil)
        }
        let model = PullRequestDetailViewModel(target: prTarget, coordinator: PullRequestCoordinatorStore(client: harness.client))
        await model.loadAll()
        return model
    }

    func testMergeNamesNoHeadWhereTheHostRefusesOne() async throws {
        for (methods, method, sendsHead) in [
            (nil, PrMergeMethod.squash, false), (["merge", "squash"], .rebase, false), (["merge", "squash"], .squash, true),
        ] as [([String]?, PrMergeMethod, Bool)] {
            let harness = try await makeHarness()
            let model = await loadedDetail(harness, head: "aaaaaaa1", headMethods: methods)
            model.requestConfirmation(for: .merge(method: method))
            await model.confirmPendingAction()
            let input = try XCTUnwrap(actionInputs(harness.bridge).first)
            XCTAssertEqual(input["action"] as? String, "merge")
            XCTAssertEqual(input["headSha"] as? String, sendsHead ? "aaaaaaa1" : nil, "\(String(describing: methods)) \(method)")
        }
    }

    func testMergeStopsAtANewCommitWhereTheHostCannotCheckTheHead() async throws {
        let harness = try await makeHarness()
        let model = await loadedDetail(harness, head: "aaaaaaa1", headMethods: nil)
        model.requestConfirmation(for: .merge(method: .squash))
        let newer = Self.detailJSON(head: "bbbbbbb2")
        let permissions = Self.json(["pullRequestCapabilities": ["capabilities": ["actions": ["merge"], "mergeMethods": ["squash"]]]])
        harness.bridge.base.rpcResponder = { method, _ in
            (true, method == "pull_request_get" ? newer : method == "pull_request_capabilities" ? permissions : "{}", nil)
        }
        await model.confirmPendingAction()
        XCTAssertTrue(actionInputs(harness.bridge).isEmpty, "nobody has seen the new commit")
        XCTAssertTrue(model.feedbackIsError)
        XCTAssertEqual(model.detail?.entry.headSha, "bbbbbbb2", "the new commit shows")
    }

    /// A pull request on another computer goes through a thread there. The host refuses every call that names none.
    func testMergeOnAPeerAsksThroughItsThread() async throws {
        let harness = try await makeHarness()
        let machine = ["nodeId": "peernode26b26ident", "name": "Peer Mac"]
        let socket = harness.bridge.base.openedSockets.first { $0.nodeID == "node-b26-hub" }?.socketID ?? "sock-\(Self.hubEnvID)"
        let frames: [[String: Any]] = [
            ["type": "fleet", "machines": [[
                "penNodeId": "peernode26b26ident",
                "status": ["machine": machine, "state": "online", "enabled": true, "hidden": false, "link": ["direct": false]] as [String: Any],
            ] as [String: Any]]],
            ["type": "projects", "machine": machine, "projects": [
                ["id": "proj-far", "title": "far", "workspaceRoot": "/Users/far/app", "isGitRepository": true] as [String: Any],
            ]],
            ["type": "card_changed", "card": [
                "id": "thr-far", "title": "Far", "projectId": "proj-far", "appliedSeq": 1, "updatedAt": "2026-12-23T00:00:00Z",
                "machine": machine, "workspace": ["root": "/Users/far/app", "branch": "f"],
            ] as [String: Any]],
        ]
        for frame in frames {
            harness.bridge.base.emitInboundFrame(environmentID: Self.hubEnvID, socketID: socket, rawJSON: Self.json(frame))
        }
        await harness.client.waitForDrainIdle()
        let detail = Self.detailJSON(head: "aaaaaaa1")
        let permissions = Self.json(["pullRequestCapabilities": ["capabilities": ["actions": ["merge"], "mergeMethods": ["squash"]]]])
        harness.bridge.base.rpcResponder = { method, params in
            let call = LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:]
            if call["machine"] != nil, call["threadId"] == nil { return (false, nil, "remote panel request requires threadId") }
            return (true, method == "pull_request_get" ? detail : method == "pull_request_capabilities" ? permissions : "{}", nil)
        }
        let target = GoatPullRequestTarget(
            environmentId: "peernode26b26ident", projectId: "proj-far", repository: "team/app", number: 77, host: "bitbucket.org",
            threadId: HostScopedThreadID.format(environmentID: "peernode26b26ident", threadID: "thr-far")
        )
        _ = try await harness.client.runPullRequestAction(target: target, action: .merge(method: .squash, headSha: "aaaaaaa1"))
        let calls = harness.bridge.recorded.filter { $0.method.hasPrefix("pull_request_") }.map { ($0.method, Self.object($0.paramsJSON)) }
        XCTAssertTrue(calls.contains { $0.0 == "pull_request_capabilities" })
        for (method, call) in calls {
            XCTAssertEqual(call["threadId"] as? String, "thr-far", method)
            XCTAssertEqual((call["machine"] as? [String: Any])?["nodeId"] as? String, "peernode26b26ident", method)
        }
        let input = try XCTUnwrap(actionInputs(harness.bridge).first)
        XCTAssertEqual(input["action"] as? String, "merge")
        XCTAssertNil(input["headSha"], "Bitbucket cannot check it")
    }

    // MARK: - D4-NEW-10: one cursor per project

    /// Project goat has three pages, pen has two and docs has one.
    private nonisolated static func pagedList(_ paramsJSON: String) -> String {
        let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
        let name = ((params["cwd"] as? String) ?? "").components(separatedBy: "/").last ?? ""
        let page = ((params["cursor"] as? [String: Any])?["page"] as? Int) ?? 1
        let base = ["goat": 100, "pen": 200, "docs": 300][name] ?? 900
        let pages = ["goat": 3, "pen": 2, "docs": 1][name] ?? 1
        var list: [String: Any] = [
            "items": [[
                "repository": "goat-si/\(name)", "number": base + page, "host": "github.com", "title": "\(name) \(page)",
                "url": "https://github.com/goat-si/\(name)/pull/\(base + page)", "state": "open",
                "headBranch": "f\(page)", "baseBranch": "main", "headSha": "sha\(page)",
            ] as [String: Any]],
        ]
        if page < pages { list["nextCursor"] = ["page": page + 1, "owner": name] as [String: Any] }
        return LiveGoatCoreClientProjections.encodeJSON(["pullRequestList": list])
    }

    private func listCalls(_ bridge: TimeoutRecordingBridge, after count: Int) -> [[String: Any]] {
        bridge.recorded.dropFirst(count).filter { $0.method == "pull_request_list" }.map { Self.object($0.paramsJSON) }
    }

    func testLoadMoreGoesPastTheFirstPageOfEveryProject() async throws {
        let harness = try await makeHarness(projects: ["goat", "pen", "docs"])
        harness.bridge.base.rpcResponder = { method, params in
            (true, method == "pull_request_list" ? Self.pagedList(params) : "{}", nil)
        }
        func request(_ cursor: String?) -> PullRequestListRequest {
            PullRequestListRequest(environmentId: Self.hubEnvID, controls: .defaultControls, cursor: cursor)
        }
        let first = try await harness.client.loadPullRequestList(request: request(nil))
        XCTAssertEqual(Set(first.items.map(\.number)), [101, 201, 301])
        let firstCursor = try XCTUnwrap(first.nextCursor, "two projects have more, so there is a next page")

        var sent = harness.bridge.recorded.count
        let second = try await harness.client.loadPullRequestList(request: request(firstCursor))
        XCTAssertEqual(Set(second.items.map(\.number)), [102, 202])
        let secondCalls = listCalls(harness.bridge, after: sent)
        XCTAssertEqual(secondCalls.count, 2, "docs has no next page, so it is not asked again")
        for call in secondCalls {
            let owner = (call["cursor"] as? [String: Any])?["owner"] as? String
            XCTAssertEqual((call["cwd"] as? String)?.hasSuffix("/\(owner ?? "?")"), true, "each project gets its own cursor")
        }

        sent = harness.bridge.recorded.count
        let third = try await harness.client.loadPullRequestList(request: request(try XCTUnwrap(second.nextCursor)))
        XCTAssertEqual(third.items.map(\.number), [103])
        XCTAssertEqual(listCalls(harness.bridge, after: sent).count, 1)
        XCTAssertNil(third.nextCursor)
    }

    func testAProjectThatFailsToLoadMoreKeepsItsCursor() async throws {
        let harness = try await makeHarness(projects: ["goat", "pen"])
        harness.bridge.base.rpcResponder = { method, params in
            (true, method == "pull_request_list" ? Self.pagedList(params) : "{}", nil)
        }
        func request(_ cursor: String?) -> PullRequestListRequest {
            PullRequestListRequest(environmentId: Self.hubEnvID, controls: .defaultControls, cursor: cursor)
        }
        let first = try await harness.client.loadPullRequestList(request: request(nil))
        let cursor = try XCTUnwrap(first.nextCursor)
        harness.bridge.base.rpcResponder = { method, params in
            let folder = (LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:])["cwd"] as? String
            if method == "pull_request_list", folder == "/Users/dev/pen" { return (false, nil, "rate limited") }
            return (true, method == "pull_request_list" ? Self.pagedList(params) : "{}", nil)
        }
        let second = try await harness.client.loadPullRequestList(request: request(cursor))
        XCTAssertEqual(second.items.map(\.number), [102])
        harness.bridge.base.rpcResponder = { method, params in
            (true, method == "pull_request_list" ? Self.pagedList(params) : "{}", nil)
        }
        let third = try await harness.client.loadPullRequestList(request: request(try XCTUnwrap(second.nextCursor)))
        XCTAssertEqual(Set(third.items.map(\.number)), [103, 202], "pen continues where it stopped")
    }

    func testAComputerThatGoesOfflineKeepsItsPlaceInTheList() async throws {
        let harness = try await makeHarness(projects: ["goat", "pen"])
        harness.bridge.base.rpcResponder = { method, params in
            (true, method == "pull_request_list" ? Self.pagedList(params) : "{}", nil)
        }
        var away = PullRequestProjectCursors()
        away[PullRequestProjectCursors.key(environmentID: "env-away", projectID: "far")] = #"{"page":2}"#
        away[PullRequestProjectCursors.key(environmentID: Self.hubEnvID, projectID: "proj-goat")] = #"{"page":3,"owner":"goat"}"#
        let page = try await harness.client.loadPullRequestList(request: PullRequestListRequest(
            environmentId: Self.hubEnvID, controls: .defaultControls, cursor: away.encoded
        ))
        XCTAssertEqual(page.items.map(\.number), [103])
        let left = try XCTUnwrap(PullRequestProjectCursors(raw: page.nextCursor))
        XCTAssertEqual(left.byProject, ["env-away|far": #"{"page":2}"#])
    }

    // MARK: - D4-NEW-19: slow Git actions get two minutes

    func testSlowGitActionsWaitTwoMinutes() async throws {
        let harness = try await makeHarness()
        harness.bridge.base.rpcResponder = { method, _ in
            (true, method == "git_status" ? #"{"gitStatus":{"isRepo":true,"refName":"feature/b26"}}"# : "{}", nil)
        }
        _ = try await harness.client.checkoutThreadGitBranch(thread: thread, branchName: "main")
        _ = try await harness.client.createThreadGitBranch(thread: thread, branchName: "feature/next")
        _ = try await harness.client.createThreadGitWorktree(
            thread: thread, input: ThreadGitCreateWorktreeInput(baseBranch: "main", newBranch: "feature/tree")
        )
        for method in ["git_checkout_branch", "git_create_branch", "handoff_worktree"] {
            let call = try XCTUnwrap(harness.bridge.recorded.first { $0.method == method }, method)
            XCTAssertEqual(call.timeoutMs, 120_000, method)
        }
        XCTAssertEqual(
            harness.bridge.recorded.first { $0.method == "git_status" }?.timeoutMs, LiveGoatCoreClient.defaultRpcTimeoutMs,
            "reads keep the short limit"
        )
    }

    // MARK: - Build 33 P2-5: a write to the forge outlasts the host's own limit

    /// The host asks for permissions and then writes, with 30 seconds for each. Giving up earlier here says "failed" for a comment that is then posted.
    func testPullRequestWritesOutlastTheHostsLimit() async throws {
        let harness = try await makeHarness()
        let client = harness.client
        let answer = Self.detailJSON(head: "abc")
        harness.bridge.base.rpcResponder = { method, _ in (true, method == "pull_request_get" ? answer : "{}", nil) }
        try await client.postPullRequestComment(target: prTarget, body: "Hi")
        try await client.updatePullRequestComment(target: prTarget, commentID: "c1", kind: .issueComment, body: "Hi")
        try await client.submitPullRequestReview(
            target: prTarget, submission: PRReviewSubmission(verdict: .comment, body: "Hi", comments: [], expectedHeadSHA: "abc")
        )
        _ = try? await client.replyToPullRequestThread(target: prTarget, threadID: "t1", body: "Hi")
        _ = try await client.updatePullRequest(target: prTarget, update: PullRequestFieldUpdate(title: "Hi"))
        _ = try await client.runPullRequestAction(target: prTarget, action: .close)
        for method in [
            "pull_request_comment", "pull_request_update_comment", "pull_request_submit_review", "pull_request_reply_thread",
            "pull_request_update", "pull_request_run_action",
        ] {
            let call = try XCTUnwrap(harness.bridge.recorded.first { $0.method == method }, method)
            XCTAssertEqual(call.timeoutMs, 75_000, method)
        }
        XCTAssertEqual(
            harness.bridge.recorded.first { $0.method == "pull_request_get" }?.timeoutMs, LiveGoatCoreClient.defaultRpcTimeoutMs,
            "reads keep the short limit"
        )
    }

    // MARK: - DV-08: remote branches and branch search

    private nonisolated static func refsJSON(_ params: String) -> String {
        let query = ((LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:])["query"] as? String)?.lowercased() ?? ""
        let refs: [[String: Any]] = [
            ["name": "feature/b26", "current": true, "isDefault": false],
            ["name": "main", "current": false, "isDefault": true],
            ["name": "origin/fix/login", "current": false, "isDefault": false, "isRemote": true, "remoteName": "origin"],
            ["name": "origin/old/rare", "current": false, "isDefault": false, "isRemote": true, "remoteName": "origin"],
        ]
        // Without a query the host's first page ends before the rare branch.
        let shown = query.isEmpty ? Array(refs.prefix(3)) : refs.filter { ($0["name"] as? String ?? "").contains(query) }
        return LiveGoatCoreClientProjections.encodeJSON(["listRefs": ["isRepo": true, "refs": shown]])
    }

    func testARemoteOnlyBranchIsListedFoundAndCheckedOut() async throws {
        let harness = try await makeHarness()
        harness.bridge.base.rpcResponder = { method, params in
            switch method {
            case "list_refs": return (true, Self.refsJSON(params), nil)
            case "git_status":
                return (true, #"{"gitStatus":{"isRepo":true,"refName":"feature/b26","worktreePath":"/Users/dev/goat"}}"#, nil)
            default: return (true, "{}", nil)
            }
        }
        let model = GitBranchesViewModel(thread: thread, client: harness.client, feedbackStore: ThreadGitActionFeedbackStore())
        await model.load()
        XCTAssertEqual(model.localBranches.map(\.name), ["feature/b26", "main"])
        XCTAssertEqual(model.remoteBranches.map(\.name), ["origin/fix/login"])

        model.branchQuery = "RARE"
        await model.searchBranches()
        XCTAssertEqual(model.remoteBranches.map(\.name), ["origin/old/rare"], "the computer searches past the first page")
        XCTAssertTrue(model.localBranches.isEmpty)

        model.branchQuery = ""
        await model.searchBranches()
        XCTAssertEqual(model.remoteBranches.map(\.name), ["origin/fix/login"])

        let remote = try XCTUnwrap(model.remoteBranches.first)
        XCTAssertFalse(model.isBranchDisabled(remote))
        harness.bridge.base.rpcResponder = { method, params in
            method == "git_status"
                ? (true, #"{"gitStatus":{"isRepo":true,"refName":"fix/login","worktreePath":"/Users/dev/goat"}}"#, nil)
                : (true, "{}", nil)
        }
        let switched = await model.checkoutBranch(remote)
        XCTAssertTrue(switched)
        let call = try XCTUnwrap(harness.bridge.recorded.last { $0.method == "git_checkout_branch" })
        XCTAssertEqual(Self.object(call.paramsJSON)["branch"] as? String, "origin/fix/login")
        XCTAssertEqual(model.localBranches.first { $0.current }?.name, "fix/login")
        XCTAssertTrue(model.remoteBranches.isEmpty, "the branch is local now")
    }

    // MARK: - RP-09: publish to GitHub

    private func status(hasRemote: Bool, canWrite: Bool = true, branch: String? = "main") -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: true, refName: branch, isDefaultRef: false, hasPrimaryRemote: hasRemote, hasUpstream: false,
            hasWorkingTreeChanges: false, workingTreeFiles: [], aheadCount: 0, behindCount: 0,
            worktreePath: "/Users/dev/goat",
            capabilities: ThreadGitCapabilities(canWriteSourceControl: canWrite, canChangeThreadBranch: canWrite, canManageBranchRefs: canWrite)
        )
    }

    func testPublishIsOfferedOnlyWithoutARemote() {
        XCTAssertTrue(ThreadGitActionsLogic.canPublish(status(hasRemote: false)))
        XCTAssertFalse(ThreadGitActionsLogic.canPublish(status(hasRemote: true)))
        XCTAssertFalse(ThreadGitActionsLogic.canPublish(status(hasRemote: false, canWrite: false)))
        XCTAssertFalse(ThreadGitActionsLogic.canPublish(status(hasRemote: false, branch: nil)), "the host needs a branch")
        XCTAssertFalse(ThreadGitActionsLogic.canPublish(nil))
    }

    func testPublishSendsTheSignedInAccountAndTheThread() async throws {
        let harness = try await makeHarness()
        harness.bridge.base.rpcResponder = { method, _ in
            switch method {
            case "forge_providers":
                return (true, #"{"forgeProviders":[{"kind":"github","label":"GitHub","status":"available","publishAuth":{"status":"authenticated","account":"jun","host":"github.com"}}]}"#, nil)
            case "publish_repository":
                return (true, #"{"publishRepository":{"repository":{"provider":"github","nameWithOwner":"goat-si/goat","url":"https://github.com/goat-si/goat","sshUrl":"x"},"remoteName":"origin","remoteUrl":"x","branch":"main","status":"pushed"}}"#, nil)
            default: return (true, "{}", nil)
            }
        }
        let model = GitPublishViewModel(thread: thread, client: harness.client, folder: "/Users/dev/goat")
        await model.load()
        XCTAssertEqual(model.account, "jun")
        XCTAssertEqual(model.repository, "jun/goat")
        XCTAssertTrue(model.isPrivate)
        model.repository = "goat-si/goat"
        let outcome = await model.publish()
        XCTAssertEqual(outcome?.nameWithOwner, "goat-si/goat")
        let call = try XCTUnwrap(harness.bridge.recorded.last { $0.method == "publish_repository" })
        let sent = Self.object(call.paramsJSON)
        XCTAssertEqual(sent["expectedAccount"] as? String, "jun", "an organisation repository is published by the person")
        XCTAssertEqual(sent["threadId"] as? String, Self.threadID)
        XCTAssertEqual(sent["repository"] as? String, "goat-si/goat")
        XCTAssertEqual(sent["visibility"] as? String, "private")
        XCTAssertEqual(sent["cwd"] as? String, "/Users/dev/goat")
        XCTAssertEqual(call.timeoutMs, 120_000)
    }

    func testANewProjectIsPublishedByTheSignedInAccount() async throws {
        let harness = try await makeHarness()
        let answer: @Sendable (String) -> String = { auth in
            #"{"forgeProviders":[{"kind":"github","label":"GitHub","status":"available","publishAuth":\#(auth)}]}"#
        }
        harness.bridge.base.rpcResponder = { method, _ in
            (true, method == "forge_providers" ? answer(#"{"status":"authenticated","account":"jun"}"#) : "{}", nil)
        }
        let projects = LiveProjectsManagerClient(client: harness.client)
        try await projects.publishRepository(
            environmentID: Self.hubEnvID, cwd: "/Users/dev/new", providerID: "github", repository: "goat-si/new"
        )
        let call = try XCTUnwrap(harness.bridge.recorded.last { $0.method == "publish_repository" })
        let sent = Self.object(call.paramsJSON)
        XCTAssertEqual(sent["expectedAccount"] as? String, "jun", "the organisation owns the repository, the person publishes it")
        XCTAssertEqual(sent["cwdOnlyIntent"] as? String, "project", "the host refuses a write without a thread or an intent")
        XCTAssertEqual(call.timeoutMs, 120_000)

        harness.bridge.base.rpcResponder = { method, _ in
            (true, method == "forge_providers" ? answer(#"{"status":"unauthenticated","account":null}"#) : "{}", nil)
        }
        let before = harness.bridge.recorded.filter { $0.method == "publish_repository" }.count
        do {
            try await projects.publishRepository(
                environmentID: Self.hubEnvID, cwd: "/Users/dev/new", providerID: "github", repository: "goat-si/new"
            )
            XCTFail("nobody is signed in")
        } catch {
            XCTAssertFalse(error.localizedDescription.isEmpty)
        }
        XCTAssertEqual(harness.bridge.recorded.filter { $0.method == "publish_repository" }.count, before)
    }

    func testPublishWaitsForASignedInAccountAndAFullName() async throws {
        let harness = try await makeHarness()
        harness.bridge.base.rpcResponder = { method, _ in
            (true, method == "forge_providers"
                ? #"{"forgeProviders":[{"kind":"github","label":"GitHub","status":"available","publishAuth":{"status":"unauthenticated","account":null}}]}"#
                : "{}", nil)
        }
        let model = GitPublishViewModel(thread: thread, client: harness.client, folder: "/Users/dev/goat")
        await model.load()
        XCTAssertNil(model.account)
        model.repository = "jun/goat"
        XCTAssertFalse(model.canPublish)
        XCTAssertFalse(GitPublishViewModel.isRepositoryName("goat"))
        XCTAssertFalse(GitPublishViewModel.isRepositoryName("a/b/c"))
        XCTAssertFalse(GitPublishViewModel.isRepositoryName("a/ b"))
        XCTAssertTrue(GitPublishViewModel.isRepositoryName("goat-si/goat"))
    }

    // MARK: - RP-10: title, description, base and draft

    func testCreatePullRequestSendsOnlyTheFieldsThatWereFilled() async throws {
        let harness = try await makeHarness()
        harness.bridge.base.rpcResponder = { method, _ in
            (true, method == "git_status" ? #"{"gitStatus":{"isRepo":true,"refName":"feature/b26"}}"# : "{}", nil)
        }
        _ = try await harness.client.runThreadGitAction(thread: thread, input: ThreadGitActionRequest(
            action: .createPR,
            pullRequest: ThreadGitPullRequestDraft(title: " Build 26 ", body: "Line 1\nLine 2", baseBranch: "goat2", isDraft: true)
        ))
        var sent = Self.object(try XCTUnwrap(harness.bridge.recorded.last { $0.method == "git_run_action" }).paramsJSON)
        XCTAssertEqual(sent["prTitle"] as? String, "Build 26")
        XCTAssertEqual(sent["prBody"] as? String, "Line 1\nLine 2")
        XCTAssertEqual(sent["prBaseBranch"] as? String, "goat2")
        XCTAssertEqual(sent["prDraft"] as? Bool, true)

        _ = try await harness.client.runThreadGitAction(
            thread: thread, input: ThreadGitActionRequest(action: .createPR, pullRequest: ThreadGitPullRequestDraft(title: "  "))
        )
        sent = Self.object(try XCTUnwrap(harness.bridge.recorded.last { $0.method == "git_run_action" }).paramsJSON)
        for key in ["prTitle", "prBody", "prBaseBranch", "prDraft"] { XCTAssertNil(sent[key], key) }
    }

    func testCreatePullRequestOpensTheForm() throws {
        let ready = ThreadGitStatusSnapshot(
            isRepo: true, refName: "feature/b26", isDefaultRef: false, hasPrimaryRemote: true, hasUpstream: true,
            hasWorkingTreeChanges: false, workingTreeFiles: [], aheadCount: 1, behindCount: 0,
            capabilities: ThreadGitCapabilities(canWriteSourceControl: true, canChangeThreadBranch: true, canManageBranchRefs: true)
        )
        let model = GitOverviewViewModel(thread: thread, client: PreviewGoatCoreClient(), initialStatus: ready)
        let row = try XCTUnwrap(model.menuRows.first { $0.item.id == .pr })
        XCTAssertEqual(model.resolveSelection(for: row), .composePullRequest)
    }

    func testAFailedCreateKeepsWhatWasTyped() async throws {
        let harness = try await makeHarness()
        let store = ThreadGitActionFeedbackStore()
        func status(_ branch: String) -> ThreadGitStatusSnapshot { ThreadGitStatusSnapshot(
            isRepo: true, refName: branch, isDefaultRef: false, hasPrimaryRemote: true, hasUpstream: true,
            hasWorkingTreeChanges: false, workingTreeFiles: [], aheadCount: 1, behindCount: 0,
            capabilities: ThreadGitCapabilities(canWriteSourceControl: true, canChangeThreadBranch: true, canManageBranchRefs: true)
        ) }
        func model(on branch: String = "feature/b26") -> GitOverviewViewModel {
            GitOverviewViewModel(thread: thread, client: harness.client, feedbackStore: store, initialStatus: status(branch))
        }
        let draft = ThreadGitPullRequestDraft(title: "Fix login", body: "Long text")
        harness.bridge.base.rpcResponder = { method, _ in
            if method == "git_run_action" { return (false, nil, "rejected") }
            return (true, "{}", nil)
        }
        await model().createPullRequest(draft)
        XCTAssertEqual(model().pullRequestDraft, draft, "the form opens with the text again")
        XCTAssertEqual(model(on: "feature/other").pullRequestDraft, ThreadGitPullRequestDraft(), "the text belongs to its branch")
    }

    // MARK: - DV-05: labels and assignees of an existing issue

    private func issueModel(_ harness: Harness, labels: [String], metadata: Bool = true) async -> ForgeIssueDetailViewModel {
        let answers: [String: String] = [
            "issue_get": Self.json(["issue": [
                "host": "github.com", "repository": "goat-si/goat", "number": 9, "url": "https://github.com/goat-si/goat/issues/9",
                "title": "T", "state": "open", "body": "B", "commentCount": 0,
                "labels": labels.map { ["name": $0, "color": "1f2937"] }, "assignees": [["login": "jun"]],
            ] as [String: Any]]),
            "issue_comments": #"{"issueComments":{"items":[],"hasOlder":false,"page":1}}"#,
        ]
        harness.bridge.base.rpcResponder = { method, params in
            if method == "issue_write" {
                let input = (LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:])["input"] as? [String: Any]
                switch input?["kind"] as? String {
                case "capabilities":
                    return (true, #"{"issueWrite":{"kind":"capabilities","accountId":"a1","create":true,"comment":true,"update":true,"close":true,"reopen":true,"metadata":\#(metadata)}}"#, nil)
                case "candidates":
                    return (true, #"{"issueWrite":{"kind":"candidates","labels":["bug","ios"],"assignees":["jun","alice"],"truncated":false}}"#, nil)
                default: return (true, #"{"issueWrite":{"kind":"applied"}}"#, nil)
                }
            }
            return (true, answers[method] ?? "{}", nil)
        }
        let model = ForgeIssueDetailViewModel(
            environmentID: Self.hubEnvID, cwd: "/Users/dev/goat",
            issueRef: ForgeIssueRef(host: "github.com", repository: "goat-si/goat", number: 9), client: harness.client
        )
        await model.loadAll()
        return model
    }

    private func issueUpdates(_ bridge: TimeoutRecordingBridge) -> [[String: Any]] {
        bridge.recorded.filter { $0.method == "issue_write" }
            .compactMap { Self.object($0.paramsJSON)["input"] as? [String: Any] }
            .filter { $0["kind"] as? String == "update" }
    }

    func testAnIssueCanBeRelabelledAndReassigned() async throws {
        let harness = try await makeHarness()
        let model = await issueModel(harness, labels: ["custom"])
        XCTAssertTrue(model.canEditMetadata)
        await model.loadEditCandidates()
        XCTAssertEqual(model.editCandidates?.labels, ["bug", "ios"])
        let saved = await model.update(title: nil, body: nil, labels: ["bug", "custom"], assignees: [])
        XCTAssertTrue(saved)
        let sent = try XCTUnwrap(issueUpdates(harness.bridge).first)
        XCTAssertEqual(sent["labels"] as? [String], ["bug", "custom"])
        XCTAssertEqual(sent["assignees"] as? [String], [], "an empty list removes everybody")
        XCTAssertNil(sent["title"])
    }

    func testLabelsStayUntouchedWhereTheyCannotBeEditedSafely() async throws {
        let harness = try await makeHarness()
        let readOnly = await issueModel(harness, labels: ["custom"], metadata: false)
        XCTAssertFalse(readOnly.canEditMetadata)
        let refused = await readOnly.update(title: nil, body: nil, labels: ["bug"], assignees: nil)
        XCTAssertFalse(refused)
        // The host takes 30 labels and replaces the whole set, so saving more would drop the rest.
        let crowded = await issueModel(harness, labels: (1...31).map { "l\($0)" })
        XCTAssertFalse(crowded.canEditMetadata)
        XCTAssertTrue(issueUpdates(harness.bridge).isEmpty)
    }

    func testPickersKeepChosenValuesThatTheSearchDidNotReturn() {
        XCTAssertEqual(ForgeIssueCandidateChips.ordered(["bug", "ios"], selected: ["custom", "ios"]), ["custom", "ios", "bug"])
    }
    // MARK: - DV-07: re-run all, merge queue, dismiss review, start a workflow

    func testForgeActionsSendExactlyWhatTheHostAccepts() async throws {
        let harness = try await makeHarness()
        let cases: [(PullRequestForgeAction, NSDictionary)] = [
            (.rerunAllChecks(headSha: "abc1234"), ["action": "rerun-all-checks", "headSha": "abc1234"]),
            (.enqueue(headSha: "abc1234"), ["action": "enqueue-merge-queue", "headSha": "abc1234"]),
            (.dequeue(headSha: "abc1234"), ["action": "dequeue-merge-queue", "headSha": "abc1234"]),
            (.dismissReview(reviewID: "PRR_1", message: "stale"), ["action": "dismiss-review", "reviewId": "PRR_1", "message": "stale"]),
            (.dispatchWorkflow(headSha: "abc1234", workflowID: 12, inputs: ["env": "prod"]),
             ["action": "dispatch-workflow", "headSha": "abc1234", "workflowId": 12, "workflowInputs": ["env": "prod"]]),
        ]
        for (action, expected) in cases {
            try await harness.client.runPullRequestForgeAction(target: prTarget, action: action)
            XCTAssertEqual(try XCTUnwrap(actionInputs(harness.bridge).last) as NSDictionary, expected)
        }
    }

    private func forgeDetail(
        actions: Set<PullRequestForgeActionKind> = Set(PullRequestForgeActionKind.allCases),
        state: PrState = .open, isDraft: Bool = false, body: String = "", labels: [String] = [],
        checkURL: String = "https://github.com/goat-si/goat/actions/runs/5/job/6",
        queue: PullRequestMergeQueueState? = nil
    ) -> PullRequestDetailRecord {
        PullRequestDetailRecord(
            entry: PullRequestListEntry(
                environmentId: Self.hubEnvID, environmentLabel: "Hub", projectId: "proj-goat", repository: "goat-si/goat", number: 77,
                host: "github.com", title: "T", url: "https://github.com/goat-si/goat/pull/77", state: state, isDraft: isDraft,
                headBranch: "f", baseBranch: "goat2", headSha: "abc1234", labels: labels.map { PullRequestLabelItem(name: $0) }
            ),
            body: body,
            checks: [PrCheckRunItem(checkID: "1", name: "CI", status: .completed, conclusion: .success, detailsURL: checkURL)],
            capabilities: PullRequestCapabilities(forgeActions: actions), mergeQueue: queue
        )
    }

    func testForgeActionsAreOfferedOnlyWhereTheyApply() {
        typealias Rules = PullRequestForgeActionRules
        XCTAssertTrue(Rules.canPerform(.rerunAllChecks, on: forgeDetail()))
        XCTAssertFalse(Rules.canPerform(.rerunAllChecks, on: forgeDetail(actions: [])))
        XCTAssertFalse(Rules.canPerform(.rerunAllChecks, on: forgeDetail(state: .merged)))
        XCTAssertFalse(Rules.canPerform(.rerunAllChecks, on: forgeDetail(checkURL: "https://ci.example.com/goat-si/goat/actions/runs/5")))

        let waiting = PullRequestMergeQueueState(enabled: true)
        XCTAssertTrue(Rules.canPerform(.enqueue, on: forgeDetail(queue: waiting)))
        XCTAssertFalse(Rules.canPerform(.dequeue, on: forgeDetail(queue: waiting)))
        XCTAssertFalse(Rules.canPerform(.enqueue, on: forgeDetail(queue: nil)))
        XCTAssertFalse(
            Rules.canPerform(.enqueue, on: forgeDetail(queue: PullRequestMergeQueueState(enabled: true, autoMergeAllowed: true))),
            "auto-merge is what joins the queue there"
        )
        let queued = PullRequestMergeQueueState(enabled: true, entryState: "QUEUED")
        XCTAssertTrue(Rules.canPerform(.dequeue, on: forgeDetail(queue: queued)))
        XCTAssertFalse(Rules.canPerform(.enqueue, on: forgeDetail(queue: queued)))

        // The author asked to wait.
        XCTAssertFalse(Rules.canPerform(.enqueue, on: forgeDetail(isDraft: true, queue: waiting)))
        XCTAssertFalse(Rules.canPerform(.enqueue, on: forgeDetail(labels: ["Do not merge"], queue: waiting)))
        XCTAssertFalse(Rules.canPerform(.enqueue, on: forgeDetail(body: "Intro\n**HOLD** until Friday", queue: waiting)))
        XCTAssertTrue(Rules.canPerform(.enqueue, on: forgeDetail(body: "~~~\nHOLD\n~~~\n<!-- HOLD -->\nHOLDER", queue: waiting)))
    }

    func testForgeActionsNeedHostViewerAndPhonePermission() {
        func parsed(host: [String], viewer: [String], reviewers: Bool = true, scope: Bool = true) -> Set<PullRequestForgeActionKind> {
            LiveGoatCoreClient.parsePullRequestCapabilities(
                ["pullRequestCapabilities": [
                    "capabilities": ["actions": host], "viewerPermissions": ["actions": viewer, "requestReviewers": reviewers],
                ]],
                fallbackEntryCanWrite: true, scopeCanWrite: scope
            ).capabilities.forgeActions
        }
        XCTAssertEqual(parsed(host: ["rerun-all-checks", "dismiss-review"], viewer: ["rerun-all-checks", "dismiss-review"]), [.rerunAllChecks, .dismissReview])
        XCTAssertEqual(parsed(host: ["rerun-all-checks", "dispatch-workflow"], viewer: ["dispatch-workflow"]), [.dispatchWorkflow])
        XCTAssertEqual(parsed(host: ["dismiss-review"], viewer: ["dismiss-review"], reviewers: false), [])
        XCTAssertEqual(parsed(host: ["rerun-all-checks"], viewer: ["rerun-all-checks"], scope: false), [])
    }

    func testAForgeActionWaitsForConfirmationAndKeepsItsHead() async throws {
        let harness = try await makeHarness()
        let model = PullRequestDetailViewModel(
            target: prTarget, coordinator: PullRequestCoordinatorStore(client: harness.client), detail: forgeDetail()
        )
        model.requestForgeAction(.rerunAllChecks)
        XCTAssertTrue(actionInputs(harness.bridge).isEmpty)
        XCTAssertNotNil(model.pendingForgeConfirmation)
        await model.confirmForgeAction()
        XCTAssertEqual(actionInputs(harness.bridge).last?["headSha"] as? String, "abc1234")
        XCTAssertNil(model.pendingForgeConfirmation)
        XCTAssertFalse(model.feedbackIsError)
    }

    func testDismissingAReviewNeedsAReason() async throws {
        let harness = try await makeHarness()
        let model = PullRequestDetailViewModel(
            target: prTarget, coordinator: PullRequestCoordinatorStore(client: harness.client), detail: forgeDetail()
        )
        func review(_ state: String, _ kind: PullRequestCommentKind = .reviewSummary) -> PullRequestActivityComment {
            PullRequestActivityComment(id: "PRR_1", kind: kind, body: "", reviewState: state)
        }
        XCTAssertTrue(model.canDismiss(review("APPROVED")))
        XCTAssertTrue(model.canDismiss(review("changes_requested")))
        XCTAssertFalse(model.canDismiss(review("DISMISSED")))
        XCTAssertFalse(model.canDismiss(review("APPROVED", .issueComment)))
        let blank = await model.dismissReview(id: "PRR_1", reason: "  \n")
        XCTAssertFalse(blank)
        XCTAssertTrue(actionInputs(harness.bridge).isEmpty)
        let done = await model.dismissReview(id: "PRR_1", reason: " outdated ")
        XCTAssertTrue(done)
        XCTAssertEqual(actionInputs(harness.bridge).last?["message"] as? String, "outdated")
    }

    func testWorkflowInputsFollowTheirDeclaration() {
        let workflow = PullRequestDispatchWorkflowItem(id: 12, name: "Release", inputs: [
            .init(name: "env", description: "Where", kind: "choice", required: true, options: ["staging", "prod"]),
            .init(name: "notes", description: "", kind: "string", required: false),
            .init(name: "dry", description: "", kind: "boolean", required: true, defaultValue: "true"),
        ])
        var form = PullRequestWorkflowForm(workflow: workflow)
        XCTAssertFalse(form.isReady, "env has no value yet")
        form.set("env", "prod")
        XCTAssertTrue(form.isReady)
        form.set("dry", "")
        XCTAssertFalse(form.isReady, "a required value was cleared")
        form.set("dry", "true")
        XCTAssertEqual(form.payload, ["env": "prod", "dry": "true"], "an empty optional field is left out")
        form.set("notes", "a\nb" + String(repeating: "x", count: 2_000))
        XCTAssertEqual(form.payload["notes"]?.count, 1_024)
        XCTAssertEqual(form.payload["notes"]?.contains("\n"), false)
    }
}
