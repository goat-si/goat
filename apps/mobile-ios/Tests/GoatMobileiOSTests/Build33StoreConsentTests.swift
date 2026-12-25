import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// App Review 5.1.2(i), 5.1.1(v) and 1.2: the question before data goes to an AI provider, account deletion without a computer, reports.
@MainActor
final class Build33StoreConsentTests: XCTestCase {
    private typealias F = ConnectAppsFixtures
    private let en = Locale(identifier: "en")
    private var defaults: UserDefaults!
    private var suite = ""
    private var gate: AIDataConsentGate { .shared }

    override func setUp() async throws {
        suite = "build33-consent-\(UUID().uuidString)"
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

    private func claude(_ computer: String = "mac") -> AIDataRecipient {
        AIDataRecipient(computerID: computer, computerName: "Studio", drivers: ["claudeAgent"])
    }

    private func waitForQuestion(in scope: String) async {
        for _ in 0..<2_000 where gate.question(in: scope) == nil { await Task.yield() }
    }

    // MARK: The answer

    func testAnAgreementIsKeptPerComputerAndProviderAndCanBeTakenBack() {
        let store = gate.store
        XCTAssertFalse(store.covers(claude()))
        store.agree(to: claude())
        let reopened = AIDataConsentStore(defaults: defaults)
        XCTAssertTrue(reopened.covers(claude()), "It outlives the app")
        XCTAssertFalse(reopened.covers(claude("other")), "Another computer asks again")
        XCTAssertFalse(reopened.covers(AIDataRecipient(computerID: "mac", computerName: nil, drivers: ["codex"])), "Another provider asks again")
        XCTAssertTrue(reopened.covers(AIDataRecipient(computerID: "mac", computerName: nil, drivers: [])))
        reopened.withdrawAll()
        XCTAssertFalse(AIDataConsentStore(defaults: defaults).covers(claude()))
    }

    func testTheQuestionNamesTheProviderAndTheComputerInEveryLanguage() {
        XCTAssertEqual(claude().provider, "Anthropic (Claude)")
        XCTAssertEqual(AIDataRecipient(computerID: "m", computerName: nil, drivers: [nil, " ", "codex_work"]).provider, "OpenAI (ChatGPT)")
        XCTAssertEqual(AIDataRecipient(computerID: "m", computerName: nil, drivers: ["opencode"]).provider, "OpenCode")
        XCTAssertEqual(AIDataRecipient(computerID: "m", computerName: nil, drivers: ["cursor"]).provider, "Cursor")
        XCTAssertNil(AIDataRecipient(computerID: "m", computerName: nil, drivers: []).provider)
        for language in GoatSupportedLocale.allCases {
            let locale = Locale(identifier: language.rawValue)
            let body = AppStoreComplianceL10n.consentBody(provider: claude().provider, computer: "Studio", locale)
            XCTAssertTrue(body.contains("Anthropic (Claude)") && body.contains("Studio"), language.rawValue)
            XCTAssertTrue(AppStoreComplianceL10n.consentTitle("OpenAI", locale).contains("OpenAI"), language.rawValue)
            XCTAssertFalse(AppStoreComplianceL10n.consentBody(provider: nil, computer: nil, locale).isEmpty)
        }
        XCTAssertEqual(LegalDocumentURL.privacy.absoluteString, "https://trygoat.ai/privacy-policy/")
    }

    func testFilesShareOneQuestionAndASecondTapAddsNothing() async {
        let first = Task { await gate.confirm(claude(), in: "s", joins: true) }
        await waitForQuestion(in: "s")
        let second = Task { await gate.confirm(claude(), in: "s", joins: true) }
        for _ in 0..<50 { await Task.yield() }
        let tapped = await gate.confirm(claude(), in: "s")
        XCTAssertFalse(tapped)
        gate.answer("s", agrees: true)
        let answers = await (first.value, second.value)
        XCTAssertTrue(answers.0 && answers.1)
        let later = await gate.confirm(claude(), in: "s")
        XCTAssertTrue(later, "Asked once")
    }

    func testAnotherProviderEndsTheOpenQuestionWithoutAnAgreement() {
        var sent = 0
        XCTAssertFalse(gate.allows(claude(), in: "s") { sent += 1 })
        let codex = AIDataRecipient(computerID: "mac", computerName: nil, drivers: ["codex"])
        XCTAssertFalse(gate.allows(codex, in: "s") { sent += 10 })
        gate.answer("s", agrees: true)
        XCTAssertEqual(sent, 10)
        XCTAssertFalse(gate.store.covers(claude()))
    }

    // MARK: Nothing leaves before Agree

    func testAThreadSendsNothingUntilThePersonAgrees() async throws {
        // The sample thread waits for an answer, and then no message goes out at all.
        let client = TestGoatCoreClient(messagesByThreadID: ["thr-ios-scaffold": [
            ThreadMessageItem(id: "m1", role: .assistant, authorLabel: "GOAT", body: "Ready", timestampLabel: "", isStreaming: false),
        ]])
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await model.load()
        guard case .loaded(let before) = model.loadState else { return XCTFail("The preview thread did not load") }
        model.draftText = "Hello from the first message"

        let declined = Task { await model.sendDraft() }
        await waitForQuestion(in: model.draftKey)
        XCTAssertNotNil(gate.question(in: model.draftKey))
        XCTAssertFalse(model.messages.contains { $0.body.contains("Hello from the first message") }, "Held back while the question is open")
        gate.answer(model.draftKey, agrees: false)
        let wentOut = await declined.value
        XCTAssertFalse(wentOut)
        XCTAssertEqual(model.draftText, "Hello from the first message", "Not now keeps the draft")
        XCTAssertEqual(model.messages.count, before.messages.count)

        let agreed = Task { await model.sendDraft() }
        await waitForQuestion(in: model.draftKey)
        gate.answer(model.draftKey, agrees: true)
        let sent = await agreed.value
        XCTAssertTrue(sent, model.sendErrorMessage ?? "no error")
        XCTAssertEqual(model.draftText, "")

        model.draftText = "Second"
        let again = await model.sendDraft()
        XCTAssertTrue(again, "The same computer and provider do not ask twice")
    }

    func testABotChatKeepsNothingToSendUntilThePersonAgrees() {
        let folder = URL.temporaryDirectory.appendingPathComponent("build33-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let model = Build23BotsChannelsVoiceTests().makeBotModel(isConnected: false, outbox: GoatBotOutbox(folder: folder))
        model.composerText = "Hello bot"
        model.sendWithComposerTriggers()
        XCTAssertTrue(model.rows.isEmpty)
        XCTAssertNotNil(gate.question(in: model.secretScope))
        gate.answer(model.secretScope, agrees: false)
        XCTAssertTrue(model.rows.isEmpty)
        XCTAssertEqual(model.composerText, "Hello bot")
        model.pickInlineQuestionOption("Yes")
        XCTAssertTrue(model.rows.isEmpty, "A tapped answer is a message too")
        gate.answer(model.secretScope, agrees: false)
        model.sendWithComposerTriggers()
        gate.answer(model.secretScope, agrees: true)
        XCTAssertEqual(model.rows.map(\.text), ["Hello bot"], "Agree sends the message once")
        XCTAssertEqual(model.composerText, "")
    }

    func testANotificationReplyWaitsForAnAgreement() async {
        func reply(_ environmentID: String = "mac", thread: String = "thread-1") async -> InteractiveNotificationActionOutcome {
            let payload = InteractiveNotificationPayload(environmentID: environmentID, threadID: thread, requestID: nil, alertKind: "needs_you")
            return await InteractiveNotificationActionCoordinator.handleAction(
                actionIdentifier: InteractiveNotificationActionCoordinator.replyActionIdentifier, userText: "Go on", payload: payload,
                client: PreviewGoatCoreClient()
            )
        }
        let refused = await reply()
        XCTAssertEqual(refused, .rejected("Open the thread to agree to the AI provider first."))
        gate.store.agree(to: claude())
        let after = await reply()
        XCTAssertNotEqual(after, refused)

        // A thread that came through a hub names its own computer in the composer and the hub in the notification.
        let throughHub = await reply("hub")
        XCTAssertEqual(throughHub, refused)
        gate.store.agree(to: AIDataRecipient(computerID: "node", computerName: nil, drivers: ["codex"]))
        let sent = await gate.confirm(AIDataRecipient(computerID: "node", computerName: nil, drivers: ["codex"], aliases: ["hub"]), in: "s")
        XCTAssertTrue(sent)
        let afterHub = await reply("hub")
        XCTAssertNotEqual(afterHub, refused)
    }

    func testMediaStudioAsksBeforeAPromptAndAPictureLeave() async {
        let model = MediaStudioViewModel(environmentId: "mac", client: PreviewMediaStudioClient())
        await model.loadInitial()
        model.draft.prompt = "A goat on a hill"
        model.submitGeneration()
        XCTAssertTrue(model.pendingJobs.isEmpty)
        XCTAssertNotNil(gate.question(in: model.aiDataScope))
        gate.answer(model.aiDataScope, agrees: false)
        XCTAssertTrue(model.pendingJobs.isEmpty)
        XCTAssertEqual(model.draft.prompt, "A goat on a hill")
        model.submitGeneration()
        gate.answer(model.aiDataScope, agrees: true)
        XCTAssertFalse(model.pendingJobs.isEmpty)
    }

    /// The app itself asks. Only screens built on their own, as in these tests, do not.
    func testTheAppTurnsTheQuestionOnAndEveryComposerShowsIt() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)
        func text(_ path: String) throws -> String { try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8) }
        XCTAssertTrue(try text("AppEntry/GoatMobileiOSApp.swift").contains("AIDataConsentGate.shared.requireConsent()"))
        XCTAssertTrue(try text("Features/Secrets/ComposerSecretChipStrip.swift").contains(".modifier(AIDataConsentPrompt(scope: scope))"))
        XCTAssertTrue(try text("Features/Media/Studio/MediaStudioScreen.swift").contains("AIDataConsentPrompt(scope: viewModel.aiDataScope)"))
    }

    // MARK: Live voice

    func testTheVoiceNoticeNamesWhoHearsTheCall() {
        let features = LiveVoiceV2Features(canType: true, canSaveSummary: false, workScopes: [.thread], playbackFeedback: false, observations: [])
        func provider(_ transports: [LiveVoiceV2Transport], rtc: Bool = true, chosen: LiveVoiceV2Transport? = nil) -> LiveVoiceNoticeProvider {
            LiveVoiceNoticeProvider(LiveVoiceV2Capabilities(features: features, transports: transports, providers: []), hasWebRTC: rtc, chosen: chosen)
        }
        XCTAssertEqual(provider([.codexWebrtc]), .named(["OpenAI (ChatGPT)"]))
        XCTAssertEqual(provider([.openaiWebrtc, .geminiPcm]), .named(["OpenAI", "Google (Gemini)"]), "The call can fall back to the second one")
        XCTAssertEqual(provider([.openaiWebrtc, .xaiPcm], chosen: .xaiPcm), .named(["xAI (Grok)"]))
        XCTAssertEqual(provider([.localStt]), .computer)
        XCTAssertEqual(provider([.openaiWebrtc], rtc: false), .unknown)
        XCTAssertEqual(LiveVoiceNoticeProvider(nil, hasWebRTC: true, chosen: nil), .unknown)
        for bot in [nil, "b"] {
            let target = LiveVoiceV2Target(environmentID: "e", threadID: "t", botID: bot)
            for language in GoatSupportedLocale.allCases {
                let words = LiveVoiceNoticeView.words(for: target, provider: .named(["OpenAI", "Google (Gemini)"]), locale: Locale(identifier: language.rawValue))
                XCTAssertTrue(words.contains("OpenAI") && words.contains("Google (Gemini)"), language.rawValue)
            }
            XCTAssertFalse(LiveVoiceNoticeView.words(for: target, provider: .named(["OpenAI"]), locale: en).contains("the voice provider"))
        }
    }

    func testTheFirstCallAsksTheComputerWhoItsProviderIs() async {
        let rig = Build23VoiceRig(), store = rig.makeStore()
        store.openOrResume(target: rig.thread, computerName: "Studio", client: rig)
        XCTAssertTrue(store.awaitsStart)
        XCTAssertEqual(store.noticeProvider, .loading)
        await rig.waitUntil { store.noticeProvider != .loading }
        XCTAssertEqual(store.noticeProvider, .computer)
        await store.endAndDismiss()
    }

    // MARK: Account deletion without a computer

    private func account(_ machine: SettingsMachineRecord?, opens: Bool = true, opened: @escaping @MainActor (URL) -> Void = { _ in }) -> SettingsAccountViewModel {
        SettingsAccountViewModel(
            machine: machine, service: Unreachable(), copier: SettingsPasteboardCopier(), onOpen: { _ in }, openURL: { opened($0); return opens }
        )
    }

    func testAnAccountCanBeDeletedFromSettingsWithoutAComputer() async {
        var opened: [URL] = []
        let model = account(nil) { opened.append($0) }
        await model.load()
        XCTAssertEqual(model.phase, .noMachine)
        XCTAssertTrue(model.showsWebDelete)
        XCTAssertFalse(model.emptyDetail.lowercased().contains("delete"), "Pairing is not a condition for deleting an account")
        await model.openWebDeletion()
        XCTAssertEqual(opened.map(\.absoluteString), ["https://trygoat.ai/account/delete/"])
        XCTAssertNil(model.actionError)
    }

    func testTheAddressIsShownWhenThePageCannotOpenAndAnUnreachableComputerIsNoDeadEnd() async {
        let model = account(SettingsMachineRecord(id: "m", label: "Studio", status: .offline), opens: false)
        await model.load()
        XCTAssertTrue(model.showsWebDelete)
        await model.openWebDeletion()
        XCTAssertTrue(model.actionError?.contains("https://trygoat.ai/account/delete/") == true)
    }

    // MARK: Reports

    func testAReportOpensAMailWithTheReplyAndWithoutKeys() throws {
        let key = "sk-ant-api03-" + String(repeating: "aB3", count: 31) + "AA"
        XCTAssertTrue(ComposerSecretScanner.containsSecret(key), "The sample has to be a key")
        let url = try XCTUnwrap(ProblemReport.reply("Bad & wrong?\n\(key)", provider: "Anthropic (Claude)").mail(locale: en))
        XCTAssertEqual(url.scheme, "mailto")
        let parts = try XCTUnwrap(URLComponents(url: url, resolvingAgainstBaseURL: false))
        XCTAssertEqual(parts.path, ProblemReport.address)
        let body = try XCTUnwrap(parts.queryItems?.first { $0.name == "body" }?.value)
        XCTAssertTrue(body.contains("Bad & wrong?") && body.contains("Anthropic (Claude)"))
        XCTAssertFalse(body.contains(key))
        let long = ProblemReport.reply(String(repeating: "a", count: 5_000)).details.joined()
        XCTAssertLessThan(long.count, ProblemReport.maxExcerpt + 20)
        let item = try XCTUnwrap(MediaStudioPreviewFixtures.sampleItems.first)
        XCTAssertTrue(ProblemReport.media(item, provider: "OpenAI").details.joined().contains(item.id))
    }

    func testAPhoneWithoutAMailAppOffersTheTextInstead() async {
        let working = ProblemReporter { _ in true }
        await working.send(.app, locale: en)
        XCTAssertNil(working.unsent)
        let missing = ProblemReporter { _ in false }
        await missing.send(.app, locale: en)
        XCTAssertEqual(missing.unsent, .app)
        missing.close()
        XCTAssertNil(missing.unsent)
    }

    func testAboutReportsAProblemAndTakesTheAgreementBack() async {
        var mails: [URL] = []
        let voice = LiveVoiceConsentStore(defaults: defaults)
        let about = SettingsAboutViewModel(
            build: SettingsAboutBuildInfo(version: "2.0.0", build: "33", bundleIdentifier: "si.goat", penChannel: .release), consent: gate.store,
            voiceConsent: voice,
            reporter: ProblemReporter { mails.append($0); return true }, onOpen: { _ in }
        )
        func rows() -> [String] { about.sections(locale: en).flatMap(\.rows).map(\.id) }
        XCTAssertEqual(rows(), ["storage", "diagnostics", "licenses", "legal", "report", "version"])
        about.perform("report")
        for _ in 0..<200 where mails.isEmpty { await Task.yield() }
        XCTAssertEqual(mails.first?.scheme, "mailto")
        voice.accept(environmentID: "mac")
        XCTAssertTrue(rows().contains("ai-consent"), "The voice notice is an agreement too")
        gate.store.agree(to: claude())
        XCTAssertEqual(rows(), ["storage", "diagnostics", "licenses", "legal", "report", "ai-consent", "version"])
        about.perform("ai-consent")
        XCTAssertFalse(rows().contains("ai-consent"))
        XCTAssertFalse(voice.isAccepted(environmentID: "mac"))
        XCTAssertFalse(gate.store.covers(claude()))
    }
}

/// A computer that never answers.
@MainActor
private final class Unreachable: SettingsAccountServing {
    private struct Away: Error {}
    func loadStatus(machineID: String) async throws -> SettingsAccountStatus { throw Away() }
    func logout(machineID: String) async throws -> SettingsAccountStatus { throw Away() }
    func unbind(machineID: String) async throws -> SettingsAccountStatus { throw Away() }
    func deleteAccount(machineID: String, phrase: String, email: String?) async throws -> SettingsAccountDeleteOutcome { throw Away() }
    func loadWebSessions(machineID: String) async throws -> SettingsWebSessionsState { throw Away() }
    func revokeWebSession(machineID: String, sessionID: String) async throws -> SettingsWebSessionRevokeResult { throw Away() }
    func revokeAllWebSessions(machineID: String) async throws -> SettingsWebSessionRevokeResult { throw Away() }
    func loadMeshDevices(machineID: String) async throws -> [SettingsMeshDevice] { throw Away() }
    func revokeMeshDevice(machineID: String, deviceID: String) async throws { throw Away() }
}
