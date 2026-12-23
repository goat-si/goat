import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// A phone paired to a hub, and a thread on a computer behind that hub. `lines` is the log the hub reads for it.
@MainActor
final class Build27InboxHost {
    nonisolated static let hubEnv = "env-b27-hub"
    nonisolated static let hubNode = "node-b27-hub"
    nonisolated static let workerNode = "node-b27-macmini"
    nonisolated static let thread = "thr-worker"

    final class Server: @unchecked Sendable {
        private let lock = NSLock()
        private var _lines: [[String: Any]] = []
        private var _older: [[String: Any]] = []
        private var _readFails = false
        private var _answer: (ok: Bool, code: String?, message: String?) = (true, nil, nil)
        var lines: [[String: Any]] { get { lock.withLock { _lines } } set { lock.withLock { _lines = newValue } } }
        /// Lines before the newest page.
        var older: [[String: Any]] { get { lock.withLock { _older } } set { lock.withLock { _older = newValue } } }
        var readFails: Bool { get { lock.withLock { _readFails } } set { lock.withLock { _readFails = newValue } } }
        func answerWith(ok: Bool, code: String? = nil, message: String? = nil) { lock.withLock { _answer = (ok, code, message) } }

        func respond(_ method: String, _ paramsJSON: String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) {
            lock.withLock {
                switch method {
                case "read_page":
                    if _readFails { return (false, nil, "500", "The computer did not answer.") }
                    let before = (LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)?["before"] as? NSNumber)?.uint64Value ?? .max
                    let isOlder = before < 1_000_000
                    let page: [String: Any] = ["threadId": Build27InboxHost.thread, "lines": isOlder ? _older : _lines, "hasMore": !isOlder && !_older.isEmpty]
                    return (true, LiveGoatCoreClientProjections.encodeJSON(["page": page]), nil, nil)
                case "resolve_request", "answer_secret_request", "handoff_take_over":
                    return (_answer.ok, _answer.ok ? "{}" : nil, _answer.code, _answer.message)
                default:
                    return (true, "{}", nil, nil)
                }
            }
        }
    }

    let client: LiveGoatCoreClient
    let bridge: FakeNativeClientBridge
    let server = Server()
    private let socketID: String

    init(scopes: [String] = ["orchestration:read", "orchestration:operate"]) async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: Self.hubEnv, nodeID: Self.hubNode, displayName: "Home Hub",
            remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(), relays: ["wss://relay.goat.si"], direct: [],
            hostAddress: "wss://relay.goat.si", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
        )])
        client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        self.bridge = bridge
        _ = try await client.loadWorkspaceSnapshot()
        socketID = bridge.openedSockets.first { $0.nodeID == Self.hubNode }?.socketID ?? "sock-\(Self.hubEnv)"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnv, socketID: socketID, state: "connected", detail: nil)], hasMore: false
        ))
        await client.waitForDrainIdle()
        let server = server
        bridge.rpcStructuredResponder = { server.respond($0, $1) }
        await emit(["type": "phone_hello", "environmentId": Self.hubEnv, "nodeId": Self.hubNode, "label": "Home Hub",
                    "trustLevel": "owner", "platform": "darwin", "scopes": scopes])
    }

    func emit(_ frame: [String: Any]) async {
        bridge.emitInboundFrame(environmentID: Self.hubEnv, socketID: socketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame))
        await client.waitForDrainIdle()
    }

    /// Sends the hub's Inbox and returns its only item.
    func list(_ wire: [String: Any]) async throws -> InboxDecisionItem {
        await emit(["type": "inbox", "items": [wire]])
        return try XCTUnwrap(client.frames.liveInboxItems(environmentID: Self.hubEnv).first)
    }

    /// What the hub makes of another computer's open request: its kind and words, and an id of its own (feeds_inbox.rs).
    nonisolated static func summary(_ kind: String, _ title: String, at: String = "2026-12-23T08:00:00Z") -> [String: Any] {
        let isDecision = kind == "decision"
        return [
            "id": "\(isDecision ? "decision" : "pending"):\(thread):remote-\(workerNode)-\(kind)", "source": isDecision ? "decision" : "pending_request",
            "kind": kind, "status": "open", "truncated": true, "title": title, "context": "", "options": [[String: Any]](),
            "machine": ["nodeId": workerNode, "name": "macmini"], "from": ["threadId": thread, "threadTitle": "Nightly build"],
            "createdAt": at, "updatedAt": at,
        ]
    }

    /// An open request as the thread's own log has it.
    nonisolated static func opened(_ seq: Int, _ id: String, _ kind: String, _ summary: String, _ extra: [String: Any] = [:]) -> [String: Any] {
        ["seq": seq, "at": "2026-12-23T08:00:0\(seq % 10)Z", "type": "request.opened", "requestId": id, "kind": kind, "summary": summary]
            .merging(extra) { $1 }
    }

    nonisolated static func resolved(_ seq: Int, _ id: String) -> [String: Any] {
        ["seq": seq, "at": "2026-12-23T08:01:00Z", "type": "request.resolved", "requestId": id, "outcome": "accept"]
    }

    func answers(_ method: String = "resolve_request") -> [(params: [String: Any], key: String?)] {
        bridge.recordedRPCs.filter { $0.method == method }.map {
            (LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) ?? [:], $0.clientRequestID)
        }
    }

    var routes: InboxRoutes {
        let client = client
        return InboxRoutes(
            openDecisionInbox: nil, openMachines: nil, openAddEnvironment: nil, openThread: { _, _ in }, machineFilterID: { nil },
            answerUserInput: { try await client.answerDecision(decisionID: $0, answers: $1) },
            answerSecretRequest: { try await client.answerSecretRequest(decisionID: $0, submission: $1) },
            respondHandoff: { try await client.respondHandoff(decisionID: $0, response: $1) },
            openHandoff: { try await client.openHandoff(decisionID: $0) }
        )
    }
}
