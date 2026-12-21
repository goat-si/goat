import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 18 P0 Lane iOS-18C-B verification suite:
/// 1. `B18-BOT-01` (#6860): Fleet Hub target resolution for Bots & CreateBot routing (never falling back to non-Hub secondaries).
/// 2. `B18-BOT-02`: Bot Chat actionable proposals (accept / dismiss / defer, single-flight lock, error recovery, real RPCs).
/// 3. Real Bot Files (`list_bot_artifacts` + real `rawBytes` hydration & inline previews in Bot Home).
final class Build18BotsHubProposalsTests: XCTestCase {
    // MARK: - Test Doubles

    private actor Build18BotService: GoatBotFullServicing {
        var bots: [GoatBotFullBot]
        var snapshots: [String: GoatBotChatSnapshot]
        var proposals: [GoatBotProposal]
        var filesListing: GoatBotFilesListing
        var previewByPath: [String: GoatBotFilePreview]
        var resolveError: (any Error)?
        var previewError: (any Error)?
        var filesError: (any Error)?

        private(set) var resolveCalls: [(botID: String, proposalID: String, accept: Bool)] = []
        private(set) var listFilesCalls: [String] = []
        private(set) var readPreviewCalls: [String] = []
        private var holdResolveGate: CheckedContinuation<Void, Never>?
        private var shouldHoldResolve = false

        init(
            bots: [GoatBotFullBot],
            snapshots: [String: GoatBotChatSnapshot],
            proposals: [GoatBotProposal] = [],
            filesListing: GoatBotFilesListing = GoatBotFilesListing(files: [], truncated: false, supported: true, machineLabel: "Mac"),
            previewByPath: [String: GoatBotFilePreview] = [:]
        ) {
            self.bots = bots
            self.snapshots = snapshots
            self.proposals = proposals
            self.filesListing = filesListing
            self.previewByPath = previewByPath
        }

        func setResolveError(_ error: (any Error)?) { resolveError = error }
        func setHoldResolve(_ hold: Bool) { shouldHoldResolve = hold }
        func releaseResolveGate() {
            let cont = holdResolveGate
            holdResolveGate = nil
            shouldHoldResolve = false
            cont?.resume()
        }
        func setFilesError(_ error: (any Error)?) { filesError = error }
        func setPreviewError(_ error: (any Error)?) { previewError = error }

        func listBots() async throws -> [GoatBotFullBot] { bots }

        func loadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
            snapshots[chatID] ?? GoatBotChatSnapshot(botID: botID, chatID: chatID, rows: [])
        }

        nonisolated func chatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
            AsyncThrowingStream { _ in }
        }

        func send(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws {}
        func stopTurn(botID: String, chatID: String) async throws {}
        func resetSession(botID: String, chatID: String) async throws {}
        func resetBotMemory(botID: String) async throws {}
        func respondToApproval(botID: String, chatID: String, requestID: String, decision: GoatBotApprovalDecision) async throws {}
        func openChat(botID: String) async throws -> GoatBotChat { GoatBotChat(id: "chat-2", title: "New chat") }
        func closeChat(botID: String, chatID: String) async throws {}
        func dismissBriefing(botID: String, briefingID: String) async throws {}
        func snoozeBriefingItem(botID: String, briefingID: String, causeKey: String, duration: GoatBotSnoozeDuration) async throws {}
        func muteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws {}
        func loadHome(botID: String) async throws -> GoatBotHomeSnapshot {
            GoatBotHomeSnapshot(botID: botID, machineLabel: "Mac Studio", routines: [], channels: .ready([]))
        }
        func setRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine {
            throw GoatBotServiceError.failed("unused")
        }
        func runRoutineNow(botID: String, routineID: String) async throws {}
        func upsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws {}
        func deleteRoutine(botID: String, routineID: String) async throws {}

        func listProposals(botID: String) async throws -> [GoatBotProposal] { proposals }

        func resolveProposal(botID: String, proposalID: String, accept: Bool) async throws -> GoatBotProposalResolution {
            resolveCalls.append((botID: botID, proposalID: proposalID, accept: accept))
            if shouldHoldResolve {
                await withCheckedContinuation { cont in
                    holdResolveGate = cont
                }
            }
            if let resolveError { throw resolveError }
            let status: GoatBotProposalStatus = accept ? .accepted : .dismissed
            proposals = proposals.map { item in
                guard item.proposalID == proposalID else { return item }
                return GoatBotProposal(
                    proposalID: item.proposalID,
                    name: item.name,
                    purpose: item.purpose,
                    instructions: item.instructions,
                    reason: item.reason,
                    expiresAt: item.expiresAt,
                    status: status,
                    face: item.face,
                    avatarEmoji: item.avatarEmoji,
                    botID: accept ? "bot_proposal_\(proposalID)" : item.botID
                )
            }
            return GoatBotProposalResolution(
                proposalID: proposalID,
                status: status,
                createdBotID: accept ? "bot_proposal_\(proposalID)" : nil
            )
        }

        func listBotFiles(botID: String) async throws -> GoatBotFilesListing {
            listFilesCalls.append(botID)
            if let filesError { throw filesError }
            return filesListing
        }

        func readBotFilePreview(botID: String, file: GoatBotArtifactFile) async throws -> GoatBotFilePreview {
            readPreviewCalls.append(file.relativePath)
            if let previewError { throw previewError }
            return previewByPath[file.relativePath] ?? .unavailable("Preview unavailable")
        }
    }

    private static func buildSamplePenQrV2Base64URL(nodeByte: UInt8, pubByte: UInt8) -> String {
        let expiresAt: UInt32 = 1_900_000_000
        var bytes: [UInt8] = [2]
        bytes.append(contentsOf: Array(repeating: nodeByte, count: 16))
        bytes.append(contentsOf: Array(repeating: pubByte, count: 32))
        bytes.append(contentsOf: Array(repeating: 0x33, count: 32))
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        let relayASCII = Array("wss://158-180-76-7.sslip.io".utf8)
        bytes.append(1)
        bytes.append(UInt8(relayASCII.count))
        bytes.append(contentsOf: relayASCII)
        bytes.append(0)
        return Data(bytes).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    @discardableResult
    private static func pairHost(
        client: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        environmentID: String,
        label: String,
        seedByte: UInt8,
        capabilities: [String] = ["host_memory", "bot_chat_tabs/1", "artifacts/1"]
    ) async throws -> String {
        let b64url = buildSamplePenQrV2Base64URL(nodeByte: seedByte, pubByte: seedByte &+ 1)
        bridge.pairHttpResponder = { method, path, _ in
            if method == "POST", path == "/api/pen/pair" {
                return PenPairingHttpResponse(status: 202, bodyText: #"{"status":"pending"}"#)
            }
            let bodyObj: [String: Any] = [
                "environmentId": environmentID,
                "label": label,
                "relays": ["wss://158-180-76-7.sslip.io"],
            ]
            return PenPairingHttpResponse(status: 200, bodyText: LiveGoatCoreClientProjections.encodeJSON(bodyObj))
        }
        _ = try await client.pairMachine(input: .pairingURI("goat2://pair?pen=\(b64url)"))
        await client.waitForDrainIdle()
        let req = try XCTUnwrap(bridge.openedSockets.last(where: { $0.socketID.contains(environmentID) }))
        let helloObj: [String: Any] = [
            "type": "phone_hello",
            "environmentId": environmentID,
            "label": label,
            "trustLevel": "owner",
            "scopes": ["orchestration:read", "orchestration:operate", "settings:write", "filesystem:read"],
            "capabilities": capabilities,
        ]
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: req.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(helloObj)
        )
        await client.waitForDrainIdle()
        return req.socketID
    }

    private func makeBot(
        id: String = "env-hub::goat",
        name: String = "GOAT Bot",
        machineName: String = "Mac Studio",
        machineID: String? = "env-hub",
        isConnected: Bool = true,
        chatID: String = "thread-main",
        isMain: Bool = true,
        isHubHosted: Bool = true
    ) -> GoatBotFullBot {
        GoatBotFullBot(
            id: id,
            name: name,
            machineName: machineName,
            machineID: machineID,
            isConnected: isConnected,
            chats: [GoatBotChat(id: chatID, title: name)],
            chatTabsSupported: true,
            isMain: isMain,
            isHubHosted: isHubHosted
        )
    }

    // MARK: - 1. B18-BOT-01 (#6860 Hub Target for Bots)

    func testB18Bot01_ResolvePoolBotCreationTargetMatchesRN6860() {
        let home = "env-home"
        let lab = "env-lab"
        let cloud = "remote::env-home::cloud"
        let candidates: [BotHubTargetCandidate] = [
            BotHubTargetCandidate(environmentID: home, nodeID: "phone-home", name: "Phone Home", available: true, isRemoteRelay: false),
            BotHubTargetCandidate(environmentID: lab, nodeID: "lab", name: "Lab Mac", available: true, isRemoteRelay: false),
            BotHubTargetCandidate(environmentID: cloud, nodeID: "cloud", name: "Cloud", available: true, isRemoteRelay: true),
        ]

        // 1. Standalone (no pool readings)
        XCTAssertEqual(
            BotHubTargetResolver.resolve(primaryEnvironmentID: home, candidates: candidates, poolReadings: [:]),
            .standalone
        )

        // 2. Pooled: Hub is paired directly as `lab` while primary is non-Hub `phone-home` -> targets Hub!
        let pairedHubReadings: [String: BotPoolReading] = [
            home: .ready(ownerNodeID: "lab"),
            lab: .ready(ownerNodeID: "lab"),
        ]
        XCTAssertEqual(
            BotHubTargetResolver.resolve(primaryEnvironmentID: home, candidates: candidates, poolReadings: pairedHubReadings),
            .direct(environmentID: lab, name: "Lab Mac", isHub: true)
        )
        XCTAssertFalse(BotHubTargetResolver.localBotCommandsAllowed(environmentID: home, candidates: candidates, poolReadings: pairedHubReadings))
        XCTAssertTrue(BotHubTargetResolver.localBotCommandsAllowed(environmentID: lab, candidates: candidates, poolReadings: pairedHubReadings))

        // 3. Pooled: Hub is `cloud` (not directly paired to phone) -> `.unpaired(name: "Cloud")`
        let unpairedReadings: [String: BotPoolReading] = [
            home: .ready(ownerNodeID: "cloud"),
        ]
        XCTAssertEqual(
            BotHubTargetResolver.resolve(primaryEnvironmentID: home, candidates: candidates, poolReadings: unpairedReadings),
            .unpaired(name: "Cloud")
        )

        // 4. Pooled: Hub is directly paired (`lab`) but offline -> `.offline(name: "Lab Mac")`
        let offlineHubCandidates: [BotHubTargetCandidate] = [
            BotHubTargetCandidate(environmentID: home, nodeID: "phone-home", name: "Phone Home", available: true, isRemoteRelay: false),
            BotHubTargetCandidate(environmentID: lab, nodeID: "lab", name: "Lab Mac", available: false, isRemoteRelay: false),
        ]
        XCTAssertEqual(
            BotHubTargetResolver.resolve(primaryEnvironmentID: home, candidates: offlineHubCandidates, poolReadings: pairedHubReadings),
            .offline(name: "Lab Mac")
        )

        // 5. Pooled: waiting on pool owner (or Hub disagrees with reported owner)
        XCTAssertEqual(
            BotHubTargetResolver.resolve(primaryEnvironmentID: home, candidates: candidates, poolReadings: [home: .waiting]),
            .waiting
        )
        let splitBrainReadings: [String: BotPoolReading] = [
            home: .ready(ownerNodeID: "lab"),
            lab: .ready(ownerNodeID: "other-hub"),
        ]
        XCTAssertEqual(
            BotHubTargetResolver.resolve(primaryEnvironmentID: home, candidates: candidates, poolReadings: splitBrainReadings),
            .waiting
        )

        // 6. Explicit standalone primary is NEVER hijacked by an unrelated pooled environment
        let standalonePrimaryWithOtherPool: [String: BotPoolReading] = [
            home: .standalone,
            lab: .ready(ownerNodeID: "cloud"),
        ]
        XCTAssertEqual(
            BotHubTargetResolver.resolve(primaryEnvironmentID: home, candidates: candidates, poolReadings: standalonePrimaryWithOtherPool),
            .standalone
        )
    }

    @MainActor
    func testB18Bot01_NewBotSheetModelRespectsHubTargetStatesAndFiltersSecondaries() {
        let hubChoice = NewBotSheetModel.MachineChoice(id: "env-hub", name: "Mac Studio", isHub: true)
        let directModel = NewBotSheetModel(
            openedOnMachineID: "env-hub",
            machineName: "Mac Studio",
            onlineMachines: [hubChoice],
            takenNames: ["GOAT Bot"],
            hubTarget: .direct(environmentID: "env-hub", name: "Mac Studio", isHub: true)
        )
        XCTAssertTrue(directModel.isHubTarget)
        XCTAssertTrue(directModel.canSubmit)
        XCTAssertNil(directModel.hubBlockNotice)

        let waitingModel = NewBotSheetModel(
            openedOnMachineID: "",
            machineName: "",
            onlineMachines: [],
            takenNames: [],
            hubTarget: .waiting
        )
        XCTAssertFalse(waitingModel.canSubmit)
        XCTAssertEqual(waitingModel.hubBlockNotice, "Finding your default machine…")

        let offlineModel = NewBotSheetModel(
            openedOnMachineID: "",
            machineName: "Mac Studio",
            onlineMachines: [],
            takenNames: [],
            hubTarget: .offline(name: "Mac Studio")
        )
        XCTAssertFalse(offlineModel.canSubmit)
        XCTAssertEqual(offlineModel.hubBlockNotice, "Mac Studio is offline.")

        let unpairedModel = NewBotSheetModel(
            openedOnMachineID: "",
            machineName: "Cloud Hub",
            onlineMachines: [NewBotSheetModel.MachineChoice(id: "env-standalone", name: "Standalone Mac")],
            takenNames: [],
            hubTarget: .unpaired(name: "Cloud Hub")
        )
        XCTAssertFalse(unpairedModel.canSubmit)
        XCTAssertEqual(
            unpairedModel.hubBlockNotice,
            "Bots on Cloud Hub are created from a computer, or pair this phone with it."
        )
        // Picking an explicitly allowed standalone machine unblocks submission.
        unpairedModel.selectMachine(NewBotSheetModel.MachineChoice(id: "env-standalone", name: "Standalone Mac"))
        XCTAssertEqual(unpairedModel.machineID, "env-standalone")
        XCTAssertTrue(unpairedModel.canSubmit)
    }

    @MainActor
    func testB18Bot01_LiveClientCreateBotAutoTargetsDirectHubAndBlocksUnpairedHub() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)

        let secSock = try await Self.pairHost(client: client, bridge: bridge, environmentID: "env-sec", label: "MacBook Secondary", seedByte: 0x31)
        let hubSock = try await Self.pairHost(client: client, bridge: bridge, environmentID: "env-hub", label: "Mac Studio Hub", seedByte: 0x32)

        bridge.emitInboundFrame(
            environmentID: "env-sec",
            socketID: secSock,
            rawJSON: """
            {"type":"host_status","subId":"hs",
             "poolOwner":{"v":1,"phase":"ready","clusterId":"cl-1","nodeId":"env-hub","generation":"2","rosterRevision":"3","roster":{"main":"goat"}},
             "poolMain":{"nodeId":"env-hub","botId":"goat"}}
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: hubSock,
            rawJSON: """
            {"type":"host_status","subId":"hs",
             "poolOwner":{"v":1,"phase":"ready","clusterId":"cl-1","nodeId":"env-hub","generation":"2","rosterRevision":"3","roster":{"main":"goat"}}}
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: hubSock,
            rawJSON: """
            {"type":"bot_changed","subId":"c","bot":{"botId":"goat","name":"GOAT Bot","role":"main","sessionThreadId":"thr-main","defaultModelSelection":{"instanceId":"codex","model":"gpt-5.4"}}}
            """
        )
        await client.waitForDrainIdle()

        bridge.rpcResponder = { method, _ in
            if method == "create_bot" {
                return (true, #"{"bot":{"botId":"bot-ops","name":"Ops","sessionThreadId":"thr-ops","role":"member"}}"#, nil)
            }
            return (false, nil, "unexpected method \(method)")
        }

        // Hub target resolver identifies env-hub and excludes non-Hub env-sec from allowed machines.
        let hubSnapshot = client.goatBotCreationHubTarget(
            machines: [
                MachineSummary(id: "env-sec", name: "MacBook Secondary", transportLabel: "Pen Relay", status: .online, activeThreadCount: 0),
                MachineSummary(id: "env-hub", name: "Mac Studio Hub", transportLabel: "Pen Relay", status: .online, activeThreadCount: 0),
            ],
            primaryMachineID: "env-sec"
        )
        XCTAssertEqual(hubSnapshot.target, .direct(environmentID: "env-hub", name: "Mac Studio Hub", isHub: true))
        XCTAssertEqual(hubSnapshot.allowedMachines.map(\.id), ["env-hub"])

        // Even if a stale caller passes secondary `env-sec`, `createBotProfile` forwards to `env-hub`!
        let created = try await client.createBotProfile(
            NewBotRequest(machineID: "env-sec", name: "Ops", purpose: "Deploys", shapeID: "round")
        )
        XCTAssertEqual(created.machineID, "env-hub")
        XCTAssertEqual(created.botID, "env-hub::bot-ops")
        let createCall = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "create_bot" }))
        XCTAssertEqual(createCall.environmentID, "env-hub")

        // Unpaired Hub case: secondary points to unpaired `env-cloud` -> fails closed without sending `create_bot`!
        let unpairedBridge = FakeNativeClientBridge()
        let unpairedStore = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let unpairedClient = LiveGoatCoreClient(bridge: unpairedBridge, identity: .preview, machineStore: unpairedStore, enableNetworkMonitor: false)
        let unpairedSecSock = try await Self.pairHost(client: unpairedClient, bridge: unpairedBridge, environmentID: "env-sec", label: "MacBook Secondary", seedByte: 0x35)
        unpairedBridge.emitInboundFrame(
            environmentID: "env-sec",
            socketID: unpairedSecSock,
            rawJSON: """
            {"type":"host_status","subId":"hs",
             "poolOwner":{"v":1,"phase":"ready","clusterId":"cl-1","nodeId":"env-cloud","generation":"2","rosterRevision":"3","roster":{"main":"goat"}},
             "poolMain":{"nodeId":"env-cloud","botId":"goat"}}
            """
        )
        await unpairedClient.waitForDrainIdle()
        do {
            _ = try await unpairedClient.createBotProfile(
                NewBotRequest(machineID: "env-sec", name: "Ops", purpose: "Deploys", shapeID: "round")
            )
            XCTFail("Expected createBotProfile to refuse non-Hub secondary when Hub is unpaired")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("env-cloud") || error.localizedDescription.lowercased().contains("pair"))
        }
        XCTAssertFalse(unpairedBridge.recordedRPCs.contains(where: { $0.method == "create_bot" }))
    }

    // MARK: - 2. B18-BOT-02 (Bot Chat Proposals & Inline Actions)

    func testB18Bot02_PageProjectionParsesRustAndRNBotProposals() throws {
        let rustProposalJSON: [String: Any] = [
            "proposalId": "prop-rust-1",
            "name": "Release Ops",
            "face": ["shape": "square", "color": "#224466", "goat": false],
            "purpose": "Monitors TestFlight builds and release notes",
            "instructions": "Check CI status before proposing a release.",
            "reason": "You asked me to watch builds every evening",
            "expiresAt": "2027-01-01T00:00:00Z",
            "status": "pending",
        ]
        let rnProposalJSON: [String: Any] = [
            "proposalId": String(repeating: "a", count: 64),
            "expiresAt": "2027-01-01T00:00:00Z",
            "status": "pending",
            "fields": [
                "name": "Triage Helper",
                "avatar": "🛠️",
                "purpose": "Summarizes new GitHub issues",
                "instructions": "Group by severity",
                "why": "Keeps inbox quiet",
            ],
        ]

        let pageObj: [String: Any] = [
            "lines": [
                [
                    "seq": 10,
                    "type": "event",
                    "text": "Bot proposal",
                    "at": "2026-12-22T00:00:00Z",
                    "botProposal": rustProposalJSON,
                ],
                [
                    "seq": 11,
                    "type": "item.completed",
                    "at": "2026-12-22T00:01:00Z",
                    "item": [
                        "id": "notif-1",
                        "type": "notification",
                        "summary": "Proposed bot",
                        "botProposal": rnProposalJSON,
                    ],
                ],
            ],
        ]
        let data = try JSONSerialization.data(withJSONObject: pageObj)
        let pageJSON = String(decoding: data, as: UTF8.self)
        let snapshot = GoatBotPageProjection.project(
            pageJSON: pageJSON,
            activeMarkdownOverride: nil,
            botID: "env-hub::goat",
            chatID: "thr-main",
            canOperate: true
        )

        XCTAssertEqual(snapshot.rows.count, 2)
        guard case .proposal(let p1) = snapshot.rows[0].kind else {
            return XCTFail("Expected first row to be .proposal")
        }
        XCTAssertEqual(p1.proposalID, "prop-rust-1")
        XCTAssertEqual(p1.name, "Release Ops")
        XCTAssertEqual(p1.purpose, "Monitors TestFlight builds and release notes")
        XCTAssertEqual(p1.instructions, "Check CI status before proposing a release.")
        XCTAssertEqual(p1.reason, "You asked me to watch builds every evening")
        XCTAssertEqual(p1.status, .pending)
        XCTAssertEqual(p1.face?.shape, "square")

        guard case .proposal(let p2) = snapshot.rows[1].kind else {
            return XCTFail("Expected second row to be .proposal")
        }
        XCTAssertEqual(p2.proposalID, String(repeating: "a", count: 64))
        XCTAssertEqual(p2.name, "Triage Helper")
        XCTAssertEqual(p2.avatarEmoji, "🛠️")
        XCTAssertEqual(p2.reason, "Keeps inbox quiet")
    }

    @MainActor
    func testB18Bot02_ProposalActionsSingleFlightDeferExpiryAndErrorRecovery() async throws {
        let now = Date(timeIntervalSince1970: 1_797_897_600) // 2026-12-22T00:00:00Z
        let liveProposal = GoatBotProposal(
            proposalID: "prop-1",
            name: "Ops Bot",
            purpose: "Handles deploys",
            instructions: "Always run dry-run first",
            reason: "Automates repetitive checks",
            expiresAt: now.addingTimeInterval(3600),
            status: .pending
        )
        let deferProposal = GoatBotProposal(
            proposalID: "prop-2",
            name: "Docs Bot",
            purpose: "Updates docs",
            instructions: nil,
            reason: "Keeps README fresh",
            expiresAt: now.addingTimeInterval(3600),
            status: .pending
        )
        let expiredProposal = GoatBotProposal(
            proposalID: "prop-expired",
            name: "Old Bot",
            purpose: "Expired",
            instructions: nil,
            reason: "Too old",
            expiresAt: now.addingTimeInterval(-60),
            status: .pending
        )

        let bot = makeBot()
        let snapshot = GoatBotChatSnapshot(
            botID: bot.id,
            chatID: "thread-main",
            rows: [
                GoatBotChatRow(id: "row-prop-1", kind: .proposal(liveProposal), text: liveProposal.name, createdAt: now),
            ],
            proposals: [liveProposal, deferProposal, expiredProposal]
        )
        let service = Build18BotService(bots: [bot], snapshots: ["thread-main": snapshot], proposals: [liveProposal, deferProposal, expiredProposal])
        let vm = GoatBotFullViewModel(service: service, now: { now })
        await vm.start()
        for _ in 0..<20 where vm.loadPhase != .loaded { await Task.yield() }
        XCTAssertEqual(vm.loadPhase, .loaded)

        // Standalone proposals exclude ones already rendered inline in `rows`.
        XCTAssertEqual(vm.standaloneProposals.map(\.proposalID), ["prop-2", "prop-expired"])

        // Expired proposal cannot be resolved and never sends an RPC.
        XCTAssertTrue(vm.isProposalExpired(expiredProposal))
        XCTAssertFalse(vm.canResolveProposal(expiredProposal))
        await vm.resolveProposal(expiredProposal, accept: true)
        let callsAfterExpired = await service.resolveCalls.count
        XCTAssertEqual(callsAfterExpired, 0)

        // Defer hides locally without sending RPC, and restore brings it back.
        vm.deferProposal(deferProposal)
        XCTAssertTrue(vm.isProposalDeferred(deferProposal.proposalID))
        let callsAfterDefer = await service.resolveCalls.count
        XCTAssertEqual(callsAfterDefer, 0)
        vm.restoreDeferredProposal(deferProposal.proposalID)
        XCTAssertFalse(vm.isProposalDeferred(deferProposal.proposalID))

        // Error recovery: failed dismiss re-opens buttons and raises alert `"Couldn't resolve proposal"`.
        await service.setResolveError(GoatBotServiceError.failed("Proposal review is unavailable."))
        await vm.resolveProposal(deferProposal, accept: false)
        XCTAssertEqual(vm.effectiveProposalStatus(deferProposal), .pending)
        XCTAssertFalse(vm.proposalsInFlight.contains(deferProposal.proposalID))
        XCTAssertEqual(vm.alert?.title, "Couldn't resolve proposal")
        XCTAssertEqual(vm.alert?.message, "Proposal review is unavailable.")
        vm.dismissAlert()

        // Single-flight lock: rapid double-tap on Accept sends ONLY ONE RPC!
        await service.setResolveError(nil)
        await service.setHoldResolve(true)
        let firstTask = Task { await vm.resolveProposal(liveProposal, accept: true) }
        for _ in 0..<20 where !vm.proposalsInFlight.contains(liveProposal.proposalID) { await Task.yield() }
        XCTAssertTrue(vm.proposalsInFlight.contains(liveProposal.proposalID))
        XCTAssertFalse(vm.canResolveProposal(liveProposal))
        await vm.resolveProposal(liveProposal, accept: true) // second rapid tap must be ignored!
        await service.releaseResolveGate()
        await firstTask.value

        let acceptCalls = await service.resolveCalls.filter { $0.proposalID == liveProposal.proposalID }
        XCTAssertEqual(acceptCalls.count, 1)
        XCTAssertEqual(acceptCalls.first?.accept, true)
        XCTAssertEqual(vm.effectiveProposalStatus(liveProposal), .accepted)

        // Dismiss succeeds and settles to `.dismissed`.
        await vm.resolveProposal(deferProposal, accept: false)
        XCTAssertEqual(vm.effectiveProposalStatus(deferProposal), .dismissed)
    }

    @MainActor
    func testB18Bot02_LiveClientListAndResolveBotProposalsRPCs() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        let sock = try await Self.pairHost(client: client, bridge: bridge, environmentID: "env-hub", label: "Mac Studio", seedByte: 0x41)

        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: sock,
            rawJSON: #"{"type":"host_status","subId":"hs","botProposals":true}"#
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: sock,
            rawJSON: #"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","name":"GOAT Bot","role":"main","sessionThreadId":"thr-main"}}"#
        )
        await client.waitForDrainIdle()

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "list_bot_proposals":
                return (
                    true,
                    ##"{"botProposals":[{"proposalId":"prop-live-1","name":"QA Bot","face":{"shape":"round","color":"#335577","goat":false},"purpose":"Runs checks","instructions":"Run tests","reason":"Requested by user","expiresAt":"2027-02-01T00:00:00Z","status":"pending"}]}"##,
                    nil
                )
            case "resolve_bot_proposal":
                if (params["proposalId"] as? String) == "prop-live-1", (params["accept"] as? Bool) == true {
                    return (
                        true,
                        #"{"bot":{"botId":"bot_proposal_prop-live-1","name":"QA Bot","role":"member","sessionThreadId":"thr-qa"}}"#,
                        nil
                    )
                }
                return (false, nil, "bad params")
            default:
                return (false, nil, "unexpected \(method)")
            }
        }

        let listed = try await client.goatBotListProposals(botID: "env-hub::goat")
        XCTAssertEqual(listed.count, 1)
        XCTAssertEqual(listed[0].proposalID, "prop-live-1")
        XCTAssertEqual(listed[0].name, "QA Bot")

        let resolution = try await client.goatBotResolveProposal(
            botID: "env-hub::goat",
            proposalID: "prop-live-1",
            accept: true
        )
        XCTAssertEqual(resolution.status, .accepted)
        XCTAssertEqual(resolution.createdBotID, "bot_proposal_prop-live-1")
        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "resolve_bot_proposal" && $0.environmentID == "env-hub" }))
    }

    // MARK: - 3. Real Bot Files (listBotArtifacts)

    func testB18Bot03_BotFilesModelsFilterGroupingAndSizeFormatting() {
        XCTAssertEqual(GoatBotFilesFormatting.sizeLabel(0), "0 B")
        XCTAssertEqual(GoatBotFilesFormatting.sizeLabel(512), "512 B")
        XCTAssertEqual(GoatBotFilesFormatting.sizeLabel(1_536), "1.5 KB")
        XCTAssertEqual(GoatBotFilesFormatting.sizeLabel(2_621_440), "2.5 MB")

        var cal = Calendar(identifier: .gregorian)
        cal.timeZone = TimeZone(secondsFromGMT: 0)!
        let now = Date(timeIntervalSince1970: 1_797_940_800) // 2026-12-22 12:00:00 UTC
        let files: [GoatBotArtifactFile] = [
            GoatBotArtifactFile(relativePath: "reports/summary.md", sizeBytes: 2_048, modifiedAt: now.addingTimeInterval(-600)),
            GoatBotArtifactFile(relativePath: "images/chart.png", sizeBytes: 48_128, modifiedAt: now.addingTimeInterval(-3 * 86_400)),
            GoatBotArtifactFile(relativePath: "archive/spec.json", sizeBytes: 1_024, modifiedAt: now.addingTimeInterval(-14 * 86_400)),
        ]

        XCTAssertEqual(GoatBotFilesFormatting.fileName(files[0].relativePath), "summary.md")
        XCTAssertEqual(GoatBotFilesFormatting.folderName(files[0].relativePath), "reports")
        XCTAssertTrue(files[1].isMedia)
        XCTAssertFalse(files[0].isMedia)

        XCTAssertEqual(GoatBotFilesFormatting.filter(files, by: .media, query: "").map(\.relativePath), ["images/chart.png"])
        XCTAssertEqual(GoatBotFilesFormatting.filter(files, by: .files, query: "spec").map(\.relativePath), ["archive/spec.json"])

        let grouped = GoatBotFilesFormatting.groupByPeriod(files, now: now, limit: 2, calendar: cal)
        XCTAssertEqual(grouped.groups.map(\.period), [.today, .week])
        XCTAssertEqual(grouped.hiddenCount, 1)
    }

    @MainActor
    func testB18Bot03_LiveClientListBotArtifactsDirectAndFallbackRealSizesAndPreview() async throws {
        // Case A: Host directly serves `list_bot_artifacts` + `read_bot_artifact` with real byte sizes.
        let directBridge = FakeNativeClientBridge()
        let directStore = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let directClient = LiveGoatCoreClient(bridge: directBridge, identity: .preview, machineStore: directStore, enableNetworkMonitor: false)
        let directSock = try await Self.pairHost(client: directClient, bridge: directBridge, environmentID: "env-hub", label: "Mac Studio", seedByte: 0x51)
        directBridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: directSock,
            rawJSON: #"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","name":"GOAT Bot","role":"main","sessionThreadId":"thr-main"}}"#
        )
        await directClient.waitForDrainIdle()
        directBridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "list_bot_artifacts":
                return (
                    true,
                    #"{"artifacts":[{"relativePath":"reports/build18.md","size":4096,"modifiedAt":"2026-12-22T00:00:00Z","mimeType":"text/markdown"}],"truncated":false}"#,
                    nil
                )
            case "read_bot_artifact":
                if (params["relativePath"] as? String) == "reports/build18.md" {
                    return (
                        true,
                        ##"{"status":"chunk","text":"# Build 18 Report\nAll green.","size":4096,"eof":true,"mimeType":"text/markdown"}"##,
                        nil
                    )
                }
                return (false, nil, "wrong path")
            default:
                return (false, nil, "unexpected \(method)")
            }
        }
        let directListing = try await directClient.goatBotListFiles(botID: "env-hub::goat")
        XCTAssertTrue(directListing.supported)
        XCTAssertEqual(directListing.files.count, 1)
        XCTAssertEqual(directListing.files[0].relativePath, "reports/build18.md")
        XCTAssertEqual(directListing.files[0].sizeBytes, 4096)
        let directPreview = try await directClient.goatBotReadFilePreview(botID: "env-hub::goat", file: directListing.files[0])
        if case .text(let body, let truncated) = directPreview {
            XCTAssertTrue(body.contains("Build 18 Report"))
            XCTAssertFalse(truncated)
        } else {
            XCTFail("Expected .text preview from read_bot_artifact")
        }

        // Case B: GOAT 2 Rust host rejects `list_bot_artifacts` (unknown variant) -> falls back to
        // `artifact_list` + `artifact_get` hydrating REAL `rawBytes` (NEVER `sizeBytes: 0`!) and `artifact_read_text`.
        let fallbackBridge = FakeNativeClientBridge()
        let fallbackStore = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let fallbackClient = LiveGoatCoreClient(bridge: fallbackBridge, identity: .preview, machineStore: fallbackStore, enableNetworkMonitor: false)
        let fallbackSock = try await Self.pairHost(client: fallbackClient, bridge: fallbackBridge, environmentID: "env-hub", label: "Mac Studio", seedByte: 0x52)
        fallbackBridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: fallbackSock,
            rawJSON: #"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","name":"GOAT Bot","role":"main","sessionThreadId":"thr-main"}}"#
        )
        await fallbackClient.waitForDrainIdle()
        fallbackBridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "list_bot_artifacts":
                // P0-1: Real GOAT 2 Rust host scrubs serde's unknown variant and returns `bad_frame` /
                // `"not a valid list_bot_artifacts frame"` (`connection.rs:338-349`).
                return (false, nil, "not a valid list_bot_artifacts frame")
            case "artifact_list":
                return (
                    true,
                    #"{"artifactList":{"artifacts":[{"artifactId":"art_0123456789abcdef0123456789abcdef","title":"Architecture / Auth Plan","kind":"markdown","latestVersion":2,"latestVersionId":"artv_0123456789abcdef0123456789abcdef","createdAtMs":1797897000000,"updatedAtMs":1797897600000},{"artifactId":"art_fedcba9876543210fedcba9876543210","title":"Unhydrated Notes","kind":"markdown","latestVersion":1,"latestVersionId":"artv_fedcba9876543210fedcba9876543210","createdAtMs":1797896000000,"updatedAtMs":1797896000000}],"nextCursor":null}}"#,
                    nil
                )
            case "artifact_get":
                if (params["artifactId"] as? String) == "art_0123456789abcdef0123456789abcdef" {
                    return (
                        true,
                        #"{"artifactDetail":{"artifact":{"artifactId":"art_0123456789abcdef0123456789abcdef","title":"Architecture / Auth Plan","kind":"markdown","latestVersion":2,"latestVersionId":"artv_0123456789abcdef0123456789abcdef","createdAtMs":1797897000000,"updatedAtMs":1797897600000},"versions":[{"artifactId":"art_0123456789abcdef0123456789abcdef","version":2,"versionId":"artv_0123456789abcdef0123456789abcdef","contentSha256":"abc","rawBytes":8192,"pinned":false,"change":"patch","createdAtMs":1797897600000}]}}"#,
                        nil
                    )
                }
                // Simulate failed artifact_get for second item -> sizeBytes MUST stay nil (never fake 0 B).
                return (false, nil, "not_found")
            case "artifact_read_text":
                return (
                    true,
                    ##"{"artifactText":{"artifact":{"artifactId":"art_0123456789abcdef0123456789abcdef","title":"Architecture / Auth Plan","kind":"markdown","latestVersion":2,"latestVersionId":"artv_0123456789abcdef0123456789abcdef","createdAtMs":1797897000000,"updatedAtMs":1797897600000},"version":{"artifactId":"art_0123456789abcdef0123456789abcdef","version":2,"versionId":"artv_0123456789abcdef0123456789abcdef","contentSha256":"abc","rawBytes":8192,"pinned":false,"change":"patch","createdAtMs":1797897600000},"text":"# Architecture Plan\nReal hydrated bytes."}}"##,
                    nil
                )
            default:
                return (false, nil, "unexpected \(method)")
            }
        }
        let hydratedListing = try await fallbackClient.goatBotListFiles(botID: "env-hub::goat")
        XCTAssertTrue(hydratedListing.supported)
        XCTAssertEqual(hydratedListing.files.count, 2)
        // P2-4: slash in title sanitized so filename isn't split/truncated.
        XCTAssertEqual(hydratedListing.files[0].relativePath, "markdown/Architecture - Auth Plan.md")
        XCTAssertEqual(hydratedListing.files[0].fileName, "Architecture - Auth Plan.md")
        XCTAssertEqual(hydratedListing.files[0].sizeBytes, 8192, "Must hydrate real rawBytes from artifact_get, never 0")
        XCTAssertEqual(hydratedListing.files[0].artifactID, "art_0123456789abcdef0123456789abcdef")
        // P1-3: unhydrated file reports nil size (omitted in UI), NEVER fake `0 B`.
        XCTAssertNil(hydratedListing.files[1].sizeBytes)
        XCTAssertNil(hydratedListing.files[1].sizeLabel)

        let hydratedPreview = try await fallbackClient.goatBotReadFilePreview(botID: "env-hub::goat", file: hydratedListing.files[0])
        if case .text(let body, _) = hydratedPreview {
            XCTAssertTrue(body.contains("Real hydrated bytes"))
        } else {
            XCTFail("Expected .text preview from artifact_read_text")
        }
    }

    @MainActor
    func testB18Bot03_ViewModelLoadsBotFilesAndPreviews() async {
        let now = Date(timeIntervalSince1970: 1_797_940_800)
        let file = GoatBotArtifactFile(
            relativePath: "docs/notes.md",
            sizeBytes: 3_072,
            modifiedAt: now,
            mimeType: "text/markdown",
            artifactID: "art_1"
        )
        let bot = makeBot()
        let service = Build18BotService(
            bots: [bot],
            snapshots: ["thread-main": GoatBotChatSnapshot(botID: bot.id, chatID: "thread-main", rows: [])],
            filesListing: GoatBotFilesListing(files: [file], truncated: false, supported: true, machineLabel: "Mac Studio"),
            previewByPath: ["docs/notes.md": .text("# Notes\nHello", truncated: false)]
        )
        let vm = GoatBotFullViewModel(service: service, now: { now })
        await vm.start()
        for _ in 0..<20 where vm.loadPhase != .loaded { await Task.yield() }

        await vm.loadBotFiles()
        XCTAssertEqual(vm.botFilesPhase, .loaded)
        XCTAssertEqual(vm.botFiles.count, 1)
        XCTAssertEqual(vm.botFiles[0].sizeBytes, 3_072)

        await vm.openBotFilePreview(file)
        XCTAssertEqual(vm.presentedBotFilePreview?.file.relativePath, "docs/notes.md")
        if case .text(let text, _) = vm.presentedBotFilePreview?.preview {
            XCTAssertEqual(text, "# Notes\nHello")
        } else {
            XCTFail("Expected .text preview state on view model")
        }
    }

    // MARK: - 4. Coordinator P0 Addendum: Disclosure Collapse Blank-White Viewport Fix

    func testP0Addendum_DisclosureSettleSuppressesBlankCullingAnchorStorms() throws {
        var anchor = GoatBotFeedAnchorState()
        XCTAssertTrue(anchor.isFollowingBottom)
        XCTAssertFalse(anchor.isDisclosureSettling)

        let expanded = GoatBotFeedScrollGeometry.measure(
            offsetY: 1_200,
            containerHeight: 600,
            contentHeight: 1_800,
            insetBottom: 0
        )
        let collapsed = GoatBotFeedScrollGeometry.measure(
            offsetY: 1_200,
            containerHeight: 600,
            contentHeight: 1_100,
            insetBottom: 0
        )

        // Start disclosure collapse: geometry updates during settling must NEVER fire anchor jumps.
        let gen1 = anchor.beginDisclosureToggle()
        XCTAssertTrue(anchor.isDisclosureSettling)
        XCTAssertFalse(anchor.handleGeometryChange(old: expanded, new: collapsed))
        XCTAssertTrue(anchor.isFollowingBottom, "Transient shrink overshoot must not drop bottom-follow during settle")

        // A second rapid toggle supersedes gen1 so stale gen1 completion cannot end settling early.
        let gen2 = anchor.beginDisclosureToggle()
        XCTAssertFalse(anchor.finishDisclosureToggle(generation: gen1, contentFits: false))
        XCTAssertTrue(anchor.isDisclosureSettling)

        // Finishing the latest generation restores normal settling and requests one gentle clamp when content overflows.
        XCTAssertTrue(anchor.finishDisclosureToggle(generation: gen2, contentFits: false))
        XCTAssertFalse(anchor.isDisclosureSettling)

        // When content already fits in the viewport, no clamp scrollTo is requested.
        let gen3 = anchor.beginDisclosureToggle()
        XCTAssertFalse(anchor.finishDisclosureToggle(generation: gen3, contentFits: true))
        XCTAssertFalse(anchor.isDisclosureSettling)

        // Verify GoatBotChatView never attaches `.defaultScrollAnchor(..., for: .sizeChanges)` or `.alignment`,
        // keeping only `.initialOffset` so iOS 18/26 LazyVStack never culls visible rows to blank white.
        let chatViewURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Bots/Chat/GoatBotChatView.swift")
        let chatCode = try String(contentsOf: chatViewURL, encoding: .utf8)
            .split(separator: "\n")
            .filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }
            .joined(separator: "\n")
        XCTAssertTrue(chatCode.contains(".defaultScrollAnchor(.bottom, for: .initialOffset)"))
        XCTAssertFalse(chatCode.contains("for: .sizeChanges"))
        XCTAssertFalse(chatCode.contains("for: .alignment"))
    }

    // MARK: - 5. C-Gate R1 Regression Guards (P0-2, P1-1, P1-2, P1-3, P2-2, P2-3)

    @MainActor
    func testR1_CutoverGateForwardingNeverBypassesLockedGateAndForwardsWhenUnlocked() async throws {
        func makeCutoverGate(unlocked: Bool) -> BootstrapCutoverGate {
            let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: unlocked))
            let reader = LegacyExpoSecureStoreReader(
                accessGroup: "test.b18.bots.\(UUID().uuidString)",
                backend: InMemoryKeychainBackend(),
                protectedDataGate: protectedData
            )
            return BootstrapCutoverGate(
                migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData)
            )
        }

        // Pair a real LiveGoatCoreClient with a pooled Hub so we can prove sync & async cutover enforcement.
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let live = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        let secSock = try await Self.pairHost(client: live, bridge: bridge, environmentID: "env-sec", label: "Secondary", seedByte: 0x61)
        let hubSock = try await Self.pairHost(client: live, bridge: bridge, environmentID: "env-hub", label: "Hub Mac", seedByte: 0x62)
        bridge.emitInboundFrame(
            environmentID: "env-sec",
            socketID: secSock,
            rawJSON: #"{"type":"host_status","subId":"hs","poolOwner":{"v":1,"phase":"ready","clusterId":"cl-1","nodeId":"env-hub","generation":"1","rosterRevision":"1","roster":{"main":"goat"}}}"#
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: hubSock,
            rawJSON: #"{"type":"host_status","subId":"hs","poolOwner":{"v":1,"phase":"ready","clusterId":"cl-1","nodeId":"env-hub","generation":"1","rosterRevision":"1","roster":{"main":"goat"}}}"#
        )
        await live.waitForDrainIdle()

        let machines = [
            MachineSummary(id: "env-sec", name: "Secondary", transportLabel: "Pen Relay", status: .online, activeThreadCount: 0),
            MachineSummary(id: "env-hub", name: "Hub Mac", transportLabel: "Pen Relay", status: .online, activeThreadCount: 0),
        ]

        // Locked cutover gate: sync Hub target must NOT peek into `live` (falls back to standalone without bypassing gate).
        let lockedGate = makeCutoverGate(unlocked: false)
        let lockedClient: any GoatBotClientCalls = CutoverGatedGoatCoreClient(underlying: live, cutoverGate: lockedGate)
        XCTAssertEqual(lockedClient.goatBotCreationHubTarget(machines: machines, primaryMachineID: "env-sec").target, .standalone)

        // Locked async calls must fail with unlock prompt via `MobileBotForwarding`.
        do {
            _ = try await lockedClient.goatBotListProposals(botID: "env-hub::goat")
            XCTFail("Locked gate must block goatBotListProposals")
        } catch let error as GoatCoreError {
            XCTAssertTrue(error.localizedDescription.contains("Unlock your iPhone"), "Unexpected error: \(error)")
        }
        do {
            _ = try await lockedClient.goatBotListFiles(botID: "env-hub::goat")
            XCTFail("Locked gate must block goatBotListFiles")
        } catch let error as GoatCoreError {
            XCTAssertTrue(error.localizedDescription.contains("Unlock your iPhone"), "Unexpected error: \(error)")
        }

        // Unlocked cutover gate: sync Hub target reaches `live` and resolves `.direct(env-hub)`.
        let unlockedGate = makeCutoverGate(unlocked: true)
        _ = await unlockedGate.awaitMigration(waitForUnlock: false)
        let unlockedClient: any GoatBotClientCalls = CutoverGatedGoatCoreClient(underlying: live, cutoverGate: unlockedGate)
        XCTAssertEqual(
            unlockedClient.goatBotCreationHubTarget(machines: machines, primaryMachineID: "env-sec").target,
            .direct(environmentID: "env-hub", name: "Hub Mac", isHub: true)
        )
    }

    @MainActor
    func testR1_WaitingPoolHostNeverClassifiedStandaloneAndBlocksCreateBot() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        let secSock = try await Self.pairHost(client: client, bridge: bridge, environmentID: "env-sec", label: "Secondary", seedByte: 0x71)
        bridge.emitInboundFrame(
            environmentID: "env-sec",
            socketID: secSock,
            rawJSON: #"{"type":"host_status","subId":"hs","poolOwner":{"v":1,"phase":"waiting","clusterId":"cl-1"}}"#
        )
        await client.waitForDrainIdle()

        let snapshot = client.goatBotCreationHubTarget(
            machines: [MachineSummary(id: "env-sec", name: "Secondary", transportLabel: "Pen Relay", status: .online, activeThreadCount: 0)],
            primaryMachineID: "env-sec"
        )
        XCTAssertEqual(snapshot.target, .waiting)
        XCTAssertTrue(snapshot.allowedMachines.isEmpty)

        do {
            _ = try await client.createBotProfile(NewBotRequest(machineID: "env-sec", name: "Ops", purpose: "", shapeID: "round"))
            XCTFail("Waiting pooled secondary must fail closed without sending create_bot")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Finding your default machine"))
        }
        XCTAssertFalse(bridge.recordedRPCs.contains(where: { $0.method == "create_bot" }))
    }

    @MainActor
    func testR1_PathTraversalAndRemoteRelayPreviewRejectedAndOfflineFilesStayIdle() async throws {
        // P1-2 path-traversal guard
        XCTAssertTrue(LiveGoatCoreClient.isSafeBotArtifactRelativePath("reports/build18.md"))
        XCTAssertFalse(LiveGoatCoreClient.isSafeBotArtifactRelativePath("/etc/passwd"))
        XCTAssertFalse(LiveGoatCoreClient.isSafeBotArtifactRelativePath("../secret.txt"))
        XCTAssertFalse(LiveGoatCoreClient.isSafeBotArtifactRelativePath("reports/../secret.txt"))
        XCTAssertFalse(LiveGoatCoreClient.isSafeBotArtifactRelativePath("reports\\secret.txt"))
        XCTAssertFalse(LiveGoatCoreClient.isSafeBotArtifactRelativePath("reports/a\0b.txt"))

        // P1-2: Remote-relayed Hub bot preview must fail closed (never read from secondary transport host).
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        let secSock = try await Self.pairHost(client: client, bridge: bridge, environmentID: "env-sec", label: "Secondary", seedByte: 0x73)
        bridge.emitInboundFrame(
            environmentID: "env-sec",
            socketID: secSock,
            rawJSON: #"{"type":"host_status","subId":"hs","poolOwner":{"v":1,"phase":"ready","clusterId":"cl-1","nodeId":"env-remote-hub","generation":"1","rosterRevision":"1","roster":{"main":"goat"}},"poolMain":{"nodeId":"env-remote-hub","botId":"goat"}}"#
        )
        await client.waitForDrainIdle()
        client.frames.botSettings.replaceRemoteHubBotProfiles(
            transportEnvironmentID: "env-sec",
            hubNodeID: "env-remote-hub",
            botObjects: [["botId": "goat", "name": "GOAT Bot", "role": "main", "sessionThreadId": "thr-main"]]
        )
        let sampleFile = GoatBotArtifactFile(relativePath: "reports/test.md", sizeBytes: 120, modifiedAt: Date())
        do {
            _ = try await client.goatBotReadFilePreview(botID: "env-remote-hub::goat", file: sampleFile)
            XCTFail("Remote-relayed bot preview must fail closed")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Pair directly"))
        }
        XCTAssertFalse(
            bridge.recordedRPCs.contains(where: { $0.method == "read_bot_artifact" || $0.method == "artifact_read_text" }),
            "Remote-relayed bot preview must never send read_bot_artifact or artifact_read_text to secondary host"
        )

        // P1-3: Offline bot keeps `botFilesPhase == .idle` (not poisoned `.loaded` with empty list).
        let offlineBot = makeBot(isConnected: false)
        let service = Build18BotService(
            bots: [offlineBot],
            snapshots: ["thread-main": GoatBotChatSnapshot(botID: offlineBot.id, chatID: "thread-main", rows: [], canResolveProposals: false)]
        )
        let vm = GoatBotFullViewModel(service: service)
        await vm.start()
        for _ in 0..<20 where vm.loadPhase != .loaded { await Task.yield() }
        await vm.loadBotFiles()
        XCTAssertEqual(vm.botFilesPhase, .idle)

        // P2-2 & P2-3: Unknown future proposal status decodes as `.unknown` (non-actionable),
        // and `canResolveProposals == false` blocks resolution on read-only pairings.
        XCTAssertEqual(GoatBotProposalStatus(wireValue: "future_terminal_state"), .unknown)
        let pending = GoatBotProposal(proposalID: "p-ro", name: "Ops", purpose: "Checks", reason: "Help", status: .pending)
        XCTAssertFalse(vm.canResolveProposal(pending))
    }

    // MARK: - Coordinator P0 Addendum #2: RN & Desktop D3 Clean Bot Chat (Zero Inline Steps / Tool Calls)

    @MainActor
    func testD3CleanBotChat_HidesStepsLinesAndInternalNoiseForMainAndMemberBots() async throws {
        // Reproduces JUN real-device screenshot 000E3351 ("Searched the web 5 times, 1 step >" above bot reply)
        // plus Web `BotChatCleanView.test.tsx` (<remote_reports>, cross-thread agent messages, memory_search).
        let page: [String: Any] = [
            "lines": [
                [
                    "seq": 1, "type": "input.accepted", "inputId": "in-human", "at": "2026-12-21T12:00:00Z",
                    "from": ["kind": "user"], "text": "Compare the latest release notes.",
                ],
                ["seq": 2, "type": "run.started", "runId": "run-1", "inputIds": ["in-human"], "at": "2026-12-21T12:00:01Z"],
                [
                    "seq": 3, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T12:00:02Z",
                    "item": ["id": "mem-1", "type": "dynamic_tool", "toolName": "memory_search", "status": "completed"],
                ],
                [
                    "seq": 4, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T12:00:03Z",
                    "item": ["id": "ws-1", "type": "web_search", "query": "release notes 1", "status": "completed"],
                ],
                [
                    "seq": 5, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T12:00:04Z",
                    "item": ["id": "ws-2", "type": "web_search", "query": "release notes 2", "status": "completed"],
                ],
                [
                    "seq": 6, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T12:00:05Z",
                    "item": ["id": "ws-3", "type": "web_search", "query": "release notes 3", "status": "completed"],
                ],
                [
                    "seq": 7, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T12:00:06Z",
                    "item": ["id": "ws-4", "type": "web_search", "query": "release notes 4", "status": "completed"],
                ],
                [
                    "seq": 8, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T12:00:07Z",
                    "item": ["id": "ws-5", "type": "web_search", "query": "release notes 5", "status": "completed"],
                ],
                [
                    "seq": 9, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T12:00:08Z",
                    "item": ["id": "cmd-1", "type": "command_execution", "command": "pnpm test --filter raw-tool-call", "status": "completed"],
                ],
                [
                    "seq": 10, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T12:00:09Z",
                    "item": ["id": "bot-reply-1", "type": "assistant_message", "text": "Here is the clean summary."],
                ],
                ["seq": 11, "type": "run.finished", "runId": "run-1", "at": "2026-12-21T12:00:10Z"],
                [
                    "seq": 12, "type": "input.accepted", "inputId": "in-remote", "at": "2026-12-21T12:00:11Z",
                    "from": ["kind": "child", "threadId": "t-lane-b"],
                    "text": "<remote_reports>\nLane B finished: 12 tests pass.\n</remote_reports>",
                ],
                [
                    "seq": 13, "type": "item.completed", "runId": "run-2", "at": "2026-12-21T12:00:12Z",
                    "item": [
                        "id": "u-agent", "type": "user_message", "messageId": "m-agent",
                        "text": "Lane C says the build is green.",
                        "createdBy": "agent", "senderThreadId": "t-lane-c", "creationSource": "mcp",
                    ],
                ],
                ["seq": 14, "type": "run.started", "runId": "run-2", "inputIds": [], "at": "2026-12-21T12:00:13Z"],
                [
                    "seq": 15, "type": "item.started", "runId": "run-2", "at": "2026-12-21T12:00:14Z",
                    "item": ["id": "ws-live", "type": "web_search", "query": "live follow-up"],
                ],
            ],
        ]
        let data = try JSONSerialization.data(withJSONObject: page)
        let json = try XCTUnwrap(String(data: data, encoding: .utf8))

        let snap = GoatBotPageProjection.project(
            pageJSON: json,
            activeMarkdownOverride: nil,
            botID: "env-hub::goat",
            chatID: "thread-main",
            canOperate: true
        )

        // Clean transcript: ONLY human message + clean bot reply (no <remote_reports>, no agent cross-thread echo, no memory/tool rows).
        XCTAssertEqual(snap.rows.map(\.kind), [.user, .bot])
        XCTAssertEqual(snap.rows.map(\.text), ["Compare the latest release notes.", "Here is the clean summary."])
        XCTAssertNotNil(snap.activityPlacement.beforeRow["bot-reply-1"], "Projection still retains step metadata for task/work tools")
        XCTAssertNotNil(snap.activityPlacement.trailing)
        XCTAssertEqual(snap.liveStatus, .working)

        // RN `GoatBotScreen.activity.test.tsx:222` (D3): BOTH main bot and member bot keep main chat free of steps lines.
        let mainBot = makeBot(id: "env-hub::goat", name: "GOAT Bot", isConnected: true, isMain: true)
        let memberBot = makeBot(id: "env-hub::scout", name: "Scout", isConnected: true, isMain: false)
        for targetBot in [mainBot, memberBot] {
            let botSnap = GoatBotChatSnapshot(
                botID: targetBot.id,
                chatID: "thread-main",
                rows: snap.rows,
                liveStatus: .working,
                turnRunning: true,
                activityPlacement: snap.activityPlacement
            )
            let vm = GoatBotFullViewModel(service: Build18BotService(bots: [targetBot], snapshots: ["thread-main": botSnap]))
            vm.requestedBotID = targetBot.id
            await vm.start()
            for _ in 0..<20 where vm.loadPhase != .loaded { await Task.yield() }

            XCTAssertFalse(vm.showsInlineActivitySteps, "Main & member bot chat must hide inline steps by default (D3)")
            XCTAssertNil(vm.visibleActivityMarkBeforeRow("bot-reply-1"), "Must not render 'Searched the web 5 times, 1 step' above bot reply")
            XCTAssertNil(vm.visibleTrailingActivityMark, "Must not render trailing tool-call steps mark in main/member bot chat")
            XCTAssertTrue(vm.showsLiveStatusFooter, "Connected working bot keeps quiet live 'Working' footer")

            // Opting into task trace still exposes the projected marks when explicitly enabled.
            vm.showsInlineActivitySteps = true
            XCTAssertNotNil(vm.visibleActivityMarkBeforeRow("bot-reply-1"))
            XCTAssertNotNil(vm.visibleTrailingActivityMark)
        }

        // RN `GoatBotScreen.activity.test.tsx:246`: offline bot hides live progress footer (kept activity is never live).
        let offlineBot = makeBot(id: "env-hub::goat", name: "GOAT Bot", isConnected: false, isMain: true)
        let offlineSnap = GoatBotChatSnapshot(
            botID: offlineBot.id,
            chatID: "thread-main",
            rows: snap.rows,
            liveStatus: .working,
            turnRunning: true,
            activityPlacement: snap.activityPlacement
        )
        let offlineVM = GoatBotFullViewModel(service: Build18BotService(bots: [offlineBot], snapshots: ["thread-main": offlineSnap]))
        await offlineVM.start()
        for _ in 0..<20 where offlineVM.loadPhase != .loaded { await Task.yield() }
        XCTAssertFalse(offlineVM.showsLiveStatusFooter, "Offline bot must never display live 'Working' footer")

        // Source-level invariant: chat views must route steps marks through the D3-gated accessors, never raw `activityPlacement`.
        let botsChatDir = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Bots/Chat")
        let feedSource = try String(contentsOf: botsChatDir.appendingPathComponent("GoatBotChatFeedViews.swift"), encoding: .utf8)
        let viewSource = try String(contentsOf: botsChatDir.appendingPathComponent("GoatBotChatView.swift"), encoding: .utf8)
        let scrollingSource = try String(contentsOf: botsChatDir.appendingPathComponent("GoatBotChatView+Scrolling.swift"), encoding: .utf8)
        XCTAssertTrue(feedSource.contains("viewModel.visibleActivityMarkBeforeRow("))
        XCTAssertFalse(feedSource.contains("viewModel.activityPlacement."))
        XCTAssertTrue(viewSource.contains("viewModel.visibleTrailingActivityMark"))
        XCTAssertFalse(viewSource.contains("viewModel.activityPlacement."))
        XCTAssertTrue(viewSource.contains("viewModel.showsLiveStatusFooter"))
        XCTAssertTrue(scrollingSource.contains("viewModel.showsLiveStatusFooter"))
    }
}
