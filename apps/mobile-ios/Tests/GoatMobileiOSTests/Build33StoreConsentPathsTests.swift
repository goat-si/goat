import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// App Review 5.1.2(i): every way words or pictures leave asks first, and names who gets them.
@MainActor
final class Build33StoreConsentPathsTests: XCTestCase {
    private var defaults: UserDefaults!
    private var suite = ""
    private var gate: AIDataConsentGate { .shared }

    override func setUp() async throws {
        suite = "build33-paths-\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        gate.store = AIDataConsentStore(defaults: defaults)
        gate.isRequired = true
    }

    override func tearDown() async throws {
        for scope in gate.questions.keys { gate.answer(scope, agrees: false) }
        gate.isRequired = false
        gate.store = .shared
        defaults.removePersistentDomain(forName: suite)
    }

    private func recipient(_ computer: String, _ driver: String) -> AIDataRecipient {
        AIDataRecipient(computerID: computer, computerName: nil, drivers: [driver])
    }

    /// Runs send, answers its question, and returns who the question named.
    private func ask(in scope: String, agrees: Bool, _ send: @escaping @MainActor () async -> Void) async -> String? {
        let sending = Task { await send() }
        for _ in 0..<2_000 where gate.question(in: scope) == nil { await Task.yield() }
        let question = gate.question(in: scope)
        XCTAssertNotNil(question, "Nothing asked in \(scope)")
        gate.answer(scope, agrees: agrees)
        await sending.value
        return question?.recipient.provider
    }

    // MARK: Who is named

    func testTheFirstDriverDecidesAlsoWhenItsCompanyIsNotKnown() {
        func name(_ drivers: [String?], label: String? = nil) -> String? {
            AIDataRecipient(computerID: "m", computerName: nil, drivers: drivers, label: label).provider
        }
        XCTAssertEqual(name(["opencode", "opencode", "claudeAgent"]), "OpenCode")
        XCTAssertEqual(name(["pi", "claudeAgent"]), "Pi")
        XCTAssertEqual(name(["acme", "claudeAgent"], label: "Acme AI"), "Acme AI")
        XCTAssertEqual(name(["work", "claudeAgent"]), "Anthropic (Claude)", "The name of an account says nothing by itself")
        XCTAssertEqual(name(["acme"]), "acme")
        gate.store.agree(to: recipient("m", "claudeAgent"))
        XCTAssertFalse(gate.store.covers(AIDataRecipient(computerID: "m", computerName: nil, drivers: ["opencode", "opencode", "claudeAgent"])))
    }

    func testANameTheComputerGivesAnAccountDecidesNothing() {
        func muse(_ label: String?) -> AIDataRecipient { AIDataRecipient(computerID: "m", computerName: nil, drivers: ["muse"], label: label) }
        gate.store.agree(to: muse("Muse Code"))
        XCTAssertEqual(muse("Muse Code").provider, "Muse Code")
        XCTAssertTrue(gate.allowsWithoutAsking(muse(nil)), "A notification only knows the driver")
        XCTAssertEqual(ThreadAIProvider.driver("acpRegistry", instanceID: "agent-1", computerID: "m", client: nil), "agent-1", "Agents of the registry are not one provider")
        XCTAssertEqual(ThreadAIProvider.driver("codex", instanceID: "work", computerID: "m", client: nil), "codex")

        let model = Build23BotsChannelsVoiceTests().makeBotModel()
        func bot(_ option: ComposerModelOption?) -> AIDataRecipient {
            model.activeModelState = GoatBotModelState(
                providerID: "Claude via OpenCode",
                configuration: ComposerConfiguration(modelID: "m", modelLabel: "M", providerInstanceID: "opencode-2"), availableModels: option.map { [$0] } ?? []
            )
            return model.aiDataRecipient
        }
        let known = bot(ComposerModelOption(
            id: "m", displayName: "M", providerLabel: "Claude via OpenCode", providerInstanceID: "opencode-2", supportsReasoningEffort: false, providerDriver: "opencode"
        ))
        XCTAssertEqual(known.provider, "OpenCode")
        XCTAssertNotEqual(bot(nil).providers.map(\.key), ["anthropic"])
    }

    // MARK: Bot pictures

    func testABotPictureIsNotGeneratedBeforeAgree() async {
        var prompts: [String] = []
        let service = BotLookService(
            models: { _ in throw CancellationError() }, imageModels: { _ in ["openai::gpt-image", "google::imagen"] },
            upload: { _, _, _ in "" }, generate: { _, prompt, _ in prompts.append(prompt); return .init(mediaID: "m", previewURL: "/p") },
            adopt: { _, _ in "" }, loadPicture: { _, _ in Data() }, loadPreview: { _, _ in Data() }
        )
        let model = BotAvatarGeneratorModel(service: service, machineID: "mac", botName: "Goat") { _ in }
        await model.load()
        model.prompt = "A calm goat"
        let either = await ask(in: model.aiDataScope, agrees: false) { await model.generate() }
        XCTAssertEqual(either, "OpenAI (ChatGPT) or Google (Gemini)", "Automatic can take either")
        XCTAssertEqual(prompts, [])
        XCTAssertEqual(model.prompt, "A calm goat")
        model.selectedModel = "google::imagen"
        let one = await ask(in: model.aiDataScope, agrees: true) { await model.generate() }
        XCTAssertEqual(one, "Google (Gemini)")
        XCTAssertEqual(prompts.count, 1)
        model.selectedModel = nil
        _ = await ask(in: model.aiDataScope, agrees: true) { await model.generate() }
        await model.generate()
        XCTAssertEqual(prompts.count, 3, "Both are agreed to now")
    }

    func testTheProfilePageAsksBeforeAPictureToo() async {
        var prompts: [String] = []
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "mac", connected: true, writable: true, supportsProfileEditing: true, imageModels: ["xai::grok-image"], bots: []) },
            rename: { _, _, _ in }, generateAvatar: { _, prompt, _ in prompts.append(prompt); return .init(mediaID: "m", previewURL: "/p") }
        )
        await model.refresh()
        let named = await ask(in: model.aiDataScope, agrees: false) { _ = await model.generateAvatar(prompt: "A goat", model: nil) }
        XCTAssertEqual(named, "xAI (Grok)")
        XCTAssertEqual(prompts, [])
        XCTAssertFalse(model.busy)
        _ = await ask(in: model.aiDataScope, agrees: true) { _ = await model.generateAvatar(prompt: "A goat", model: nil) }
        XCTAssertEqual(prompts, ["A goat"])
    }

    // MARK: Scheduled tasks

    func testAScheduledPromptIsNotSavedBeforeAgree() async {
        var sent: [String] = [], looked: [String?] = []
        func saved(_ prompt: String) -> GoatScheduledTask {
            GoatScheduledTask(id: "t", projectID: "p1", title: "Nightly", prompt: prompt, enabled: true, schedule: .interval(everyMilliseconds: 1_800_000))
        }
        func editor(_ task: GoatScheduledTask?) -> SettingsScheduledTaskEditorModel {
            let model = SettingsScheduledTaskEditorModel(
                session: SettingsScheduledTaskEditorSession(
                    environmentID: "mac", environmentLabel: "Studio", task: task, projects: [GoatScheduledTaskProject(id: "p1", title: "Goat")]
                ),
                createTask: { _, input in sent.append(input.prompt); return saved(input.prompt) },
                updateTask: { _, input in sent.append(input.prompt ?? "same"); return saved(input.prompt ?? "Old words") },
                rotateWebhookSecret: { _, _ in throw CancellationError() }
            )
            model.findAIProvider = { computer, _, project in looked.append(project); return ThreadAIProvider(computerID: computer, driver: "codex") }
            return model
        }
        let new = editor(nil)
        new.draft.title = "Nightly"
        new.draft.prompt = "Check the backups"
        new.draft.scheduleMode = .interval
        new.draft.intervalMinutes = "30"
        let named = await ask(in: new.aiDataScope, agrees: false) { await new.save {} }
        XCTAssertEqual(named, "OpenAI (ChatGPT)")
        XCTAssertEqual(looked, ["p1"])
        XCTAssertEqual(sent, [])
        XCTAssertFalse(new.didSave || new.isSaving)
        XCTAssertEqual(new.draft.prompt, "Check the backups")
        _ = await ask(in: new.aiDataScope, agrees: true) { await new.save {} }
        XCTAssertEqual(sent, ["Check the backups"])

        gate.store.withdrawAll()
        let rename = editor(saved("Old words"))
        rename.draft.title = "Weekly"
        await rename.save {}
        XCTAssertEqual(sent.last, "same", "A new title gives the provider no new words")
        let reword = editor(saved("Old words"))
        reword.draft.prompt = "New words"
        _ = await ask(in: reword.aiDataScope, agrees: false) { await reword.save {} }
        XCTAssertFalse(sent.contains("New words"))
    }

    // MARK: Messages to another bot

    func testAMessageToAnotherBotAsksAboutThatBotsProvider() throws {
        let folder = URL.temporaryDirectory.appendingPathComponent("build33-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        func bot(_ id: String, _ name: String, _ driver: String?) -> GoatBotFullBot {
            GoatBotFullBot(
                id: "env-mac::\(id)", name: name, machineName: "Mac", machineID: "env-mac", isConnected: false, chats: [GoatBotChat(id: "chat-\(id)", title: name)],
                modelState: driver.map { GoatBotModelState(providerID: $0, configuration: ComposerConfiguration(modelID: "m", modelLabel: "M")) }
            )
        }
        let model = Build23BotsChannelsVoiceTests().makeBotModel(isConnected: false, outbox: GoatBotOutbox(folder: folder))
        let own = bot("goat", "GOAT", "claudeAgent")
        model.bot = own
        model.bots = [own, bot("helper", "Helper", "codex"), bot("quiet", "Quiet", nil)]
        gate.store.agree(to: recipient("env-mac", "claudeAgent"))

        model.composerText = "@Helper look at this"
        model.sendWithComposerTriggers()
        XCTAssertEqual(gate.question(in: model.secretScope)?.recipient.provider, "OpenAI (ChatGPT)")
        XCTAssertTrue(model.rows.isEmpty, "Agreeing to this chat's provider does not cover the other bot")
        gate.answer(model.secretScope, agrees: true)
        XCTAssertEqual(model.rows.map(\.text), ["look at this"])

        let row = try XCTUnwrap(model.rows.first?.id)
        gate.store.withdrawAll()
        gate.store.agree(to: recipient("env-mac", "claudeAgent"))
        model.retry(rowID: row)
        XCTAssertEqual(gate.question(in: model.secretScope)?.recipient.provider, "OpenAI (ChatGPT)", "A retry goes to the same bot")
        gate.answer(model.secretScope, agrees: false)

        model.composerText = "@Quiet hello"
        model.sendWithComposerTriggers()
        let unnamed = try XCTUnwrap(gate.question(in: model.secretScope))
        XCTAssertNil(unnamed.recipient.provider)
        gate.answer(model.secretScope, agrees: false)
        XCTAssertEqual(model.rows.count, 1)
    }

    // MARK: Media Studio and thread cards

    func testAMaskIsNotUploadedBeforeAgree() async {
        let model = MediaStudioViewModel(environmentId: "mac", client: PreviewMediaStudioClient())
        await model.loadInitial()
        _ = await ask(in: model.aiDataMaskScope, agrees: false) { _ = await model.applyMaskPNG(Data([1])) }
        XCTAssertNil(model.draft.maskPath)
        XCTAssertFalse(model.isUploadingMask)
        _ = await ask(in: model.aiDataMaskScope, agrees: true) { _ = await model.applyMaskPNG(Data([1])) }
        XCTAssertNotNil(model.draft.maskPath)
    }

    func testARetriedPictureAsksAboutTheProviderItWasMadeFor() {
        let model = MediaStudioViewModel(environmentId: "mac", client: PreviewMediaStudioClient())
        let made = MediaGenerateRequest.generateImage(MediaGenerateImageArgs(prompt: "A goat", model: "gpt-image", provider: "openai"))
        XCTAssertEqual(model.aiDataRecipient(retrying: made).provider, "OpenAI (ChatGPT)")
    }

    func testAnAppInFullScreenAsksOnItsOwnScreenAndCommandsDoNotAsk() async throws {
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await model.load()
        _ = await ask(in: model.aiDataAppScope, agrees: false) { try? await model.queueMcpAppMessage("from the app", in: model.aiDataAppScope) }
        _ = await ask(in: model.aiDataFeedScope, agrees: false) { try? await model.queueMcpAppMessage("from the feed") }
        XCTAssertFalse(model.outboxEntries.contains { $0.text.hasPrefix("from the") })
        for text in ["", "/status"] {
            model.draftText = text
            _ = await model.sendDraft()
            XCTAssertTrue(gate.questions.isEmpty, "'\(text)' stays on this phone")
        }
    }

    // MARK: Live voice

    func testANoticeThatNamesNobodyAcceptsNothing() async {
        let rig = Build23VoiceRig(), store = rig.makeStore()
        store.openOrResume(target: rig.thread, computerName: "Studio", client: nil)
        XCTAssertEqual(store.noticeProvider, .unknown)
        store.startAfterNotice()
        XCTAssertTrue(store.awaitsStart, "It asks the computer again")
        XCTAssertNil(store.controller)
        XCTAssertFalse(rig.consent.isAccepted(environmentID: rig.thread.environmentID))
        await store.endAndDismiss()
        for language in GoatSupportedLocale.allCases {
            let words = LiveVoiceNoticeView.words(
                for: rig.thread, provider: .computer, chat: recipient("env-1", "claudeAgent"), locale: Locale(identifier: language.rawValue)
            )
            XCTAssertTrue(words.contains("Anthropic (Claude)"), language.rawValue)
        }
    }

    func testACallAsksAgainForAChatWithAnotherProvider() async {
        let rig = Build23VoiceRig(), store = rig.makeStore()
        rig.consent.accept(environmentID: rig.thread.environmentID)
        store.openOrResume(target: rig.thread, computerName: "Studio", client: rig)
        XCTAssertNil(store.controller)
        await rig.waitUntil { store.noticeProvider == .computer }
        XCTAssertTrue(store.awaitsStart, "The voice notice was accepted, and the chat's provider was not")
        XCTAssertEqual(store.noticeChat?.providers, [])
        store.startAfterNotice()
        await rig.waitUntil { store.isConnected }
        XCTAssertEqual(rig.startedTargets.count, 1)
        await store.endAndDismiss()

        store.openOrResume(target: rig.thread, computerName: "Studio", client: rig)
        await rig.waitUntil { store.isConnected }
        XCTAssertEqual(rig.startedTargets.count, 2, "An agreed chat starts by itself")

        gate.store.withdrawAll()
        store.followOpenedThread(GoatThreadRef(environmentId: rig.thread.environmentID, threadId: "thr-b"))
        await rig.waitUntil { store.awaitsStart }
        XCTAssertTrue(store.awaitsStart, "The call does not move to a chat nobody agreed to")
        XCTAssertEqual(rig.startedTargets.count, 2)
        await store.endAndDismiss()
    }

    func testALockedPhoneOpensNoMicrophoneAfterTheCheck() async {
        let rig = Build23VoiceRig(), store = rig.makeStore()
        rig.consent.accept(environmentID: rig.thread.environmentID)
        gate.store.agree(to: AIDataRecipient(computerID: rig.thread.environmentID, computerName: nil, drivers: []))
        store.openOrResume(target: rig.thread, computerName: "Studio", client: rig)
        XCTAssertEqual(store.noticeProvider, .checking)
        await store.handleBackgroundTransition()
        for _ in 0..<500 { await Task.yield() }
        XCTAssertNil(store.controller)
        XCTAssertEqual(rig.startedTargets, [])
        await store.handleForegroundTransition()
        await rig.waitUntil { store.isConnected }
        XCTAssertEqual(rig.startedTargets, ["thread:thr-a"], "The call goes on when the person is back")
        store.followOpenedThread(GoatThreadRef(environmentId: rig.thread.environmentID, threadId: "thr-b"))
        await rig.waitUntil { rig.startedTargets.count == 2 }
        XCTAssertEqual(rig.startedTargets.last, "thread:thr-b", "An agreed move still works")
        await store.endAndDismiss()
    }

    // MARK: Account

    func testTheWebPageIsNotOfferedWhileADeletionRuns() async {
        let store = SettingsAccountDeletionStore()
        let model = SettingsAccountViewModel(
            machine: SettingsMachineRecord(id: "m", label: "Studio", status: .offline), service: nil, copier: SettingsPasteboardCopier(),
            onOpen: { _ in }, deletionStore: store
        )
        await model.load()
        XCTAssertTrue(model.showsWebDelete)
        store.beginRequest("m")
        XCTAssertFalse(model.showsWebDelete)
    }
}
