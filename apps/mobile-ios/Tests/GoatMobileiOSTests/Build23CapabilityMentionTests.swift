import XCTest
@testable import GoatMobileiOSCore

/// CEO phone report on Build 22 (2026-12-22): a sent `@Browser` message showed its raw `<goat_context>` block and
/// `[Capability: Browser; ref=capability_browser]`, and the composer showed `[Browser](goat-context://…)`.
@MainActor
final class Build23CapabilityMentionTests: XCTestCase {
    private nonisolated static let browserLink = "[Browser](goat-context://v1/capability/capability_browser)"

    private func makeViewModel() -> ThreadDetailViewModel {
        ThreadDetailViewModel(threadID: "thr", machineID: "env", client: PreviewGoatCoreClient())
    }

    // MARK: - Sent message

    func testOnlyARecognizedBlockAtTheEndIsRemoved() throws {
        try requireSharedCore()
        let browser = "<context kind=\"capability\" id=\"capability_browser\">\ncapability: browser\n</context>"
        func block(_ entries: String) -> String { "<goat_context version=\"1\">\n\(entries)\n</goat_context>" }
        let marker = "[Capability: Browser; ref=capability_browser]"
        let unchanged = [
            "What does `<goat_context version=\"1\">` mean?",
            "```xml\nUse \(marker)\n\(block(browser))\n```",
            "Use \(marker)\n\n\(block(browser))\n\nand more text",
            "Use `\(marker)`\n\n\(block(browser))",
            "No marker\n\n\(block(browser))",
            "Use \(marker) without a block",
            "Use \(marker)\n\n\(block("free text"))",
        ]
        for text in unchanged { XCTAssertEqual(ThreadUserMessageText.display(text), text) }

        let file = "<context kind=\"file\" id=\"f1\">\na.txt\n</context>"
        XCTAssertEqual(ThreadUserMessageText.display("Use \(marker)\n\n\(block(browser + "\n" + file))"), "Use @Browser\n\n\(block(file))")
        let review = "<review_comment id=\"1\">\nFix\n</review_comment>"
        XCTAssertEqual(ThreadUserMessageText.display("Use \(marker)\n\n\(block(browser))\n\n\(review)"), "Use @Browser\n\n\(review)")
        XCTAssertEqual(ThreadUserMessageText.display("`\(marker)` is \(marker)\n\n\(block(browser))"), "`\(marker)` is @Browser")
    }

    // MARK: - Queued messages

    private static let env = "env-b23-mention"

    private func makeOfflineClient() async throws -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, reconnect: () -> Void) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: Self.env, nodeID: "node-b23", displayName: "Mac",
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock { _ = client.socketIDByEnv.removeValue(forKey: Self.env) }
        bridge.rpcResponder = { method, _ in method == "send_input" ? (true, #"{"inputId":"in-1"}"#, nil) : (true, "{}", nil) }
        return (client, bridge, { client.lock.withLock { client.socketIDByEnv[Self.env] = "sock-b23" } })
    }

    private func sent(_ method: String, _ bridge: FakeNativeClientBridge) throws -> [String: Any] {
        let rpc = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == method })
        return try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
    }

    /// C-Gate P1: a message that waited on the phone reached the host with raw links and without its instructions.
    func testAMessageQueuedOfflineSendsWhatADirectSendDoes() async throws {
        try requireSharedCore()
        let (client, bridge, reconnect) = try await makeOfflineClient()
        let draft = "Open \(Self.browserLink) for [Fix](goat-thread://v1/t9)"
        let entry = try await client.queueOutboxMessage(threadID: "\(Self.env)::thr", text: draft, attachments: [])
        XCTAssertEqual(ThreadUserMessageText.plain(entry.text), "Open @Browser for @Fix")
        reconnect()
        _ = try await client.retryOutboxMessage(entryID: entry.id)
        let expected = try ComposerContextWire.prepare(draft, target: Self.env)
        let payload = try sent("send_input", bridge)
        XCTAssertEqual(payload["text"] as? String, expected.text)
        XCTAssertEqual((payload["contextRecords"] as? [[String: Any]])?.compactMap { $0["threadId"] as? String }, ["t9"])
    }

    /// An older build wrote these words around the mention. The message is prepared again and keeps the tab, which only its record names.
    func testAMessageAnOlderBuildQueuedKeepsItsRecords() async throws {
        try requireSharedCore()
        let (client, _, _) = try await makeOfflineClient()
        let tab: [String: Any] = ["kind": "tab", "mentionId": "tab_1", "tabId": "t1", "title": "Docs", "url": "https://goat.dev"]
        let thread: [String: Any] = [
            "kind": "thread", "mentionId": "thread_t9", "threadId": "t9", "title": "Fix", "machine": ["nodeId": "studio-1", "name": "Mac Studio"],
        ]
        let queued: [String: Any] = [
            "threadId": "thr", "contextRecords": [tab, thread],
            "text": "[Docs](https://goat.dev) [Thread: Fix](thread:studio-1:t9) [Capability: Browser; ref=capability_browser]\n\n"
                + "<goat_context version=\"1\">\n<context kind=\"capability\" id=\"capability_browser\">\nold words\n</context>\n</goat_context>",
        ]
        let json = LiveGoatCoreClientProjections.encodeJSON(queued)
        let sent = try await client.prepareOutboxPayloadForSend(
            environmentID: Self.env, threadID: "thr", payloadObj: queued, fallbackPayloadJSON: json, entryID: "outbox-1"
        )
        let payload = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sent.paramsJSON))
        XCTAssertNotEqual(payload["text"] as? String, queued["text"] as? String)
        XCTAssertEqual(payload["contextRecords"] as? NSArray, [tab, thread] as NSArray)
    }

    /// C-Gate P1: saving an edited queued message dropped the capability.
    func testAnEditedQueuedMessageKeepsItsCapability() async throws {
        try requireSharedCore()
        let (client, bridge, reconnect) = try await makeOfflineClient()
        let threadID = "\(Self.env)::thr"
        let entry = try await client.queueOutboxMessage(threadID: threadID, text: "Open \(Self.browserLink)", attachments: [])
        let vm = ThreadDetailViewModel(threadID: threadID, machineID: Self.env, client: client)
        vm.beginEditingQueuedMessage(entry)
        vm.composerText = "Open @Browser now"
        let saved = await vm.saveEditedQueuedMessage()
        XCTAssertTrue(saved, vm.sendErrorMessage ?? "")
        let queued = try XCTUnwrap(bridge.outboxEntries.first { $0.entryID == entry.id })
        reconnect()
        _ = try await client.retryOutboxMessage(entryID: queued.entryID)
        let expected = try ComposerContextWire.prepare("Open \(Self.browserLink) now").text
        XCTAssertEqual(try sent("send_input", bridge)["text"] as? String, expected)

        // One the host already holds.
        _ = try await client.editQueuedMessage(threadID: threadID, entryID: "host-1", newText: "Open \(Self.browserLink) now")
        XCTAssertEqual(try sent("edit_queued", bridge)["text"] as? String, expected)
    }

    func testStoredLinksAndEditedMessagesOpenClean() throws {
        let vm = makeViewModel()
        vm.draftText = "Go [@Browser](capability:browser)now"
        XCTAssertEqual(vm.composerText, "Go @Browser now")
        vm.composerText = "Go @Browser now!"
        XCTAssertEqual(vm.draftText, "Go [@Browser](capability:browser) now!")
        try requireSharedCore()

        let sent = try ComposerContextWire.prepare("Open \(Self.browserLink) here").text
        let entry = OutboxMessageEntry(
            id: "q1", threadID: "thr", text: sent, attachments: [], createdAt: Date()
        )
        vm.beginEditingQueuedMessage(entry)
        XCTAssertEqual(vm.composerText, "Open @Browser here")
        XCTAssertEqual(try ComposerContextWire.prepare(vm.draftText).text, sent)
        vm.cancelEditingQueuedMessage()
        XCTAssertEqual(vm.composerText, "Go @Browser now!")

        let edit = ThreadBranchState()
        edit.rewindEditedText = ThreadUserMessageText.draft(sent)
        XCTAssertEqual(edit.composerText, "Open @Browser here")
        edit.composerText = "Open @Browser there"
        XCTAssertEqual(try ComposerContextWire.prepare(edit.rewindEditedText).text, sent.replacingOccurrences(of: "here\n", with: "there\n"))
    }
}
