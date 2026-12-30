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

    // MARK: - Helpers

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
