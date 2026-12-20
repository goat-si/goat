import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Regression suite covering iOS Audit Pass 9 (`L9-01`..`L9-10`), E2E Round 3 findings
/// (ISO timestamps, send `CancellationError`, resolved question summary, `usage_limit` drop),
/// orange status dot while online, R7-06 `shellSummary()` non-live counts, `#6650`/`#6659`/`#6660`,
/// and thread-list `providerID` / bot-hiding fields.
final class M3IntiOSPass9AndRound3Tests: XCTestCase {

    private static func buildSamplePenQrV2Base64URL() -> String {
        let expiresAt = UInt32(Date().timeIntervalSince1970) + 600
        let relay = "wss://158-180-76-7.sslip.io"
        var bytes: [UInt8] = [2]
        bytes.append(contentsOf: Array(repeating: 0x51, count: 16))
        bytes.append(contentsOf: Array(repeating: 0x52, count: 32))
        bytes.append(contentsOf: Array(repeating: 0x53, count: 32))
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        let relayASCII = Array(relay.utf8)
        bytes.append(1)
        bytes.append(UInt8(relayASCII.count))
        bytes.append(contentsOf: relayASCII)
        bytes.append(1)
        bytes.append(4)
        bytes.append(contentsOf: [100, 64, 1, 9])
        bytes.append(UInt8((47021 >> 8) & 0xFF))
        bytes.append(UInt8(47021 & 0xFF))
        return PairingLinkParser.encodeBase64URL(Data(bytes))
    }

    private static func makePairedClient(
        envID: String = "env-demo-mac",
        label: String = "Demo Mac"
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, String) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .dev,
            machineStore: store,
            enableNetworkMonitor: false
        )
        bridge.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(
                status: 200,
                bodyText: "{\"deviceId\":\"dev-ios\",\"environmentId\":\"\(envID)\",\"label\":\"\(label)\"}"
            )
        }
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        _ = try await client.pairMachine(input: .pairingURI("goat2-native-dev://pair?pen=\(buildSamplePenQrV2Base64URL())"))
        await client.waitForDrainIdle()
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        return (client, bridge, sock)
    }

    /// L9-04 + L9-05 + L9-08 + L9-09 + L9-10 + #6650:
    /// - `input.accepted` + `item.completed(user_message)` draws the prompt ONCE (not twice).
    /// - `command_execution` and `approval_request` do NOT leak as extra plain bubbles at the bottom of `ThreadFeedSourceResolver.merge`.
    /// - `ThreadMessageItem` carries `createdAt`/`updatedAt` (`Date?`) with empty `timestampLabel` (no raw ISO).
    /// - `file_change.fileName` and `web_search.patterns` populate structured fields with empty host `label`.
    func testL9FeedDeduplicatesPromptWorkRowsAndFormatsDatesWithoutISOStrings() async throws {
        let (client, bridge, _) = try await Self.makePairedClient()
        let pageJSON = """
        {"lines":[
          {"v":1,"seq":1,"at":"2026-12-19T02:18:50.123456Z","type":"input.accepted","inputId":"in-1","text":"Run diagnostics"},
          {"v":1,"seq":2,"at":"2026-12-19T02:18:51.000000Z","type":"run.started","runId":"run-1"},
          {"v":1,"seq":3,"at":"2026-12-19T02:18:51.250000Z","type":"item.completed","runId":"run-1","item":{"id":"u-1","messageId":"in-1","type":"user_message","text":"Run diagnostics"}},
          {"v":1,"seq":4,"at":"2026-12-19T02:18:52.000000Z","type":"item.completed","runId":"run-1","item":{"id":"cmd-1","type":"command_execution","input":"swift test","output":"PASS","exitCode":0}},
          {"v":1,"seq":5,"at":"2026-12-19T02:18:53.000000Z","type":"item.completed","runId":"run-1","item":{"id":"fc-1","type":"file_change","fileName":"Sources/App.swift"}},
          {"v":1,"seq":6,"at":"2026-12-19T02:18:53.500000Z","type":"item.completed","runId":"run-1","item":{"id":"ws-1","type":"web_search","patterns":["swift 6 actors"],"glob":"*.swift","path":"Sources"}},
          {"v":1,"seq":7,"at":"2026-12-19T02:18:54.000000Z","type":"request.opened","requestId":"req-cmd-1","kind":"approval","approval":{"kind":"command","prompt":"git status"}},
          {"v":1,"seq":8,"at":"2026-12-19T02:18:54.500000Z","type":"item.completed","runId":"run-1","item":{"id":"appr-1","type":"approval_request","requestId":"req-cmd-1","requestKind":"command","prompt":"git status"}},
          {"v":1,"seq":9,"at":"2026-12-19T02:18:55.869583Z","type":"item.completed","runId":"run-1","item":{"id":"a-1","type":"assistant_message","text":"Diagnostics passed."}},
          {"v":1,"seq":10,"at":"2026-12-19T02:18:56.000000Z","type":"run.finished","runId":"run-1","outcome":"completed"},
          {"v":1,"seq":11,"at":"2026-12-19T02:18:57.000000Z","type":"input.accepted","inputId":"in-2","text":"Unechoed follow-up"},
          {"v":1,"seq":12,"at":"2026-12-19T02:18:58.000000Z","type":"input.accepted","inputId":"in-3","text":"Cancelled follow-up"},
          {"v":1,"seq":13,"at":"2026-12-19T02:18:58.500000Z","type":"input.cancelled","inputId":"in-3"}
        ]}
        """
        bridge.rpcResponder = { method, _ in
            method == "read_page" ? (true, pageJSON, nil) : (true, "{}", nil)
        }

        let detail = try await client.loadThreadDetail(threadID: "env-demo-mac::thr-1", machineID: "env-demo-mac")

        // L9-05: Echoed `input.accepted`+`user_message` renders ONCE; unechoed `input.accepted` renders ONCE; cancelled input is suppressed.
        let userMessages = detail.messages.filter { $0.role == .user }
        XCTAssertEqual(userMessages.map(\.body), ["Run diagnostics", "Unechoed follow-up"], "L9-05: coveredUserInputIds dedup + unechoed fallback + cancelled suppression")

        // L9-04: command_execution is NOT emitted as a .tool message; merged feed has ONLY the 3 real messages (2 user + 1 assistant).
        XCTAssertTrue(detail.messages.allSatisfy { $0.role != .tool }, "L9-04: command_execution must not emit .tool message when feed is populated")
        let feed = try XCTUnwrap(detail.feed)
        let merged = ThreadFeedSourceResolver.resolve(feed: feed, messages: detail.messages, isStreamingActive: false).source
        let mergedMessages = merged.entries.compactMap { entry -> ThreadFeedMessage? in
            if case .message(let m) = entry { return m }
            return nil
        }
        XCTAssertEqual(mergedMessages.count, 3, "L9-04: command/approval must not leak as extra plain bubbles at bottom of merged feed")

        // Pending approval card is still discoverable via ThreadPendingRequests with L9-02 requiresBiometricApproval == false and L9-09 title.
        let pendingApprovals = ThreadPendingRequests.approvals(in: detail.messages)
        XCTAssertEqual(pendingApprovals.count, 1)
        XCTAssertEqual(pendingApprovals[0].decisionID, "req-cmd-1")
        XCTAssertEqual(pendingApprovals[0].title, "Run a command")
        XCTAssertFalse(pendingApprovals[0].requiresBiometricApproval, "L9-02: requiresBiometricApproval must be false")

        // L9-10 / #6650 / Round-3 E2E #1: Dates populated, timestampLabel empty (never raw ISO string).
        for msg in detail.messages {
            XCTAssertEqual(msg.timestampLabel, "", "Must not pass raw ISO string into timestampLabel")
            XCTAssertNotNil(msg.createdAt, "Must populate createdAt Date")
        }

        // L9-08: structured fileName / searchQuery / searchGlob / searchTarget and empty host label.
        let activities = feed.entries.compactMap { entry -> ThreadFeedActivity? in
            if case .activity(let a) = entry { return a }
            return nil
        }
        let cmdAct = try XCTUnwrap(activities.first(where: { $0.kind == .commandExecution }))
        XCTAssertEqual(cmdAct.label, "", "L9-08: leave label empty when host has no title so displayLabel words it")
        XCTAssertEqual(cmdAct.callText, "swift test")

        let fileAct = try XCTUnwrap(activities.first(where: { $0.kind == .fileChange }))
        XCTAssertEqual(fileAct.changedFiles, ["Sources/App.swift"])

        let searchAct = try XCTUnwrap(activities.first(where: { $0.kind == .webSearch }))
        XCTAssertEqual(searchAct.searchQuery, "swift 6 actors")
        XCTAssertEqual(searchAct.searchGlob, "*.swift")
        XCTAssertEqual(searchAct.searchTarget, "Sources")
    }

    /// L9-06 + Round-3 E2E #3: `request.resolved` updates `askRequest.answeredText` with chosen answer summary
    /// (`"Which layout should be used?: Compact"`) and removes the question from `ThreadPendingRequests.questions(in:)`.
    func testL906QuestionResolutionUpdatesAskRequestWithChosenAnswerSummary() async throws {
        let (client, bridge, _) = try await Self.makePairedClient()
        let pageJSON = """
        {"lines":[
          {"v":1,"seq":1,"at":"2026-12-19T02:20:00Z","type":"item.completed","item":{"id":"u-1","type":"user_message","text":"Configure layout"}},
          {"v":1,"seq":2,"at":"2026-12-19T02:20:01Z","type":"request.opened","requestId":"req-q-42","kind":"question","questions":[{"id":"layout","header":"Layout","question":"Which layout should be used?","options":[{"label":"Compact","value":"compact"},{"label":"Expanded","value":"expanded"}]}]},
          {"v":1,"seq":3,"at":"2026-12-19T02:20:05Z","type":"request.resolved","requestId":"req-q-42","outcome":"answered","answers":{"layout":"compact"}}
        ]}
        """
        bridge.rpcResponder = { method, _ in
            method == "read_page" ? (true, pageJSON, nil) : (true, "{}", nil)
        }

        let detail = try await client.loadThreadDetail(threadID: "env-demo-mac::thr-q", machineID: "env-demo-mac")
        let asks = detail.messages.compactMap(\.askRequest)
        XCTAssertEqual(asks.count, 1)
        XCTAssertEqual(asks[0].decisionID, "req-q-42")
        XCTAssertEqual(asks[0].answeredText, "Which layout should be used?: Compact")
        XCTAssertTrue(
            ThreadPendingRequests.questions(in: detail.messages).isEmpty,
            "Resolved question must clear from pending questions so card collapses cleanly"
        )
    }

    /// L9-07 + L9-02 + Round-3 E2E #4: `usage_limit` dropped from Inbox; `recommended`, `machine`, `routedTo`,
    /// `escalation`, `handoff`, and `secret` projected cleanly with `requiresBiometricApproval == false`.
    func testL907InboxDropsUsageLimitAndProjectsRecommendedMachineEscalationHandoffSecret() async throws {
        let (client, bridge, sock) = try await Self.makePairedClient()
        let inboxJSON = """
        {"type":"inbox","subId":"si-1","items":[
          {"id":"ul-1","source":"pending_request","kind":"usage_limit","title":"Usage limit","context":"Limit hit","status":"open","pending":{"threadId":"thr-1","requestId":"req-ul"}},
          {"id":"dec-1","source":"decision","kind":"decision","title":"Ship release?","context":"All checks green","status":"open","createdAt":"2026-12-19T02:20:30Z","recommended":"opt_yes","routedTo":"parent","machine":{"nodeId":"peer-studio","name":"Mac Studio"},"from":{"threadId":"thr-2","threadTitle":"Release","parentThreadTitle":"Coordinator"},"escalation":{"by":"Coordinator","at":"2026-12-19T02:21:00Z","reason":"Needs owner sign-off"},"options":[{"id":"opt_yes","label":"Ship","consequence":"Deploys to TestFlight"}]},
          {"id":"ho-1","source":"pending_request","kind":"handoff","title":"Finish sign-in","context":"Browser login","status":"open","pending":{"threadId":"thr-3","requestId":"req-ho","handoff":{"title":"Sign in on browser","reason":"2FA required","target":"browser","kind":"signin","state":"waiting","canCancel":true}}},
          {"id":"sec-1","source":"pending_request","kind":"secret","title":"API key","context":"Provide token","status":"open","pending":{"threadId":"thr-4","requestId":"req-sec","secret":{"label":"OpenAI key","reason":"Needed for test","kind":"value","placeholder":"sk-..."}}}
        ]}
        """
        bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: inboxJSON)

        let ws = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(ws.inboxItems.count, 3, "usage_limit must be dropped from Inbox")
        XCTAssertFalse(ws.inboxItems.contains(where: { $0.id == "ul-1" }))
        XCTAssertTrue(ws.inboxItems.allSatisfy { !$0.requiresBiometricApproval })

        let dec = try XCTUnwrap(ws.inboxItems.first(where: { $0.id == "dec-1" }))
        XCTAssertEqual(dec.kind, .decision)
        XCTAssertEqual(dec.machineID, "peer-studio")
        XCTAssertNotNil(dec.createdAt, "#6664: InboxDecisionItem carries createdAt Date")
        XCTAssertTrue(dec.routedToParent)
        XCTAssertEqual(dec.parentTitle, "Coordinator")
        XCTAssertEqual(dec.decision?.recommendedOptionID, "opt_yes")
        XCTAssertEqual(dec.escalation?.reason, "Needs owner sign-off")

        let ho = try XCTUnwrap(ws.inboxItems.first(where: { $0.id == "ho-1" }))
        XCTAssertEqual(ho.kind, .handoff)
        XCTAssertEqual(ho.handoff?.target, .browser)
        XCTAssertEqual(ho.handoff?.title, "Sign in on browser")

        let sec = try XCTUnwrap(ws.inboxItems.first(where: { $0.id == "sec-1" }))
        XCTAssertEqual(sec.kind, .secret)
        XCTAssertEqual(sec.secret?.label, "OpenAI key")
        XCTAssertEqual(sec.secret?.requestKind, .value)
    }

    /// Orange status dot while online: 1 running activity (`bucket == "running"`, `reason == nil`) +
    /// 1 unread_done activity + 1 online machine -> `needsYouCount == 0` and `inboxItems.isEmpty`.
    func testOrangeDotRegressionRunningActivityNeverProducesNeedsYouCount() async throws {
        let (client, bridge, _) = try await Self.makePairedClient()
        bridge.activityItems = [
            NativeActivityItemRecord(
                id: "thr-running", environmentID: "env-demo-mac", threadID: "thr-running",
                title: "Running build", summary: "Running", bucket: "running",
                reason: nil, unread: false, snoozedUntilMs: nil, updatedAtMs: 1_766_000_000_000
            ),
            NativeActivityItemRecord(
                id: "thr-done", environmentID: "env-demo-mac", threadID: "thr-done",
                title: "Completed", summary: "Done", bucket: "unread_done",
                reason: nil, unread: true, snoozedUntilMs: nil, updatedAtMs: 1_766_000_000_000
            ),
        ]

        let ws = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(ws.activeMachine?.status, .online)
        XCTAssertEqual(ws.needsYouCount, 0, "Running/unread_done activity must NOT trigger orange dot (needsYouCount == 0)")
        XCTAssertTrue(ws.inboxItems.isEmpty)
    }

    /// R7-06 `shellSummary()`: cached per-machine `waitingCount`/`runningCount` apply strictly to
    /// non-live machines (`offline`), leaving live (`.online`) machines with `nil` cached counts.
    func testR706ShellSummaryAppliesCachedCountsToNonLiveMachinesOnly() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-live", nodeID: "node-live", displayName: "Live Mac",
                remoteNoisePubB64: "pub1", relays: ["wss://158-180-76-7.sslip.io"], direct: [],
                hostAddress: "100.64.1.1", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
            PersistedPairedMachineRecord(
                environmentID: "env-offline", nodeID: "node-offline", displayName: "Offline Studio",
                remoteNoisePubB64: "pub2", relays: ["wss://158-180-76-7.sslip.io"], direct: [],
                hostAddress: "100.64.1.2", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        bridge.failingConnectEnvironments = ["env-offline"]
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        bridge.shellSummaryResult = NativeShellSummaryRecord(
            totalCards: 12, archivedCards: 1, totalRunning: 3, totalNeedsYou: 4,
            machines: [
                NativeShellMachineCountRecord(machineID: "env-live", totalCards: 5, archivedCards: 0, runningCards: 2, needsYouCards: 1),
                NativeShellMachineCountRecord(machineID: "env-offline", totalCards: 7, archivedCards: 1, runningCards: 1, needsYouCards: 3),
            ]
        )
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .dev,
            machineStore: store,
            enableNetworkMonitor: false
        )
        // Promote only `env-live` to online via phone_hello; keep `env-offline` non-live.
        bridge.emitInboundFrame(
            environmentID: "env-live",
            socketID: "sock-live-1",
            rawJSON: #"{"type":"phone_hello","environmentId":"env-live","label":"Live Mac"}"#
        )
        bridge.triggerWake(with: NativeChangeBatch(changes: [
            .socketStateChanged(environmentID: "env-live", socketID: "sock-live-1", state: "connected", detail: nil),
        ], hasMore: false))
        await client.waitForDrainIdle()

        let ws = try await client.loadWorkspaceSnapshot()
        let liveMachine = try XCTUnwrap(ws.machines.first(where: { $0.id == "env-live" }))
        let offlineMachine = try XCTUnwrap(ws.machines.first(where: { $0.id == "env-offline" }))
        XCTAssertEqual(liveMachine.status, .online)
        XCTAssertNil(liveMachine.waitingCount, "Live machines must not overwrite counts from cached shell_summary")
        XCTAssertNil(liveMachine.runningCount)
        XCTAssertEqual(offlineMachine.waitingCount, 3)
        XCTAssertEqual(offlineMachine.runningCount, 1)
    }

    /// L9-03 + #6659 + #6660 + providerID + bot-hiding fields + L9-01 dispatch/resume:
    func testL903BotsContractAnd6659ThreadSummaryFieldsAnd6660ThreadChromeAndDispatch() async throws {
        let (client, bridge, sock) = try await Self.makePairedClient()
        let cardJSON = """
        {"type":"card_changed","subId":"s1","card":{
          "id":"thr-codex-1","kind":"bot","botId":"bot-1","botWorkKind":"coding",
          "title":"Bot Coding Thread","projectId":"proj-1",
          "status":"needs_you","needsYou":{"kind":"question","summary":"Pick branch"},
          "engine":{"providerInstanceId":"codex-main","modelSelection":{"instanceId":"codex-main","model":"gpt-6"},"cwd":"/Users/jun/goat"},
          "engineRef":{"driver":"codex","id":"sess-1"},
          "workspace":{"mode":"worktree","root":"/Users/jun/goat","worktreePath":"/Users/jun/goat/.wt","branch":"feat/demo","managed":true},
          "parent":{"threadId":"thr-parent","relationship":"delegated"},
          "launchedBy":{"kind":"bot","threadId":"thr-bot-root"},
          "sideChatOf":"thr-main",
          "updatedAt":"2026-12-19T02:25:00Z"
        }}
        """
        bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: cardJSON)
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" {
                let botsJSON = """
                {"bots":[
                  {"botId":"bot-1","name":"Reviewer","purpose":"Reviews PRs","sessionThreadId":"thr-codex-1","defaultModelSelection":{"instanceId":"codex-main","model":"gpt-6.1-terra"}},
                  {"botId":"bot-archived","name":"Old Bot","purpose":"Retired","sessionThreadId":"thr-old","archivedAt":"2026-12-01T00:00:00Z"}
                ]}
                """
                return (true, botsJSON, nil)
            }
            if method == "send_input" {
                return (true, #"{"inputId":"in-steer-1"}"#, nil)
            }
            return (true, "{}", nil)
        }

        let ws = try await client.loadWorkspaceSnapshot()
        let thread = try XCTUnwrap(ws.threads.first(where: { $0.id == "env-demo-mac::thr-codex-1" }))
        XCTAssertEqual(thread.status, .input)
        XCTAssertEqual(thread.providerID, "codex")
        XCTAssertEqual(thread.botSession, true)
        XCTAssertEqual(thread.botWorkKind, "coding")
        XCTAssertEqual(thread.launchedBy, "bot")
        XCTAssertEqual(thread.lineageParentThreadID, "thr-parent")
        XCTAssertEqual(thread.lineageRelationship, "delegated")
        XCTAssertEqual(thread.sideChatOfThreadID, "thr-main")
        XCTAssertNotNil(thread.updatedAt)

        // L9-03 + #6664: Archived bot filtered out, purpose/sessionThreadId/machineID & live status joined.
        XCTAssertEqual(ws.bots.count, 1)
        XCTAssertEqual(ws.bots[0].id, "bot-1")
        XCTAssertEqual(ws.bots[0].machineID, "env-demo-mac")
        XCTAssertEqual(ws.bots[0].roleSummary, "Reviews PRs")
        XCTAssertEqual(ws.bots[0].activeThreadID, "env-demo-mac::thr-codex-1")
        XCTAssertEqual(ws.bots[0].activityState, .needsAttention)
        XCTAssertTrue(ws.bots[0].needsYou)

        // #6660: loadThreadChrome populates projectId and currentBranch.
        let chrome = try await client.loadThreadChrome(threadID: "env-demo-mac::thr-codex-1")
        XCTAssertEqual(chrome.projectId, "proj-1")
        XCTAssertEqual(chrome.currentBranch, "feat/demo")

        // L9-01: dispatchMessage(.steer) and resumeThread use canonical wire tags.
        let dispatchRes = try await client.dispatchMessage(
            threadID: "env-demo-mac::thr-codex-1",
            text: "Steer now",
            attachments: [],
            configuration: ComposerConfiguration(interactionMode: .build),
            dispatchMode: .steer
        )
        XCTAssertEqual(dispatchRes.message.id, "in-steer-1")
        XCTAssertEqual(dispatchRes.message.timestampLabel, "")
        let steerRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "send_input" }))
        XCTAssertTrue(steerRPC.paramsJSON.contains("\"mode\":\"steer\""))

        _ = try await client.resumeThread(threadID: "env-demo-mac::thr-codex-1")
        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "resume_queue" }))
    }

    /// Round-3 E2E #2: `LiveRefreshCoalescer` NEVER cancels an in-flight `refreshSilently()` RPC
    /// when a burst of live thread events arrives, and runs exactly one coalesced follow-up pass.
    @MainActor
    func testLiveRefreshCoalescerDoesNotCancelInFlightRefresh() async {
        final class RefreshProbe: @unchecked Sendable {
            private let lock = NSLock()
            var startedCount = 0
            var cancelledCount = 0
            func recordStart() -> Int { lock.withLock { startedCount += 1; return startedCount } }
            func recordCancel() { lock.withLock { cancelledCount += 1 } }
        }
        let probe = RefreshProbe()
        let coalescer = LiveRefreshCoalescer()

        coalescer.schedule(debounceMs: 0) {
            let run = probe.recordStart()
            if run == 1 {
                // Burst 4 live notifications while the first refresh is mid-flight.
                for _ in 0..<4 {
                    coalescer.schedule(debounceMs: 0) {
                        _ = probe.recordStart()
                        if Task.isCancelled { probe.recordCancel() }
                    }
                }
                await Task.yield()
                await Task.yield()
                if Task.isCancelled { probe.recordCancel() }
            }
        }

        await coalescer.waitForIdle()
        XCTAssertEqual(probe.cancelledCount, 0, "In-flight refresh must NEVER be cancelled by trailing live events")
        XCTAssertEqual(probe.startedCount, 2, "Burst of trailing events must coalesce into exactly 1 follow-up refresh")
    }

    /// C4 P1 #1 + #2:
    /// - `user_message` keyed by `messageId` reconciles `ThreadDetailViewModel.sendDraft()` without duplicating at bottom.
    /// - Real host `input.changed { cancelled: true }` and `input.delivered { outcome: "refused" }` suppress accepted inputs.
    @MainActor
    func testSendDraftReconcilesMessageIdWhenItemIdDiffersAndSuppressesHostCancelledInputs() async throws {
        let (client, bridge, _) = try await Self.makePairedClient()
        let pageJSON = """
        {"lines":[
          {"v":1,"seq":1,"at":"2026-12-19T02:30:00Z","type":"input.accepted","inputId":"in-srv-1","text":"Reconcile me"},
          {"v":1,"seq":2,"at":"2026-12-19T02:30:01Z","type":"item.completed","runId":"r1","item":{"id":"u-distinct-99","messageId":"in-srv-1","type":"user_message","text":"Reconcile me"}},
          {"v":1,"seq":3,"at":"2026-12-19T02:30:02Z","type":"item.completed","runId":"r1","item":{"id":"a-1","type":"assistant_message","text":"Done."}},
          {"v":1,"seq":4,"at":"2026-12-19T02:30:03Z","type":"input.accepted","inputId":"in-cancelled","text":"Never show cancelled"},
          {"v":1,"seq":5,"at":"2026-12-19T02:30:03Z","type":"input.changed","inputId":"in-cancelled","cancelled":true},
          {"v":1,"seq":6,"at":"2026-12-19T02:30:04Z","type":"input.accepted","inputId":"in-refused","text":"Never show refused"},
          {"v":1,"seq":7,"at":"2026-12-19T02:30:04Z","type":"input.delivered","inputId":"in-refused","outcome":"refused"}
        ]}
        """
        final class PageGate: @unchecked Sendable {
            private let lock = NSLock()
            var sent = false
            func markSent() { lock.withLock { sent = true } }
            func isSent() -> Bool { lock.withLock { sent } }
        }
        let gate = PageGate()
        bridge.rpcResponder = { method, _ in
            if method == "send_input" {
                gate.markSent()
                return (true, #"{"inputId":"in-srv-1"}"#, nil)
            }
            if method == "read_page" {
                return (true, gate.isSent() ? pageJSON : #"{"lines":[]}"#, nil)
            }
            return (true, "{}", nil)
        }
        let vm = ThreadDetailViewModel(
            threadID: "env-demo-mac::thr-reconcile",
            machineID: "env-demo-mac",
            client: client
        )
        await vm.load()
        vm.draftText = "Reconcile me"
        await vm.sendDraft()
        XCTAssertNil(vm.sendErrorMessage, "sendDraft must succeed without error")
        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "send_input" }), "sendDraft must actually dispatch send_input")
        await vm.refreshSilently()

        let userBodies = vm.messages.filter { $0.role == .user }.map(\.body)
        XCTAssertEqual(userBodies, ["Reconcile me"], "sendDraft reconciliation must match messageId and suppress input.changed(cancelled) + input.delivered(refused)")
    }

    /// C4 P1 #3: Live bot roster re-projects dynamically against arriving cards/inbox with
    /// `latestAnswerExcerpt`, `activeRunStartedAt` (`workingStartedAt`), and `ownedAskCount` (excluding `routedToParent`).
    func testBotRosterDynamicallyReprojectsLiveExcerptWorkingStartedAtAndOwnedAsks() async throws {
        let (client, bridge, sock) = try await Self.makePairedClient()
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" {
                return (true, #"{"bots":[{"botId":"bot-dyn","name":"Ops","purpose":"Deploys","sessionThreadId":"thr-bot-1"}]}"#, nil)
            }
            return (true, "{}", nil)
        }
        // First snapshot fetches `list_bots` BEFORE cards/inbox arrive.
        let initialWS = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(initialWS.bots.count, 1)
        let firstInitialBot = try XCTUnwrap(initialWS.bots.first)
        XCTAssertNil(firstInitialBot.latestAnswerExcerpt)

        // Now live cards (bot session + delegated child) and live inbox (direct ask + child ask + parent-routed ask) arrive.
        let cardsJSON = """
        {"type":"cards_changed","subId":"sc-1","cards":[
          {"id":"thr-bot-1","kind":"bot","botId":"bot-dyn","title":"Ops Session","status":"running","activeRunStartedAt":"2026-12-19T02:20:00Z","latestAnswerExcerpt":"Deploying v2...","updatedAt":"2026-12-19T02:25:00Z"},
          {"id":"thr-child-1","kind":"user","title":"Subtask","status":"idle","parent":{"threadId":"thr-bot-1","relationship":"delegated"},"updatedAt":"2026-12-19T02:25:00Z"}
        ]}
        """
        let inboxJSON = """
        {"type":"inbox","subId":"si-1","items":[
          {"id":"ask-direct","source":"pending_request","kind":"approval","title":"Direct","status":"open","pending":{"threadId":"thr-bot-1","requestId":"r1"}},
          {"id":"ask-child","source":"pending_request","kind":"question","title":"Child","status":"open","pending":{"threadId":"thr-child-1","requestId":"r2"}},
          {"id":"ask-routed","source":"pending_request","kind":"approval","title":"Routed","status":"open","routedTo":"parent","pending":{"threadId":"thr-bot-1","requestId":"r3"}}
        ]}
        """
        bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: cardsJSON)
        bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: inboxJSON)

        let liveWS = try await client.loadWorkspaceSnapshot()
        let bot = try XCTUnwrap(liveWS.bots.first(where: { $0.id == "bot-dyn" }))
        XCTAssertEqual(bot.activityState, .working)
        XCTAssertEqual(bot.latestAnswerExcerpt, "Deploying v2...")
        XCTAssertEqual(bot.ownedAskCount, 2, "Must count direct + child asks and exclude routedToParent")
        let expectedStart = ISO8601DateFormatter().date(from: "2026-12-19T02:20:00Z")
        XCTAssertEqual(bot.workingStartedAt, expectedStart)
    }

    /// C4 P1 #4: `request.opened` reads `item.questions` / `restartQuestions`, and a subsequent 1-question
    /// `item.completed(user_input_request)` replaces a placeholder from `request.opened`.
    func testRequestOpenedItemQuestionsAndSingleQuestionEnrichmentOnItemCompleted() async throws {
        let (client, bridge, _) = try await Self.makePairedClient()
        let pageJSON = """
        {"lines":[
          {"v":1,"seq":1,"at":"2026-12-19T02:40:00Z","type":"request.opened","requestId":"req-enrich","kind":"question"},
          {"v":1,"seq":2,"at":"2026-12-19T02:40:01Z","type":"item.completed","runId":"r1","item":{"id":"ui-1","type":"user_input_request","requestId":"req-enrich","questions":[{"id":"mode","header":"Mode","question":"Pick mode?","options":[{"label":"Fast","description":"Skip slow checks"}]}]}},
          {"v":1,"seq":3,"at":"2026-12-19T02:40:02Z","type":"request.opened","requestId":"req-item-q","kind":"question","item":{"questions":[{"id":"env","header":"Env","question":"Which env?","options":[{"label":"Dev"}]}]}}
        ]}
        """
        bridge.rpcResponder = { method, _ in method == "read_page" ? (true, pageJSON, nil) : (true, "{}", nil) }

        let detail = try await client.loadThreadDetail(threadID: "env-demo-mac::thr-q-enrich", machineID: "env-demo-mac")
        let asks = detail.messages.compactMap(\.askRequest)
        let enriched = try XCTUnwrap(asks.first(where: { $0.decisionID == "req-enrich" }))
        XCTAssertEqual(enriched.questions.first?.id, "mode")
        XCTAssertEqual(enriched.questions.first?.header, "Mode")
        XCTAssertEqual(enriched.questions.first?.options.map(\.label), ["Fast"])

        let fromOpenedItem = try XCTUnwrap(asks.first(where: { $0.decisionID == "req-item-q" }))
        XCTAssertEqual(fromOpenedItem.questions.first?.id, "env")
        XCTAssertEqual(fromOpenedItem.questions.first?.options.map(\.label), ["Dev"])
    }

    /// Regression for `-j 4` flaky bot-roster race: an earlier connect-triggered `refreshBotsAsync`
    /// returning an empty payload after a newer `loadWorkspaceSnapshot` `list_bots` must never
    /// overwrite the newer cached roster.
    func testStaleConnectRefreshBotsCannotClobberNewerWorkspaceBotList() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .dev,
            machineStore: store,
            enableNetworkMonitor: false
        )
        bridge.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(
                status: 200,
                bodyText: #"{"deviceId":"dev-ios","environmentId":"env-race","label":"Race Mac"}"#
            )
        }
        // Leave `rpcResponder` nil so connect-triggered `refreshBotsAsync` sends `list_bots` (req-1) and stays pending.
        bridge.rpcResponder = nil
        _ = try await client.pairMachine(input: .pairingURI("goat2-native-dev://pair?pen=\(Self.buildSamplePenQrV2Base64URL())"))
        await client.waitForDrainIdle()
        for _ in 0..<500 where !bridge.recordedRPCs.contains(where: { $0.method == "list_bots" }) {
            await Task.yield()
        }
        let staleReqIndex = try XCTUnwrap(bridge.recordedRPCs.firstIndex(where: { $0.method == "list_bots" }))
        let staleReqID = "req-\(staleReqIndex + 1)"

        // Now `loadWorkspaceSnapshot` sends a newer `list_bots` that succeeds with a real bot.
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" {
                return (true, #"{"bots":[{"botId":"bot-fresh","name":"Fresh Bot","purpose":"Live","sessionThreadId":"thr-f"}]}"#, nil)
            }
            return (true, "{}", nil)
        }
        let ws = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(ws.bots.map(\.id), ["bot-fresh"])

        // Deliver the stale empty response for the earlier `refreshBotsAsync` request.
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.rpcResponseReceived(
                environmentID: "env-race",
                requestID: staleReqID,
                ok: true,
                resultJSON: "{}",
                errorCode: nil,
                errorMessage: nil
            )],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        // Yield so the resumed `refreshBotsAsync` task finishes its generation check.
        for _ in 0..<20 { await Task.yield() }

        let wsAfter = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(wsAfter.bots.map(\.id), ["bot-fresh"], "Stale connect refreshBotsAsync must never clobber newer bot roster")
    }
}
