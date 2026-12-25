import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// A machine on a slow link: `read_page` is answered only when the test says so, saved pages live in a store that outlives the
/// client, and every frame that leaves the phone is kept in order.
final class SlowNetBridge: NativeClientBridgeProtocol, NativeThreadBaselineCacheBridge, NativeTopicSubscriptionIDBridge, @unchecked Sendable {
    struct Sent: Equatable {
        let kind: String
        let params: String
        var cursor: String?
        func value(_ key: String) -> Any? { LiveGoatCoreClientProjections.parseJSONObject(params)?[key] }
    }

    let inner = FakeNativeClientBridge()
    let core = LinkCoreDouble()
    private let lock = NSLock()
    private var storedSent: [Sent] = []
    private var storedPages: [String: NativeThreadBaselineRecord] = [:]
    private var storedAnswersPages = true
    private var storedHoldsOlder = false
    private var storedLines: [[String: Any]] = []
    private var storedHeld: [(requestID: String, params: String)] = []
    private var storedUnsubscribed: [String] = []

    private var storedRaw: [String] = []
    private var storedOrder: [String] = []
    private var storedFeeds: [String] = []
    private var storedLiveText: String?
    private var storedNamesFeeds = false

    /// Surface claims and thread feeds in the order they left the phone.
    var order: [String] { lock.withLock { storedOrder } }
    func clearOrder() { lock.withLock { storedOrder = [] } }
    /// The thread feeds the machine still sends, by the text they were opened with. The Rust client ends all feeds of one text.
    var openThreadFeeds: [String] { lock.withLock { storedFeeds } }
    /// The machine ended every feed on its own.
    func endFeedsOnTheMachine() { lock.withLock { storedFeeds = [] } }
    /// The reply text the Rust client holds for the thread on screen.
    var liveText: String? {
        get { lock.withLock { storedLiveText } }
        set { lock.withLock { storedLiveText = newValue } }
    }
    /// The Rust client says which subscription a feed got: "feed-1" for the first thread feed.
    var namesFeeds: Bool {
        get { lock.withLock { storedNamesFeeds } }
        set { lock.withLock { storedNamesFeeds = newValue } }
    }

    /// Frames sent as they are, such as `resync_item`.
    var rawTexts: [String] { lock.withLock { storedRaw } }
    var sent: [Sent] { lock.withLock { storedSent } }
    var pages: [Sent] { sent.filter { $0.kind == "read_page" } }
    /// The newest pages asked for, without older ones and the one-line probe.
    var newestPages: [Sent] {
        pages.filter {
            ($0.value("before") as? NSNumber)?.int64Value == LiveGoatCoreClientProjections.maxSafeWireInteger && ($0.value("limit") as? Int) != 1
        }
    }
    var subscribed: [Sent] { sent.filter { $0.kind == "subscribe_thread" } }
    var unsubscribed: [String] { lock.withLock { storedUnsubscribed } }
    var answersPages: Bool {
        get { lock.withLock { storedAnswersPages } }
        set { lock.withLock { storedAnswersPages = newValue } }
    }

    /// Leaves requests for older lines waiting while the newest page is answered.
    var holdsOlderPages: Bool {
        get { lock.withLock { storedHoldsOlder } }
        set { lock.withLock { storedHoldsOlder = newValue } }
    }

    /// The thread's whole log on the machine.
    func setLog(_ lines: [[String: Any]]) { lock.withLock { storedLines = lines } }

    func savePage(_ threadID: String, _ payloadJSON: String) {
        lock.withLock { storedPages["env-1:\(threadID)"] = .init(scopeKey: "env-1:\(threadID)", seq: 1, payloadJSON: payloadJSON) }
    }

    func savedPage(_ threadID: String) -> String? { lock.withLock { storedPages["env-1:\(threadID)"]?.payloadJSON } }

    /// Answers the requests that were left waiting.
    func answerHeldPages() {
        let held = lock.withLock { () -> [(requestID: String, params: String)] in defer { storedHeld = [] }; return storedHeld }
        for request in held { answer(request.requestID, request.params) }
    }

    private func answer(_ requestID: String, _ params: String) {
        let asked = LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:]
        let before = (asked["before"] as? NSNumber)?.int64Value ?? .max, limit = (asked["limit"] as? Int) ?? 100
        let older = lock.withLock { storedLines }.filter { (($0["seq"] as? Int).map(Int64.init) ?? 0) < before }
        let page: [String: Any] = [
            "type": "page", "threadId": asked["threadId"] ?? "", "lines": Array(older.suffix(limit)), "hasMore": older.count > limit,
        ]
        inner.triggerWake(with: NativeChangeBatch(changes: [.rpcResponseReceived(
            environmentID: "env-1", requestID: requestID, ok: true, resultJSON: LiveGoatCoreClientProjections.encodeJSON(page),
            errorCode: nil, errorMessage: nil
        )], hasMore: false))
    }

    func sendRpcRequest(
        socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?
    ) throws -> String {
        lock.withLock { storedSent.append(Sent(kind: method, params: paramsJSON)) }
        guard method == "read_page", inner.rpcStructuredResponder == nil else {
            return try inner.sendRpcRequest(
                socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON,
                clientRequestID: clientRequestID, timeoutMs: timeoutMs
            )
        }
        let requestID = "page-\(UUID().uuidString)"
        let before = (LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)?["before"] as? NSNumber)?.int64Value
        let holds = holdsOlderPages && before != LiveGoatCoreClientProjections.maxSafeWireInteger
        if answersPages, !holds { answer(requestID, paramsJSON) } else { lock.withLock { storedHeld.append((requestID, paramsJSON)) } }
        return requestID
    }

    func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
        lock.withLock {
            storedSent.append(Sent(kind: topic, params: paramsJSON ?? "{}", cursor: cursor))
            guard topic == "subscribe_thread" else { return }
            storedOrder.append(topic)
            storedFeeds.append(paramsJSON ?? "{}")
        }
        try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
    }

    func recordUnsubscribe(topic: String, paramsJSON: String?) {
        lock.withLock {
            storedUnsubscribed.append("\(topic) \(paramsJSON ?? "")")
            storedOrder.append("un\(topic)")
            storedFeeds.removeAll { $0 == paramsJSON }
        }
    }

    // MARK: Saved pages

    func subscriptionID(environmentID: String, topic: String, paramsJSON: String?) -> String? {
        lock.withLock { storedNamesFeeds ? "feed-\(storedSent.filter { $0.kind == "subscribe_thread" }.count)" : nil }
    }

    func threadBaselineScopeKey(environmentID: String, threadID: String) -> String { "\(environmentID):\(threadID)" }
    func loadThreadBaseline(environmentID: String, threadID: String) throws -> NativeThreadBaselineRecord? {
        lock.withLock { storedPages["\(environmentID):\(threadID)"] }
    }
    func saveThreadBaseline(environmentID: String, threadID: String, seq: UInt64, payloadJSON: String, essential: Bool) throws {
        let key = "\(environmentID):\(threadID)"
        lock.withLock { storedPages[key] = .init(scopeKey: key, seq: seq, payloadJSON: payloadJSON) }
    }
    func removeThreadBaseline(environmentID: String, threadID: String) throws {
        lock.withLock { _ = storedPages.removeValue(forKey: "\(environmentID):\(threadID)") }
    }

    // MARK: Forwarding

    func syncSupervisorTick(nowMs: UInt64) { core.note("tick") }

    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
    func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
    func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
    func setActiveSurface(_ surface: NativeClientSurface) {
        lock.withLock { storedOrder.append("surface") }
        inner.setActiveSurface(surface)
    }
    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
    func canonicalMethodName(_ method: String) -> String { method }
    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
        try inner.openManagedSocket(environmentID: environmentID, request: request)
    }
    func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
    func sendRawText(socketID: String, text: String) throws {
        lock.withLock { storedRaw.append(text) }
        try inner.sendRawText(socketID: socketID, text: text)
    }
    func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
    func phoneIdentity(fromNoiseKeyB64 key: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: key) }
    func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
    func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
    }
    func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
        try inner.queryShellCards(environmentID: environmentID, limit: limit)
    }
    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try inner.listActivityItems(environmentID: environmentID) }
    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { liveText }
    func enqueueOutbox(
        entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String,
        attachmentPaths: [String]
    ) throws -> NativeOutboxEntryRecord {
        try inner.enqueueOutbox(
            entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind,
            payloadJSON: payloadJSON, attachmentPaths: attachmentPaths
        )
    }
    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
        try inner.listOutbox(environmentID: environmentID, scopeID: scopeID)
    }
    func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
    func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
    func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
    func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
        try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs)
    }
    func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
    func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
    func trimMemory() -> NativeTrimReport { inner.trimMemory() }
    func penHttpUpload(
        request: PenHttpUploadRequest, progress: @escaping @Sendable (_ bytesSent: UInt64, _ totalBytes: UInt64) -> Void
    ) async throws -> PenHttpUploadResponse {
        try await inner.penHttpUpload(request: request, progress: progress)
    }
    func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
    func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
        inner.setSocketCloseDetailHandler(handler)
    }
}

/// One paired machine, "Studio", and its thread "Fix login".
@MainActor
struct SlowNetHost {
    static let threadID = "env-1::thr-1"
    let client: LiveGoatCoreClient
    let bridge: SlowNetBridge
    private(set) var socketID = ""

    init(connected: Bool = true) async throws {
        bridge = SlowNetBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-1", nodeID: "node-1", displayName: "Studio",
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        if !connected { bridge.inner.openSocketHandler = { _, _, _ in nil } }
        client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        slowNetShortTimings(client)
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()
        socketID = bridge.inner.openedSockets.last?.socketID ?? ""
        guard connected else { return }
        emit(["type": "phone_hello", "environmentId": "env-1", "nodeId": "node-1", "label": "Studio", "scopes": ["orchestration:read"]])
        sendCard()
    }

    func emit(_ frame: [String: Any]) {
        bridge.inner.emitInboundFrame(environmentID: "env-1", socketID: socketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame))
    }

    /// Answers the open questions for a sign of life, each with its own number.
    func answerProbes() {
        for subID in bridge.rawTexts.compactMap(probeSubID(ofQuestion:)) { emit(["type": "host_status", "subId": subID]) }
    }

    func sendCard(_ extra: [String: Any] = [:], thread: String = "thr-1") {
        let card: [String: Any] = [
            "id": thread, "title": "Fix login", "status": "idle", "appliedSeq": 9,
            "updatedAt": "2026-12-22T01:00:05Z", "createdAt": "2026-12-22T01:00:00Z",
        ]
        emit(["type": "card_changed", "subId": "cards", "card": card.merging(extra) { _, new in new }])
    }

    func screen(_ threadID: String = SlowNetHost.threadID) -> ThreadDetailViewModel {
        let screen = ThreadDetailViewModel(threadID: threadID, machineID: "env-1", client: client)
        slowNetSeed(screen)
        return screen
    }

    func socketState(_ state: String, socketID: String? = nil) async {
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(
            environmentID: "env-1", socketID: socketID ?? self.socketID, state: state, detail: state == "connected" ? nil : "1006"
        )], hasMore: false))
        await client.waitForDrainIdle()
    }

    // MARK: Log lines

    static func message(_ seq: Int, _ text: String? = nil, user: Bool = false) -> [String: Any] {
        ["v": 1, "seq": seq, "type": "item.completed", "at": "2026-12-22T01:00:00Z", "runId": "r1", "item": [
            "id": "m\(seq)", "type": user ? "user_message" : "assistant_message", "messageId": "m\(seq)", "text": text ?? "Message \(seq)",
        ]]
    }

    static func messages(_ range: ClosedRange<Int>) -> [[String: Any]] { range.map { message($0) } }

    static func approval(_ seq: Int) -> [String: Any] {
        ["v": 1, "seq": seq, "type": "request.opened", "at": "2026-12-22T01:00:00Z", "requestId": "req-1", "runId": "r1", "kind": "approval",
         "summary": "Run make clean"]
    }

    static func page(_ lines: [[String: Any]], hasMore: Bool = false) -> String {
        LiveGoatCoreClientProjections.encodeJSON(["type": "page", "threadId": "thr-1", "lines": lines, "hasMore": hasMore])
    }
}

/// The number of a question for a sign of life. The host repeats it in its answer.
func probeSubID(ofQuestion text: String) -> String? {
    guard let asked = LiveGoatCoreClientProjections.parseJSONObject(text), asked["type"] as? String == "subscribe_host_status",
          let subID = asked["subId"] as? String, subID.hasPrefix("probe-fg-") else { return nil }
    return subID
}

extension XCTestCase {
    /// Polls until `condition` holds, up to 10 s.
    @MainActor
    func eventually(_ what: String, file: StaticString = #filePath, line: UInt = #line, _ condition: @MainActor () -> Bool) async {
        for _ in 0..<1_000 {
            if condition() { return }
            try? await Task.sleep(for: .milliseconds(10))  // discipline-allow: test-fixed-sleep bounded poll
        }
        XCTFail("\(what) did not happen", file: file, line: line)
    }
}
