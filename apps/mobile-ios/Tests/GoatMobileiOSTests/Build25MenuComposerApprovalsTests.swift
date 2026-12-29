import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 25 lane I4: what the thread menu, the model picker and the approval card offer on a live computer.
/// Every case goes through `LiveGoatCoreClient` and the frames a host sends, never a snapshot filled by hand.
@MainActor
final class Build25MenuComposerApprovalsTests: XCTestCase {
    nonisolated static let env = "env-b25"
    nonisolated static let peer = "node-peer-25"
    nonisolated static let threadID = "env-b25::thr-1"

    /// Records every call and answers a thread's reads from its log lines.
    final class Host: @unchecked Sendable {
        private let lock = NSLock()
        private var recorded: [(method: String, params: [String: Any])] = []
        private var answers: [String: String] = [:]
        private var refusals: [String: (code: String, message: String)] = [:]
        private var storedLines: [[String: Any]] = [["seq": 1, "at": "2026-12-23T00:00:00Z", "type": "thread.created"]]

        var lines: [[String: Any]] {
            get { lock.withLock { storedLines } }
            set { lock.withLock { storedLines = newValue } }
        }
        func answer(_ method: String, _ value: [String: Any]) { lock.withLock { answers[method] = json(value) } }
        func refuse(_ method: String, code: String, message: String) { lock.withLock { refusals[method] = (code, message) } }
        func calls(_ method: String) -> [[String: Any]] {
            lock.withLock { recorded.filter { $0.method == method }.map(\.params) }
        }

        func attach(to bridge: FakeNativeClientBridge) {
            bridge.rpcStructuredResponder = { [self] method, paramsJSON in
                lock.withLock {
                    recorded.append((method, LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]))
                    if let refusal = refusals[method] { return (false, nil, refusal.code, refusal.message) }
                    if method == "read_page" { return (true, json(["lines": storedLines, "hasMore": false]), nil, nil) }
                    return (true, answers[method] ?? "{}", nil, nil)
                }
            }
        }
    }

    struct Live {
        let client: LiveGoatCoreClient
        let bridge: FakeNativeClientBridge
        let host: Host
        let socket: String

        @MainActor func emit(_ frame: [String: Any]) async {
            bridge.emitInboundFrame(environmentID: env, socketID: socket, rawJSON: json(frame))
            await client.waitForDrainIdle()
        }
    }

    nonisolated static func json(_ value: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(value) }

    static func connected(trust: String = "owner") async throws -> Live {
        let bridge = FakeNativeClientBridge()
        let host = Host()
        host.attach(to: bridge)
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: env, nodeID: "node-b25", displayName: "Studio",
            remoteNoisePubB64: Data(repeating: 0x25, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = bridge.openedSockets.first?.socketID ?? "sock-\(env)"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: env, socketID: socket, state: "connected", detail: nil)], hasMore: false
        ))
        await client.waitForDrainIdle()
        let live = Live(client: client, bridge: bridge, host: host, socket: socket)
        await live.emit([
            "type": "phone_hello", "environmentId": env, "nodeId": "node-b25", "label": "Studio", "trustLevel": trust,
            "scopes": ["orchestration:read", "orchestration:operate", "settings:write", "terminal:read", "terminal:operate"],
            "hello": ["capabilities": ["computer_use_stop"]], "capabilities": ["computer_use_stop"],
        ])
        return live
    }

    nonisolated static func card(_ id: String = "thr-1", _ more: [String: Any] = [:]) -> [String: Any] {
        ["id": id, "threadId": id, "title": "Thread \(id)", "projectId": "proj-1", "worktreePath": "/work/app", "status": "idle",
         "createdAt": "2026-12-23T00:00:00Z", "updatedAt": "2026-12-23T00:00:00Z"].merging(more) { $1 }
    }

    nonisolated static func projects(_ scripts: [[String: Any]]) -> [String: Any] {
        ["type": "projects", "subId": "p", "projects": [
            ["id": "proj-1", "title": "App", "workspaceRoot": "/work/app", "scripts": scripts],
        ]]
    }

    func threadActions(_ chrome: ThreadChromeViewModel) -> [ThreadMenuEntry] {
        ThreadHeaderLogic.threadActionEntries(
            snapshot: chrome.snapshot, layout: .phone, available: Set(ThreadChromeActionKind.allCases)
        )
    }

    // MARK: - FR-13 Signed-out and missing providers

    nonisolated static func provider(_ id: String, installed: Bool = true, auth: String = "authenticated", isDefault: Bool = false) -> [String: Any] {
        ["instanceId": id, "driver": id, "displayName": id.capitalized, "enabled": true, "probe": [
            "installed": installed, "status": "ready", "auth": ["status": auth],
            "models": [["slug": "\(id)-model", "name": "\(id) model", "isDefault": isDefault]],
        ]]
    }

    // MARK: - GP-11 Computer use app grant

    nonisolated static func appRequest(codeCell: Bool = false) -> [String: Any] {
        var line: [String: Any] = [
            "seq": 4, "at": "2026-12-23T00:01:00Z", "type": "request.opened", "requestId": "cua_app1", "runId": "run-1",
            "kind": "approval", "summary": "Allow GOAT to use Notes?", "computerUseApp": ["app": "Notes"],
            "context": "GOAT's computer use wants to read and control Notes for this conversation."
                + "\nApprove: this run only. Always allow this session: this conversation from now on, until revoked. Decline: not in this run.",
        ]
        if codeCell {
            line["codeCellApproval"] = ["path": "computer_use.request"]
            line["context"] = "Approve: this exact single call only. Decline: not in this run."
        }
        return line
    }

    func testAComputerUseAppCanBeAllowedForTheSession() throws {
        func decisions(_ line: [String: Any]) throws -> [ThreadApprovalDecision] {
            let card = try XCTUnwrap(LiveGoatCoreClientProjections.parseInlineApproval(line, typeTag: "request.opened"))
            return card.offeredOptions(fallback: ThreadApprovalPresentation.resolve(card).fallbackOptions).map(\.decision)
        }
        XCTAssertEqual(try decisions(Self.appRequest()), [.accept, .acceptForSession, .decline])
        XCTAssertEqual(try decisions(Self.appRequest(codeCell: true)), [.accept, .decline], "a code cell grant is one call")
        var other = Self.appRequest()
        other["computerUseApp"] = nil
        other["summary"] = "Allow this action?"
        other["context"] = "Approve: this run only. Decline: not in this run."
        XCTAssertEqual(try decisions(other), [.accept, .decline], "only an app grant lasts for the session")
    }

    // MARK: - NQ-06 Typed answers

    nonisolated static func approval(_ id: String = "req-1", seq: Int = 4, summary: String = "Run the migration?") -> [String: Any] {
        ["seq": seq, "at": "2026-12-23T00:01:00Z", "type": "request.opened", "requestId": id, "runId": "run-1",
         "kind": "approval", "summary": summary]
    }

    nonisolated static var running: [[String: Any]] { [
        ["seq": 1, "at": "2026-12-23T00:00:00Z", "type": "thread.created"],
        ["seq": 2, "at": "2026-12-23T00:00:10Z", "type": "input.accepted", "inputId": "in-1", "from": ["kind": "user"],
         "createdBy": "user", "text": "Migrate", "mode": "steer"],
        ["seq": 3, "at": "2026-12-23T00:00:11Z", "type": "run.started", "runId": "run-1", "inputIds": ["in-1"]],
    ] }

    func openThread(_ live: Live, _ requests: [[String: Any]]) async -> ThreadDetailViewModel {
        live.host.lines = Self.running + requests
        await live.emit(["type": "card_changed", "subId": "c", "card": Self.card("thr-1", ["status": "needs_approval"])])
        let model = ThreadDetailViewModel(threadID: Self.threadID, machineID: Self.env, client: live.client)
        await model.load()
        return model
    }

    func testTypedYesApprovesTheOpenApproval() async throws {
        // Each card has its own id: the app remembers answered ones for the life of the process.
        for (index, word) in ["yes", "Approve!", "승인"].enumerated() {
            let id = "req-word-\(index)"
            let live = try await Self.connected()
            let model = await openThread(live, [Self.approval(id)])
            XCTAssertEqual(ThreadPendingRequests.approvals(in: model.messages).map(\.decisionID), [id])
            model.draftText = word
            let sent = await model.sendDraft()
            XCTAssertTrue(sent, model.sendErrorMessage ?? "")
            let answer = try XCTUnwrap(live.host.calls("send_chat_approval").first, word)
            XCTAssertEqual(answer["text"] as? String, word)
            XCTAssertEqual((answer["chatApprovalBinding"] as? [String: Any])?["requestId"] as? String, id)
            XCTAssertTrue(live.host.calls("resolve_request").isEmpty, "never declined")
            XCTAssertTrue(live.host.calls("send_input").isEmpty, "never sent as a message")
            XCTAssertEqual(model.draftText, "")
        }
    }

    func testTypedYesNeverDeclinesACardThatNeedsATap() async throws {
        let live = try await Self.connected()
        let model = await openThread(live, [Self.appRequest().merging(["requestId": "cua_app_typed"]) { $1 }])
        model.draftText = "yes"
        let sent = await model.sendDraft()
        XCTAssertFalse(sent)
        XCTAssertTrue(live.host.calls("resolve_request").isEmpty)
        XCTAssertTrue(live.host.calls("send_input").isEmpty)
        XCTAssertEqual(model.draftText, "yes")
        XCTAssertNotNil(model.sendErrorMessage)
    }

    /// A child's approval is drawn above the thread's own, so the word could mean either.
    func testTypedYesAsksForATapWhileAChildAlsoWaits() async throws {
        let live = try await Self.connected()
        await live.emit(["type": "card_changed", "subId": "c", "card": Self.card("thr-kid", [
            "status": "running", "openRequestKind": "approval", "openAsks": 1,
            "parent": ["threadId": "thr-1", "relationship": "subagent"],
        ])])
        let model = await openThread(live, [Self.approval("req-with-child")])
        model.draftText = "yes"
        let sent = await model.sendDraft()
        XCTAssertFalse(sent)
        XCTAssertTrue(live.host.calls("send_chat_approval").isEmpty)
        XCTAssertTrue(live.host.calls("resolve_request").isEmpty)
        XCTAssertEqual(model.draftText, "yes")
    }

    func testTypedYesWithAFileNeitherAnswersNorDeclines() async throws {
        let live = try await Self.connected()
        let model = await openThread(live, [Self.approval("req-with-file")])
        model.draftText = "yes"
        model.stagedAttachments = [ComposerAttachmentItem(id: "a", fileName: "n.txt", mimeType: "text/plain", sizeLabel: "1 KB", localURI: "")]
        let sent = await model.sendDraft()
        XCTAssertFalse(sent)
        XCTAssertTrue(live.host.calls("send_chat_approval").isEmpty)
        XCTAssertTrue(live.host.calls("resolve_request").isEmpty)
        XCTAssertEqual(model.sendErrorMessage, ThreadTypedApproval.needsTapMessage(locale: GoatL10n.activeLocale))
    }

    /// The word answers the quoted message, which can be about something else.
    func testAQuotedYesNeitherAnswersNorDeclines() async throws {
        let live = try await Self.connected()
        let model = await openThread(live, [Self.approval("req-quoted")])
        let quote = GoatQuotedMessage(excerpt: "Shall I also fix the tests?", messageId: "m-1")
        model.draftText = "yes"
        model.composerQuote = quote
        let sent = await model.sendDraft()
        XCTAssertFalse(sent)
        XCTAssertTrue(live.host.calls("send_chat_approval").isEmpty)
        XCTAssertTrue(live.host.calls("resolve_request").isEmpty)
        XCTAssertEqual(model.draftText, "yes")
        XCTAssertEqual(model.composerQuote, quote)
        XCTAssertEqual(model.sendErrorMessage, ThreadTypedApproval.needsTapMessage(locale: GoatL10n.activeLocale))
    }

    func testMoreThanTheWordStillDeclinesWithFeedback() async throws {
        let live = try await Self.connected()
        let model = await openThread(live, [Self.approval("req-feedback")])
        model.draftText = "yes, but on staging"
        _ = await model.sendDraft()
        XCTAssertTrue(live.host.calls("send_chat_approval").isEmpty)
        XCTAssertEqual(live.host.calls("resolve_request").first?["text"] as? String, "yes, but on staging")
    }
}
