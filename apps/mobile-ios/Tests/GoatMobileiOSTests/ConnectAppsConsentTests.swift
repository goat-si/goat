import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Google data reaches an AI only after the person agreed to that very AI, and never a free Gemini key.
@MainActor
final class ConnectAppsConsentTests: XCTestCase {
    private typealias F = ConnectAppsFixtures
    private typealias Transfer = SettingsGoogleAITransfer
    nonisolated private static let address = "https://accounts.google.com/o/oauth2/v2/auth?state=s1&redirect_uri=https%3A%2F%2Fsignin.example.invalid%2Freturn"

    @MainActor private final class Computer {
        var connectors: [SettingsBotConnector] = [F.connector("google-calendar", state: "needs_auth", health: "needs_auth")]
        var transfer: Transfer?
        var perBot: [String: Transfer] = [:]
        var bots: [SettingsConnectorBot] = []
        var reviewTools: [String: [String]] = [:]
        var botsAreKnown = true
        var inBrowser = 0
        var details = 0
        var sent: [SettingsConnectorAction] = []
        var opened = 0
        /// Runs when the computer gets an action. Throwing refuses it.
        var answer: @MainActor (Computer, SettingsConnectorAction) throws -> Void = { _, _ in }
        var stateAfterSignIn = "connected"
        init(_ transfer: Transfer?) { self.transfer = transfer }
        var consents: [SettingsConnectorAction] { sent.filter { if case .recordGoogleConsent = $0 { true } else { false } } }
    }

    private var defaults: UserDefaults!
    private var suite = ""
    private let id = "google-calendar"
    private let plus = Transfer(policy: .personalPlan, providerID: "codex", accountID: "a", planTier: "plus", fingerprint: "fp-plus")
    private let api = Transfer(policy: .commercial, providerID: "claudeAgent", fingerprint: "fp-api")
    private let free = Transfer(policy: .blocked, reason: "gemini_api_key_unverified_billing", providerID: "antigravity", providerInstanceID: "gem-1", fingerprint: "fp-gem")
    private let freeKey = Transfer(policy: .blocked, reason: "gemini_api_key_unverified_billing", providerID: "antigravity", providerInstanceID: "gem-1", fingerprint: "fp-gem", canAttestPaidKey: true)
    private let paidKey = Transfer(policy: .commercial, providerID: "antigravity", fingerprint: "fp-gem", canAttestPaidKey: true, paidKeyAttested: true)

    override func setUp() async throws {
        suite = "connect-apps-consent-" + UUID().uuidString
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() async throws { defaults.removePersistentDomain(forName: suite) }

    private func page(_ computer: Computer) async -> SettingsBotConnectorsModel {
        let flow = SettingsConnectorSignInFlow(reachesThisDevice: { _ in true }, consent: ConnectAppsGoogleConsentStore(defaults: defaults))
        flow.authorize = { _ in
            computer.opened += 1
            computer.connectors = [F.connector("google-calendar", state: computer.stateAfterSignIn, accounts: [F.account()])]
            return URL(string: "goat2://oauth/connector-callback?state=s1&result=ok")!
        }
        let model = SettingsBotConnectorsModel(
            load: { F.snapshot(computer.connectors, transfer: computer.transfer, perBot: computer.perBot, bots: computer.bots, reviewTools: computer.reviewTools, botsAreKnown: computer.botsAreKnown) },
            canOpen: { _ in true }, onOpen: { _ in },
            perform: { action in
                computer.sent.append(action)
                try computer.answer(computer, action)
                if case .startOAuth = action { return URL(string: Self.address) }
                if case .reconsent = action { computer.connectors = [F.connector("google-calendar", accounts: [F.account()])] }
                return nil
            }, openURL: { _ in computer.inBrowser += 1 }, performDetail: { _ in computer.details += 1 }, signIn: flow
        )
        await model.refresh()
        return model
    }

    private func asked(_ model: SettingsBotConnectorsModel) -> Transfer? {
        if case let .googleConsent(_, _, transfer, _) = model.signIn.sheet { transfer } else { nil }
    }
    /// A tap on Agree under the question on screen.
    private func agree(_ model: SettingsBotConnectorsModel) async {
        guard let shown = asked(model) else { return }
        await model.agreeToGoogleConsent(id, to: shown)
    }
    private func app(_ model: SettingsBotConnectorsModel) -> ConnectApp? { model.connectApps.apps.first { $0.id == id } }
    private func bot(_ id: String, _ access: SettingsConnectorAccess = .readOnly) -> SettingsConnectorBot { .init(id: id, name: id, defaultAccess: access, connectorAccess: [:]) }

    // MARK: Which question

    func testAComputerThatNamesNoAIIsNotAskedForGoogleData() async {
        let computer = Computer(nil)
        let model = await page(computer)
        await model.signIn(to: id)
        XCTAssertNil(asked(model), "an answer could not be recorded")
        XCTAssertTrue(computer.sent.isEmpty)
        XCTAssertEqual(computer.opened, 0)
    }

    func testAgreeingIsRecordedOnTheComputerBeforeTheSignInOpens() async {
        for transfer in [plus, api] {
            let computer = Computer(transfer)
            let model = await page(computer)
            await model.signIn(to: id)
            XCTAssertEqual(asked(model), transfer)
            XCTAssertTrue(computer.sent.isEmpty)
            await agree(model)
            XCTAssertEqual(computer.sent, [
                .recordGoogleConsent(connectorID: id, fingerprint: transfer.fingerprint!, consented: true), .startOAuth(server: id, mobileScheme: "goat2"),
            ])
            XCTAssertEqual(app(model)?.state, .connected)
            defaults.removePersistentDomain(forName: suite)
        }
    }

    func testALocalModelIsNotAsked() async {
        let computer = Computer(Transfer(policy: .localOnly, fingerprint: "fp-local"))
        let model = await page(computer)
        await model.signIn(to: id)
        XCTAssertNil(model.signIn.sheet)
        XCTAssertEqual(computer.opened, 1)
        XCTAssertTrue(computer.consents.isEmpty)
    }

    func testClosingTheQuestionIsNeverAYes() async {
        let computer = Computer(plus)
        let model = await page(computer)
        await model.signIn(to: id)
        await model.closeSignInSheet()
        await agree(model)
        XCTAssertTrue(computer.sent.isEmpty)
        XCTAssertEqual(computer.opened, 0)
    }

    // MARK: Free Gemini

    func testFreeGeminiCannotBeAgreedTo() async {
        let computer = Computer(free)
        let model = await page(computer)
        await model.signIn(to: id)
        XCTAssertEqual(asked(model), free)
        XCTAssertEqual(asked(model)?.offersPaidKey, false, "an older computer cannot take the paid key answer")
        await agree(model)
        await model.attestPaidGeminiKey(id)
        XCTAssertTrue(computer.sent.isEmpty)
        XCTAssertEqual(computer.opened, 0)
        XCTAssertEqual(app(model)?.state, .notConnected)
    }

    func testAPaidKeyStillNeedsTheUsualAgreement() async {
        let computer = Computer(freeKey)
        let paid = paidKey
        computer.answer = { computer, action in if case .attestPaidGeminiKey = action { computer.transfer = paid } }
        let model = await page(computer)
        await model.signIn(to: id)
        let taken = await model.attestPaidGeminiKey(id)
        XCTAssertTrue(taken)
        XCTAssertEqual(computer.sent, [.attestPaidGeminiKey(providerInstanceID: "gem-1", fingerprint: "fp-gem")])
        XCTAssertEqual(asked(model), paid)
        XCTAssertEqual(computer.opened, 0)
        await agree(model)
        XCTAssertEqual(computer.opened, 1)
    }

    func testAnAnswerForAReplacedKeyAsksAgain() async {
        let computer = Computer(freeKey)
        let next = Transfer(policy: .blocked, reason: "gemini_api_key_unverified_billing", providerID: "antigravity", providerInstanceID: "gem-1", fingerprint: "fp-new", canAttestPaidKey: true)
        computer.answer = { computer, _ in computer.transfer = next; throw GoatCoreError.rpcFailure(message: "stale") }
        let model = await page(computer)
        await model.signIn(to: id)
        let taken = await model.attestPaidGeminiKey(id)
        XCTAssertFalse(taken)
        XCTAssertEqual(asked(model), next)
        XCTAssertNil(model.signIn.guideError)
    }

    func testARefusedPaidKeyAnswerSaysWhy() async {
        let computer = Computer(freeKey)
        computer.answer = { _, _ in throw GoatCoreError.rpcFailure(message: "Not allowed here.") }
        let model = await page(computer)
        await model.signIn(to: id)
        await model.attestPaidGeminiKey(id)
        XCTAssertEqual(asked(model), freeKey)
        XCTAssertEqual(model.signIn.guideError, "Not allowed here.")
    }

    func testOnlyAFreeGeminiKeyCanBeCalledPaid() {
        for reason in ["antigravity_personal_telemetry_unverified", "unverified_provider_training_policy", "gemini_key_not_ruled_out", "unknown_provider_or_plan", nil] {
            XCTAssertFalse(Transfer(policy: .blocked, reason: reason, providerInstanceID: "i", fingerprint: "fp", canAttestPaidKey: true).offersPaidKey)
        }
        XCTAssertTrue(freeKey.offersPaidKey)
    }

    func testACancelledTryIsForgottenAfterAMoment() async throws {
        let computer = Computer(api)
        let model = await page(computer)
        model.signIn.authorize = { _ in throw SettingsChannelAuthorizationError.cancelled }
        await model.signIn(to: id)
        await agree(model)
        let notice = try XCTUnwrap(model.signIn.notice)
        XCTAssertEqual(app(model)?.state, .cancelled)
        await model.fadeCancelled(notice, after: .zero)
        XCTAssertNil(model.signIn.notice)
        XCTAssertEqual(app(model)?.state, .notConnected)
        model.signIn.notice = .init(kind: .failed, connectorID: id, name: "x")
        await model.fadeCancelled(model.signIn.notice!, after: .zero)
        XCTAssertNotNil(model.signIn.notice, "a failure stays until the person answers it")
    }

    // MARK: Another AI

    func testAnAIThatChangedBeforeTheSignInIsAskedAbout() async {
        let computer = Computer(plus)
        let api = api
        computer.answer = { computer, action in
            guard case .recordGoogleConsent(_, "fp-plus", _) = action else { return }
            computer.transfer = api
            throw GoatCoreError.rpcFailure(message: "stale")
        }
        let model = await page(computer)
        await model.signIn(to: id)
        await agree(model)
        XCTAssertEqual(asked(model), api)
        XCTAssertEqual(computer.opened, 0)
        XCTAssertNil(model.signIn.notice)
    }

    func testAComputerThatRefusesTheRecordOpensNothing() async {
        let computer = Computer(plus)
        computer.answer = { _, _ in throw GoatCoreError.rpcFailure(message: "Storage is full.") }
        let model = await page(computer)
        await model.signIn(to: id)
        await agree(model)
        XCTAssertEqual(computer.opened, 0)
        XCTAssertEqual(model.signIn.notice?.kind, .failed)
        XCTAssertEqual(model.signIn.notice?.message, "Storage is full.")
    }

    func testAConnectedAppAsksAgainWhenProviderAccountOrPlanChanges() async {
        let changes = [
            api, Transfer(policy: .personalPlan, providerID: "codex", accountID: "b", planTier: "plus", fingerprint: "fp-b"),
            Transfer(policy: .personalPlan, providerID: "codex", accountID: "a", planTier: "pro", fingerprint: "fp-pro"), free,
        ]
        for next in changes {
            let computer = Computer(plus)
            let model = await page(computer)
            await model.signIn(to: id)
            await agree(model)
            XCTAssertEqual(app(model)?.state, .connected)
            computer.transfer = next
            await model.refresh()
            XCTAssertEqual(app(model)?.state, .needsReconsent)
            XCTAssertEqual(app(model)?.action, .confirmAI)
            XCTAssertEqual(app(model)?.note, .aiChanged)
            model.askForGoogleConsent(id, signsIn: false)
            await agree(model)
            XCTAssertEqual(app(model)?.state, next.policy == .blocked ? .needsReconsent : .connected)
            XCTAssertEqual(computer.opened, 1, "a connected app needs no new sign-in")
            defaults.removePersistentDomain(forName: suite)
        }
    }

    func testMovingFromALocalModelToAnOnlineOneAsks() async {
        let computer = Computer(Transfer(policy: .localOnly, fingerprint: "fp-local"))
        let model = await page(computer)
        await model.signIn(to: id)
        XCTAssertEqual(app(model)?.state, .connected)
        computer.transfer = plus
        await model.refresh()
        XCTAssertEqual(app(model)?.action, .confirmAI)
    }

    func testAnAppConnectedElsewhereIsLeftAlone() async {
        let computer = Computer(plus)
        computer.connectors = [F.connector(id, accounts: [F.account()])]
        let model = await page(computer)
        XCTAssertEqual(app(model)?.state, .connected)
    }

    func testSigningOutWithdrawsTheAgreement() async {
        let computer = Computer(plus)
        let model = await page(computer)
        await model.signIn(to: id)
        await agree(model)
        computer.answer = { computer, action in
            if case .revokeOAuth = action { computer.connectors = [F.connector("google-calendar", state: "needs_auth", health: "needs_auth")] }
        }
        await model.perform(.revokeOAuth(server: id))
        XCTAssertEqual(computer.consents.last, .recordGoogleConsent(connectorID: id, fingerprint: "fp-plus", consented: false))
        await model.signIn(to: id)
        XCTAssertEqual(asked(model), plus)
    }

    // MARK: Bots with their own AI

    func testEveryAIThatWouldUseTheAppIsAskedAbout() async {
        let computer = Computer(plus)
        computer.bots = [bot("main"), bot("writer"), bot("muted", .off)]
        computer.perBot = ["writer": api, "muted": Transfer(policy: .personalPlan, providerID: "grok", fingerprint: "fp-grok")]
        let model = await page(computer)
        await model.signIn(to: id)
        XCTAssertEqual(asked(model), plus)
        await agree(model)
        XCTAssertEqual(asked(model), api)
        XCTAssertEqual(computer.opened, 0)
        await agree(model)
        XCTAssertEqual(computer.opened, 1)
        XCTAssertEqual(computer.consents.count, 2, "a bot without access is not asked about")
    }

    func testABlockedBotDoesNotStopTheOthers() async {
        let computer = Computer(plus)
        computer.bots = [bot("gem"), bot("main")]
        computer.perBot = ["gem": free]
        let model = await page(computer)
        await model.signIn(to: id)
        XCTAssertEqual(asked(model), plus)
        computer.bots = [bot("gem")]
        await model.refresh()
        XCTAssertEqual(model.googleQuestion(id), free)
    }

    func testWithoutTheListOfBotsEveryNamedAIIsAskedAbout() async {
        let computer = Computer(Transfer(policy: .localOnly, fingerprint: "fp-local"))
        computer.perBot = ["writer": api]
        let model = await page(computer)
        await model.signIn(to: id)
        XCTAssertEqual(computer.opened, 1, "no bot uses the other AI")
        XCTAssertNil(model.signIn.sheet)
        let unsure = Computer(Transfer(policy: .localOnly, fingerprint: "fp-local"))
        unsure.perBot = ["writer": api]
        unsure.botsAreKnown = false
        defaults.removePersistentDomain(forName: suite)
        let other = await page(unsure)
        await other.signIn(to: id)
        XCTAssertEqual(asked(other), api)
        XCTAssertEqual(unsure.opened, 0)
    }

    func testAnAgreementCountsOnlyForTheAIThatWasShown() async {
        let computer = Computer(plus)
        let model = await page(computer)
        await model.signIn(to: id)
        let taken = await model.agreeToGoogleConsent(id, to: api)
        XCTAssertFalse(taken)
        XCTAssertEqual(asked(model), plus)
        XCTAssertTrue(computer.sent.isEmpty)
    }

    // MARK: Finishing with an address

    private func cancelled(_ computer: Computer) async -> SettingsBotConnectorsModel {
        let model = await page(computer)
        model.signIn.authorize = { _ in throw SettingsChannelAuthorizationError.cancelled }
        await model.signIn(to: id)
        await agree(model)
        return model
    }

    func testFinishingWithAnAddressAsksAboutANewAIFirst() async {
        for next in [api, free] {
            let computer = Computer(plus)
            let model = await cancelled(computer)
            XCTAssertNotNil(model.signIn.notice?.attempt)
            computer.transfer = next
            await model.refresh(preservingSnapshotOnFailure: true)
            model.finishWithAddress()
            XCTAssertEqual(asked(model), next)
            XCTAssertNil(model.signIn.attempt)
            await model.openGuidePage()
            XCTAssertEqual(computer.inBrowser, 0)
            defaults.removePersistentDomain(forName: suite)
        }
    }

    func testAnAIThatChangesUnderTheOpenGuideStopsIt() async {
        let computer = Computer(plus)
        let model = await cancelled(computer)
        model.finishWithAddress()
        XCTAssertNotNil(model.signIn.attempt)
        computer.transfer = api
        await model.refresh(preservingSnapshotOnFailure: true)
        await model.openGuidePage()
        XCTAssertEqual(computer.inBrowser, 0)
        XCTAssertEqual(asked(model), api)
        XCTAssertNil(model.signIn.attempt)
        XCTAssertNil(model.signIn.activity[id])
    }

    func testTheGuideReadsTheComputerBeforeItOpensGoogle() async {
        let computer = Computer(plus)
        let model = await cancelled(computer)
        model.finishWithAddress()
        // The phone has not read this change yet.
        computer.transfer = free
        await model.openGuidePage()
        XCTAssertEqual(computer.inBrowser, 0)
        XCTAssertEqual(asked(model), free)
    }

    func testALocalModelIsReadAgainBeforeTheSignInOpens() async {
        let computer = Computer(Transfer(policy: .localOnly, fingerprint: "fp-local"))
        let model = await page(computer)
        computer.transfer = plus
        await model.signIn(to: id)
        XCTAssertEqual(asked(model), plus)
        XCTAssertEqual(computer.opened, 0)
    }

    func testTheOldPasteFieldFollowsTheSameRule() async {
        let google = "http://127.0.0.1:4123/cb?state=other&code=c&scope=https://www.googleapis.com/auth/calendar"
        let computer = Computer(plus)
        let model = await page(computer)
        let taken = await model.submitCallbackURL(google)
        XCTAssertFalse(taken)
        XCTAssertNotNil(model.error)
        XCTAssertEqual(computer.details, 0, "no address of Google leaves the phone without its question")
        let other = await model.submitCallbackURL("http://127.0.0.1:4123/cb?state=other&code=c")
        XCTAssertTrue(other)
        XCTAssertEqual(computer.details, 1)
    }

    func testAMissingListOfBotsDoesNotLookLikeANewAI() async {
        let computer = Computer(plus)
        computer.bots = [bot("main"), bot("writer", .off)]
        computer.perBot = ["writer": api]
        let model = await page(computer)
        await model.signIn(to: id)
        await agree(model)
        XCTAssertEqual(app(model)?.state, .connected)
        computer.botsAreKnown = false
        await model.refresh()
        XCTAssertEqual(app(model)?.state, .connected)
    }

    func testSigningOutTakesTheOldNoticeAway() async {
        let computer = Computer(plus)
        let model = await cancelled(computer)
        await model.perform(.revokeOAuth(server: id))
        XCTAssertNil(model.signIn.notice)
        model.finishWithAddress()
        XCTAssertNil(model.signIn.attempt)
    }

    // MARK: Allowing the tools after a first sign-in

    func testAFirstSignInEndsWithTheToolsToAllow() async {
        let computer = Computer(plus)
        computer.stateAfterSignIn = "needs_reconsent"
        computer.reviewTools = [id: ["list_events"]]
        let model = await page(computer)
        await model.signIn(to: id)
        await agree(model)
        XCTAssertEqual(model.signIn.sheet, .allowTools(connectorID: id, name: "Google-Calendar"))
        XCTAssertEqual(model.toolsToAllow(id), ["list_events"])
        XCTAssertNil(model.signIn.notice)
        XCTAssertEqual(app(model)?.state, .needsReconsent)
        let allowed = await model.allowTools(id)
        XCTAssertTrue(allowed)
        XCTAssertNil(model.signIn.sheet)
        XCTAssertEqual(app(model)?.state, .connected)
    }

    // MARK: What the computer sends

    func testParsesThePolicy() {
        let catalog = LiveGoatCoreClient.parseConnectorCatalog([
            "googleAiTransfer": ["policy": "free_gemini_blocked", "providerId": "antigravity", "providerInstanceId": "gem-1", "accountId": "d", "planTier": "free", "fingerprint": "fp", "reason": "gemini_api_key_unverified_billing", "canAttestPaidGeminiKey": true],
            "googleAiTransferPerBot": ["b1": ["policy": "commercial_or_api_confirm", "paidGeminiKeyAttested": true], "b2": ["policy": "local_only"], "b3": ["policy": "from_the_future"], "b4": "nonsense", "b5": ["policy": "other_blocked"]],
        ])
        XCTAssertEqual(catalog.aiTransfer, Transfer(policy: .blocked, reason: "gemini_api_key_unverified_billing", providerID: "antigravity", providerInstanceID: "gem-1", accountID: "d", planTier: "free", fingerprint: "fp", canAttestPaidKey: true))
        XCTAssertEqual(catalog.aiTransferPerBot, [
            // A claim without a provider and a plan is not proven, and an entry that cannot be read is no looser than the computer.
            "b1": Transfer(policy: .blocked, paidKeyAttested: true), "b2": Transfer(policy: .blocked), "b3": Transfer(policy: .blocked), "b4": Transfer(policy: .blocked), "b5": Transfer(policy: .blocked),
        ])
        let voice = LiveGoatCoreClient.parseConnectorCatalog(["googleAiTransferPerProvider": ["live-voice:openai": ["policy": "commercial_or_api_confirm", "providerId": "openai", "planTier": "api"]]])
        XCTAssertEqual(voice.aiTransferPerProvider, ["live-voice:openai": Transfer(policy: .commercial, providerID: "openai", planTier: "api")])
        XCTAssertNil(voice.aiTransfer)
        let old = LiveGoatCoreClient.parseConnectorCatalog([:])
        XCTAssertNil(old.aiTransfer)
        XCTAssertTrue(old.aiTransferPerBot.isEmpty && old.reviewTools.isEmpty && old.ownClientIDs.isEmpty)
        XCTAssertFalse(Transfer(policy: .blocked, reason: "gemini_api_key_unverified_billing", providerID: "antigravity", providerInstanceID: "gem-1", fingerprint: "fp").offersPaidKey)
    }

    func testParsesTheNewerCatalogFields() {
        let catalog = LiveGoatCoreClient.parseConnectorCatalog([
            "catalog": [["id": "figma", "unavailableReason": "needs_provider_approval"], ["id": "gmail", "managedOauthClient": true], ["id": "notion"]],
            "reviewTools": ["notion": ["search"]], "ownClientIds": ["gmail"],
        ])
        let broken = LiveGoatCoreClient.parseConnectorCatalog(["catalog": [NSNull(), 7, ["id": "notion"], ["name": "x"]]])
        XCTAssertEqual(broken.entries.map(\.id), ["notion"], "one bad entry does not hide the others")
        XCTAssertEqual(catalog.entries.map(\.unavailableReason), ["needs_provider_approval", nil, nil])
        XCTAssertEqual(catalog.entries.map(\.managedOAuthClient), [false, true, false])
        XCTAssertEqual(catalog.reviewTools, ["notion": ["search"]])
        XCTAssertEqual(catalog.ownClientIDs, ["gmail"])
    }

    func testAnAppNobodyCanConnectHasNoConnectButton() throws {
        for (reason, note) in [("needs_provider_approval", ConnectAppsNote.needsProviderApproval), ("not_released", .notReleased), ("later", .notReleased)] {
            let catalog = SettingsConnectorCatalog(entries: [F.entry("figma", "Figma", unavailable: reason)], recommendedIDs: ["figma"], phoneCanInstall: true)
            let installed = [
                F.connector("figma", state: "needs_auth", health: "needs_auth"), F.connector("figma", accounts: [F.account(needsSignIn: true)]),
                F.connector("figma", health: "unreachable"), F.connector("figma", enabled: false),
            ]
            for connectors in [[]] + installed.map({ [$0] }) {
                let projection = ConnectAppsProjection.make(ConnectAppsInput(connectors: connectors, catalog: catalog))
                let app = try XCTUnwrap(projection.apps.first)
                XCTAssertEqual(app.action, .details)
                XCTAssertEqual(app.note, note)
                XCTAssertEqual(ConnectAppsWords.button(app).string(Locale(identifier: "ko")), "아직 지원하지 않음")
                XCTAssertFalse(projection.sections.contains { $0.kind == .recommended })
            }
        }
        let connected = ConnectAppsProjection.make(ConnectAppsInput(connectors: [F.connector("figma")], catalog: SettingsConnectorCatalog(entries: [F.entry("figma", "Figma", unavailable: "not_released")])))
        XCTAssertEqual(connected.apps.first?.state, .connected, "what already works keeps working")
    }

    func testAnAppNobodyCanConnectNeverStartsASignIn() async {
        var sent: [SettingsConnectorAction] = []
        let snapshot = F.snapshot([F.connector("figma", accounts: [F.account()]), F.connector("notion", state: "needs_auth", health: "needs_auth")])
        let model = SettingsBotConnectorsModel(load: { snapshot }, canOpen: { _ in true }, onOpen: { _ in }, perform: { sent.append($0); return nil })
        await model.refresh()
        XCTAssertFalse(model.canSignIn("figma"))
        XCTAssertTrue(model.canSignIn("notion"))
        await model.signIn(to: "figma")
        XCTAssertTrue(sent.isEmpty)
    }

    func testGoogleTurnsOneTapWithAClient() throws {
        let gmail = F.connector("gmail", state: "needs_auth", health: "needs_auth")
        func action(managed: Bool = false, own: Set<String> = []) -> ConnectAppsAction? {
            let entry = F.entry("gmail", "Gmail", auth: "oauth_byo_client_id", managed: managed)
            return ConnectAppsProjection.make(ConnectAppsInput(connectors: [gmail], catalog: F.catalog([entry], ownClientIDs: own))).apps.first?.action
        }
        XCTAssertEqual(action(), .setUpClient)
        XCTAssertEqual(action(managed: true), .connect)
        XCTAssertEqual(action(own: ["gmail"]), .connect)
    }

    func testAWrongGoogleClientCanBeReplaced() {
        func app(_ state: String, own: Set<String> = [], managed: Bool = false) -> ConnectApp? {
            let entry = F.entry("gmail", "Gmail", auth: "oauth_byo_client_id", managed: managed)
            let gmail = F.connector("gmail", state: state, health: state == "connected" ? "healthy" : "needs_auth")
            return ConnectAppsProjection.make(ConnectAppsInput(connectors: [gmail], catalog: F.catalog([entry], ownClientIDs: own))).apps.first
        }
        XCTAssertEqual(app("needs_auth", own: ["gmail"])?.canChangeClient, true)
        XCTAssertEqual(app("connected")?.canChangeClient, true)
        XCTAssertEqual(app("needs_auth")?.canChangeClient, false, "its main button is the setup already")
        XCTAssertEqual(app("connected", managed: true)?.canChangeClient, false)
    }

    func testTheKeptKeyHidesTheAccount() {
        let key = Transfer(policy: .personalPlan, providerID: "codex", accountID: "digest-1", planTier: "plus").consentKey
        XCTAssertFalse(key.contains("digest-1") || key.contains("codex"))
    }

    func testAnIdIsNotShownAsAnAccountName() throws {
        let named = { (label: String) in ConnectAppsProjection.make(ConnectAppsInput(connectors: [
            F.connector("notion", accounts: [SettingsConnectorAccount(id: "acc-7", label: label, authKind: "oauth", isDefault: true)]),
        ])).apps.first?.accountName }
        XCTAssertNil(named("acc-7"))
        XCTAssertEqual(named("Studio"), "Studio")
    }

    func testAccessDeniedMeansThePersonSaidNo() {
        let back = URL(string: "goat2://oauth/connector-callback?state=s1&result=error&error=access_denied")!
        XCTAssertEqual(SettingsConnectorOAuthReturn.parse(back, scheme: "goat2", expectedState: "s1"), "cancelled")
        let broken = URL(string: "goat2://oauth/connector-callback?state=s1&result=error&error=server_error")!
        XCTAssertEqual(SettingsConnectorOAuthReturn.parse(broken, scheme: "goat2", expectedState: "s1"), "error")
        XCTAssertEqual(SettingsConnectorOAuthReturn.pastedCallbackURL("http://127.0.0.1/cb?state=s&error=access_denied")?.isDenied, true)
        XCTAssertEqual(SettingsConnectorOAuthReturn.pastedCallbackURL("http://127.0.0.1/cb?state=s&error=server_error")?.isDenied, false)
    }
}
