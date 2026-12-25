import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// A computer behind a Hub with one bot chat. It answers read_page from its log, as the host does, and refuses what the host refuses
/// on a phone connection.
final class Build31BotHost: @unchecked Sendable {
    static let botID = "env-home::goat", chatID = "bot-chat"
    static let refusal = "this command is not allowed on a phone connection"
    private static let status = #"{"type":"host_status","subId":"hs","poolOwner":{"v":1,"phase":"ready","clusterId":"cl-1","nodeId":"env-home","generation":"1","rosterRevision":"1","roster":{"main":"goat"}},"poolMain":{"nodeId":"env-home","botId":"goat"}}"#

    private let lock = NSLock()
    private var storedLines: [[String: Any]] = []
    private var storedCalls: [(method: String, params: [String: Any])] = []
    private var storedPageTaken: (@Sendable () -> Void)?
    private var storedIsAlive = true
    let bridge = FakeNativeClientBridge()

    /// A computer that works says so when the phone asks, however long a test takes on a busy Mac. False: its connection is dead.
    var isAlive: Bool {
        get { lock.withLock { storedIsAlive } }
        set { lock.withLock { storedIsAlive = newValue } }
    }
    var lines: [[String: Any]] {
        get { lock.withLock { storedLines } }
        set { lock.withLock { storedLines = newValue } }
    }
    var reads: [[String: Any]] { lock.withLock { storedCalls.filter { $0.method == "read_page" }.map(\.params) } }
    /// Runs once, after the next page was taken from the log and before the phone gets it.
    var onNextPageTaken: (@Sendable () -> Void)? {
        get { lock.withLock { storedPageTaken } }
        set { lock.withLock { storedPageTaken = newValue } }
    }
    var refused: [String] { lock.withLock { storedCalls.filter { $0.method == "list_bots" && $0.params["machine"] == nil }.map(\.method) } }

    func sent(_ method: String) -> Bool { lock.withLock { storedCalls.contains { $0.method == method } } }

    /// One question, its tool calls, the reply, and the copy of the reply that the host writes for the person.
    static func turn(_ number: Int, from seq: Int, tools: Int = 10, isFinished: Bool = true) -> [[String: Any]] {
        var seq = seq, lines: [[String: Any]] = []
        let start = Date(timeIntervalSince1970: 1_766_000_000 + Double(number) * 600)
        func add(_ line: [String: Any]) {
            var line = line
            line["v"] = 1
            line["seq"] = seq
            line["at"] = start.addingTimeInterval(Double(lines.count)).ISO8601Format()
            lines.append(line)
            seq += 1
        }
        let run = "run-\(number)"
        add(["type": "input.accepted", "inputId": "in-\(number)", "from": ["kind": "user"], "text": "Q\(number)", "startsRun": true])
        add(["type": "run.started", "runId": run, "inputIds": ["in-\(number)"]])
        for tool in 0..<tools {
            add(["type": "item.completed", "runId": run, "item": [
                "id": "tool-\(number)-\(tool)", "type": "command_execution", "command": "ls", "status": "completed",
            ]])
        }
        guard isFinished else { return lines }
        add(["type": "item.completed", "runId": run, "item": ["id": "item-\(number)", "type": "assistant_message", "text": "A\(number) is done."]])
        add(["type": "user.notified", "runId": run, "kind": "result", "source": "session", "text": "A\(number) is done."])
        add(["type": "run.finished", "runId": run, "outcome": "completed"])
        return lines
    }

    func addTurns(_ numbers: ClosedRange<Int>, tools: Int = 10) {
        // All at once, so no page is taken between two of them.
        lock.withLock {
            for number in numbers { storedLines += Self.turn(number, from: storedLines.count + 1, tools: tools) }
        }
    }

    private func answer(_ method: String, _ paramsJSON: String) -> (ok: Bool, resultJSON: String?, error: String?) {
        let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
        lock.withLock { storedCalls.append((method, params)) }
        if method == "list_bots", params["machine"] == nil { return (false, nil, Self.refusal) }
        guard method == "read_page" else { return (true, "{}", nil) }
        let before = LiveGoatCoreClientProjections.uint64Value(params["before"]) ?? .max
        let limit = (params["limit"] as? NSNumber)?.intValue ?? 100
        let held = lines.filter { (LiveGoatCoreClientProjections.uint64Value($0["seq"]) ?? 0) < before }
        let page: [String: Any] = ["type": "page", "threadId": Self.chatID, "lines": Array(held.suffix(limit)), "hasMore": held.count > limit]
        let taken = lock.withLock { () -> (@Sendable () -> Void)? in
            defer { storedPageTaken = nil }
            return storedPageTaken
        }
        taken?()
        return (true, LiveGoatCoreClientProjections.encodeJSON(page), nil)
    }

    func connect(knowsBots: Bool = true) async throws -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-hub", nodeID: "node-hub", displayName: "Hub",
                remoteNoisePubB64: Data(repeating: 0x24, count: 32).base64EncodedString(), relays: ["https://relay.example.test"], direct: [],
                hostAddress: "", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        bridge.openSocketHandler = { environmentID, request, _ in
            NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: environmentID, socketID: request.socketID, state: "connected", detail: nil)], hasMore: false
            )
        }
        bridge.rpcResponder = { [weak self] method, params in self?.answer(method, params) ?? (true, "{}", nil) }
        bridge.onRawText = { [weak self] socketID, text in
            guard let question = probeSubID(ofQuestion: text) else { return }
            // Not on the queue that asks, as from a real connection.
            DispatchQueue.global().async { [weak self] in
                guard let self, self.isAlive else { return }
                self.bridge.emitInboundFrame(environmentID: "env-hub", socketID: socketID, rawJSON: Self.status.replacing(#""subId":"hs""#, with: "\"subId\":\"\(question)\""))
            }
        }
        let client = LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: store, reconnectBaseDelaySeconds: 60, reconnectMaxDelaySeconds: 60,
            botSettingsHostStatusWaitTimeoutNanoseconds: 50_000_000, enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()
        guard knowsBots else { return client }
        let socket = try XCTUnwrap(client.lock.withLock { client.socketIDByEnv["env-hub"] })
        bridge.emitInboundFrame(
            environmentID: "env-hub", socketID: socket,
            rawJSON: Self.status
        )
        await client.waitForDrainIdle()
        client.frames.botSettings.replaceRemoteHubBotProfiles(
            transportEnvironmentID: "env-hub", hubNodeID: "env-home",
            botObjects: [["botId": "goat", "name": "GOAT Bot", "role": "main", "sessionThreadId": Self.chatID]]
        )
        return client
    }

    @MainActor
    static func model(_ calls: any GoatBotClientCalls) -> GoatBotFullViewModel {
        let folder = URL.temporaryDirectory.appendingPathComponent("build31-\(UUID().uuidString)")
        let model = GoatBotFullViewModel(service: ClientGoatBotFullService(calls: calls), attachmentStagingDirectory: folder)
        model.outbox = GoatBotOutbox(folder: folder)
        model.deferHomeLoad = true
        model.bot = GoatBotFullBot(
            id: botID, name: "GOAT Bot", machineName: "Home", machineID: "env-home", isConnected: true,
            chats: [GoatBotChat(id: chatID, title: "GOAT Bot")], isMain: true
        )
        model.chats = model.bot?.chats ?? []
        model.chatID = chatID
        return model
    }
}
