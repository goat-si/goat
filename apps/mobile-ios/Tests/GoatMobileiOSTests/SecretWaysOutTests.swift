import XCTest
@testable import GoatMobileiOSCore

/// Every composer other than the thread's own, and the files their drafts live in.
@MainActor
final class SecretWaysOutTests: XCTestCase {
    private let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined()
    private var directory = URL(fileURLWithPath: "/")
    private var state: ComposerSecretState { .shared }

    override func setUp() async throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent("sv4a-ways-\(UUID().uuidString)")
    }

    override func tearDown() async throws { try? FileManager.default.removeItem(at: directory) }

    private func files() -> String {
        let urls = FileManager.default.enumerator(at: directory, includingPropertiesForKeys: nil)?.compactMap { $0 as? URL } ?? []
        return urls.compactMap { try? String(contentsOf: $0, encoding: .utf8) }.joined()
    }

    func testANewTaskKeepsAKeyOffTheDiskAndAsksBeforeSendingIt() async throws {
        let client = PreviewGoatCoreClient()
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("tasks.json"), scheduler: { _, work in work() })
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()
        let id = "d-\(UUID().uuidString)"
        flow.store.update(id) { $0.environmentId = "mac-studio"; $0.projectId = "proj-goat"; $0.text = "키는 \(self.key)" }
        try flow.store.flushNow()
        XCTAssertTrue(files().contains("키는 API_KEY"))
        XCTAssertFalse(files().contains(key))
        let model = NewTaskDraftViewModel(draftId: id, flow: flow, onOpenThread: { _ in }, makeID: { UUID().uuidString })
        XCTAssertEqual(model.text, "키는 \(key)", "the editor keeps what the person typed")
        let first = await model.send()
        XCTAssertNil(first)
        XCTAssertEqual(state.warning(in: model.secretScope), .found)
        XCTAssertTrue(client.enqueuedNewThreadMessageIDs.isEmpty)
        state.approve(model.text, in: model.secretScope)
        let second = await model.send()
        XCTAssertNotNil(second)
        XCTAssertEqual(client.enqueuedNewThreadMessageIDs.count, 1)
    }

    func testABotChatAsksBeforeSendingAKey() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        for text in ["키는 \(key)", "/x \(key)"] {
            model.composerText = text
            model.sendWithComposerTriggers()
            XCTAssertEqual(state.warning(in: model.secretScope), .found)
            XCTAssertEqual(model.composerText, text, "nothing left the composer")
            state.dismissWarning(model.secretScope)
        }
        model.composerText = "키는 \(key)"
        state.approve(model.composerText, in: model.secretScope)
        model.sendWithComposerTriggers()
        XCTAssertEqual(model.composerText, "")
    }

    func testAnOldDraftIsCleanedWhenItsThreadOpens() async throws {
        let url = directory.appendingPathComponent("drafts.json")
        func store() -> ComposerDraftStore { ComposerDraftStore(fileURL: url, scheduler: { _, work in work() }) }
        let threadKey = ComposerDraftStore.key(environmentID: nil, threadID: "thr-ios-scaffold")
        let first = store()
        first.setDraft("MARKER", attachments: [], for: threadKey)
        first.flush()
        let written = try String(contentsOf: url, encoding: .utf8)
        try written.replacingOccurrences(of: "MARKER", with: "키는 \(key)").write(to: url, atomically: true, encoding: .utf8)
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: nil, client: PreviewGoatCoreClient(), draftStore: store())
        model.flushDraft()
        XCTAssertEqual(model.draftText, "키는 \(key)")
        XCTAssertFalse(files().contains(key))
        let fork = store()
        fork.setDraft("fork \(key)", attachments: [], for: "other")
        fork.flush()
        XCTAssertFalse(files().contains(key), "every caller of the store is covered")
    }

    func testAnAnswerNeverMovesToAnotherConnection() async throws {
        let bridge = FakeNativeClientBridge()
        let machines = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        machines.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-1", nodeID: "node-1", displayName: "env-1",
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: machines, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let choice = VaultChoiceItem(id: "sec_1", name: "Key")
        let check = try await client.openSecretIntake(threadID: "env-1::thr-1", requestID: "r1")
        XCTAssertEqual(check.reply, .notReported)
        let pin = try XCTUnwrap(check.pin)
        XCTAssertNotNil(pin.socketID)
        for moved in [SecretRoutePin(environmentID: "env-1", nodeID: nil, socketID: "gone"), SecretRoutePin(environmentID: "hub", nodeID: nil, socketID: nil),
                      SecretRoutePin(environmentID: "env-1", nodeID: "other", socketID: pin.socketID)] {
            do {
                try await client.answerThreadSecretRequest(threadID: "env-1::thr-1", requestID: "r1", choice: choice, pin: moved)
                XCTFail("sent over another connection")
            } catch { XCTAssertTrue(error is SecretRouteMoved) }
            let saved = await client.createVaultSecret(threadID: "env-1::thr-1", name: "K", marker: "m", value: SecretBytes("v"), pin: moved)
            XCTAssertEqual(saved, .routeMoved)
        }
        XCTAssertTrue(bridge.recordedRPCs.allSatisfy { !["answer_secret_request", "create_secret"].contains($0.method) })
        try await client.answerThreadSecretRequest(threadID: "env-1::thr-1", requestID: "r1", choice: choice, pin: pin)
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "answer_secret_request" }.count, 1)
    }
}
