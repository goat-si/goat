import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build21CreditsRecoveryGroupsRpcsTests: XCTestCase {
    private nonisolated static let hubEnvID = "env-b21-hub"
    private nonisolated static let hubNodeID = "node-b21-hub"
    private nonisolated static let samplePub = Data(repeating: 0x55, count: 32).base64EncodedString()

    private func makeConnectedHubClient(
        fake: FakeNativeClientBridge
    ) async throws -> (LiveGoatCoreClient, String) {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.hubNodeID,
                displayName: "Studio Hub",
                remoteNoisePubB64: Self.samplePub,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: fake,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let hubSocket = fake.openedSockets.first(where: { $0.nodeID == Self.hubNodeID })?.socketID
            ?? "sock-\(Self.hubEnvID)"
        fake.triggerWake(with: NativeChangeBatch(
            changes: [
                .socketStateChanged(
                    environmentID: Self.hubEnvID,
                    socketID: hubSocket,
                    state: "connected",
                    detail: nil
                ),
            ],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        fake.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "hello": ["capabilities": ["provider.consumeResetCredit"]], "host": ["id": Self.hubNodeID, "name": "Studio Hub"],
                "scopes": ["orchestration:read", "orchestration:operate", "diagnostics:read", "settings:write"],
            ])
        )
        await client.waitForDrainIdle()
        return (client, hubSocket)
    }

    // MARK: - 1. U-P0-3: Usage Reset Credit Redemption

    func testConsumeResetCreditSendsRealRpcParsesAllOutcomesAndValidatesSourceTargets() async throws {
        let fake = FakeNativeClientBridge()
        let (client, _) = try await makeConnectedHubClient(fake: fake)

        final class Box: @unchecked Sendable {
            var calls: [(method: String, params: [String: Any])] = []
            var nextResponse: (Bool, String?, String?) = (true, #"{"outcome":"reset"}"#, nil)
        }
        let box = Box()
        fake.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            box.calls.append((method, params))
            if method == LiveGoatCoreClient.providerConsumeResetCreditMethod {
                return box.nextResponse
            }
            return (true, "{}", nil)
        }

        let service = ClientUsageService(client: client)

        // Direct instanceId redemption -> .reset
        let outcome = try await service.consumeResetCredit(accountID: "codex")
        XCTAssertEqual(outcome, .reset)
        XCTAssertEqual(box.calls.last?.method, "provider.consumeResetCredit")
        XCTAssertEqual(box.calls.last?.params["instanceId"] as? String, "codex")

        // Hub/source prefixed target with explicit creditId + warning
        box.nextResponse = (true, #"{"value":{"outcome":"reset","warning":"Quota refreshes in 10s."}}"#, nil)
        let hubResult = try await service.consumeResetCredit(
            accountID: "hub:pool-1:acct-9",
            environmentID: Self.hubEnvID,
            creditID: "cred-9"
        )
        XCTAssertEqual(hubResult, UsageResetCreditResult(outcome: .reset, warning: "Quota refreshes in 10s."))
        XCTAssertEqual(box.calls.last?.params["sourceId"] as? String, "pool-1")
        XCTAssertEqual(box.calls.last?.params["accountId"] as? String, "acct-9")
        XCTAssertEqual(box.calls.last?.params["creditId"] as? String, "cred-9")
        XCTAssertNil(box.calls.last?.params["instanceId"])

        // Source/hub target without creditId must fail before network dispatch
        let countBefore = box.calls.count
        do {
            _ = try await service.consumeResetCredit(accountID: "source:p1:a1", environmentID: Self.hubEnvID, creditID: nil)
            XCTFail("Expected missing creditId to throw")
        } catch {
            XCTAssertEqual(box.calls.count, countBefore)
        }

        // All remaining host outcomes
        for (raw, expected) in [
            ("nothing_to_reset", UsageResetCreditOutcome.nothingToReset),
            ("nothingToReset", UsageResetCreditOutcome.nothingToReset),
            ("no_credit", UsageResetCreditOutcome.noCredit),
            ("noCredit", UsageResetCreditOutcome.noCredit),
            ("already_redeemed", UsageResetCreditOutcome.alreadyRedeemed),
            ("alreadyRedeemed", UsageResetCreditOutcome.alreadyRedeemed),
        ] {
            box.nextResponse = (true, LiveGoatCoreClientProjections.encodeJSON(["outcome": raw]), nil)
            let res = try await service.consumeResetCredit(accountID: "codex")
            XCTAssertEqual(res, expected)
        }

        // Malformed outcome must throw
        box.nextResponse = (true, #"{"outcome":"bogus"}"#, nil)
        do {
            _ = try await service.consumeResetCredit(accountID: "codex")
            XCTFail("Expected unknown outcome to throw")
        } catch {}
    }

    func testUsageViewModelOptimisticDecrementRefreshAndRollbackOnError() async {
        final class FakeUsageService: UsageServiceProtocol, @unchecked Sendable {
            var nextResult: Result<UsageResetCreditResult, any Error> = .success(.init(outcome: .reset, warning: nil))
            var loadCount = 0
            var refreshedSnapshot: UsageSnapshot

            init(refreshedSnapshot: UsageSnapshot) {
                self.refreshedSnapshot = refreshedSnapshot
            }

            func loadUsage(window: UsageWindow) async throws -> UsageSnapshot {
                loadCount += 1
                return refreshedSnapshot
            }

            func consumeResetCredit(accountID: String) async throws -> UsageResetCreditOutcome {
                try nextResult.get().outcome
            }

            func consumeResetCredit(accountID: String, environmentID: String?, creditID: String?) async throws -> UsageResetCreditResult {
                try nextResult.get()
            }
        }

        let initialAccount = UsageLimitAccount(
            id: "codex-1",
            provider: .codex,
            name: "Codex",
            status: .blocked,
            windows: [UsageLimitWindow(id: "w1", label: "5h", usedPercent: 100)],
            resetCredits: UsageResetCredits(
                availableCount: 2,
                expiresIn: "2d 4h",
                canManage: true,
                nextCreditID: "cred-1",
                options: [UsageResetCreditOption(creditID: "cred-1", label: "Reset 5h", availableCount: 2)],
                environmentID: "studio",
                providerInstanceID: "codex"
            )
        )
        let clearedAccount = UsageLimitAccount(
            id: "codex-1",
            provider: .codex,
            name: "Codex",
            status: .ready,
            windows: [UsageLimitWindow(id: "w1", label: "5h", usedPercent: 0)],
            resetCredits: UsageResetCredits(availableCount: 1, expiresIn: "2d 4h", canManage: true)
        )
        let initialSnap = UsageSnapshot(environments: [
            UsageEnvironmentRecord(id: "studio", label: "Studio", enabled: true, connected: true, limits: [initialAccount]),
        ])
        let clearedSnap = UsageSnapshot(environments: [
            UsageEnvironmentRecord(id: "studio", label: "Studio", enabled: true, connected: true, limits: [clearedAccount]),
        ])

        let service = FakeUsageService(refreshedSnapshot: clearedSnap)
        let vm = UsageViewModel(service: service, initialSnapshot: initialSnap)

        // Failure rolls back optimistic decrement and flags error
        service.nextResult = .failure(GoatCoreError.rpcFailure(message: "Limit reset failed"))
        await vm.redeemResetCredit(accountID: "codex", environmentID: "studio", creditID: "cred-1", locale: Locale(identifier: "ko"))
        XCTAssertTrue(vm.resetCreditIsError)
        XCTAssertEqual(vm.resetCreditStatus, "Limit reset failed")
        XCTAssertEqual(vm.snapshot.environments.first?.limits.first?.resetCredits?.availableCount, 2)
        XCTAssertEqual(service.loadCount, 0)

        vm.dismissResetCreditStatus()
        XCTAssertNil(vm.resetCreditStatus)
        XCTAssertFalse(vm.resetCreditIsError)

        // Success applies reset, shows localized Korean confirmation, and refreshes live snapshot
        service.nextResult = .success(.init(outcome: .reset, warning: nil))
        await vm.redeemResetCredit(accountID: "codex", environmentID: "studio", creditID: "cred-1", locale: Locale(identifier: "ko"))
        XCTAssertFalse(vm.resetCreditIsError)
        XCTAssertEqual(vm.resetCreditStatus, "초기화 크레딧을 사용했습니다. 한도가 초기화되었습니다.")
        XCTAssertEqual(service.loadCount, 1)
        XCTAssertEqual(vm.snapshot.environments.first?.limits.first?.resetCredits?.availableCount, 1)
    }

    // MARK: - 2. U-P0-12: 7-Day Deleted Thread Recovery

    func testSevenDayDeleteReceiptsListRestoreAndPurgeEndToEnd() async throws {
        let fake = FakeNativeClientBridge()
        let (client, _) = try await makeConnectedHubClient(fake: fake)

        final class Box: @unchecked Sendable {
            var methods: [(String, [String: Any])] = []
        }
        let box = Box()
        fake.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            box.methods.append((method, params))
            switch method {
            case "list_delete_receipts":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "deleteReceipts": [
                        [
                            "receiptId": "rcpt-1",
                            "threadId": "thr-del-1",
                            "title": "Fix migration script",
                            "projectId": "proj-1",
                            "branch": "fix/mig",
                            "deletedAt": "2026-12-20T10:00:00Z",
                            "expiresAt": "2026-12-27T10:00:00Z",
                        ],
                        [
                            "receiptId": "rcpt-2",
                            "threadId": "thr-del-2",
                            "title": "Old spike",
                            "deletedAt": "2026-12-19T10:00:00Z",
                            "expiresAt": "2026-12-26T10:00:00Z",
                        ],
                        [
                            "receiptId": "rcpt-already",
                            "threadId": "thr-del-3",
                            "title": "Already restored",
                            "deletedAt": "2026-12-18T10:00:00Z",
                            "expiresAt": "2026-12-25T10:00:00Z",
                            "restoredAt": "2026-12-19T12:00:00Z",
                        ],
                    ],
                ]), nil)
            case "restore_deleted_thread":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["threadId": "thr-del-1"]), nil)
            case "purge_delete_receipt":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["purgedDeleteReceiptId": "rcpt-2"]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let source = GoatClientArchivedThreadsSource(client: client)
        let vm = SettingsArchivedThreadsViewModel(
            source: source,
            machines: [SettingsMachineRecord(id: Self.hubEnvID, label: "Studio Hub", status: .online)]
        )
        await vm.load()

        // Restored receipts are filtered out; newest first by deletedAt
        XCTAssertEqual(vm.deletedRows.map(\.receiptID), ["rcpt-1", "rcpt-2"])
        XCTAssertEqual(vm.deletedRows[0].displayTitle(locale: Locale(identifier: "en")), "Fix migration script")
        XCTAssertTrue(vm.deletedRows[0].expiryLabel(now: RFC3339FastParser.parseDate("2026-12-21T10:00:00Z")!, locale: Locale(identifier: "ko")).contains("6d"))

        // Restore rcpt-1
        await vm.restoreDeletedReceipt(vm.deletedRows[0])
        XCTAssertEqual(vm.deletedRows.map(\.receiptID), ["rcpt-2"])
        XCTAssertTrue(box.methods.contains { $0.0 == "restore_deleted_thread" && ($0.1["receiptId"] as? String) == "rcpt-1" })

        // Purge rcpt-2
        await vm.purgeDeletedReceipt(vm.deletedRows[0])
        XCTAssertTrue(vm.deletedRows.isEmpty)
        XCTAssertTrue(box.methods.contains { $0.0 == "purge_delete_receipt" && ($0.1["receiptId"] as? String) == "rcpt-2" })
        XCTAssertNil(vm.deletedErrorMessage)
    }

    // MARK: - 3. U-P0-13: Phase 3A Manual Thread Groups & Live Attention

    func testThreadGroupsSubscriptionCrudAndLiveAttentionWithCursorDedup() async throws {
        let fake = FakeNativeClientBridge()
        let (client, hubSocket) = try await makeConnectedHubClient(fake: fake)

        final class Box: @unchecked Sendable {
            var orchestrationOps: [(op: String, input: [String: Any])] = []
        }
        let box = Box()
        fake.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            if method == "orchestration_change",
               let req = params["request"] as? [String: Any],
               let op = req["op"] as? String,
               let input = req["input"] as? [String: Any] {
                box.orchestrationOps.append((op, input))
                switch op {
                case "create_group":
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "threadGroup": [
                            "groupId": "tg_new",
                            "title": input["title"] as? String ?? "Release",
                            "ownerMachine": Self.hubNodeID,
                            "members": [["machineId": Self.hubEnvID, "threadId": "thr-1", "role": "member"]],
                            "createdBy": "person",
                            "rollbackOnEmpty": false,
                            "position": 1,
                            "revision": 1,
                            "createdAt": "2026-12-22T00:00:00Z",
                            "updatedAt": "2026-12-22T00:00:00Z",
                        ],
                    ]), nil)
                case "update_group":
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "threadGroup": [
                            "groupId": input["groupId"] as? String ?? "tg_new",
                            "title": input["title"] as? String ?? "Renamed",
                            "ownerMachine": Self.hubNodeID,
                            "members": [["machineId": Self.hubEnvID, "threadId": "thr-1", "role": "member"]],
                            "createdBy": "person",
                            "rollbackOnEmpty": false,
                            "position": 1,
                            "revision": 2,
                            "createdAt": "2026-12-22T00:00:00Z",
                            "updatedAt": "2026-12-22T00:01:00Z",
                        ],
                    ]), nil)
                case "delete_group":
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "threadGroupDeleted": ["groupId": input["groupId"] as? String ?? "tg_new", "deleted": true],
                    ]), nil)
                default:
                    return (true, "{}", nil)
                }
            }
            return (true, "{}", nil)
        }

        let vm = ThreadsViewModel()
        vm.syncThreadGroupsAndAttention(client: client, connectedMachineIDs: [Self.hubEnvID])
        await Task.yield()

        // Verify raw subscribe_thread_groups & subscribe_attention frames were emitted
        let sentFrames = fake.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
        let groupSub = try XCTUnwrap(sentFrames.first(where: { ($0["type"] as? String) == "subscribe_thread_groups" }))
        let groupSubID = try XCTUnwrap(groupSub["subId"] as? String)
        let attnSub = try XCTUnwrap(sentFrames.first(where: { ($0["type"] as? String) == "subscribe_attention" }))
        let attnSubID = try XCTUnwrap(attnSub["subId"] as? String)

        // Emit HostFrame::ThreadGroups snapshot
        fake.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "thread_groups",
                "subId": groupSubID,
                "groups": [
                    [
                        "groupId": "tg_1",
                        "title": "Build 21",
                        "ownerMachine": Self.hubNodeID,
                        "members": [["machineId": Self.hubEnvID, "threadId": "thr-1", "role": "member"]],
                        "createdBy": "person",
                        "rollbackOnEmpty": false,
                        "position": 0,
                        "revision": 3,
                        "createdAt": "2026-12-22T00:00:00Z",
                        "updatedAt": "2026-12-22T00:00:00Z",
                    ],
                ],
            ])
        )
        // Emit HostFrame::Attention batch with gap
        fake.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "attention",
                "subId": attnSubID,
                "events": [
                    [
                        "botId": "bot-main",
                        "botName": "GOAT",
                        "threadId": "thr-1",
                        "eventId": "ev-10",
                        "sequence": 10,
                        "kind": "approval",
                        "generation": 1,
                        "occurredAt": "2026-12-22T01:00:00Z",
                    ],
                ],
                "gap": ["from": 1, "to": 9],
            ])
        )

        // Yield deterministically until AsyncStream delivers on MainActor (no fixed sleep)
        for _ in 0..<200 where vm.groupsAndAttention.allGroups.isEmpty || vm.groupsAndAttention.attentionEvents.isEmpty {
            await Task.yield()
        }

        XCTAssertTrue(vm.groupsAndAttention.hasLiveGroups)
        XCTAssertEqual(vm.groupsAndAttention.allGroups.map(\.groupID), ["tg_1"])
        XCTAssertEqual(vm.groupsAndAttention.attentionEvents.map(\.eventID), ["ev-10"])
        XCTAssertEqual(vm.groupsAndAttention.lastAttentionSequence(for: Self.hubEnvID), 10)
        XCTAssertEqual(vm.groupsAndAttention.lastAttentionGapByEnvironment[Self.hubEnvID], ThreadAttentionGapRecord(from: 1, to: 9))

        // Resolve sections against threads
        let sampleThread = ThreadSummary(
            id: HostScopedThreadID.format(environmentID: Self.hubEnvID, threadID: "thr-1"),
            title: "Ship iOS B21",
            projectName: "goat",
            machineName: "Studio Hub",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: Self.hubEnvID,
            status: .approval
        )
        let sections = vm.resolvedThreadGroupSections(threads: [sampleThread])
        XCTAssertEqual(sections.count, 1)
        XCTAssertEqual(sections[0].threads.map(\.id), [sampleThread.id])
        XCTAssertEqual(sections[0].needsAttentionCount, 1)

        // Manual CRUD: create -> rename -> delete
        let created = await vm.groupsAndAttention.createManualGroup(
            title: "Release",
            threads: [sampleThread],
            environmentID: Self.hubEnvID,
            client: client
        )
        XCTAssertEqual(created?.groupID, "tg_new")
        let renamed = await vm.groupsAndAttention.renameGroup(try XCTUnwrap(created), newTitle: "Release v21", client: client)
        XCTAssertEqual(renamed?.title, "Release v21")
        XCTAssertEqual(renamed?.revision, 2)
        let deleted = await vm.groupsAndAttention.deleteGroup(try XCTUnwrap(renamed), client: client)
        XCTAssertTrue(deleted)
        XCTAssertEqual(box.orchestrationOps.map(\.op), ["create_group", "update_group", "delete_group"])

        vm.groupsAndAttention.stopAll()
    }

    // MARK: - 4. U-P0-4: rewind_branch, switch_branch, list_bot_work, work_stall_wait/stop, send_chat_approval

    func testRewindAndSwitchBranchWireContractsAndPhonePolicyGuards() async throws {
        let fake = FakeNativeClientBridge()
        let (client, _) = try await makeConnectedHubClient(fake: fake)

        final class Box: @unchecked Sendable {
            var calls: [(String, [String: Any])] = []
        }
        let box = Box()
        fake.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            box.calls.append((method, params))
            switch method {
            case "rewind_branch":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "branchSwitched": [
                        "threadId": "thr-b1",
                        "seq": 42,
                        "activeHeadRunId": "run-1",
                        "executionMode": "native_fork",
                        "switched": true,
                        "inputId": "inp-9",
                    ],
                ]), nil)
            case "switch_branch":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "branchSwitched": [
                        "threadId": "thr-b1",
                        "seq": 43,
                        "activeHeadRunId": "run-2",
                        "executionMode": "native_resume",
                        "switched": true,
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let scopedID = HostScopedThreadID.format(environmentID: Self.hubEnvID, threadID: "thr-b1")
        let vm = ThreadDetailViewModel(threadID: scopedID, machineID: Self.hubEnvID, client: client)

        let rewind = await vm.rewindBranch(targetRunID: "run-2", newText: "Retry with Swift 6")
        XCTAssertEqual(rewind?.activeHeadRunID, "run-1")
        XCTAssertEqual(rewind?.executionMode, .nativeFork)
        XCTAssertEqual(rewind?.inputID, "inp-9")

        let rewindCall = try XCTUnwrap(box.calls.first(where: { $0.0 == "rewind_branch" }))
        XCTAssertEqual(rewindCall.1["threadId"] as? String, "thr-b1")
        XCTAssertEqual(rewindCall.1["targetRunId"] as? String, "run-2")
        XCTAssertEqual(rewindCall.1["newText"] as? String, "Retry with Swift 6")
        // Phone policy: machine & restoreCheckpointTurn MUST be omitted
        XCTAssertNil(rewindCall.1["machine"])
        XCTAssertNil(rewindCall.1["restoreCheckpointTurn"])

        let switched = await vm.switchBranch(targetRunID: "run-2")
        XCTAssertEqual(switched?.activeHeadRunID, "run-2")
        XCTAssertEqual(switched?.executionMode, .nativeResume)
        let switchCall = try XCTUnwrap(box.calls.first(where: { $0.0 == "switch_branch" }))
        XCTAssertEqual(switchCall.1["targetRunId"] as? String, "run-2")
        XCTAssertNil(switchCall.1["machine"])

        // Remote relayed threads MUST fail closed on paired phone
        do {
            _ = try await client.rewindThreadBranch(
                threadID: HostScopedThreadID.format(environmentID: Self.hubEnvID, threadID: "goat2-remote:peer-1:thr-r"),
                targetRunID: "run-1"
            )
            XCTFail("Expected remote thread rewind to fail closed")
        } catch {}
    }

    func testBotWorkListStallWaitStopAndSendChatApproval() async throws {
        let fake = FakeNativeClientBridge()
        let (client, _) = try await makeConnectedHubClient(fake: fake)

        final class Box: @unchecked Sendable {
            var calls: [(String, [String: Any])] = []
        }
        let box = Box()
        fake.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            box.calls.append((method, params))
            switch method {
            case "list_bot_work":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "botWork": [
                        [
                            "workKey": "ios-b21",
                            "threadId": "thr-w1",
                            "title": "Build iOS 21",
                            "state": "no_progress",
                            "since": "2026-12-22T00:00:00Z",
                            "machine": "Studio Hub",
                            "deliverables": ["done": 2, "total": 4],
                        ],
                    ],
                ]), nil)
            case "work_stall_wait":
                return (true, "{}", nil)
            case "work_stall_stop":
                return (false, nil, "thread_not_found: stall already cleared")
            case "send_chat_approval":
                return (true, "{}", nil)
            default:
                return (true, "{}", nil)
            }
        }

        let controller = BotWorkController(client: client, environmentID: Self.hubEnvID, botID: "goat")
        await controller.refresh()
        XCTAssertEqual(controller.rows.count, 1)
        XCTAssertEqual(controller.rows[0].state, .noProgress)
        XCTAssertEqual(controller.rows[0].deliverables, BotWorkDeliverablesRecord(done: 2, total: 4))

        let notice = BotWorkStallNotice(
            threadID: "thr-w1",
            runID: "run-w1",
            lastActivityAt: "2026-12-22T00:00:00.000Z",
            title: ""
        )
        let active = controller.visibleStalls(from: [notice])
        XCTAssertEqual(active.count, 1)
        XCTAssertEqual(active[0].title, "Build iOS 21")

        await controller.keepWaiting(on: active[0])
        XCTAssertTrue(controller.visibleStalls(from: [notice]).isEmpty)
        let waitCall = try XCTUnwrap(box.calls.first(where: { $0.0 == "work_stall_wait" }))
        XCTAssertEqual(waitCall.1["threadId"] as? String, "thr-w1")
        XCTAssertEqual(waitCall.1["runId"] as? String, "run-w1")

        // Direct stopStalledBotWork maps host `thread_not_found` -> .alreadyCleared
        let stopRes = try await client.stopStalledBotWork(
            environmentID: Self.hubEnvID,
            workerThreadID: "thr-w1",
            runID: "run-w1",
            lastActivityAt: "2026-12-22T00:00:00Z"
        )
        XCTAssertNotNil(box.calls.first(where: { $0.0 == "work_stall_stop" }))
        XCTAssertEqual(stopRes, .alreadyCleared)

        // send_chat_approval exact wire contract + 64-char validation
        let binding = ChatApprovalTargetBindingRecord(
            requestID: "req-1",
            approvalContentHash: String(repeating: "f", count: 64),
            cardRevision: 12,
            expiresAtMs: 1_900_000_000_000
        )
        try await client.sendChatApproval(
            environmentID: Self.hubEnvID,
            threadID: "thr-w1",
            text: "Approve",
            binding: binding
        )
        let approvalCall = try XCTUnwrap(box.calls.first(where: { $0.0 == "send_chat_approval" }))
        XCTAssertEqual(approvalCall.1["text"] as? String, "Approve")
        let wireBinding = try XCTUnwrap(approvalCall.1["chatApprovalBinding"] as? [String: Any])
        XCTAssertEqual(wireBinding["requestId"] as? String, "req-1")
        XCTAssertEqual(wireBinding["cardRevision"] as? UInt64 ?? (wireBinding["cardRevision"] as? NSNumber)?.uint64Value, 12)

        do {
            try await client.sendChatApproval(
                environmentID: Self.hubEnvID,
                threadID: "thr-w1",
                text: String(repeating: "a", count: 65),
                binding: binding
            )
            XCTFail("Expected >64 char chat approval text to be rejected")
        } catch {}
    }

    // MARK: - 5. U-P1-6: 6 Additional Phone-Allowed RPCs

    func testExtendedSixPhoneAllowedRpcsWireContracts() async throws {
        let fake = FakeNativeClientBridge()
        let (client, _) = try await makeConnectedHubClient(fake: fake)

        final class Box: @unchecked Sendable {
            var methods: [String] = []
        }
        let box = Box()
        fake.rpcResponder = { method, _ in
            box.methods.append(method)
            switch method {
            case "import_from_dev":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "devImport": [
                        "settings": "imported",
                        "providerInstances": "imported",
                        "providerInstancesImported": 2,
                        "projects": "imported",
                        "projectsImported": 3,
                        "projectsSkipped": 1,
                        "approvedSetupScripts": "skipped",
                        "approvedSetupScriptsImported": 0,
                    ],
                ]), nil)
            case "artifact_render_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "artifactRender": [
                        "renderUrl": "/api/artifacts/render/tok1/index.html",
                        "expiresAt": 1_800_000_000_000,
                        "artifactId": "art_1",
                        "version": 2,
                        "versionId": "artv_2",
                        "contentSha256": String(repeating: "a", count: 64),
                        "frameGeneration": 1,
                        "capabilities": ["storage": true],
                        "bridgeHandle": "bh_1",
                    ],
                ]), nil)
            case "bot_api":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "botApi": [
                        "status": [
                            "botId": "goat",
                            "enabled": true,
                            "keyId": "k-1",
                            "keyHint": "gbak_1234",
                            "keyGeneration": 3,
                            "actsAsOwner": false,
                            "permissionVersion": 1,
                            "path": "/v1/bots/goat/messages",
                        ],
                        "attempts": [
                            ["at": "2026-12-22T00:00:00Z", "firstAt": "2026-12-22T00:00:00Z", "status": 200, "code": "ok", "asOwner": false, "count": 1],
                        ],
                    ],
                ]), nil)
            case "list_desktop_apps":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "desktopApps": [
                        "platform": "macos",
                        "computerUseEnabled": true,
                        "windowTitlesAvailable": true,
                        "apps": [
                            ["id": "xcode", "name": "Xcode", "bundleId": "com.apple.dt.Xcode", "running": true, "frontmost": true, "installed": true, "alwaysAllowed": true],
                        ],
                    ],
                ]), nil)
            case "open_project_folder":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "projectOpened": [
                        "project": ["id": "proj-9", "title": "goat", "workspaceRoot": "/Users/dev/goat"],
                        "created": true,
                    ],
                ]), nil)
            case "surface_icon_url":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "assetUrl": ["relativeUrl": "/api/assets/tok/surface-icon.png", "expiresAt": 1_800_000_000_000],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let devImport = try await client.importFromDev(environmentID: Self.hubEnvID)
        XCTAssertEqual(devImport.projectsImported, 3)

        let render = try await client.openArtifactRender(environmentID: Self.hubEnvID, artifactID: "art_1", storageCapability: true)
        XCTAssertEqual(render.renderURL, "/api/artifacts/render/tok1/index.html")
        XCTAssertTrue(render.storageGranted)

        let apiStatus = try await client.queryBotApiStatus(environmentID: Self.hubEnvID, botID: "goat")
        XCTAssertTrue(apiStatus.enabled)
        XCTAssertEqual(apiStatus.keyHint, "gbak_1234")

        let attempts = try await client.listBotApiAttempts(environmentID: Self.hubEnvID, botID: "goat")
        XCTAssertEqual(attempts.count, 1)

        let desktopApps = try await client.listDesktopApps(environmentID: Self.hubEnvID)
        XCTAssertEqual(desktopApps.apps.first?.name, "Xcode")

        let opened = try await client.openProjectFolder(environmentID: Self.hubEnvID, workspaceRoot: "/Users/dev/goat")
        XCTAssertTrue(opened.created)
        XCTAssertEqual(opened.projectID, "proj-9")

        let validHash = String(repeating: "b", count: 64)
        let icon = try await client.mintSurfaceIconURL(environmentID: Self.hubEnvID, iconHash: validHash)
        XCTAssertEqual(icon.relativeURL, "/api/assets/tok/surface-icon.png")
        XCTAssertEqual(icon.expiresAtMs, 1_800_000_000_000)

        // Reject invalid iconHash length
        do {
            _ = try await client.mintSurfaceIconURL(environmentID: Self.hubEnvID, iconHash: "short")
            XCTFail("Expected invalid iconHash to throw")
        } catch {}

        XCTAssertEqual(
            Set(box.methods),
            ["import_from_dev", "artifact_render_open", "bot_api", "list_desktop_apps", "open_project_folder", "surface_icon_url"]
        )
    }

    // MARK: - 6. C-Gate R1 Regressions (Forwarding Gate, Pooling, Concurrent Rollback, Sub Lifecycle, Project Filter)

    func testCutoverGatedDeferredForwardingEnforcesGateAndForwardsStreams() async throws {
        let fake = FakeNativeClientBridge()
        let (live, hubSocket) = try await makeConnectedHubClient(fake: fake)

        // Blocked cutover gate (protected data unavailable -> incomplete) MUST refuse streams and send zero subscribe frames
        let lockedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: false))
        let blockedMigrator = LegacyExpoSecureStoreMigrator(
            reader: LegacyExpoSecureStoreReader(backend: InMemoryKeychainBackend(), protectedDataGate: lockedData),
            protectedDataGate: lockedData
        )
        let blockedGate = BootstrapCutoverGate(migrator: blockedMigrator)
        _ = await blockedGate.awaitMigration(waitForUnlock: false)
        let blockedClient = CutoverGatedGoatCoreClient(underlying: live, cutoverGate: blockedGate)
        let rawBefore = fake.rawFramesSent.count
        var blockedEvents: [ThreadGroupsSubscriptionEvent] = []
        for await ev in blockedClient.subscribeThreadGroups(environmentID: Self.hubEnvID) {
            blockedEvents.append(ev)
        }
        XCTAssertTrue(blockedEvents.isEmpty)
        XCTAssertEqual(fake.rawFramesSent.count, rawBefore)

        // Ready nested CutoverGatedGoatCoreClient MUST unwrap recursively via mobileLiveClient and deliver real frames
        let unlockedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let readyMigrator = LegacyExpoSecureStoreMigrator(
            reader: LegacyExpoSecureStoreReader(backend: InMemoryKeychainBackend(), protectedDataGate: unlockedData),
            protectedDataGate: unlockedData
        )
        let readyGate = BootstrapCutoverGate(migrator: readyMigrator)
        _ = await readyGate.awaitMigration(waitForUnlock: false)
        let innerGated = CutoverGatedGoatCoreClient(underlying: live, cutoverGate: readyGate)
        let readyClient = CutoverGatedGoatCoreClient(underlying: innerGated, cutoverGate: readyGate)
        let vm = ThreadsViewModel()
        vm.syncThreadGroupsAndAttention(client: readyClient, connectedMachineIDs: [Self.hubEnvID])
        for _ in 0..<200 where !fake.rawFramesSent.contains(where: { $0.text.contains("subscribe_thread_groups") }) {
            await Task.yield()
        }
        let sentFrames = fake.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
        let groupSub = try XCTUnwrap(sentFrames.last(where: { ($0["type"] as? String) == "subscribe_thread_groups" }))
        let groupSubID = try XCTUnwrap(groupSub["subId"] as? String)
        fake.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "thread_groups",
                "subId": groupSubID,
                "groups": [
                    [
                        "groupId": "tg_gated",
                        "title": "Gated Group",
                        "ownerMachine": Self.hubNodeID,
                        "members": [],
                        "createdBy": "person",
                        "rollbackOnEmpty": false,
                        "position": 0,
                        "revision": 1,
                        "createdAt": "2026-12-22T00:00:00Z",
                        "updatedAt": "2026-12-22T00:00:00Z",
                    ],
                ],
            ])
        )
        for _ in 0..<200 where vm.groupsAndAttention.allGroups.isEmpty {
            await Task.yield()
        }
        XCTAssertEqual(vm.groupsAndAttention.allGroups.map(\.groupID), ["tg_gated"])

        // Removing environment clears attention reducer & prevents resurrection; refusal breaks out cleanly
        let attnSub = try XCTUnwrap(sentFrames.last(where: { ($0["type"] as? String) == "subscribe_attention" }))
        let attnSubID = try XCTUnwrap(attnSub["subId"] as? String)
        fake.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "attention",
                "subId": attnSubID,
                "events": [[
                    "botId": "b1", "botName": "GOAT", "threadId": "t1",
                    "eventId": "ev-99", "sequence": 99, "kind": "question",
                    "generation": 1, "occurredAt": "2026-12-22T02:00:00Z",
                ]],
            ])
        )
        for _ in 0..<200 where vm.groupsAndAttention.attentionEvents.isEmpty {
            await Task.yield()
        }
        XCTAssertEqual(vm.groupsAndAttention.attentionEvents.map(\.eventID), ["ev-99"])
        vm.syncThreadGroupsAndAttention(client: readyClient, connectedMachineIDs: [])
        XCTAssertTrue(vm.groupsAndAttention.attentionEvents.isEmpty)
        XCTAssertNil(vm.groupsAndAttention.lastAttentionSequence(for: Self.hubEnvID))
    }

    func testPooledUsageAccountsPreservesManageableRoutingAndConcurrentRollbackDoesNotClobber() async throws {
        let now = Date(timeIntervalSince1970: 50_000)
        let olderManageable = UsageLimitAccount(
            id: "codex-acct",
            provider: .codex,
            name: "Codex",
            resetCredits: UsageResetCredits(
                availableCount: 3,
                expiresIn: "4d",
                canManage: true,
                nextCreditID: "cred-A",
                options: [UsageResetCreditOption(creditID: "cred-A", label: "Reset A", availableCount: 3)],
                environmentID: "env-A",
                providerInstanceID: "inst-A"
            ),
            checkedAt: now.addingTimeInterval(-60)
        )
        let newerReadOnly = UsageLimitAccount(
            id: "codex-acct",
            provider: .codex,
            name: "Codex",
            resetCredits: UsageResetCredits(
                availableCount: 1,
                expiresIn: "2d",
                canManage: false,
                nextCreditID: nil,
                options: [],
                environmentID: "env-B",
                providerInstanceID: "inst-B"
            ),
            checkedAt: now
        )
        let pooled = pooledUsageAccounts([
            UsageEnvironmentRecord(id: "env-A", label: "A", enabled: true, connected: true, limits: [olderManageable]),
            UsageEnvironmentRecord(id: "env-B", label: "B", enabled: true, connected: true, limits: [newerReadOnly]),
        ], now: now)
        let credits = try XCTUnwrap(pooled.first?.resetCredits)
        // Balance follows newer report, while manageable routing stays pinned to env-A!
        XCTAssertEqual(credits.availableCount, 1)
        XCTAssertEqual(credits.expiresIn, "2d")
        XCTAssertTrue(credits.canManage)
        XCTAssertEqual(credits.environmentID, "env-A")
        XCTAssertEqual(credits.providerInstanceID, "inst-A")
        XCTAssertEqual(credits.nextCreditID, "cred-A")

        // Concurrent refresh during failing redeemResetCredit must NOT clobber newer snapshot
        final class RacyUsageService: UsageServiceProtocol, @unchecked Sendable {
            var newerSnapshot: UsageSnapshot
            var onRedeemStarted: (@MainActor () async -> Void)?
            init(newerSnapshot: UsageSnapshot) { self.newerSnapshot = newerSnapshot }
            func loadUsage(window: UsageWindow) async throws -> UsageSnapshot { newerSnapshot }
            func consumeResetCredit(accountID: String) async throws -> UsageResetCreditOutcome { .noCredit }
            func consumeResetCredit(accountID: String, environmentID: String?, creditID: String?) async throws -> UsageResetCreditResult {
                await onRedeemStarted?()
                throw GoatCoreError.rpcFailure(message: "Network dropped")
            }
        }
        let staleSnap = UsageSnapshot(environments: [
            UsageEnvironmentRecord(id: "env-A", label: "A", enabled: true, connected: true, limits: [olderManageable]),
        ])
        let freshSnap = UsageSnapshot(environments: [
            UsageEnvironmentRecord(id: "env-A", label: "A", enabled: true, connected: true, totals: UsageTotals(totalTokens: 99_999), limits: [olderManageable]),
        ])
        let racy = RacyUsageService(newerSnapshot: freshSnap)
        let vm = UsageViewModel(service: racy, initialSnapshot: staleSnap)
        racy.onRedeemStarted = {
            await vm.refresh()
        }
        await vm.redeemResetCredit(accountID: "inst-A", environmentID: "env-A", creditID: "cred-A")
        XCTAssertEqual(vm.snapshot.environments.first?.totals.totalTokens, 99_999)
        XCTAssertTrue(vm.resetCreditIsError)
    }

    func testThreadGroupsProjectFilterSupportsUnifiedRepoKeysAndExcludesUnmatchedProjectlessGroups() {
        let catalog = ThreadProjectRepositoryCatalog(projects: [
            NewTaskProjectOption(
                id: "proj-goat",
                environmentId: "env-1",
                title: "goat",
                workspaceRoot: "/Users/dev/goat",
                repositoryIdentity: "github.com/goat-si/goat"
            ),
        ])
        let goatThread = ThreadSummary(
            id: HostScopedThreadID.format(environmentID: "env-1", threadID: "t-goat"),
            title: "Goat task", projectName: "goat", machineName: "Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, isArchived: false,
            machineID: "env-1", projectID: "proj-goat", projectTitle: "goat"
        )
        let otherThread = ThreadSummary(
            id: HostScopedThreadID.format(environmentID: "env-1", threadID: "t-other"),
            title: "Other task", projectName: "other", machineName: "Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, isArchived: false,
            machineID: "env-1", projectID: "proj-other", projectTitle: "other"
        )
        let repoGroup = ThreadGroupRecord(
            groupID: "tg-repo", environmentID: "env-1", title: "Goat Group",
            ownerMachine: "env-1", projectID: "proj-goat",
            members: [ThreadGroupMemberRecord(machineID: "env-1", threadID: "t-goat")],
            position: 0
        )
        let matchingProjectless = ThreadGroupRecord(
            groupID: "tg-none-match", environmentID: "env-1", title: "Cross Group",
            ownerMachine: "env-1", projectID: nil,
            members: [ThreadGroupMemberRecord(machineID: "env-1", threadID: "t-goat")],
            position: 1
        )
        let unmatchedProjectless = ThreadGroupRecord(
            groupID: "tg-none-other", environmentID: "env-1", title: "Other Group",
            ownerMachine: "env-1", projectID: nil,
            members: [ThreadGroupMemberRecord(machineID: "env-1", threadID: "t-other")],
            position: 2
        )
        let unifiedKey = ThreadProjectRepositoryCatalog.unifiedKey(forRepositoryIdentity: "github.com/goat-si/goat")
        let sections = ThreadGroupResolution.resolveSections(
            groups: [repoGroup, matchingProjectless, unmatchedProjectless],
            threads: [goatThread, otherThread],
            projectFilter: unifiedKey,
            projectCatalog: catalog
        )
        XCTAssertEqual(sections.map(\.id), ["tg-repo", "tg-none-match"])
    }
}
