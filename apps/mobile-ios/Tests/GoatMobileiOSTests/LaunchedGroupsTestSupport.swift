import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// A live client on a scripted connection to one host.
@MainActor
struct LaunchedHost {
    nonisolated static let env = "env-launched", node = "node-launched"
    nonisolated static let newHost = ["launch_pages/1", "launch_pages/2", "zero_idle_bootstrap/1"]

    let client: LiveGoatCoreClient
    let fake: FakeNativeClientBridge
    let socketID: String

    /// Connected. The host has not said hello.
    static func connect(preparing prepare: (LiveGoatCoreClient, FakeNativeClientBridge) -> Void = { _, _ in }) async throws -> LaunchedHost {
        let fake = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: env, nodeID: node, displayName: "Studio", remoteNoisePubB64: Data(repeating: 0x51, count: 32).base64EncodedString(),
            relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
        )])
        let client = LiveGoatCoreClient(bridge: fake, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        prepare(client, fake)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = fake.openedSockets.first { $0.nodeID == node }?.socketID ?? "sock-\(env)"
        fake.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: env, socketID: socketID, state: "connected", detail: nil)], hasMore: false
        ))
        await client.waitForDrainIdle()
        return LaunchedHost(client: client, fake: fake, socketID: socketID)
    }

    static func connect(capabilities: [String]) async throws -> LaunchedHost {
        let host = try await connect()
        await host.sayHello(capabilities)
        return host
    }

    func sayHello(_ capabilities: [String]) async {
        await emit([
            "type": "phone_hello", "host": ["id": Self.node, "name": "Studio"], "capabilities": capabilities,
            "scopes": ["orchestration:read", "orchestration:operate"],
        ])
    }

    func emit(_ frame: [String: Any]) async {
        fake.emitInboundFrame(environmentID: Self.env, socketID: socketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame))
        await client.waitForDrainIdle()
    }

    func goAway() async {
        fake.openSocketHandler = { _, _, _ in nil }
        fake.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.env, socketID: socketID, state: "closed", detail: "network-drop")], hasMore: false
        ))
        await client.waitForDrainIdle()
    }

    /// The connection the phone is opening. Nobody answers it before connectAgain().
    func dial() async -> String {
        fake.openSocketHandler = { _, _, _ in nil }
        return await withCheckedContinuation { [client] dialed in
            client.reconnectQueue.async {
                let (machine, pending) = client.lock.withLock { (client.pairedMachines[Self.env], client.pendingSocketIDByEnv[Self.env]) }
                if pending == nil, let machine { try? client.connectMachineSocket(machine) }
                dialed.resume(returning: client.lock.withLock { client.pendingSocketIDByEnv[Self.env] } ?? "")
            }
        }
    }

    /// A new connection. The host has not said hello on it.
    func connectAgain() async -> LaunchedHost {
        let next = LaunchedHost(client: client, fake: fake, socketID: await dial())
        XCTAssertFalse(next.socketID.isEmpty, "the phone opens no connection")
        fake.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.env, socketID: next.socketID, state: "connected", detail: nil)], hasMore: false
        ))
        await client.waitForDrainIdle()
        return next
    }

    static func scoped(_ id: String) -> String { HostScopedThreadID.format(environmentID: env, threadID: id) }

    static func card(_ id: String, running: Bool = false, unread: Bool = false, seq: Int = 5, launcher: String? = nil, node: String? = nil) -> [String: Any] {
        var card: [String: Any] = [
            "id": id, "kind": "thread", "title": "Thread \(id)", "status": running ? "running" : "idle", "unread": unread,
            "appliedSeq": seq, "updatedAt": "2026-12-24T08:00:00Z",
        ]
        if let launcher { card["launchedBy"] = ["kind": "launch", "threadId": launcher, "via": "thread_launch"] }
        if let node { card["machine"] = ["nodeId": node, "name": node] }
        return card
    }

    /// A job as the host sends it. Four threads.
    static func job(_ id: String, running: Int = 1, needsYou: Int = 0, unread: Int = 0) -> [String: Any] {
        ["jobId": id, "jobKey": id, "grouping": "session", "title": "Job \(id)", "active": running + needsYou > 0,
         "createdAt": "2026-12-24T07:00:00Z", "originClient": ["key": "k", "label": "Client A", "kind": "other", "transport": "mcp"],
         "updatedAt": "2026-12-24T08:00:00Z", "totalThreads": 4, "runningThreads": running, "needsYouThreads": needsYou, "doneThreads": 2,
         "failedThreads": 0, "unreadThreads": unread, "prCount": 0, "artifactCount": 0]
    }

    static func jobsFrame(_ active: [[String: Any]], past: Int = 0, changed: [String] = []) -> [String: Any] {
        ["type": "external_jobs", "subId": "j", "active": active, "activeTotal": active.count, "pastTotal": past, "archivedTotal": 0,
         "changedJobIds": changed]
    }

    static func rollups(_ owner: String, total: Int, running: Int = 0, unread: Int = 0, latestSeq: Int = 40, node: String? = nil) -> [String: Any] {
        let frame = rollups(owner, total: total, running: running, unread: unread, latestSeq: latestSeq)
        return node.map { frame.merging(["nodeId": $0]) { $1 } } ?? frame
    }

    private static func rollups(_ owner: String, total: Int, running: Int, unread: Int, latestSeq: Int) -> [String: Any] {
        ["type": "group_rollups", "subId": "cards", "epoch": "e1", "seq": 1, "reset": true, "groupCount": 1,
         "totals": ["total": total, "running": running, "needsYou": 0, "failedUnread": 0, "unread": unread],
         "rows": [["groupKey": "thread:\(owner)", "kind": "thread", "ownerThreadId": owner, "total": total, "running": running, "needsYou": 0,
                   "failedUnread": 0, "unread": unread, "latestSeq": latestSeq]]]
    }

    /// Every cards request, as `projectPage`. The first of a socket goes out as a topic, later ones as a frame.
    func cardsRequests() -> [[String: Any]] {
        let topics = fake.subscribedTopics.filter { $0.topic == "subscribe_cards" }
            .compactMap { $0.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject) }
        return (topics + frames("subscribe_cards")).compactMap { $0["projectPage"] as? [String: Any] }
    }

    func frames(_ type: String) -> [[String: Any]] {
        fake.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }.filter { $0["type"] as? String == type }
    }

    /// The request of an open sheet, once it was sent.
    func sheetRequest(after count: Int = 0) async throws -> [String: Any] {
        for _ in 0..<2_000 {
            let sent = frames("subscribe_cards").filter { ($0["subId"] as? String)?.hasPrefix(sheetPageSubId(unique: "")) == true }
            if sent.count > count { return sent[count] }
            await Task.yield()
            // discipline-allow: test-fixed-sleep bounded poll of the frames sent
            try await Task.sleep(for: .milliseconds(2))
        }
        XCTFail("The sheet sent no request")
        throw CancellationError()
    }

    func answer(_ request: [String: Any], cards: [[String: Any]], before: String?, remaining: Int) async throws {
        let subID = try XCTUnwrap(request["subId"] as? String)
        await emit(["type": "cards_changed", "subId": subID, "cards": cards])
        await emit(["type": "card_page", "subId": subID, "pages": [["before": before ?? NSNull(), "remaining": remaining] as [String: Any]]])
    }
}

/// The saved list of the fake bridge is `shellCards`.
extension FakeNativeClientBridge: NativeSavedCardsBridge {
    func savedThreadIDs(machineID: String) throws -> [String] { shellCards.filter { $0.environmentID == machineID }.map(\.threadID) }
    func removeSavedCard(threadID: String, nodeID: String?, environmentID: String, socketID: String) throws {
        shellCards.removeAll { $0.threadID == threadID && $0.environmentID == nodeID ?? environmentID }
    }
}

/// Serves scripted pages to the sheet models.
final class ScriptedGroupsClient: LaunchedGroupsClient, @unchecked Sendable {
    private let lock = NSLock()
    private var pages: [Result<LaunchedGroupPage, any Error>] = []
    private var asked: [(source: LaunchedGroupSource, cursor: String?)] = []
    private var details: [Result<String, any Error>] = []
    private var detailParams: [String] = []
    private var lists: [Result<String, any Error>] = []
    private var listed: [(environmentID: String, cursor: String?)] = []
    private var reads: [String] = []
    var readFailure: (any Error)?, readFailures: [JobReadFailure] = []
    var isReachable = true, failsWhenCancelled = false
    private var pagesByKey: [String: [LaunchedGroupPage]] = [:]
    private var parses: [(id: String, isOnMain: Bool)] = []
    /// Runs before a card is read, with its id.
    var onParse: (@Sendable (String) -> Void)?
    /// Runs while a page is on its way.
    var onLoad: (@MainActor () -> Void)?
    var jobs: [ExternalJobItem] = [], past: [PastJobsCount] = [], places = ExternalJobPlaces()
    var sources: [LaunchedGroupSource] = [ScriptedGroupsClient.source("g")]

    static func source(_ key: String, total: Int? = nil) -> LaunchedGroupSource {
        LaunchedGroupSource(environmentID: "env", nodeID: nil, includesRemote: false, kind: .group(key: key), counts: total.map { LaunchedGroupCounts(total: $0) })
    }

    var requests: [(source: LaunchedGroupSource, cursor: String?)] { lock.withLock { asked } }
    var jobRequests: [String] { lock.withLock { detailParams } }
    func queue(_ page: LaunchedGroupPage) { lock.withLock { pages.append(.success(page)) } }
    /// Only for the list with this key.
    func queue(_ page: LaunchedGroupPage, for key: String) { lock.withLock { pagesByKey[key, default: []].append(page) } }
    var parsed: [String] { lock.withLock { parses.map(\.id) } }
    var parsedOnMain: Bool { lock.withLock { parses.contains(where: \.isOnMain) } }
    func queueFailure() { lock.withLock { pages.append(.failure(GoatCoreError.rpcFailure(message: "no answer"))) } }
    func queueJob(_ detail: String) { lock.withLock { details.append(.success(detail)) } }
    func queueJobFailure() { lock.withLock { details.append(.failure(GoatCoreError.rpcFailure(message: "no answer"))) } }

    func launchPageTargets() -> [String: ThreadLaunchPageTarget] { [:] }
    func canListThreads(machineID: String) -> Bool { isReachable }
    func launchedGroupSources(threadID: String, machineID: String) -> [LaunchedGroupSource] { sources }
    func loadLaunchedGroupPage(_ source: LaunchedGroupSource, cursor: String?) async throws -> LaunchedGroupPage {
        if let onLoad { await onLoad() }
        if failsWhenCancelled { try Task.checkCancellation() }
        return try lock.withLock {
            asked.append((source, cursor))
            if case .group(let key) = source.kind, pagesByKey[key]?.isEmpty == false { return pagesByKey[key]!.removeFirst() }
            return pages.isEmpty ? LaunchedGroupPage() : try pages.removeFirst().get()
        }
    }
    func readTargets(threadIDs: [String]) -> [String: ThreadReadTarget] { [:] }
    func activeExternalJobs() -> [ExternalJobItem] { jobs }
    func pastExternalJobs() -> [PastJobsCount] { past }
    func externalJobPlaces() -> ExternalJobPlaces { places }
    var listRequests: [(environmentID: String, cursor: String?)] { lock.withLock { listed } }
    var jobReads: [String] { lock.withLock { reads } }
    func queueList(_ list: String) { lock.withLock { lists.append(.success(list)) } }
    func queueListFailure() { lock.withLock { lists.append(.failure(GoatCoreError.rpcFailure(message: "no answer"))) } }
    func loadPastExternalJobs(environmentID: String, paramsJSON: String) async throws -> String {
        try lock.withLock {
            listed.append((environmentID, LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)?["cursor"] as? String))
            return try lists.removeFirst().get()
        }
    }
    func markExternalJobRead(environmentID: String, jobID: String, seen: [ThreadReadTarget]) async throws -> [JobReadFailure] {
        lock.withLock { reads.append(jobID) }
        if let readFailure { throw readFailure }
        return readFailures
    }
    func loadExternalJob(environmentID: String, paramsJSON: String) async throws -> String {
        try lock.withLock {
            detailParams.append(paramsJSON)
            return try details.removeFirst().get()
        }
    }
    func launchedThreads(cards: [String], environmentID: String) -> [LaunchedThread] {
        cards.compactMap(LiveGoatCoreClientProjections.parseJSONObject).compactMap { card in
            guard let id = card["id"] as? String else { return nil }
            let isOnMain = Thread.isMainThread
            lock.withLock { parses.append((id, isOnMain)) }
            onParse?(id)
            return Self.thread(id, unread: card["unread"] as? Bool == true, seq: LiveGoatCoreClientProjections.uint64Value(card["appliedSeq"]) ?? 5)
        }
    }

    static func thread(_ id: String, _ status: ThreadListStatus = .ready, unread: Bool = false, seq: UInt64 = 5, at seconds: Double = 0) -> LaunchedThread {
        LaunchedThread(
            thread: ThreadSummary(
                id: id, title: "Thread \(id)", projectName: "goat", machineName: "Studio", previewText: "", runState: status.runState,
                unreadCount: unread ? 1 : 0, isPinned: false, machineID: "env", status: status,
                updatedAt: Date(timeIntervalSince1970: 1_800_000_000 + seconds)
            ),
            lifecycle: ThreadListLifecycle(), sequence: seq, read: nil
        )
    }
}
