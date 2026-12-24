import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 L5: thread subscribe replay gaps, assistant reply sanitizing, relayed machine interest and
/// thread link prompts.
@MainActor
final class Build23ThreadDetailSteerSyncTransportTests: XCTestCase {
    private static let hubID = "env-hub"
    private static let socketID = "sock-hub-1"
    private static let relayedThreadID = "goat2-remote:node-studio:thr-9"

    // MARK: - G3-11: allowReplayGap

    func testReconnectThatResumesAThreadFromACursorOffersAllowReplayGap() throws {
        let (client, bridge) = makeClient()
        client.emitInitialHostSubscriptions(environmentID: Self.hubID, socketID: Self.socketID)
        _ = try client.frames.rpcSession.registerSubscription(
            scopeID: "thread::\(Self.hubID)::thr-resume", environmentID: Self.hubID, socketID: Self.socketID,
            topic: "subscribe_thread", paramsJSON: #"{"threadId":"thr-resume"}"#,
            cursor: #"{"epoch":"ep-1","lineSeq":41}"#
        )
        client.emitInitialHostSubscriptions(environmentID: Self.hubID, socketID: "sock-hub-2")

        let resumed = threadSubscribes(bridge, threadID: "thr-resume")
        XCTAssertEqual(resumed.count, 1)
        XCTAssertEqual(resumed.last?["allowReplayGap"] as? Bool, true)
    }

    func testFreshThreadOpenAndCursorlessReplayLeaveAllowReplayGapOut() {
        let (client, bridge) = makeClient()
        client.emitInitialHostSubscriptions(environmentID: Self.hubID, socketID: Self.socketID)
        client.ensureThreadSubscribed(environmentID: Self.hubID, rawThreadID: "thr-fresh")
        client.lock.withLock { client.subscribedThreadsByEnv.removeAll() }
        client.emitInitialHostSubscriptions(environmentID: Self.hubID, socketID: "sock-hub-2")

        let sent = threadSubscribes(bridge, threadID: "thr-fresh")
        XCTAssertEqual(sent.count, 2, "one fresh open and one replay without a cursor")
        XCTAssertTrue(sent.allSatisfy { $0["allowReplayGap"] == nil })
    }

    /// The transcript is read with `read_page`, so a replay gap on `thread_caught_up` must not leave a silent hole.
    func testALatestPageThatOpensASeqGapDropsTheStaleWindowAndKeepsOlderHistoryReachable() {
        let store = ThreadHistoryPageStore()
        func page(_ seqs: ClosedRange<Int>) -> String {
            LiveGoatCoreClientProjections.encodeJSON([
                "type": "page", "threadId": "thr-gap", "hasMore": true,
                "lines": seqs.map { ["seq": $0, "type": "item.completed"] },
            ])
        }
        _ = store.mergeLatestPageParsed(scopedThreadID: "env-hub::thr-gap", pageJSON: page(1...10))
        let after = store.mergeLatestPageParsed(scopedThreadID: "env-hub::thr-gap", pageJSON: page(200...210))

        XCTAssertEqual(after.oldestSeq, 200, "lines 1...10 are dropped, so no unmarked hole sits between them")
        XCTAssertTrue(after.hasMore, "scrolling up reads the omitted range from the host")
    }

    // MARK: - G3-01 / I14: assistant reply sanitizer (ports `internal_delivery/tests_reply.rs`)

    func testReplyAfterASilentMarkerAndLeakedEchoShowsOnlyTheAnswer() throws {
        struct Vectors: Decodable { let answerAfterEcho: [[String]] }
        let url = URL(fileURLWithPath: #filePath)
            .appendingPathComponent("../../../../../packages/goat2-client/src/botNotifyDedup.parity.json")
            .standardizedFileURL
        let vectors = try JSONDecoder().decode(Vectors.self, from: Data(contentsOf: url)).answerAfterEcho
        XCTAssertGreaterThan(vectors.count, 20)
        // As in the Rust test, only the vectors that cut an echo: the reply sanitizer also strips blocks from the others.
        for vector in vectors where vector[0] != vector[1] {
            XCTAssertEqual(sanitize(vector[0]), vector[1], String(reflecting: vector[0]))
        }
        for marker in ["[SILENT]", "[SILENT] quiet", "No response."] {
            let reply = "\(marker)\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED] x\n</USER_REQUEST>\nThe build passed."
            XCTAssertEqual(sanitize(reply), "The build passed.", marker)
        }
        XCTAssertEqual(
            sanitize("NO_REPLY\r\nuser\r\n<USER_REQUEST>\r\nx\r\n</USER_REQUEST>\r\nThe build passed."),
            "The build passed."
        )
        XCTAssertEqual(
            sanitize("NO_REPLY\n[GOAT watchdog: STALLED] x\nSilent worker recap is a feature."),
            "Silent worker recap is a feature."
        )
    }

    func testMarkerProseAndFormattedSilentWordsStayAsTheyAre() {
        for text in [
            "NO_REPLY\n<USER_REQUEST> is the tag used for input.\nHere is the explanation.",
            "* [SILENT] Build failed.",
            "**[SILENT] flag** explained in one line.",
            "NO_REPLY\nuser\n[GOAT: the agent in GOAT thread \"thr_1\" sent this message, not the user.]\n\nPlease rebase.",
        ] {
            XCTAssertEqual(sanitize(text), text)
            XCTAssertEqual(sanitize(text, streaming: true), text)
        }
        let enclosed = "NO_REPLY\n<USER_REQUEST>\n[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]\nSilent worker recap (thr_1): 5 command(s).\n</USER_REQUEST>\nThe build passed."
        XCTAssertEqual(sanitize(enclosed), "The build passed.")
    }

    func testHalfStreamedEnvelopeNeverShows() {
        let answer = "빌드 확인 완료했습니다."
        let tail = "\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED] internal\n</USER_REQUEST>\n<ADDITIONAL_METADATA>now</ADDITIONAL_METADATA>"
        for length in "\nuser\n<U".count...tail.count {
            let text = answer + String(tail.prefix(length))
            XCTAssertEqual(sanitize(text, streaming: true), answer, String(reflecting: text))
        }
    }

    func testStreamedEchoNeverShowsInternalText() {
        for answer in ["The result is ready.", "NO_REPLY"] {
            let full = "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED] PrivateMarker\n</USER_REQUEST>\n\(answer)"
            for length in 1...full.count {
                let shown = sanitize(String(full.prefix(length)), streaming: true)
                XCTAssertFalse(shown.contains("PrivateMarker") || shown.contains("watchdog"), String(reflecting: shown))
                // A bare marker is hidden by the no-reply suppression rule, which is separate from this one.
                XCTAssertTrue(answer.hasPrefix(shown) || "NO_REPLY\nuser\n<".hasPrefix(shown), String(reflecting: shown))
            }
            XCTAssertEqual(sanitize(full), answer == "NO_REPLY" ? "NO_REPLY" : answer)
        }
    }

    func testReplySanitizerKeepsProseAndFencedCode() {
        let fence = "```"
        for text in [
            "<USER_REQUEST> is the element that wraps your input.\nHere is how it works.",
            "The closing tag is </remote_reports>",
            "Compare a < b\n\n\nand c.\r\nDone <",
            "Example:\n\(fence)xml\n<USER_REQUEST>\nhello\n</USER_REQUEST>\n<USER_RE\n\(fence)",
            "Streaming example:\n\(fence)xml\n<USER_RE",
            "<USER_REQUEST> wraps input.\n\(fence)xml\n</USER_REQUEST>\n\(fence)\nEnd.",
        ] {
            XCTAssertEqual(sanitize(text), text)
            XCTAssertEqual(sanitize(text, streaming: true), text)
        }
        XCTAssertEqual(
            sanitize("<remote_reports>x</remote_reports>\nAnswer.\n<remote_reports> is the wrapper.\nMore."),
            "Answer.\n<remote_reports> is the wrapper.\nMore."
        )
    }

    func testReplySanitizerStripsLeaks() {
        for (text, shown) in [
            ("Done.\n<USER_REQUEST> fix it\n</USER_REQUEST>", "Done."),
            ("Done.\n<USER_REQUEST> [GOAT watchdog: STALLED] x", "Done."),
            ("Done.\n<remote_reports>\nThread a (completed): ok</remote_reports>\nMore.", "Done.\nMore."),
            ("Done.\n</remote_reports>", "Done."),
            ("<USER_REQUEST>\n```\nlog\n</USER_REQUEST>\nMore.", "More."),
            ("Done.\nuser\n<USER_REQUEST>\nx\n</USER_REQUEST>\nuser\n<ADDIT", "Done."),
            ("<remote_reports>\nThread a (completed): ok\n</remote_reports>", ""),
        ] {
            XCTAssertEqual(sanitize(text), shown, String(reflecting: text))
        }
        // A first half tag is hidden only while more text may come.
        XCTAssertEqual(sanitize("Done.\n<USER_RE", streaming: true), "Done.")
        XCTAssertEqual(sanitize("Done.\n<USER_RE"), "Done.\n<USER_RE")
    }

    func testSpaceAfterATagIsNoProseInAnEchoAndQuotedClosingTagsDoNotEndABlock() {
        for text in [
            "Done.\nuser\n<USER_REQUEST> INTERNAL words",
            "Done.\n<USER_REQUEST>\na\n</USER_REQUEST>\n<ADDITIONAL_METADATA> INTERNAL time",
            "Done.\n<USER_REQUEST>a</USER_REQUEST>\n\nuser\n<ADDITIONAL_METADATA> INTERNAL",
        ] {
            XCTAssertEqual(sanitize(text), "Done.", String(reflecting: text))
            XCTAssertEqual(sanitize(text, streaming: true), "Done.", String(reflecting: text))
        }
        for text in [
            "Answer.\n<USER_REQUEST>\nfix the </USER_REQUEST> parser INTERNAL\n</USER_REQUEST>",
            "Answer.\n<USER_REQUEST>\nExample:\n```xml\n</USER_REQUEST>\n```\nINTERNAL rest\n</USER_REQUEST>",
        ] {
            XCTAssertEqual(sanitize(text), "Answer.", String(reflecting: text))
        }
        let answer = "Run this:\n```\nmake\n```"
        XCTAssertEqual(sanitize("<USER_REQUEST>\n```\nlog\n</USER_REQUEST>\n\(answer)"), answer)
    }

    func testAnswerAfterAnEchoKeepsItsOwnTagsAndCode() {
        let quoted = "The leaked format is:\n<USER_REQUEST>...\nThat is the whole answer."
        XCTAssertEqual(sanitize("NO_REPLY\n<user_input>x</user_input>\n\(quoted)"), quoted)
        XCTAssertEqual(sanitize("NO_REPLY\n<USER_REQUEST>\n```\ncode\n```</USER_REQUEST>\nFinal answer."), "Final answer.")
        XCTAssertEqual(
            sanitize("Start.\n<USER_REQUEST>\n```\ncode\n```</USER_REQUEST>\nFinal answer."),
            "Start.\nFinal answer."
        )
    }

    /// 40,000 lines: a scan to the end for every tag or fence would read hundreds of millions of lines.
    func testManyUnclosedTagsAndFencesScanEachLineOnce() {
        let started = Date()
        let unclosedTags = String(repeating: "<USER_REQUEST> is a tag.\n", count: 40_000) + "End."
        XCTAssertEqual(sanitize(unclosedTags), unclosedTags)
        let closedTags = String(repeating: "<USER_REQUEST>x</USER_REQUEST>\n", count: 40_000) + "End."
        XCTAssertEqual(sanitize(closedTags), "End.")
        let unclosedFences = String(repeating: "<USER_REQUEST>\n```xml\nx\n</USER_REQUEST>\n", count: 20_000) + "End."
        XCTAssertEqual(sanitize(unclosedFences), "End.")
        let open = "Start.\n<USER_REQUEST>\n" + String(repeating: "```\nx\n```\n", count: 20_000)
        XCTAssertEqual(sanitize(open), "Start.")
        XCTAssertEqual(sanitize(open + "</USER_REQUEST>\nAnswer"), "Start.\nAnswer")
        XCTAssertLessThan(Date().timeIntervalSince(started), 60)
    }

    // MARK: - I07: relayed machine interest

    func testOpeningARelayedThreadRaisesItsMachineInterestAndClosingReleasesIt() async throws {
        let (client, bridge) = makeClient()
        let screen = ThreadScreenFocusState(claims: ThreadFocusSurfaceClaims())
        let thread = viewModel(client, Self.relayedThreadID)

        screen.gain(viewModel: thread, isDraft: false, landAtLatest: {})
        await waitUntil("interest raised") { self.interest(bridge).count == 2 }
        XCTAssertEqual(interest(bridge), ["open_machine node-studio", "set_machine_interest node-studio visible"])
        XCTAssertEqual(bridge.rawFramesSent.first?.socketID, Self.socketID)

        screen.lose()
        await waitUntil("interest released") { self.interest(bridge).count == 3 }
        XCTAssertEqual(interest(bridge).last, "set_machine_interest node-studio summary")
    }

    func testALocalThreadSendsNoMachineInterest() async throws {
        let (client, bridge) = makeClient()
        let screen = ThreadScreenFocusState(claims: ThreadFocusSurfaceClaims())
        screen.gain(viewModel: viewModel(client, "thr-local"), isDraft: false, landAtLatest: {})
        try await Task.sleep(for: .milliseconds(200))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        screen.lose()
        XCTAssertEqual(interest(bridge), [])
    }

    func testTwoScreensOnOneMachineShareTheInterestAndAThreadChangeMovesIt() async throws {
        let (client, bridge) = makeClient()
        let claims = ThreadFocusSurfaceClaims()
        let first = ThreadScreenFocusState(claims: claims), second = ThreadScreenFocusState(claims: claims)
        first.gain(viewModel: viewModel(client, Self.relayedThreadID), isDraft: false, landAtLatest: {})
        await waitUntil("interest raised") { self.interest(bridge).count == 2 }
        second.gain(viewModel: viewModel(client, "goat2-remote:node-studio:thr-10"), isDraft: false, landAtLatest: {})
        try await Task.sleep(for: .milliseconds(200))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        first.lose()
        try await Task.sleep(for: .milliseconds(100))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        XCTAssertEqual(interest(bridge).count, 2, "the second screen still holds the machine")

        second.threadChanged(viewModel(client, "goat2-remote:node-mini:thr-1"))
        await waitUntil("interest moved") { self.interest(bridge).count == 5 }
        XCTAssertEqual(interest(bridge).suffix(3), [
            "set_machine_interest node-studio summary",
            "open_machine node-mini",
            "set_machine_interest node-mini visible",
        ])
        second.threadChanged(viewModel(client, "thr-local"))
        await waitUntil("interest released") { self.interest(bridge).count == 6 }
        XCTAssertEqual(interest(bridge).last, "set_machine_interest node-mini summary")
    }

    func testABackgroundedAppReleasesTheMachineUntilItReturns() async throws {
        let (client, bridge) = makeClient()
        let screen = ThreadScreenFocusState(claims: ThreadFocusSurfaceClaims())
        let thread = viewModel(client, Self.relayedThreadID)
        screen.gain(viewModel: thread, isDraft: false, landAtLatest: {})
        await waitUntil("interest raised") { self.interest(bridge).count == 2 }

        screen.appLeft()
        // A live update can still reach the screen while the app is in the background.
        screen.shellChanged(thread)
        try await Task.sleep(for: .milliseconds(200))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        XCTAssertEqual(interest(bridge).dropFirst(2), ["set_machine_interest node-studio summary"])

        screen.appReturned(thread)
        await waitUntil("interest raised again") { self.interest(bridge).count == 5 }
        XCTAssertEqual(interest(bridge).last, "set_machine_interest node-studio visible")
        screen.lose()
    }

    func testAReconnectRaisesTheHeldMachineAgainOnTheNewSocket() async throws {
        let (client, bridge) = makeClient()
        let screen = ThreadScreenFocusState(claims: ThreadFocusSurfaceClaims())
        screen.gain(viewModel: viewModel(client, Self.relayedThreadID), isDraft: false, landAtLatest: {})
        await waitUntil("interest raised") { self.interest(bridge).count == 2 }

        client.handlePhoneHelloConnected(environmentID: Self.hubID, socketID: "sock-hub-2")
        let onNewSocket = bridge.rawFramesSent.filter { $0.socketID == "sock-hub-2" && $0.text.contains("machine") }
        XCTAssertEqual(onNewSocket.count, 2, "open_machine and the level go to the new socket")
        screen.lose()
    }

    // MARK: - G3-09: thread link prompt

    func testAThreadLinkPromptOpensTheThreadWithThePromptInItsDraft() async throws {
        let navigator = makeNavigator()
        let store = makeDraftStore()
        let url = try XCTUnwrap(URL(string: "goat2://threads/env-1/thr-9?prompt=Fix+the%0Abuild"))
        let ref = GoatThreadRef(environmentId: "env-1", threadId: "thr-9")
        XCTAssertEqual(GoatDeepLink.parse(url), .threadPrompt(ref, .success(LinkedPrompt(text: "Fix the\nbuild", hiddenCharacters: 0))))

        XCTAssertTrue(navigator.open(url: url, draftStore: store))
        XCTAssertEqual(navigator.path, [.thread(.existing(ref))])
        let key = ComposerDraftStore.key(environmentID: "env-1", threadID: "thr-9")
        await waitUntil("draft prefilled") { store.draft(for: key)?.text == "Fix the\nbuild" }
    }

    func testAThreadLinkPromptNeverOverwritesWhatThePersonTyped() async throws {
        let navigator = makeNavigator()
        let store = makeDraftStore()
        let key = ComposerDraftStore.key(environmentID: "env-1", threadID: "thr-9")
        store.setDraft("my own words", attachments: [], for: key)
        ThreadLinkedPromptNotices.shared.clear(key)

        navigator.open(url: try XCTUnwrap(URL(string: "goat2://threads/env-1/thr-9?prompt=linked")), draftStore: store)
        await waitUntil("the linked prompt was handled") { ThreadLinkedPromptNotices.shared.byDraftKey[key] != nil }

        XCTAssertEqual(store.draft(for: key)?.text, "my own words")
    }

    /// A cold launch opens the link before the drafts file is read.
    func testAThreadLinkPromptWaitsForTheStoredDraftToLoad() async throws {
        let fileURL = temporaryDirectory().appendingPathComponent("drafts.json")
        let key = ComposerDraftStore.key(environmentID: "env-1", threadID: "thr-9")
        let earlier = ComposerDraftStore(fileURL: fileURL, scheduler: { _, work in work() })
        earlier.setDraft("typed yesterday", attachments: [], for: key)
        earlier.flush()

        let store = ComposerDraftStore(fileURL: fileURL)
        ThreadLinkedPromptNotices.shared.clear(key)
        makeNavigator().open(url: try XCTUnwrap(URL(string: "goat2://threads/env-1/thr-9?prompt=linked")), draftStore: store)
        await waitUntil("the linked prompt was handled") { ThreadLinkedPromptNotices.shared.byDraftKey[key] != nil }

        XCTAssertEqual(store.draft(for: key)?.text, "typed yesterday")
    }

    func testAnAlreadyOpenThreadShowsTheLinkedPromptWithoutSendingIt() async throws {
        let (client, bridge) = makeClient()
        let store = makeDraftStore()
        let open = ThreadDetailViewModel(threadID: "thr-9", machineID: Self.hubID, client: client, draftStore: store)

        makeNavigator().open(url: try XCTUnwrap(URL(string: "goat2://threads/\(Self.hubID)/thr-9?prompt=linked")), draftStore: store)
        await waitUntil("composer shows the prompt") { open.draftText == "linked" }

        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "send_input" })
    }

    func testThreadLinkPromptRulesMatchReactNative() throws {
        let ref = GoatThreadRef(environmentId: "env-1", threadId: "thr-9")
        func parse(_ string: String) throws -> GoatDeepLink? { GoatDeepLink.parse(try XCTUnwrap(URL(string: string))) }
        XCTAssertEqual(try parse("goat2://threads/env-1/thr-9?prompt=%20%20"), .detail(.thread(.existing(ref))))
        XCTAssertEqual(
            try parse("https://app.goat.si/threads/env-1/thr-9?prompt=a%0Ab"),
            .threadPrompt(ref, .success(LinkedPrompt(text: "a\nb", hiddenCharacters: 0)))
        )
        XCTAssertNil(try parse("https://evil.test/threads/env-1/thr-9?prompt=a"))
        guard case .threadPrompt(ref, .failure) = try parse("goat2://threads/env-1/thr-9?prompt=%E2%80%8B") else {
            return XCTFail("a prompt of hidden characters opens the thread and carries the refusal")
        }
        let long = String(repeating: "a", count: 8_001)
        guard case .threadPrompt(ref, .failure) = try parse("goat2://threads/env-1/thr-9?prompt=\(long)") else {
            return XCTFail("a prompt over 8,000 characters is refused")
        }
        guard case .promptLink = try parse("goat2://new?prompt=hello") else {
            return XCTFail("a new-thread prompt link is unchanged")
        }
    }

    // MARK: - Helpers

    private func sanitize(_ text: String, streaming: Bool = false) -> String {
        ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(text, streaming: streaming)
    }

    private func makeClient() -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.b23.l5.\(UUID().uuidString)")
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubID, nodeID: "node-hub", displayName: "Hub Mac",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.example"], direct: [], hostAddress: "100.64.0.23", routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false,
            hotShellStore: .inMemory(), cardCursorStore: .inMemory()
        )
        client.lock.withLock {
            client.socketIDByEnv[Self.hubID] = Self.socketID
            client.connectionStatusByEnv[Self.hubID] = .online
        }
        return (client, bridge)
    }

    private func viewModel(_ client: LiveGoatCoreClient, _ threadID: String) -> ThreadDetailViewModel {
        ThreadDetailViewModel(threadID: threadID, machineID: Self.hubID, client: client)
    }

    private func threadSubscribes(_ bridge: FakeNativeClientBridge, threadID: String) -> [[String: Any]] {
        bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" }
            .compactMap { $0.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject) }
            .filter { $0["threadId"] as? String == threadID }
    }

    /// The machine interest frames in send order, as "type node [level]".
    private func interest(_ bridge: FakeNativeClientBridge) -> [String] {
        bridge.rawFramesSent.compactMap { frame in
            guard let root = LiveGoatCoreClientProjections.parseJSONObject(frame.text),
                  let type = root["type"] as? String, type == "open_machine" || type == "set_machine_interest",
                  let node = (root["machine"] as? [String: Any])?["nodeId"] as? String else { return nil }
            return [type, node, root["level"] as? String].compactMap { $0 }.joined(separator: " ")
        }
    }

    private func makeNavigator() -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        registry.register(.thread) { route in Text(route.name.rawValue) }
        let navigator = GoatNavigator(
            registry: registry,
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { XCTFail("unregistered \($0.name.rawValue)") }
        )
        navigator.linkSchemes = ["goat2"]
        return navigator
    }

    private func temporaryDirectory() -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("b23-l5-\(UUID().uuidString)", isDirectory: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        return url
    }

    private func makeDraftStore() -> ComposerDraftStore {
        ComposerDraftStore(fileURL: temporaryDirectory().appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
    }

    private func waitUntil(_ what: String, _ condition: () -> Bool) async {
        let deadline = Date().addingTimeInterval(3)
        while !condition(), Date() < deadline {
            try? await Task.sleep(for: .milliseconds(10))  // discipline-allow: test-fixed-sleep bounded poll
        }
        XCTAssertTrue(condition(), what)
    }
}
