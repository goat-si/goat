import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// What only the joined lanes of Build 33 have: the question about AI data in Notes, and none in Demo Mode.
@MainActor
final class Build33IntegrationTests: XCTestCase {
    private var defaults: UserDefaults!
    private var suite = ""
    private var gate: AIDataConsentGate { .shared }
    private var showsSampleData: (@MainActor () -> Bool)!

    override func setUp() async throws {
        suite = "build33-joined-\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        showsSampleData = gate.showsSampleData
        gate.store = AIDataConsentStore(defaults: defaults)
        gate.isRequired = true
    }

    override func tearDown() async throws {
        for scope in gate.questions.keys { gate.answer(scope, agrees: false) }
        gate.isRequired = false
        gate.showsSampleData = showsSampleData
        gate.store = .shared
        defaults.removePersistentDomain(forName: suite)
    }

    private func startWork() async -> NoteStartWorkViewModel {
        let model = NoteStartWorkViewModel(environmentID: "mac", path: "ideas/standup.md", client: PreviewGoatCoreClient())
        await model.load()
        return model
    }

    /// Launches, waits for the question and answers it.
    private func launch(_ model: NoteStartWorkViewModel, agrees: Bool) async -> (provider: String?, thread: GoatThreadRef?) {
        let run = Task { await model.launch() }
        for _ in 0..<2_000 where gate.question(in: model.aiDataScope) == nil { await Task.yield() }
        let question = gate.question(in: model.aiDataScope)
        XCTAssertNotNil(question)
        XCTAssertTrue(model.isLaunching, "A second tap adds nothing while the question is open")
        gate.answer(model.aiDataScope, agrees: agrees)
        return (question?.recipient.provider, await run.value)
    }

    func testANoteStartsNoWorkBeforeAgree() async {
        let model = await startWork()
        model.selectedModelID = "gpt-5.4"
        let declined = await launch(model, agrees: false)
        XCTAssertEqual(declined.provider, "Codex")
        XCTAssertNil(declined.thread)
        XCTAssertNil(model.errorMessage)
        XCTAssertTrue(model.canLaunch, "The person can try again")
        let agreed = await launch(model, agrees: true)
        XCTAssertEqual(agreed.thread?.environmentId, "mac")
        let again = await model.launch()
        XCTAssertNotNil(again, "Asked once")
    }

    func testTheProjectsOwnModelIsAnUnknownProviderUntilTheComputerNamesIt() async {
        let model = await startWork()
        XCTAssertNil(model.selectedModelID)
        let asked = await launch(model, agrees: true)
        XCTAssertNil(asked.provider)
        XCTAssertNotNil(asked.thread)
        model.selectedModelID = "gpt-5.4"
        let named = await launch(model, agrees: false)
        XCTAssertNil(named.thread, "An agreement about an unknown provider does not cover a named one")
    }

    func testAModelIDThatTwoProvidersShareNamesBoth() async {
        let model = await startWork()
        model.modelsByHost["mac"] = [
            GoatNoteWorkModelOption(id: "sonnet", label: "Sonnet", providerLabel: "Work", providerDriver: "claudeAgent", providerInstanceID: "claude_work"),
            GoatNoteWorkModelOption(id: "sonnet", label: "Sonnet", providerLabel: "Home", providerDriver: "claudeAgent", providerInstanceID: "claude"),
            GoatNoteWorkModelOption(id: "sonnet", label: "Sonnet", providerLabel: "Codex", providerDriver: "codex", providerInstanceID: "codex"),
        ]
        let recipient = await model.aiDataRecipient(hostID: "mac", projectID: "proj-goat", modelID: "sonnet")
        XCTAssertEqual(recipient.providers.map(\.name), ["Anthropic (Claude)", "OpenAI (ChatGPT)"])
        XCTAssertEqual(recipient.computerID, "mac")
    }

    /// "default" goes out as no model, and then the computer picks. Naming one provider would be a guess.
    func testAModelCalledDefaultNamesNoProvider() async {
        let model = await startWork()
        model.modelsByHost["mac"] = [
            GoatNoteWorkModelOption(id: "default", label: "Default", providerLabel: "Codex", providerDriver: "codex", providerInstanceID: "codex"),
        ]
        let recipient = await model.aiDataRecipient(hostID: "mac", projectID: "proj-goat", modelID: "default")
        XCTAssertEqual(recipient.providers, [])
    }

    func testAPageThatClosedAsksNothing() async {
        let model = await startWork()
        model.isOnScreen = false
        let thread = await model.launch()
        XCTAssertNil(thread)
        XCTAssertNil(gate.question(in: model.aiDataScope))
        XCTAssertFalse(model.isLaunching)
    }

    func testAnInterruptedDemoLeavesNoNoteText() {
        XCTAssertTrue(DemoModeStorageGuard.guardedPaths.contains("goat-note-typing"))
    }

    /// The ids of the sample computers can be those of real ones.
    func testDemoModeAsksNothingAndLeavesNoAgreement() async throws {
        gate.showsSampleData = { true }
        let studio = AIDataRecipient(computerID: DemoModeFixtures.studioID, computerName: "Studio Mac", drivers: ["claudeAgent"])
        let allowed = await gate.confirm(studio, in: "demo")
        XCTAssertTrue(allowed)
        XCTAssertNil(gate.question(in: "demo"))
        XCTAssertFalse(gate.store.hasAgreements)
        XCTAssertFalse(gate.allowsWithoutAsking(studio), "A reply from a notification goes to a real computer, also during the demo")
        gate.showsSampleData = { false }
        XCTAssertTrue(gate.needsQuestion(studio))
    }

    func testDemoModeOffersNoWayToTakeARealAgreementBack() {
        gate.store.agree(to: AIDataRecipient(computerID: "mac", computerName: nil, drivers: ["codex"]))
        let about = SettingsAboutViewModel(
            build: SettingsAboutBuildInfo(version: "1.0.0", build: "33", bundleIdentifier: "si.goat", penChannel: .release), consent: gate.store,
            voiceConsent: LiveVoiceConsentStore(defaults: defaults), reporter: ProblemReporter { _ in true }, onOpen: { _ in }
        )
        func offered() -> Bool { about.sections(locale: Locale(identifier: "en")).flatMap(\.rows).contains { $0.id == "ai-consent" } }
        XCTAssertTrue(offered())
        gate.showsSampleData = { true }
        XCTAssertFalse(offered())
    }

    /// The consent store reads the storage that an interrupted demo left, so the storage is put back first.
    func testTheStorageIsPutBackBeforeTheConsentIsRead() throws {
        let app = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Sources/AppEntry/GoatMobileiOSApp.swift")
        let text = try String(contentsOf: app, encoding: .utf8)
        let restore = try XCTUnwrap(text.range(of: "recoverAtLaunch()")), consent = try XCTUnwrap(text.range(of: "requireConsent()"))
        XCTAssertLessThan(restore.lowerBound, consent.lowerBound)
    }

    func testLegalPagesAndReportsNameOneAddress() {
        XCTAssertEqual(LegalDocumentURL.contactEmail, "jun@lidgeai.com")
        XCTAssertEqual(ProblemReport.address, LegalDocumentURL.contactEmail)
    }
}
