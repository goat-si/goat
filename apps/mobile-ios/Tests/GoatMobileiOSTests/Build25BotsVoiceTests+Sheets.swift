import XCTest
@testable import GoatMobileiOSCore

/// What the New bot sheet, the member editor and the Board sheet send, and what they drop.
extension Build25BotsVoiceTests {
    // MARK: - New bot (BO-02)

    func testANewBotIsCreatedWithItsModelColorAndPicture() async throws {
        let model = newBot(Build25Look())
        await model.loadModels()
        XCTAssertEqual(model.defaultModel?.model, "usual-env-1")
        model.modelChoiceID = "codex::fast-env-1"
        model.selectColor("#5C9A57")
        await model.uploadPhoto(Data("p".utf8), unreadable: "")
        let sent = try await submitted(model)
        XCTAssertEqual(sent.model?.model, "fast-env-1")
        XCTAssertEqual(sent.colorHex, "#5C9A57")
        XCTAssertEqual(sent.imagePath, "env-1/photo")
    }

    func testPicksStayOnTheComputerTheyWerePickedOn() async throws {
        let look = Build25Look()
        let model = newBot(look)
        await model.loadModels()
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
        XCTAssertNil(sent.colorHex, "Never chosen")
    }

    func testCreateWaitsForThePhotoAndALatePhotoForAnotherComputerIsDropped() async {
        let look = Build25Look()
        look.holdsUploads = true
        let model = newBot(look)
        let upload = Task { await model.uploadPhoto(Data("p".utf8), unreadable: "") }
        while look.heldUpload == nil { await Task.yield() }
        XCTAssertFalse(model.canSubmit)
        model.selectMachine(.init(id: "env-2", name: "Mini"))
        XCTAssertTrue(model.canSubmit, "The other computer has nothing to wait for")
        look.heldUpload?.resume(returning: "env-1/photo")
        await upload.value
        XCTAssertNil(model.imagePath)
        XCTAssertTrue(model.canSubmit)
    }

    func testAnUnreadablePhotoSaysSo() async {
        let model = newBot(Build25Look())
        await model.uploadPhoto(nil, unreadable: "Cannot read it")
        XCTAssertEqual(model.pictureError, "Cannot read it")
        XCTAssertTrue(model.canSubmit)
    }

    func testABotThatMovedToAnotherComputerDropsItsPicks() async {
        let model = newBot(Build25Look())
        await model.uploadPhoto(Data("p".utf8), unreadable: "")
        let outcome = await model.submit { _ in throw NewBotError.computerChanged }
        guard case .failure = outcome else { return XCTFail("refused") }
        XCTAssertEqual(model.errorText, NewBotError.computerChanged.localizedDescription)
        XCTAssertNil(model.imagePath)
        XCTAssertTrue(model.canSubmit, "It can be created without them")
    }

    func testCreateBotCarriesTheModelAndThePicture() async throws {
        let hub = try await bots.hub()
        hub.answer("create_bot") { _ in ["bot": ["botId": "new", "name": "Ops", "sessionThreadId": "thr-new"]] }
        let choice = SettingsBotModelChoice(
            instanceID: "claude", model: "opus", label: "Opus", providerLabel: "Claude", options: [.init(id: "effort", value: .text("high"))]
        )
        let machineID = Build22BotsFullParityTests.hub
        _ = try await hub.client.createBotProfile(NewBotRequest(
            machineID: machineID, name: "Ops", purpose: "", shapeID: "cat", colorHex: "#5C9A57", model: choice, imagePath: "/api/bots/avatars/av_1.png"
        ))
        let sent = try XCTUnwrap(hub.calls("create_bot").last)
        XCTAssertEqual(
            sent["modelSelection"] as? NSDictionary,
            ["instanceId": "claude", "model": "opus", "options": [["id": "effort", "value": "high"]]] as NSDictionary
        )
        XCTAssertEqual(
            sent["face"] as? NSDictionary,
            ["shape": "cat", "color": "#5C9A57", "goat": false, "imageUrl": "/api/bots/avatars/av_1.png", "imageCrop": "circle"] as NSDictionary
        )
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
        } catch { XCTAssertTrue(error is NewBotError, "\(error)") }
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

    private func submitted(_ model: NewBotSheetModel) async throws -> NewBotRequest {
        var sent: NewBotRequest?
        _ = await model.submit { request in
            sent = request
            return BotCreateResult(botID: "new", machineID: request.machineID, sessionThreadID: nil)
        }
        return try XCTUnwrap(sent)
    }

    // MARK: - A generated picture

    func testAGeneratedPictureIsTakenOnlyWhileItsSheetIsOpen() async {
        var taken: [String] = []
        let model = BotAvatarGeneratorModel(service: Build25Look().service, machineID: "env-1", botName: "Ops") { taken.append($0) }
        await model.load()
        XCTAssertEqual(model.imageModels, ["gen::one"])
        await model.generate()
        XCTAssertEqual(model.candidate?.mediaID, "env-1/Ops bot character, \(model.style.suffix)")
        model.close()
        await model.use()
        XCTAssertTrue(taken.isEmpty)
        let open = BotAvatarGeneratorModel(service: Build25Look().service, machineID: "env-1", botName: "Ops") { taken.append($0) }
        await open.generate()
        await open.use()
        XCTAssertEqual(taken.count, 1)
        XCTAssertTrue(open.isDone)
    }

    // MARK: - Fast replies of a member (BO-04)

    func testAMembersFastRepliesKeepAModelPickedElsewhereMeanwhile() async throws {
        let hub = try await fastHub()
        let source = try await hub.client.goatBotMemberSource(botID: Build22BotsFullParityTests.helper)
        XCTAssertTrue(source.canSetFastReplies)
        XCTAssertFalse(source.profile.fastReplies)
        var changed = try XCTUnwrap(Build22BotsFullParityTests.member["bot"] as? [String: Any])
        changed["fastRouting"] = ["enabled": false, "fastModel": "gpt-6-luna"]
        await bots.emit([["type": "bot_changed", "subId": "c", "bot": changed]], hub)
        var edited = source.profile
        edited.fastReplies = true
        try await hub.client.goatBotSaveMember(botID: Build22BotsFullParityTests.helper, from: source.profile, to: edited)
        XCTAssertEqual(
            hub.calls("update_bot").last as NSDictionary?,
            ["botId": "helper", "fastRouting": ["enabled": true, "fastModel": "gpt-6-luna"]] as NSDictionary
        )
    }

    // MARK: - Search (BO-14)

    func testSearchFindsFoldedAndHiddenBotsByNameAndLine() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "build25-\(UUID().uuidString)"))
        let roster = BotsViewModel(
            pinStore: UserDefaultsBotPinStore(defaults: defaults), hiddenStore: UserDefaultsBotHiddenStore(defaults: defaults), computerID: "env-1"
        )
        var all = (1...12).map { bot("b\($0)", name: "Bot \($0)") }
        all.append(bot("cafe", name: "Café 요리사", excerpt: "Menu drafted"))
        roster.hide(botID: "b12", in: all)
        let everyone = roster.rosterProjection(for: all)
        func found(_ query: String) -> [String] {
            let sections = everyone.matching(query, machineNamesByID: ["env-1": "Studio"], locale: Locale(identifier: "en")).sections
            return (sections.pinned + sections.visibleUnpinned + sections.hidden).map(\.id)
        }
        XCTAssertFalse(everyone.sections.visibleUnpinned.contains { $0.id == "cafe" }, "Folded behind Show more")
        XCTAssertEqual(found("cafe"), ["cafe"])
        XCTAssertEqual(found(" 요리 "), ["cafe"])
        XCTAssertEqual(found("menu"), ["cafe"])
        XCTAssertEqual(found("bot 12"), ["b12"], "Hidden")
        XCTAssertEqual(found("nobody"), [])
        XCTAssertEqual(everyone.matching("  ", machineNamesByID: [:], locale: Locale(identifier: "en")), everyone)
    }

    // MARK: - The Board (BT-12)

    func testTheBoardIsTheBotsOwnAndJoiningNamesTheWorker() async throws {
        let hub = try await boardHub()
        let handoff = try await handoff(hub)
        await handoff.load()
        let peek = try XCTUnwrap(handoff.peek)
        XCTAssertEqual(peek.goalTitle, "Ship")
        XCTAssertEqual(peek.outcomes.map(\.text), ["Green build"])
        XCTAssertEqual(peek.members.map(handoff.name), ["GOAT"], "Members that left are not listed")
        XCTAssertTrue(peek.canJoin)

        hub.answer("board_action", with: Self.board(joined: true))
        await handoff.join()
        let owner = try hub.client.confirmedBotTarget(Build22BotsFullParityTests.main).sessionThreadID
        let actions = hub.calls("board_action").compactMap { $0["action"] as? NSDictionary }
        XCTAssertTrue(actions.contains(["action": "join_thread", "boardId": "brd_\(owner)", "threadId": "thr-worker"]), "\(actions)")
        XCTAssertEqual(handoff.peek?.isMember, true)
        XCTAssertEqual(handoff.peek?.canJoin, false)
        XCTAssertNil(handoff.joinError)
    }

    func testABotWithoutABoardIsAskedOnlyOnce() async throws {
        let hub = try await boardHub()
        hub.answer("board_action") { _ in ["boardAction": ["action": "summary", "boardId": "brd_x"]] }
        let handoff = try await handoff(hub)
        await handoff.load()
        XCTAssertEqual(handoff.peek?.exists, false)
        XCTAssertEqual(handoff.peek?.canJoin, false)
        XCTAssertEqual(hub.calls("board_action").count, 1)
    }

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

    func testARefusedJoinIsShownAndCanBeTriedAgain() async throws {
        let hub = try await boardHub()
        let handoff = try await handoff(hub)
        await handoff.load()
        hub.refuse("board_action", "the thread and the board's owner are in different trust partitions")
        await handoff.join()
        XCTAssertNotNil(handoff.joinError)
        XCTAssertFalse(handoff.isJoining)
        XCTAssertEqual(handoff.peek?.canJoin, true)
    }

    /// The chat finds the Board calls by casting its client, so both shipping wrappers must carry them. Fails to compile otherwise.
    func testTheShippingClientsReachTheBoard() {
        let shipping: [any GoatBotBoardClientProtocol.Type] = [CutoverGatedGoatCoreClient.self, DeferredLiveGoatCoreClient.self]
        XCTAssertEqual(shipping.count, 2)
    }

    func boardHub() async throws -> Build22BotsFullParityTests.Hub {
        let hub = try await bots.hub()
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
    private(set) var heldUpload: CheckedContinuation<String, any Error>?

    var service: BotLookService {
        BotLookService(
            models: { machine in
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
            generate: { machine, prompt, _ in SettingsBotAvatarCandidate(mediaID: "\(machine)/\(prompt)", previewURL: "/p") },
            adopt: { _, mediaID in mediaID },
            loadPicture: { _, _ in Data() }
        )
    }
}
