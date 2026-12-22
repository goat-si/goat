import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 25, lane I6: live voice that needs WebRTC, command cards, new bots, fast replies, search, unread and the Board.
@MainActor
final class Build25BotsVoiceTests: XCTestCase {
    let bots = Build22BotsFullParityTests()

    // MARK: - A computer whose live voice needs WebRTC (BO-06)

    func testACallThatNeedsWebRTCSaysSoBeforeTheMicrophoneOpens() async {
        for transports in [[LiveVoiceV2Transport.codexWebrtc], [.openaiWebrtc], [.codexWebrtc, .openaiWebrtc]] {
            let computer = Build25VoiceComputer(transports: transports)
            let call = computer.makeController()
            await call.startBestPcmSession(target: computer.target)
            XCTAssertEqual(call.phase, .error)
            XCTAssertEqual(computer.starts, 0, "The host refuses any connection it did not offer")
            XCTAssertEqual(computer.microphoneRequests, 0, "Nothing to record for")
            let words = call.errorCause?.userMessage ?? ""
            XCTAssertNotEqual(words, LiveVoiceErrorCause.setupNeeded.userMessage, "The person already set a provider up")
            XCTAssertNotEqual(words, LiveVoiceErrorCause.startFailed.userMessage)
            XCTAssertTrue(words.contains("ChatGPT") && words.contains("OpenAI"), words)
            for language in GoatSupportedLocale.allCases where language != .en {
                let translated = LiveVoiceL10n(Locale(identifier: language.rawValue))
                XCTAssertNotEqual(translated(words), words, language.rawValue)
                XCTAssertNotEqual(translated(LiveVoiceL10n.cannotCallYet), LiveVoiceL10n.cannotCallYet, language.rawValue)
            }
        }
    }

    func testAComputerThatAlsoOffersAnotherConnectionStillCalls() async {
        for other in [LiveVoiceV2Transport.geminiPcm, .xaiPcm, .localStt] {
            let computer = Build25VoiceComputer(transports: [.codexWebrtc, other])
            let call = computer.makeController()
            await call.startBestPcmSession(target: computer.target)
            XCTAssertEqual(computer.starts, 1, "\(other)")
            XCTAssertNil(call.errorCause)
            await call.endSession(reason: "test")
        }
    }

    // MARK: - A command card and the message being typed (GP-07)

    func testACommandCardLeavesTheMessageBeingTyped() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.composerText = "Half a thought"
        XCTAssertTrue(model.genUiActions.perform(.runCommandProposal(command: "swift test", rationale: nil)))
        XCTAssertEqual(model.composerText, "Half a thought")
        XCTAssertNotNil(model.alert, "The person hears why the command did not appear")
        model.dismissAlert()
        model.composerText = " \n"
        XCTAssertTrue(model.genUiActions.perform(.runCommandProposal(command: "swift test", rationale: nil)))
        XCTAssertEqual(model.composerText, "swift test")
        XCTAssertNil(model.alert)
    }

    func testACommandCardLeavesAnAttachedFileAlone() async throws {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.stageData(Data("notes".utf8), fileName: "notes.txt", mimeType: "text/plain", failureTitle: "")
        let attached = try XCTUnwrap(model.attachments.first)
        defer { model.removeAttachment(id: attached.id) }
        XCTAssertTrue(model.genUiActions.perform(.runCommandProposal(command: "swift test", rationale: nil)))
        XCTAssertEqual(model.composerText, "")
        XCTAssertNotNil(model.alert)
    }

    // MARK: - Fast replies (BO-04)

    func testFastRepliesAreReadAndSavedWithTheirOtherChoices() async throws {
        let hub = try await fastHub()
        let shown = try await hub.client.loadSettingsBotModels(environmentID: Build22BotsFullParityTests.hub)
        XCTAssertEqual(shown.sessionRouting, "reception", "Fast replies are on")
        try await hub.client.setSettingsBotRouting(environmentID: Build22BotsFullParityTests.hub, update: .sessionRouting("session"))
        let sent = try XCTUnwrap(hub.calls("update_bot").last)
        XCTAssertEqual(sent["botId"] as? String, "goat")
        XCTAssertEqual(
            sent["fastRouting"] as? NSDictionary,
            ["enabled": false, "fastModel": "gpt-6-luna", "allowEffortDowngrade": true] as NSDictionary,
            "The host replaces the whole setting"
        )
    }

    func testAComputerThatCannotKeepFastRepliesShowsNoSetting() async throws {
        let hub = try await fastHub(supported: false)
        let shown = try await hub.client.loadSettingsBotModels(environmentID: Build22BotsFullParityTests.hub)
        XCTAssertNil(shown.sessionRouting)
        do {
            try await hub.client.setSettingsBotRouting(environmentID: Build22BotsFullParityTests.hub, update: .sessionRouting("session"))
            XCTFail("Nothing is sent to a computer that would drop it")
        } catch {}
        XCTAssertTrue(hub.calls("update_bot").isEmpty)
    }

    func fastHub(supported: Bool = true) async throws -> Build22BotsFullParityTests.Hub {
        let main: [String: Any] = [
            "botId": "goat", "role": "main", "name": "GOAT", "sessionThreadId": "thr-goat",
            "defaultModelSelection": ["instanceId": "codex", "model": "gpt-6-sol"],
            "fastRouting": ["enabled": true, "fastModel": "gpt-6-luna", "allowEffortDowngrade": true],
        ]
        let profile = Build22BotsFullParityTests.json(main)
        let hub = try await bots.hub([
            ["type": "host_status", "subId": "hs", "botTurnEconomy": supported], ["type": "bot_changed", "subId": "c", "bot": main],
        ])
        hub.answer("list_bots") { _ in (true, "{\"bots\":[\(profile)]}", nil, nil) }
        return hub
    }

    // MARK: - Unread (BO-15)

    #if os(macOS)
    func testAnUnreadBotLooksUnread() throws {
        for (name, screen) in [("row", row), ("pinned face", face)] {
            XCTAssertNotEqual(try picture(screen(1, false)), try picture(screen(0, false)), name)
            XCTAssertEqual(try picture(screen(1, true)), try picture(screen(0, true)), "\(name): a bot that needs you keeps that marker alone")
            XCTAssertTrue(labels(screen(1, false)).contains { $0.contains("Unread") }, "\(name): VoiceOver")
            XCTAssertFalse(labels(screen(0, false)).contains { $0.contains("Unread") }, name)
        }
    }

    private func row(_ unread: Int, _ needsYou: Bool) -> AnyView {
        let bot = bot(unread: unread, needsYou: needsYou)
        return AnyView(BotRosterRow(bot: bot, status: status(bot), canPin: true, showsPin: true, onOpen: {}, onPin: {}).frame(height: 80))
    }

    private func face(_ unread: Int, _ needsYou: Bool) -> AnyView {
        let bot = bot(unread: unread, needsYou: needsYou)
        return AnyView(PinnedBotFace(bot: bot, status: status(bot), showsStatus: false, onUnpin: nil, onOpen: {}).frame(height: 120))
    }

    private func status(_ bot: BotRosterItem) -> BotStatusLine {
        .resolve(bot, isMain: false, now: Date(timeIntervalSince1970: 0), machineNamesByID: [:], locale: Locale(identifier: "en"))
    }

    // MARK: - What the screens offer (BO-14, BO-02, BO-04, BT-12)

    /// Guards the tests below: a reader that sees nothing would make every missing label look like a missing control.
    func testTheScreenReaderReadsWhatIsThere() async throws {
        let row = bot()
        XCTAssertTrue(labels(self.row(0, false)).contains { $0.contains(row.name) }, "\(labels(self.row(0, false)))")
        let hub = try await bots.hub()
        let work = labels(AnyView(GoatBotHomeWorkSectionView(viewModel: withWork(await bots.chat(hub)))))
        XCTAssertTrue(work.contains { $0.contains("Fix the build") }, "\(work)")
    }

    func testTheBotsTabOffersASearch() async {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        await workspace.refresh()
        let shown = labels(AnyView(BotsTabView(workspace: workspace)))
        XCTAssertTrue(shown.contains("Search bots"), "\(shown)")
    }

    func testTheNewBotSheetOffersAColor() {
        let model = NewBotSheetModel(
            openedOnMachineID: "env-1", machineName: "Studio", onlineMachines: [.init(id: "env-1", name: "Studio")], takenNames: []
        )
        let shown = labels(AnyView(NewBotSheet(model: model, onCancel: {}, onSubmit: {})))
        XCTAssertTrue(shown.contains { $0.hasPrefix("Color") }, "\(shown)")
    }

    func testTheMemberEditorOffersAnAIAvatarAndFastReplies() async throws {
        let hub = try await fastHub()
        let model = await bots.chat(hub, bot: "helper")
        await model.openMemberEditor()
        let editor = try XCTUnwrap(model.parity.memberEditor)
        let shown = labels(AnyView(GoatBotMemberEditorSheet(viewModel: model, editor: editor)), height: 1_600)
        XCTAssertTrue(shown.contains("Generate with AI"), "\(shown)")
        XCTAssertTrue(shown.contains { $0.hasPrefix("Fast replies") }, "\(shown)")
    }

    func testTheMainBotsSettingsNameFastReplies() async throws {
        let hub = try await fastHub()
        let model = SettingsBotModelsModel(
            load: { try await hub.client.loadSettingsBotModels(environmentID: Build22BotsFullParityTests.hub) }, saveFallbacks: { _, _, _ in }
        )
        await model.refresh()
        let shown = labels(AnyView(SettingsBotModelsSection(model: model)))
        XCTAssertTrue(shown.contains("Fast replies"), "\(shown)")
        XCTAssertFalse(shown.contains { $0.contains("reception") || $0.contains("bot session") }, "\(shown)")
    }

    func testTheCallScreenExplainsACallItCannotMake() async {
        let computer = Build25VoiceComputer(transports: [.openaiWebrtc])
        let call = computer.makeController()
        await call.startBestPcmSession(target: computer.target)
        let providers = LiveVoiceByokViewModel(client: ThreadUnattachedLiveVoiceProvider(), environmentID: "env-1")
        let shown = labels(AnyView(LiveVoiceV2OverlayView(controller: call, byokViewModel: providers, target: computer.target, onDismiss: {})))
        XCTAssertTrue(shown.contains("Can't call from here yet"), "\(shown)")
        XCTAssertFalse(shown.contains { $0.localizedCaseInsensitiveContains("interrupted") }, "It never started: \(shown)")
        XCTAssertTrue(shown.contains("Configure Providers") && shown.contains("Try Again"), "\(shown)")
    }

    func testABotsWorkOffersTheBoard() async throws {
        let hub = try await bots.hub([["type": "host_status", "subId": "hs", "boardWs": true]])
        let model = await bots.chat(hub)
        let shown = labels(AnyView(GoatBotHomeWorkSectionView(viewModel: withWork(model))))
        XCTAssertTrue(shown.contains { $0.hasPrefix("Board") }, "\(shown)")
    }

    // MARK: - Reading a screen

    func labels(_ view: AnyView, height: CGFloat = 900) -> [String] {
        let screen = Build25Screen(view, size: CGSize(width: 390, height: height))
        defer { screen.close() }
        return screen.labels
    }

    func picture(_ view: AnyView) throws -> Data {
        let screen = Build25Screen(view, size: CGSize(width: 390, height: 130))
        defer { screen.close() }
        return try XCTUnwrap(screen.picture)
    }
    #endif

    func bot(_ id: String = "helper", name: String = "Helper", unread: Int = 0, needsYou: Bool = false, excerpt: String? = nil) -> BotRosterItem {
        BotRosterItem(
            id: id, name: name, roleSummary: "", machineID: "env-1", activityState: .offline, needsYou: needsYou, unreadCount: unread,
            activeThreadID: "chat", latestAnswerExcerpt: excerpt
        )
    }

    /// One finished worker on the bot's computer.
    func withWork(_ model: GoatBotFullViewModel, machineID: String = Build22BotsFullParityTests.hub) -> GoatBotFullViewModel {
        model.setHomeWorkItems([GoatBotHomeWorkItem(thread: ThreadSummary(
            id: "thr-worker", title: "Fix the build", projectName: "goat", machineName: "Studio", previewText: "", runState: .idle,
            unreadCount: 0, isPinned: false, isArchived: false, isOwnedAgent: false, machineID: machineID, status: .ready, projectID: "p"
        ))])
        return model
    }
}
