import XCTest
@testable import GoatMobileiOSCore

/// What the New bot sheet, the member editor and the Board sheet send, and what they drop.
extension Build25BotsVoiceTests {
    // MARK: - New bot (BO-02)

    func testPicksStayOnTheComputerTheyWerePickedOn() async throws {
        let look = Build25Look()
        let model = newBot(look)
        await model.loadModels()
        XCTAssertFalse(model.hasUnsavedText, "a new sheet closes when the computer changes")
        model.purpose = "Watch the release"
        XCTAssertTrue(model.hasUnsavedText, "and one with words in it stays")
        model.purpose = ""
        model.modelChoiceID = "codex::fast-env-1"
        await model.uploadPhoto(Data("p".utf8), unreadable: "")
        let late = try XCTUnwrap(model.makeGenerator())
        await late.generate()
        model.selectMachine(.init(id: "env-2", name: "Mini"))
        await late.use()
        XCTAssertNil(model.imagePath, "A picture made for the other computer")
        await model.loadModels()
        XCTAssertEqual(model.modelChoices.map(\.model), ["usual-env-2", "fast-env-2"])
        let sent = try await submitted(model)
        XCTAssertNil(sent.model)
        XCTAssertNil(sent.imagePath)
        XCTAssertEqual(sent.colorHex, model.colorHex, "The colour on screen")
    }

    /// The Hub took over between opening the sheet and Create: the picture is on the old computer.
    func testCreateBotRefusesPicksThatStayedOnAnotherComputer() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines(["env-sec", "env-hub"].map {
            PersistedPairedMachineRecord(
                environmentID: $0, nodeID: $0, displayName: $0, remoteNoisePubB64: Data(repeating: 0x22, count: 32).base64EncodedString(),
                relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            )
        })
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()
        for environmentID in ["env-sec", "env-hub"] {
            let socketID = bridge.openedSockets.last { $0.socketID.contains(environmentID) }?.socketID ?? "sock-\(environmentID)"
            bridge.triggerWake(with: NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: environmentID, socketID: socketID, state: "connected", detail: nil)], hasMore: false
            ))
            await client.waitForDrainIdle()
            let owner: [String: Any] = [
                "v": 1, "phase": "ready", "clusterId": "c", "nodeId": "env-hub", "generation": "2", "rosterRevision": "1", "roster": ["main": "goat"],
            ]
            let hello: [String: Any] = [
                "type": "phone_hello", "environmentId": environmentID, "label": environmentID, "trustLevel": "owner",
                "scopes": ["orchestration:read", "orchestration:operate"],
            ]
            for frame in [hello, ["type": "host_status", "subId": "hs", "poolOwner": owner]] {
                bridge.emitInboundFrame(environmentID: environmentID, socketID: socketID, rawJSON: Build22BotsFullParityTests.json(frame))
            }
            await client.waitForDrainIdle()
        }
        bridge.rpcResponder = { _, _ in (true, "{\"bot\":{\"botId\":\"new\"}}", nil) }
        var request = NewBotRequest(machineID: "env-sec", name: "Ops", purpose: "", shapeID: "cat", imagePath: "/api/bots/avatars/av_1.png")
        do {
            _ = try await client.createBotProfile(request)
            XCTFail("The Hub does not have that picture")
        } catch NewBotError.computerChanged(let id, _) { XCTAssertEqual(id, "env-hub") }
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "create_bot" })
        request.imagePath = nil
        let created = try await client.createBotProfile(request)
        XCTAssertEqual(created.machineID, "env-hub")
    }

    private func newBot(_ look: Build25Look) -> NewBotSheetModel {
        NewBotSheetModel(
            openedOnMachineID: "env-1", machineName: "Studio",
            onlineMachines: [.init(id: "env-1", name: "Studio"), .init(id: "env-2", name: "Mini")], takenNames: [], look: look.service
        )
    }

    func testAComputerThatGoesAwayWhileTheSheetIsOpenKeepsTheWords() {
        let model = newBot(Build25Look())
        model.notePurpose("Watches the lantern")
        XCTAssertTrue(model.canSubmit)
        model.updateMachines([.init(id: "env-2", name: "Mini")])
        XCTAssertFalse(model.canSubmit)
        XCTAssertNotNil(model.unavailableReason)
        XCTAssertTrue(model.machinePickerEnabled, "the one that is left can be chosen")
        XCTAssertEqual(model.machineID, "env-1")
        XCTAssertEqual(model.purpose, "Watches the lantern")
        model.updateMachines([.init(id: "env-1", name: "Studio")])
        XCTAssertTrue(model.canSubmit)
    }

    private func submitted(_ model: NewBotSheetModel) async throws -> NewBotRequest {
        var sent: NewBotRequest?
        _ = await model.submit { request in
            sent = request
            return BotCreateResult(botID: "new", machineID: request.machineID, sessionThreadID: nil)
        }
        return try XCTUnwrap(sent)
    }

    // MARK: - A revoked computer's saved bots (PL-02)

    func testARevokedComputerLeavesNoSavedBots() async throws {
        let suite = "build25-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        func item(_ id: String, _ machineID: String) -> BotRosterItem {
            BotRosterItem(
                id: id, name: "\(id) name", roleSummary: "\(id) role", machineID: machineID, activityState: .idle, needsYou: false, unreadCount: 0,
                activeThreadID: nil, face: BotFaceDescriptor(shape: "cat", color: "#5C9A57", isGoat: false)
            )
        }
        let cache = BotRosterDiskCache(defaults: defaults)
        cache.save(bots: [item("gone", "revoked")], scopeKey: "revoked")
        cache.save(bots: [item("gone", "revoked"), item("kept", "studio")], scopeKey: "studio")
        // Still queued when the computer is removed.
        cache.saveAsync(bots: [item("late", "revoked"), item("kept", "studio")], scopeKey: "elsewhere")
        cache.removeMachine("revoked")
        await cache.waitForPendingIO()

        let saved = String(decoding: try XCTUnwrap(defaults.data(forKey: BotRosterDiskCache.storageKey)), as: UTF8.self)
        for word in ["gone", "late", "revoked"] { XCTAssertFalse(saved.contains(word), word) }
        let machines = ["revoked", "studio"].map {
            MachineSummary(id: $0, name: $0, transportLabel: "", status: .offline, activeThreadCount: 0)
        }
        let next = BotRosterDiskCache(defaults: defaults)
        for scope in ["revoked", "studio", "elsewhere", ""] {
            XCTAssertEqual(next.loadOfflineBots(scopeKey: scope, machines: machines).map(\.id), scope == "revoked" ? [] : ["kept"], scope)
        }
        let faces = await next.loadKnownFaces()
        XCTAssertEqual(Array(faces.keys), [BotKnownFaces.key("studio", "kept")])
    }

    // MARK: - The Board (BT-12)

    func testAReadOnlyBoardAndAThreadElsewhereCannotJoin() async throws {
        let hub = try await boardHub()
        hub.answer("board_action", with: Self.board(readOnly: true))
        let closed = try await handoff(hub)
        await closed.load()
        XCTAssertEqual(closed.peek?.isReadOnly, true)
        XCTAssertEqual(closed.peek?.canJoin, false)

        hub.answer("board_action", with: Self.board())
        let elsewhere = try await handoff(hub, machineID: "another-computer")
        await elsewhere.load()
        XCTAssertEqual(elsewhere.peek?.canJoin, false)
        await elsewhere.join()
        XCTAssertFalse(hub.calls("board_action").contains { ($0["action"] as? [String: Any])?["action"] as? String == "join_thread" })
    }

    func boardHub() async throws -> Build22BotsFullParityTests.Hub {
        let hub = try await bots.hub([["type": "host_status", "subId": "hs", "boardWs": true]])
        hub.answer("board_action", with: Self.board())
        return hub
    }

    func handoff(
        _ hub: Build22BotsFullParityTests.Hub, machineID: String = Build22BotsFullParityTests.hub
    ) async throws -> GoatBotBoardHandoffModel {
        let model = withWork(await bots.chat(hub), machineID: machineID)
        let thread = try XCTUnwrap(model.homeWorkItems.first?.thread)
        return try XCTUnwrap(model.boardHandoff(for: thread, scopedID: "\(machineID)::\(thread.id)"))
    }

    private nonisolated static func board(readOnly: Bool = false, joined: Bool = false) -> @Sendable ([String: Any]) -> [String: Any] {
        { params in
            let action = params["action"] as? [String: Any]
            let boardID = action?["boardId"] as? String ?? (action?["input"] as? [String: Any])?["boardId"] as? String ?? ""
            switch action?["action"] as? String {
            case "summary":
                return ["boardAction": ["action": "summary", "boardId": boardID, "summary": ["boardId": boardID, "readOnly": readOnly, "tombstoned": false]]]
            case "plan_read":
                return ["boardAction": ["action": "plan_read", "result": ["plan": [
                    "goal": ["title": "Ship", "line": "This week"], "outcomes": [["id": "o1", "text": "Green build"]],
                ]]]]
            case "members":
                return ["boardAction": ["action": "members", "result": ["members": [
                    ["memberId": "bmb_owner", "threadKey": String(boardID.dropFirst(4)), "active": true],
                    ["memberId": "bmb_worker", "threadKey": "thr-worker", "active": joined, "alias": "worker"],
                ]]]]
            default:
                return ["boardAction": ["action": "join_thread", "result": [:]]]
            }
        }
    }
}

/// Answers every look call from the computer's name. Uploads can be held open.
@MainActor
final class Build25Look {
    var holdsUploads = false
    var refusesModels = false
    private(set) var heldUpload: CheckedContinuation<String, any Error>?

    var service: BotLookService {
        BotLookService(
            models: { machine in
                if self.refusesModels { throw GoatCoreError.rpcFailure(message: "offline") }
                let choices = ["usual", "fast"].map {
                    SettingsBotModelChoice(instanceID: "codex", model: "\($0)-\(machine)", label: $0, providerLabel: "Codex")
                }
                return SettingsBotModelsSnapshot(
                    environmentID: machine, botID: "goat", connected: true, writable: true, selected: choices[0], choices: choices,
                    backupsSupported: false, fallbacks: []
                )
            },
            imageModels: { _ in ["gen::one"] },
            upload: { machine, _, _ in
                guard self.holdsUploads else { return "\(machine)/photo" }
                return try await withCheckedThrowingContinuation { self.heldUpload = $0 }
            },
            generate: { machine, prompt, _ in SettingsBotAvatarCandidate(mediaID: "\(machine)/\(prompt)", previewURL: "/api/media-gen/file/\(String(repeating: "0", count: 64))") },
            adopt: { _, mediaID in mediaID },
            loadPicture: { _, _ in Data() },
            loadPreview: { _, _ in Data() }
        )
    }
}
