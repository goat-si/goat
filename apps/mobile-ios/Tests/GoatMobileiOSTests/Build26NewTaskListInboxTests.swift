import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I5: New Task, the thread list and Inbox.
@MainActor
final class Build26NewTaskListInboxTests: XCTestCase {
    nonisolated static let env = "env-b26-i5", peer = "peer-b26-i5"
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("b26-i5-\(UUID().uuidString)", isDirectory: true)

    override func setUp() async throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        LastExecutionMachineStore.shared.reset(primary: Self.env)
    }

    override func tearDown() async throws {
        LastExecutionMachineStore.shared.reset(primary: Self.env)
        try? FileManager.default.removeItem(at: directory)
    }

    // MARK: - Fixtures

    /// What the host answers to each start_thread, in order. The last answer repeats.
    final class Starts: @unchecked Sendable {
        private let lock = NSLock()
        private var answers: [(ok: Bool, result: String?, error: String?)] = [(true, #"{"threadId":"thr-new"}"#, nil)]
        func answer(_ next: [(ok: Bool, result: String?, error: String?)]) { lock.withLock { answers = next } }
        private var uploads = 0
        /// The host gives every upload an ID of its own.
        func nextUpload() -> String {
            let number = lock.withLock { uploads += 1; return uploads }
            return #"{"attachmentUpload":{"attachmentId":"att-\#(number)","relativeUrl":"/api/attachments/upload/tok_\#(number)","expiresAt":9999999999999}}"#
        }
        func next() -> (ok: Bool, resultJSON: String?, error: String?) {
            lock.withLock {
                let first = answers[0]
                if answers.count > 1 { answers.removeFirst() }
                return (first.ok, first.result, first.error)
            }
        }
    }

    func makeClient(online: Bool = true, withSecondComputer: Bool = false) -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, starts: Starts) {
        let bridge = FakeNativeClientBridge(), starts = Starts()
        let machines = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let paired = withSecondComputer ? [(Self.env, "Studio"), (Self.peer, "Laptop")] : [(Self.env, "Studio")]
        machines.savePairedMachines(paired.map { id, name in
            PersistedPairedMachineRecord(
                environmentID: id, nodeID: "node-\(id)", displayName: name,
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
            )
        })
        machines.saveActiveMachineID(Self.env)
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: machines, enableNetworkMonitor: false)
        client.lock.withLock { client.activeMachineID = Self.env }
        setOnline(online, client)
        if withSecondComputer {
            client.lock.withLock {
                client.socketIDByEnv[Self.peer] = "sock-peer"
                client.connectionStatusByEnv[Self.peer] = .online
            }
        }
        bridge.rpcResponder = { method, _ in
            switch method {
            case "list_refs": (true, #"{"refs":[{"name":"main","current":true,"isDefault":true}],"nextCursor":null}"#, nil)
            case "start_thread": starts.next()
            case "create_attachment_upload_url":
                (true, starts.nextUpload(), nil)
            default: (true, "{}", nil)
            }
        }
        return (client, bridge, starts)
    }

    func setOnline(_ online: Bool, _ client: LiveGoatCoreClient) {
        client.lock.withLock {
            client.socketIDByEnv[Self.env] = online ? "sock-b26" : nil
            client.connectionStatusByEnv[Self.env] = online ? .online : .offline
        }
    }

    func emit(_ frame: [String: Any], to client: LiveGoatCoreClient) {
        client.frames.handleInboundFrame(
            environmentID: Self.env, socketID: "sock-b26", rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame), machineNameLookup: { _ in "Studio" }
        )
    }

    func deliverProject(_ extra: [String: Any] = [:], to client: LiveGoatCoreClient) {
        let project: [String: Any] = ["id": "proj-1", "title": "goat", "workspaceRoot": "/w/goat", "isGitRepository": true]
        emit(["type": "projects", "subId": "p", "projects": [project.merging(extra) { $1 }]], to: client)
    }

    func provider(_ instance: String, signedIn: Bool = true, models: [String] = ["opus"]) -> [String: Any] {
        ["instanceId": instance, "driver": "claude", "displayName": instance, "enabled": true, "installed": true,
         "auth": ["status": signedIn ? "authenticated" : "unauthenticated"],
         "probe": ["installed": true, "auth": ["status": signedIn ? "authenticated" : "unauthenticated"], "models": models.map { ["slug": $0, "name": $0] }]]
    }

    func deliverProviders(_ providers: [[String: Any]], to client: LiveGoatCoreClient) {
        emit(["type": "providers", "subId": "v", "providers": providers], to: client)
    }

    private var draftsURL: URL { directory.appendingPathComponent("drafts/drafts.json") }

    func openDraft(_ client: LiveGoatCoreClient, id: String = "draft") async -> NewTaskDraftViewModel {
        let flow = NewTaskFlowStore(
            client: client, store: NewTaskDraftStore(fileURL: draftsURL, scheduler: { _, work in work() }),
            shareHandoff: IncomingShareAttachmentHandoff(directory: nil)
        )
        await flow.loadContext()
        return NewTaskDraftModelCache(flow: flow).model(for: GoatThreadDraft(
            requestId: id, environmentId: Self.env, projectId: "proj-1", defaultMachine: false, extras: [:]
        ))
    }

    func starts(_ bridge: FakeNativeClientBridge) -> [(id: String?, params: [String: Any])] {
        bridge.recordedRPCs.filter { $0.method == "start_thread" }
            .map { ($0.clientRequestID, LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) ?? [:]) }
    }

    func photo(_ name: String = "photo.png") throws -> ComposerAttachmentItem {
        let url = directory.appendingPathComponent(name)
        try Data("photo".utf8).write(to: url)
        return ComposerAttachmentItem(id: name, fileName: name, mimeType: "image/png", sizeLabel: "5 B", localURI: url.absoluteString)
    }

    // MARK: - D1-NEW-03: the account the person picked

    func testANewTaskRunsOnTheAccountThePersonPicked() async throws {
        let (client, bridge, _) = makeClient()
        deliverProject(to: client)
        deliverProviders([provider("work"), provider("home")], to: client)
        let model = await openDraft(client)
        model.text = "Go"
        model.configuration = ComposerConfiguration(modelID: "opus", modelLabel: "Opus", providerInstanceID: "home")
        _ = await model.send()
        let selection = try XCTUnwrap(starts(bridge).first?.params["modelSelection"] as? [String: Any])
        XCTAssertEqual(selection["instanceId"] as? String, "home")
        XCTAssertEqual(selection["model"] as? String, "opus")
    }

    func testThePickedAccountIsStillThereAfterARestart() async throws {
        let (client, _, _) = makeClient()
        deliverProject(to: client)
        deliverProviders([provider("work"), provider("home")], to: client)
        let model = await openDraft(client)
        model.configuration = ComposerConfiguration(modelID: "opus", modelLabel: "Opus", providerInstanceID: "home")
        model.flow.store.flush()
        let reopened = NewTaskDraftStore(fileURL: draftsURL, scheduler: { _, work in work() })
        XCTAssertEqual(reopened.record("draft")?.configuration?.configuration.providerInstanceID, "home")
    }

    /// A draft written by Build 25 has no account in it.
    func testADraftFromAnEarlierBuildStillOpens() throws {
        let current = try JSONEncoder().encode(NewTaskStoredConfiguration(ComposerConfiguration(modelID: "opus")))
        var object = try XCTUnwrap(JSONSerialization.jsonObject(with: current) as? [String: Any])
        object["providerInstanceID"] = nil
        let decoded = try JSONDecoder().decode(NewTaskStoredConfiguration.self, from: JSONSerialization.data(withJSONObject: object))
        XCTAssertEqual(decoded.configuration.modelID, "opus")
        XCTAssertNil(decoded.configuration.providerInstanceID)
    }

    // MARK: - GP-15: the whole project default

    func testAProjectDefaultBringsItsAccountAndOptions() async throws {
        let (client, bridge, _) = makeClient()
        deliverProject(["defaultModelSelection": [
            "instanceId": "home", "model": "opus", "options": [["id": "effort", "value": "max"], ["id": "fastMode", "value": true]],
        ]], to: client)
        deliverProviders([provider("work"), provider("home")], to: client)
        let model = await openDraft(client)
        model.text = "Go"
        _ = await model.send()
        let selection = try XCTUnwrap(starts(bridge).first?.params["modelSelection"] as? [String: Any])
        XCTAssertEqual(selection["instanceId"] as? String, "home")
        let options = try XCTUnwrap(selection["options"] as? [[String: Any]], "the project's effort and speed go along")
        XCTAssertEqual(options.first { $0["id"] as? String == "effort" }?["value"] as? String, "max")
        XCTAssertEqual(options.first { $0["id"] as? String == "fastMode" }?["value"] as? Bool, true)
    }

    // MARK: - FR-13: a provider that is signed out

    func testASignedOutProvidersModelIsNotPreselected() async {
        let (client, bridge, _) = makeClient()
        deliverProject(to: client)
        deliverProviders([provider("work", signedIn: false)], to: client)
        let model = await openDraft(client)
        model.text = "Go"
        XCTAssertNil(model.configuration, "nothing on this computer can run")
        _ = await model.send()
        XCTAssertTrue(starts(bridge).isEmpty)
    }

    func testAModelWhoseAccountSignedOutIsNotSent() async {
        let (client, bridge, _) = makeClient()
        deliverProject(to: client)
        deliverProviders([provider("work", signedIn: false), provider("home", models: ["haiku"])], to: client)
        let model = await openDraft(client)
        model.text = "Go"
        model.configuration = ComposerConfiguration(modelID: "opus", modelLabel: "Opus", providerInstanceID: "work")
        XCTAssertFalse(model.canSend)
        _ = await model.send()
        XCTAssertTrue(starts(bridge).isEmpty)
        XCTAssertNotNil(model.alert, "the person is told why")
    }

    // MARK: - NQ-01, NQ-02: Start from remote

    func testStartFromRemoteFollowsTheSettingsTheComputerSent() async throws {
        let (client, bridge, _) = makeClient()
        emit(["type": "settings", "subId": "s", "settings": ["newWorktreesStartFromOrigin": false]], to: client)
        deliverProject(["defaultThreadEnvMode": "worktree"], to: client)
        deliverProviders([provider("work")], to: client)
        let model = await openDraft(client)
        model.text = "Go"
        await model.loadInitialBranchIfNeeded()
        _ = await model.send()
        let strategy = try XCTUnwrap(starts(bridge).first?.params["workspaceStrategy"] as? [String: Any])
        XCTAssertEqual(strategy["type"] as? String, "worktree")
        XCTAssertEqual(strategy["startFromOrigin"] as? Bool, false, "the computer has this turned off")
    }

    func testAMachineBehindAnotherOneUsesTheRelayingComputersSetting() async throws {
        let (client, _, _) = makeClient()
        emit(["type": "settings", "subId": "s", "settings": ["newWorktreesStartFromOrigin": false]], to: client)
        emit(["type": "fleet", "subId": "f", "snapshot": ["machines": [[
            "status": ["machine": ["nodeId": Self.peer, "name": "Peer"], "state": "online", "enabled": true, "link": ["phase": "connected"]],
            "penNodeId": "cccccccccccccccccccccccccc",
        ]]]], to: client)
        let model = await openDraft(client)
        XCTAssertFalse(model.flow.startsNewWorktreesFromRemote(Self.peer))
        XCTAssertTrue(model.flow.startsNewWorktreesFromRemote("unknown"), "a computer that has not said starts from the remote")
    }

    // MARK: - D1-NEW-39

    func testANewTaskTakesAsManyFilesAsTheHost() async throws {
        let (client, _, _) = makeClient()
        let context = try await client.loadNewTaskContext()
        XCTAssertEqual(context.maxAttachments, 100)
    }

    // MARK: - D1-NEW-05: a refused start and a lost answer

    func testARefusedStartIsSentAgainAsANewRequest() async throws {
        let (client, bridge, answers) = makeClient()
        deliverProject(to: client)
        answers.answer([(false, nil, "Unknown project"), (true, #"{"threadId":"thr-new"}"#, nil)])
        let model = await openDraft(client)
        model.text = "Go"
        model.configuration = ComposerConfiguration(modelID: "default")
        let refused = await model.send()
        XCTAssertNil(refused)
        XCTAssertNil(model.record?.pendingSubmission, "a refused draft is an ordinary draft again, with Discard")
        model.text = "Go, second try"
        let sent = await model.send()
        XCTAssertEqual(sent?.threadId, "thr-new")
        let ids = starts(bridge).map(\.id)
        guard ids.count == 2 else { return XCTFail("One refused and one new request: \(ids)") }
        XCTAssertNotEqual(ids[0], ids[1], "the host remembers the refused request for 30 minutes")
    }

    func testALostAnswerRepeatsTheSameRequestAndKeepsLaterEdits() async throws {
        let (client, bridge, answers) = makeClient()
        deliverProject(to: client)
        answers.answer([
            (false, nil, "RPC 'start_thread' timed out after 15000ms."), (true, #"{"threadId":"thr-first"}"#, nil), (true, #"{"threadId":"thr-second"}"#, nil),
        ])
        let model = await openDraft(client)
        model.text = "Go"
        model.configuration = ComposerConfiguration(modelID: "default")
        _ = await model.send()
        model.text = "Go, edited"
        let sent = await model.send()
        let calls = starts(bridge)
        guard calls.count == 3 else { return XCTFail("The first request again, then the edited text: \(calls.map(\.id))") }
        XCTAssertEqual(calls[0].id, calls[1].id)
        XCTAssertEqual(calls[1].params as NSDictionary, calls[0].params as NSDictionary, "the host takes a request ID only with the same arguments")
        XCTAssertEqual(calls[2].params["text"] as? String, "Go, edited")
        XCTAssertNotEqual(calls[2].id, calls[0].id)
        XCTAssertEqual(sent?.threadId, "thr-second")
    }

    func testAStartWithAKeyIsNeverSavedAndNeverRepeatedUnseen() async throws {
        let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined(), lost = "RPC 'start_thread' timed out after 15000ms."
        for restarts in [false, true] {
            let id = "draft-\(restarts)", (client, bridge, answers) = makeClient()
            deliverProject(to: client)
            answers.answer([(false, nil, lost), (true, #"{"threadId":"thr-second"}"#, nil)])
            var model = await openDraft(client, id: id)
            model.text = "Use \(key)"
            model.configuration = ComposerConfiguration(modelID: "default")
            ComposerSecretState.shared.approve(model.text, in: model.secretScope)
            _ = await model.send()
            guard starts(bridge).count == 1 else { return XCTFail("The agreed text goes out once: \(starts(bridge).count)") }
            let file = try String(contentsOf: draftsURL, encoding: .utf8)
            XCTAssertTrue(file.contains(id))
            XCTAssertFalse(file.contains(key), "The file never holds a key")

            if restarts { model = await openDraft(client, id: id) }
            model.text = "Use the other one"
            model.configuration = ComposerConfiguration(modelID: "default")
            let sent = await model.send()
            let calls = starts(bridge)
            XCTAssertEqual(calls.map { ($0.params["text"] as? String)?.contains(key) }, [true, false], "restarts: \(restarts)")
            XCTAssertNotEqual(calls.first?.id, calls.last?.id)
            XCTAssertEqual(sent?.threadId, "thr-second")
        }
    }

    func testADraftMovedToAnotherComputerAfterALostAnswerStartsThere() async throws {
        let (client, bridge, answers) = makeClient(withSecondComputer: true)
        deliverProject(to: client)
        client.frames.handleInboundFrame(
            environmentID: Self.peer, socketID: "sock-peer", rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "projects", "subId": "p", "projects": [["id": "proj-2", "title": "goat", "workspaceRoot": "/w/other", "isGitRepository": true]],
            ]), machineNameLookup: { _ in "Laptop" }
        )
        answers.answer([(false, nil, "RPC 'start_thread' timed out after 15000ms."), (true, #"{"threadId":"thr-moved"}"#, nil)])
        let model = await openDraft(client)
        model.text = "Go"
        model.configuration = ComposerConfiguration(modelID: "default")
        _ = await model.send()
        model.flow.retarget("draft", environmentId: Self.peer, projectId: "proj-2")
        model.syncFromStore()
        model.configuration = ComposerConfiguration(modelID: "default")
        let sent = await model.send()
        let calls = bridge.recordedRPCs.filter { $0.method == "start_thread" }
        XCTAssertEqual(calls.map(\.environmentID), [Self.env, Self.peer])
        XCTAssertEqual(starts(bridge).map { $0.params["cwd"] as? String }, ["/w/goat", "/w/other"], "the first computer's folder does not go to the second one")
        XCTAssertNotEqual(calls.first?.clientRequestID, calls.last?.clientRequestID)
        XCTAssertEqual(sent, GoatThreadRef(environmentId: Self.peer, threadId: "thr-moved"))
    }

    func testNewSettingsAfterALostAnswerAreNotDroppedWithTheDraft() async throws {
        let (client, bridge, answers) = makeClient()
        deliverProject(to: client)
        answers.answer([
            (false, nil, "RPC 'start_thread' timed out after 15000ms."), (true, #"{"threadId":"thr-first"}"#, nil), (true, #"{"threadId":"thr-second"}"#, nil),
        ])
        let model = await openDraft(client)
        model.text = "Go"
        model.configuration = ComposerConfiguration(modelID: "default", runtimeMode: .fullAccess)
        _ = await model.send()
        model.configuration = ComposerConfiguration(modelID: "default", runtimeMode: .approvalRequired)
        let first = await model.send()
        XCTAssertNil(first)
        XCTAssertEqual(starts(bridge).count, 2, "only the first request, once more")
        XCTAssertEqual(model.record?.text, "Go", "the person sees that the earlier settings were used and still has the draft")
        XCTAssertNotNil(model.alert)
        let second = await model.send()
        XCTAssertEqual(second?.threadId, "thr-second")
        let calls = starts(bridge)
        XCTAssertNotEqual(calls.last?.id, calls.first?.id)
        XCTAssertNotEqual(calls.last?.params["runtimeMode"] as? String, calls.first?.params["runtimeMode"] as? String)
    }

    func testABranchTheAppFilledInIsNoChangeOfSettings() async throws {
        let (client, bridge, answers) = makeClient()
        deliverProject(to: client)
        answers.answer([(false, nil, "RPC 'start_thread' timed out after 15000ms."), (true, #"{"threadId":"thr-first"}"#, nil)])
        let model = await openDraft(client)
        model.text = "Go"
        model.configuration = ComposerConfiguration(modelID: "default")
        XCTAssertNil(model.workspace.branch)
        _ = await model.send()
        await model.loadInitialBranchIfNeeded()
        XCTAssertEqual(model.workspace.branch?.name, "main")
        let sent = await model.send()
        XCTAssertEqual(sent?.threadId, "thr-first")
        XCTAssertNil(model.alert)
        XCTAssertEqual(starts(bridge).count, 2)
    }

    func testAPickedAccountIsNeverSwappedForAnotherOne() async throws {
        let (client, bridge, _) = makeClient()
        deliverProject(to: client)
        deliverProviders([provider("claude-work")], to: client)
        let model = await openDraft(client)
        model.text = "Go"
        model.configuration = ComposerConfiguration(modelID: "opus", providerInstanceID: "claude-home")
        XCTAssertEqual(model.configuration?.providerInstanceID, "claude-home")
        let sent = await model.send()
        XCTAssertNil(sent)
        XCTAssertNotNil(model.alert, "the person picks another account")
        XCTAssertTrue(starts(bridge).isEmpty)
    }

    // MARK: - DV-08: a checkout over a slow connection

    func testSwitchingAndCreatingABranchWaitsAsLongAsOtherSlowGitCalls() async throws {
        let (client, bridge, _) = makeClient()
        _ = try await client.switchNewTaskBranch(environmentId: Self.env, cwd: "/w/goat", refName: "main")
        _ = try await client.createNewTaskBranch(environmentID: Self.env, cwd: "/w/goat", name: "fix")
        let calls = bridge.recordedRPCs.filter { ["git_checkout_branch", "git_create_branch"].contains($0.method) }
        XCTAssertEqual(calls.map(\.timeoutMs), [120_000, 120_000])
    }

    // MARK: - D1-NEW-10: files while the computer is away

    func testANewTaskWithAPhotoWaitsForTheComputerAndThenGoesOut() async throws {
        let (client, bridge, _) = makeClient(online: false)
        deliverProject(to: client)
        let model = await openDraft(client)
        model.text = "Look at this"
        model.configuration = ComposerConfiguration(modelID: "default")
        model.addAttachment(try photo())
        let queued = await model.send()
        XCTAssertNotNil(queued, model.alert?.message ?? "")
        XCTAssertNil(model.record, "the queue owns the message now")
        let entry = try XCTUnwrap(bridge.listOutbox(environmentID: Self.env, scopeID: "").first)
        let files = LiveGoatCoreClientProjections.decodeOutboxAttachments(
            LiveGoatCoreClientProjections.parseJSONObject(entry.payloadJSON)?["attachments"] as? [[String: Any]] ?? []
        )
        let saved = try XCTUnwrap(files.first.flatMap { URL(string: $0.localURI) })
        XCTAssertEqual(try Data(contentsOf: saved), Data("photo".utf8), "the draft deleted its copy, so the queue has its own")
        setOnline(true, client)
        await client.drainPendingOutbox(environmentID: Self.env)
        let sent = try XCTUnwrap(starts(bridge).first?.params["attachments"] as? [[String: Any]])
        XCTAssertEqual(sent.count, 1)
        XCTAssertNil(sent.first?["localURI"], "the host gets the uploaded file")
    }

    func testAQueuedPhotoKeepsItsUploadWhenTheAnswerIsLost() async throws {
        let (client, bridge, answers) = makeClient(online: false)
        deliverProject(to: client)
        let model = await openDraft(client)
        model.text = "Look at this"
        model.configuration = ComposerConfiguration(modelID: "default")
        model.addAttachment(try photo())
        _ = await model.send()
        answers.answer([(false, nil, "RPC 'start_thread' timed out after 15000ms."), (true, #"{"threadId":"thr-new"}"#, nil)])
        setOnline(true, client)
        await client.drainPendingOutbox(environmentID: Self.env)
        await client.drainPendingOutbox(environmentID: Self.env)
        let calls = starts(bridge)
        guard calls.count == 2 else { return XCTFail("The start and its repetition: \(calls.map(\.id))") }
        XCTAssertEqual(calls[0].id, calls[1].id)
        XCTAssertEqual(calls[0].params as NSDictionary, calls[1].params as NSDictionary, "the host refuses a request ID with other arguments")
    }

    // MARK: - D3-NEW-03: Date comparisons on the iOS 27.2 betas

    /// Some 27.2 betas report 27.2 without Foundation's Date <= and >=, and the call jumps to address 0. No test Mac shows
    /// that, so this reads the four places.
    func testTheListAndTheBrokerCompareDatesWithoutTheMissingSymbols() throws {
        let sources = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources")
        for (file, banned) in [
            ("Features/Threads/List/ThreadsViewModel.swift", ["currentNow >= ", "snooze <= "]),
            ("Features/Threads/List/ThreadListBotsFold.swift", ["$0 <= now"]),
            ("Core/RPC/LiveGoatCoreClientLiveBrokers.swift", ["expiresAt <= "]),
        ] {
            let text = try String(contentsOf: sources.appendingPathComponent(file), encoding: .utf8)
            for comparison in banned { XCTAssertFalse(text.contains(comparison), "\(file): \(comparison)") }
        }
    }
}
