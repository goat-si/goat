import XCTest
@testable import GoatMobileiOSCore

/// CEO phone report on Build 22 (2026-12-22): a sent `@Browser` message showed its raw `<goat_context>` block and
/// `[Capability: Browser; ref=capability_browser]`, and the composer showed `[Browser](goat-context://…)`.
@MainActor
final class Build23CapabilityMentionTests: XCTestCase {
    private nonisolated static let browserLink = "[Browser](goat-context://v1/capability/capability_browser)"
    private nonisolated static let phoneLink = "[Phone](goat-context://v1/phone-capability/capability_phone)"

    private func makeViewModel() -> ThreadDetailViewModel {
        ThreadDetailViewModel(threadID: "thr", machineID: "env", client: PreviewGoatCoreClient())
    }

    /// Picks a row of the `@` menu the way `ComposerMentionMenu` does, with the caret at the end of the shown text.
    private func pick(_ candidate: ComposerTriggerCandidate, in composer: some ComposerMentionDrafting) throws -> Int {
        let text = composer.composerText
        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: composer.composerTriggerText, cursorUTF16: text.utf16.count))
        let applied = applyComposerTriggerAction(candidate.action, trigger: trigger, text: text)
        return composer.applyComposerText(applied.text, cursorUTF16: applied.cursorUTF16)
    }

    private func capability(_ id: String) throws -> ComposerTriggerCandidate {
        try XCTUnwrap(ComposerMentionSource.capabilityCandidates().first { $0.id == "capability:\(id)" })
    }

    private func thread(_ id: String, title: String) throws -> ComposerTriggerCandidate {
        let summary = ThreadSummary(
            id: "env::\(id)", title: title, projectName: "p", machineName: "Mac", previewText: "",
            runState: .idle, unreadCount: 0, isPinned: false, machineID: "env"
        )
        return try XCTUnwrap(ComposerMentionSource.threadCandidates([summary]).first)
    }

    private func assertClean(_ text: String, file: StaticString = #filePath, line: UInt = #line) {
        for leak in ["goat_context", "goat-context://", "ref=capability", "[Capability", "capability:", "<context"] {
            XCTAssertFalse(text.contains(leak), "\(leak) in \(text)", file: file, line: line)
        }
    }

    // MARK: - Sent message

    func testASentBrowserMessageReadsAsWritten() {
        let sent = ComposerContextSerializer.prepareForSend(text: "직접 상황을 \(Self.browserLink) 로봐봐").text
        XCTAssertTrue(sent.contains("[Capability: Browser; ref=capability_browser]"))
        XCTAssertTrue(sent.contains(#"<goat_context version="1">"#))
        XCTAssertEqual(ThreadUserMessageText.display(sent), "직접 상황을 @Browser 로봐봐")
        XCTAssertEqual(ThreadUserMessageText.display(sent.replacingOccurrences(of: "\n", with: "\r\n")), "직접 상황을 @Browser 로봐봐")
        XCTAssertTrue(ComposerInlineTokens.collect(in: "직접 상황을 @Browser 로봐봐").contains { $0.source == "@Browser" }, "drawn as a tinted mention")

        let newTask = ComposerContextWireSerializer.prepareForSend(text: "\(Self.browserLink) and \(Self.phoneLink)").text
        XCTAssertEqual(ThreadUserMessageText.display(newTask), "@Browser and @Phone")
        XCTAssertEqual(ThreadUserMessageText.display("Queued \(Self.browserLink) and [@Computer](capability:computer-use)"), "Queued @Browser and @Computer")
    }

    func testCopyAndPromptLinkHoldNoRawContext() throws {
        let sent = ComposerContextSerializer.prepareForSend(text: "Check \(Self.browserLink) now").text
        let link = try XCTUnwrap(ThreadPromptLink.link(forMessage: ThreadUserMessageText.display(sent)))
        XCTAssertEqual(link, "goat2://new?prompt=Check+%40Browser+now")
        let source = try String(contentsOf: Self.detail("ThreadMessageComponents.swift"), encoding: .utf8)
        let bubble = try XCTUnwrap(source.components(separatedBy: "private func userBubbleBody").last?.components(separatedBy: "private func flatCanvasBody").first)
        XCTAssertEqual(bubble.components(separatedBy: "message.body").count, 2, "only Edit may read the stored text")
        XCTAssertTrue(bubble.contains("ThreadMessageEditButton(messageID: message.id, text: message.body)"))
        let strip = try String(contentsOf: Self.detail("ThreadQueueStripView.swift"), encoding: .utf8)
        XCTAssertFalse(strip.contains(": input.text)") || strip.contains(": entry.text)"))
    }

    func testOnlyARecognizedBlockAtTheEndIsRemoved() {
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

    // MARK: - Composer

    func testPickingBrowserShowsAMentionAndSendsTheSameMessage() throws {
        let vm = makeViewModel()
        vm.composerText = "직접 상황을 @bro"
        let caret = try pick(capability("browser"), in: vm)
        XCTAssertEqual(vm.composerText, "직접 상황을 @Browser ")
        XCTAssertEqual(caret, vm.composerText.utf16.count)
        XCTAssertEqual(ComposerContextSerializer.extractChips(from: vm.draftText).map(\.label), ["Browser"])

        // Every step of Hangul composition: the editor must get back exactly what it holds.
        for step in ["ㄹ", "로", "롭", "로보", "로봐", "로봐ㅂ", "로봐봐"] {
            let shown = "직접 상황을 @Browser " + step
            vm.composerText = shown
            XCTAssertEqual(vm.composerText, shown)
        }
        assertClean(vm.composerText)
        XCTAssertEqual(
            ComposerContextSerializer.prepareForSend(text: vm.draftText),
            ComposerContextSerializer.prepareForSend(text: "직접 상황을 \(Self.browserLink) 로봐봐")
        )
    }

    /// Random edits around mentions, code and look-alikes. A different text back would end Hangul composition.
    func testTheEditorAlwaysGetsItsOwnTextBack() throws {
        struct Seeded: RandomNumberGenerator {
            var state: UInt64
            mutating func next() -> UInt64 {
                state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
                return state ^ (state >> 29)
            }
        }
        let pieces = [
            "@Browser", "@Fix", "@Fix (2)", "로", "봐", "ㅂ", " ", " ", "\n", "`", "```\n", "!", "(", ")", "[", "]", ".", "/", "a", "2", "@", "👍",
        ]
        for seed in 1...60 {
            var random = Seeded(state: UInt64(seed))
            let vm = makeViewModel()
            vm.draftText = "\(Self.browserLink) [Fix](goat-thread://v1/t1) and [Fix](goat-thread://v1/t2) "
            XCTAssertEqual(vm.composerText, "@Browser @Fix and @Fix (2) ")
            for step in 0..<120 {
                var characters = Array(vm.composerText)
                let start = Int.random(in: 0...characters.count, using: &random)
                let end = min(characters.count, start + Int.random(in: 0...3, using: &random))
                characters.replaceSubrange(start..<end, with: Array(Bool.random(using: &random) ? pieces.randomElement(using: &random)! : ""))
                let shown = String(characters)
                vm.composerText = shown
                guard vm.composerText == shown else {
                    return XCTFail("seed \(seed) step \(step): \(shown.debugDescription) became \(vm.composerText.debugDescription)")
                }
                XCTAssertEqual(vm.composerTriggerText.utf16.count, shown.utf16.count)
            }
        }
    }

    func testAMentionStaysAReferenceWhileTheTextAroundItChanges() throws {
        let vm = makeViewModel()
        vm.composerText = "@phone"
        _ = try pick(capability("phone"), in: vm)
        for shown in ["@Phone로", "see @Phone, then", "@Phone.", "(@Phone)", "A\n@Phone\nB"] {
            vm.composerText = shown
            XCTAssertEqual(vm.composerText, shown)
            XCTAssertTrue(vm.draftText.contains(Self.phoneLink), shown)
        }
        for shown in ["@Phon", "@Phones", "x@Phone", "@Phone/a", "@Phone.md", "`@Phone`", "!@Phone"] {
            vm.composerText = shown
            XCTAssertEqual(vm.composerText, shown)
            XCTAssertEqual(vm.draftText, shown, "no longer a reference")
        }
        vm.composerText = ""
        vm.composerText = "@Phone"
        XCTAssertEqual(vm.draftText, "@Phone", "typing the word asks for nothing")
    }

    /// Seen in the simulator: after the pick, typing on opened "No matching mentions" again.
    func testAPickedMentionIsNotSearchedAgain() throws {
        let vm = makeViewModel()
        func trigger() -> ComposerTrigger? {
            detectComposerTrigger(text: vm.composerTriggerText, cursorUTF16: vm.composerText.utf16.count)
        }
        vm.composerText = "직접 상황을 @bro"
        XCTAssertEqual(trigger()?.query, "bro")
        _ = try pick(capability("browser"), in: vm)
        for shown in ["직접 상황을 @Browser", "직접 상황을 @Browser ", "직접 상황을 @Browser 로봐", "직접 상황을 @Browser로 봐"] {
            vm.composerText = shown
            XCTAssertNil(trigger(), shown)
            XCTAssertNil(vm.activeAutocompleteToken, shown)
        }
        vm.composerText = "@Browser @pho"
        XCTAssertEqual(trigger(), ComposerTrigger(kind: .path, query: "pho", rangeStart: 9, rangeEnd: 13))
        vm.composerText = "@Browser /mod"
        XCTAssertEqual(vm.slashTrigger()?.rangeStart, 9)
        vm.composerText = "직접 상황을 @Browse"
        XCTAssertEqual(trigger()?.query, "Browse", "a changed mention is a search again")
    }

    func testRemovingAChipRemovesItsMention() throws {
        let vm = makeViewModel()
        vm.composerText = "Use @bro"
        _ = try pick(capability("browser"), in: vm)
        vm.composerText += "now"
        vm.removeComposerChip(try XCTUnwrap(ComposerContextSerializer.extractChips(from: vm.draftText).first))
        XCTAssertEqual(vm.composerText, "Use now")
        vm.composerText = "Use @Browser now"
        XCTAssertEqual(vm.draftText, "Use @Browser now")
    }

    func testThreadsWithOneTitleKeepTheirOwnTargets() throws {
        let vm = makeViewModel()
        vm.composerText = "@thread:fix"
        _ = try pick(thread("t1", title: "Fix `login` flow"), in: vm)
        vm.composerText += "@thread:fix"
        let caret = try pick(thread("t2", title: "Fix `login` flow"), in: vm)
        XCTAssertEqual(vm.composerText, "@Fix 'login' flow @Fix 'login' flow (2) ")
        XCTAssertEqual(caret, vm.composerText.utf16.count)
        let records = ComposerContextSerializer.prepareForSend(text: vm.draftText).contextRecords
        XCTAssertEqual(records.map(\.threadID), ["t1", "t2"])
        XCTAssertEqual(records.map(\.title), ["Fix 'login' flow", "Fix 'login' flow"], "the number is only shown")
        vm.composerText = "@Fix 'login' flow (2) "
        XCTAssertEqual(vm.composerText, "@Fix 'login' flow (2) ")
        XCTAssertEqual(ComposerContextSerializer.prepareForSend(text: vm.draftText).contextRecords.map(\.threadID), ["t2"])
    }

    /// C-Gate P1: a send clears the draft without the editor, and the next message must not inherit its references.
    func testATypedNameAsksForNothingAfterASend() throws {
        let vm = makeViewModel()
        vm.composerText = "@bro"
        _ = try pick(capability("browser"), in: vm)
        vm.composerText += "go"
        vm.draftText = ""
        vm.composerText = "what does @Browser do?"
        XCTAssertEqual(vm.draftText, "what does @Browser do?")

        let edit = ThreadBranchState()
        edit.rewindEditedText = Self.browserLink
        edit.composerText = "@Browser a"
        edit.rewindEditedText = "Another message"
        edit.composerText = "Another message @Browser"
        XCTAssertEqual(edit.rewindEditedText, "Another message @Browser")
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
        let (client, bridge, reconnect) = try await makeOfflineClient()
        let draft = "Open \(Self.browserLink) for [Fix](goat-thread://v1/t9)"
        let entry = try await client.queueOutboxMessage(threadID: "\(Self.env)::thr", text: draft, attachments: [])
        XCTAssertEqual(ThreadUserMessageText.plain(entry.text), "Open @Browser for @Fix")
        reconnect()
        _ = try await client.retryOutboxMessage(entryID: entry.id)
        let expected = ComposerContextSerializer.prepareForSend(text: draft, currentEnvironmentID: Self.env)
        let payload = try sent("send_input", bridge)
        XCTAssertEqual(payload["text"] as? String, expected.text)
        XCTAssertEqual((payload["contextRecords"] as? [[String: Any]])?.compactMap { $0["threadId"] as? String }, ["t9"])
    }

    /// C-Gate P1: saving an edited queued message dropped the capability.
    func testAnEditedQueuedMessageKeepsItsCapability() async throws {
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
        let expected = ComposerContextSerializer.prepareForSend(text: "Open \(Self.browserLink) now").text
        XCTAssertEqual(try sent("send_input", bridge)["text"] as? String, expected)

        // One the host already holds.
        _ = try await client.editQueuedMessage(threadID: threadID, entryID: "host-1", newText: "Open \(Self.browserLink) now")
        XCTAssertEqual(try sent("edit_queued", bridge)["text"] as? String, expected)
    }

    private func newTask(_ text: String, message: String) -> NewTaskEnqueueRequest {
        NewTaskEnqueueRequest(
            threadId: "thr-\(message)", commandId: "cmd-\(message)", messageId: message, createdAt: Date(),
            environmentId: Self.env, projectId: "proj-1", cwd: nil, workspace: NewTaskWorkspaceSelection(mode: .local),
            currentCheckoutBranch: nil, configuration: ComposerConfiguration(modelID: "default"), text: text, attachments: []
        )
    }

    /// C-Gate P1: a new task that waited on the phone and was edited there started its thread with raw links.
    func testAnEditedNewTaskStartsLikeOneWrittenThatWay() async throws {
        let (client, bridge, reconnect) = try await makeOfflineClient()
        let app = "[Safari](goat-context://v1/app/com.apple.Safari)"
        let first = "Open \(Self.browserLink) and \(app) for [Fix](goat-thread://v1/t8)"
        let second = "Now open \(Self.browserLink) and \(app) for [Fix](goat-thread://v1/t9)"
        _ = try await client.enqueueNewThread(newTask(first, message: "edited"))
        _ = try await client.enqueueNewThread(newTask(second, message: "direct"))
        func queued(_ message: String) throws -> [String: Any] {
            let record = try XCTUnwrap(bridge.outboxEntries.first { $0.entryID == "new-thread-\(message)" })
            return try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(record.payloadJSON))
        }
        let entry = OutboxMessageEntry(
            id: "new-thread-edited", threadID: "\(Self.env)::thr-edited", text: try XCTUnwrap(try queued("edited")["text"] as? String),
            attachments: [], createdAt: Date()
        )
        let vm = ThreadDetailViewModel(threadID: entry.threadID, machineID: Self.env, client: client)
        vm.beginEditingQueuedMessage(entry)
        vm.draftText = vm.draftText.replacingOccurrences(of: "Open", with: "Now open").replacingOccurrences(of: "v1/t8", with: "v1/t9")
        XCTAssertTrue(vm.draftText.contains(Self.browserLink))
        let saved = await vm.saveEditedQueuedMessage()
        XCTAssertTrue(saved, vm.sendErrorMessage ?? "")

        let edited = try queued("edited"), direct = try queued("direct")
        XCTAssertEqual(edited["text"] as? String, direct["text"] as? String)
        func records(_ payload: [String: Any]) throws -> [String] {
            try XCTUnwrap(payload["contextRecords"] as? [[String: Any]]).map(LiveGoatCoreClientProjections.encodeJSON).sorted()
        }
        XCTAssertEqual(try records(edited), try records(direct))
        XCTAssertEqual(try records(edited).count, 2)
        XCTAssertEqual(edited["projectId"] as? String, "proj-1")

        // A reference taken out of the text is no longer attached.
        _ = try await client.editQueuedMessage(threadID: entry.threadID, entryID: entry.id, newText: "Nothing to open")
        XCTAssertEqual(try queued("edited")["text"] as? String, "Nothing to open")
        XCTAssertNil(try queued("edited")["contextRecords"])
        _ = try await client.editQueuedMessage(threadID: entry.threadID, entryID: entry.id, newText: "Open \(Self.browserLink)")
        _ = try bridge.cancelOutbox(entryID: "new-thread-direct")
        reconnect()
        await client.drainPendingOutbox(environmentID: Self.env)
        XCTAssertEqual(
            try sent("start_thread", bridge)["text"] as? String,
            ComposerContextWireSerializer.prepareForSend(text: "Open \(Self.browserLink)").text
        )
    }

    /// The host does not have the thread yet, so it cannot be asked to edit the message.
    func testEditingAQueuedNewTaskWhileConnectedAsksTheHostForNothing() async throws {
        let (client, bridge, reconnect) = try await makeOfflineClient()
        _ = try await client.enqueueNewThread(newTask("Before", message: "late"))
        reconnect()
        let edited = try await client.editQueuedMessage(threadID: "\(Self.env)::thr-late", entryID: "new-thread-late", newText: "After")
        XCTAssertEqual(edited.text, "After")
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "edit_queued" })
        XCTAssertNil(client.lock.withLock { client.outboxScopeByEntryID["new-thread-late"] })
    }

    func testAnUnsentTaskIsNamedByWhatWasWritten() {
        let draft = "Open \(Self.browserLink) here"
        let sent = [ComposerContextSerializer.prepareForSend(text: draft).text, ComposerContextWireSerializer.prepareForSend(text: draft).text]
        for text in [draft] + sent {
            XCTAssertEqual(ThreadUserMessageText.display(text), "Open @Browser here")
            XCTAssertEqual(PreviewGoatCoreClient.unsentThreadTitle(text: text, attachmentCount: 0), "Open @Browser here")
        }
    }

    func testStoredLinksAndEditedMessagesOpenClean() {
        let vm = makeViewModel()
        vm.draftText = "Go [@Browser](capability:browser)now"
        XCTAssertEqual(vm.composerText, "Go @Browser now")
        vm.composerText = "Go @Browser now!"
        XCTAssertEqual(ComposerContextSerializer.extractChips(from: vm.draftText).count, 1)

        let sent = ComposerContextSerializer.prepareForSend(text: "Open \(Self.browserLink) here").text
        let entry = OutboxMessageEntry(
            id: "q1", threadID: "thr", text: sent, attachments: [], createdAt: Date()
        )
        vm.beginEditingQueuedMessage(entry)
        XCTAssertEqual(vm.composerText, "Open @Browser here")
        XCTAssertEqual(ComposerContextSerializer.prepareForSend(text: vm.draftText).text, sent)
        vm.cancelEditingQueuedMessage()
        XCTAssertEqual(vm.composerText, "Go @Browser now!")

        let edit = ThreadBranchState()
        edit.rewindEditedText = ThreadUserMessageText.draft(sent)
        XCTAssertEqual(edit.composerText, "Open @Browser here")
        edit.composerText = "Open @Browser there"
        XCTAssertEqual(ComposerContextSerializer.prepareForSend(text: edit.rewindEditedText).text, sent.replacingOccurrences(of: "here\n", with: "there\n"))
    }

    func testTheNewTaskComposerShowsMentionsToo() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("b23-mention-\(UUID().uuidString)")
        addTeardownBlock { try? FileManager.default.removeItem(at: directory) }
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let flow = NewTaskFlowStore(client: PreviewGoatCoreClient(), store: store)
        store.update("d1") { $0.environmentId = "mac-studio"; $0.projectId = "proj-goat" }
        let vm = NewTaskDraftViewModel(draftId: "d1", flow: flow, onOpenThread: { _ in })
        vm.composerText = "@bro"
        _ = try pick(XCTUnwrap(NewTaskComposerTriggerLogic.capabilityCandidates().first { $0.id == "capability:browser" }), in: vm)
        vm.composerText += "@app:saf"
        _ = try pick(XCTUnwrap(NewTaskComposerTriggerLogic.appCandidates([NewTaskMentionApp(bundleID: "com.apple.Safari", name: "Safari")]).first), in: vm)
        XCTAssertEqual(vm.composerText, "@Browser @Safari ")
        XCTAssertEqual(vm.text, "\(Self.browserLink) [Safari](goat-context://v1/app/com.apple.Safari) ")
    }

    private nonisolated static func detail(_ name: String) -> URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Threads/Detail/\(name)")
    }
}
