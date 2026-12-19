import Foundation
import XCTest
@testable import GoatMobileiOSCore

// Wave 12E-iOS: decision history (RN SettingsDecisionInboxRouteScreen) rules and view model.
final class Wave12EDecisionHistoryTests: XCTestCase, Wave12EFixtures {
    // MARK: - Decision history

    func testDecisionHistoryRowCopy() throws {
        let items = try XCTUnwrap(PreviewDecisionHistoryService.samplePages["env-studio"]?.items)
        XCTAssertEqual(DecisionHistoryRules.profileLabel(" Owner "), "Owner")
        XCTAssertEqual(DecisionHistoryRules.profileLabel("readonly"), "Read-only")
        XCTAssertEqual(DecisionHistoryRules.profileLabel("READ-ONLY"), "Read-only")
        XCTAssertEqual(DecisionHistoryRules.profileLabel("qa-lead"), "Answer as: qa-lead")
        XCTAssertEqual(DecisionHistoryRules.statusLine(items[0]), "Open · Owner · Human response required · mac-studio")
        XCTAssertEqual(DecisionHistoryRules.statusLine(items[2]), "Expired · Read-only")
        XCTAssertEqual(
            DecisionHistoryRules.optionLine(items[0].options[0], recommendedOptionID: items[0].recommendedOptionID),
            "SQLite (recommended): One file, WAL mode"
        )
        XCTAssertEqual(DecisionHistoryRules.optionLine(items[0].options[1], recommendedOptionID: "sqlite"), "Plain files: No migrations")
        XCTAssertEqual(DecisionHistoryRules.optionLine(DecisionHistoryOption(id: "a", label: "A"), recommendedOptionID: nil), "A")
        XCTAssertEqual(DecisionHistoryRules.answeredLine(items[1]), "Answered: Squash · Jun")
        XCTAssertNil(DecisionHistoryRules.answeredLine(items[0]))
        let raw = DecisionHistoryItem(id: "r", title: "t", context: "c", status: .answered, requiredProfile: "owner", answer: "use files", answeredBy: "jun")
        XCTAssertEqual(DecisionHistoryRules.answeredLine(raw), "Answered: use files · jun")
        let expires = try XCTUnwrap(
            DecisionHistoryRules.expiresLine(items[0], locale: Locale(identifier: "en_US"), timeZone: TimeZone(identifier: "UTC")!)
        )
        XCTAssertTrue(expires.hasPrefix("Expires 12/20/2025"), expires)
        XCTAssertNil(DecisionHistoryRules.expiresLine(items[1]))

        let question = DecisionHistoryItem(
            id: "q",
            title: "Which port?",
            context: "c",
            status: .open,
            requiredProfile: "worker",
            pendingQuestions: [
                DecisionHistoryQuestion(
                    id: "q1",
                    question: "Pick a port",
                    options: [DecisionHistoryQuestionOption(label: "8080", description: "Default dev port")]
                ),
            ],
            options: [DecisionHistoryOption(id: "x", label: "X")]
        )
        XCTAssertFalse(DecisionHistoryRules.showsOptions(question), "Pending questions replace the option rows")
        XCTAssertTrue(DecisionHistoryRules.showsOptions(items[0]))
        XCTAssertEqual(DecisionHistoryRules.questionOptionLine(question.pendingQuestions[0].options[0]), "8080: Default dev port")
        XCTAssertEqual(
            DecisionHistoryRules.unavailableHostLine(DecisionHistoryUnavailableHost(host: "cc-linux-01", message: "Update GOAT 2")),
            "cc-linux-01: Update GOAT 2"
        )
        XCTAssertEqual(DecisionHistoryRules.toggleTitle(includeClosed: false), "Show answered and expired")
        XCTAssertEqual(DecisionHistoryRules.toggleTitle(includeClosed: true), "Show open only")
        XCTAssertEqual(DecisionHistoryRules.emptyTitle(includeClosed: false), "No open decisions.")
        XCTAssertEqual(DecisionHistoryRules.emptyDetail(includeClosed: false), "When an agent needs a choice or approval, it appears here and in the Inbox tab.")
        XCTAssertEqual(DecisionHistoryRules.emptyTitle(includeClosed: true), "No decisions yet.")
        XCTAssertEqual(DecisionHistoryRules.emptyDetail(includeClosed: true), "Decisions requested by agents on this machine will appear here.")
        XCTAssertEqual(DecisionHistoryRules.title, "Decision inbox")
        XCTAssertEqual(items[0].rowKey(sectionEnvironmentID: "env-studio"), "env-studio|mac-studio|dec-store")
    }

    func testSettingsErrorMessageKeepsSentencesAndHidesDumps() {
        let fallback = DecisionHistoryRules.loadErrorFallback
        XCTAssertEqual(ReviewAndDecisionsFormatting.settingsErrorMessage(raw: " Host refused the request. ", fallback: fallback), "Host refused the request.")
        XCTAssertEqual(ReviewAndDecisionsFormatting.settingsErrorMessage(raw: "", fallback: fallback), fallback)
        XCTAssertEqual(ReviewAndDecisionsFormatting.settingsErrorMessage(raw: "TypeError: x is undefined", fallback: fallback), fallback)
        XCTAssertEqual(ReviewAndDecisionsFormatting.settingsErrorMessage(raw: "[object Object]", fallback: fallback), fallback)
        XCTAssertEqual(ReviewAndDecisionsFormatting.settingsErrorMessage(raw: "connect ECONNREFUSED 127.0.0.1", fallback: fallback), fallback)
        XCTAssertEqual(
            ReviewAndDecisionsFormatting.settingsErrorMessage(raw: "Host is busy.\n    at run (host.js:1:2)", fallback: fallback),
            "Host is busy."
        )
        struct Plain: Error {}
        XCTAssertEqual(ReviewAndDecisionsFormatting.settingsErrorMessage(Plain(), fallback: fallback), fallback)
    }

    @MainActor
    func testDecisionHistoryLoadsOpenThenAllDecisionsWithTheRNRequest() async {
        let service = PreviewDecisionHistoryService()
        let model = DecisionHistoryViewModel(service: service)
        XCTAssertEqual(model.screenState, .loadingTargets)
        await model.load()
        XCTAssertEqual(model.screenState, .environments([DecisionHistoryEnvironment(id: "env-studio", label: "mac-studio")]))
        XCTAssertEqual(model.section(for: "env-studio").page?.items.map(\.id), ["dec-store"])
        XCTAssertFalse(model.section(for: "env-studio").isPending)
        var request = await service.lastRequest()
        XCTAssertEqual(request?.environmentID, "env-studio")
        XCTAssertEqual(request?.includeClosed, false)
        XCTAssertEqual(request?.limit, 100)

        await model.toggleIncludeClosed()
        XCTAssertTrue(model.includeClosed)
        XCTAssertEqual(model.section(for: "env-studio").page?.items.map(\.id), ["dec-store", "dec-merge", "dec-retry"], "Server order")
        request = await service.lastRequest()
        XCTAssertEqual(request?.includeClosed, true)

        await model.toggleIncludeClosed()
        XCTAssertFalse(model.includeClosed)
        XCTAssertEqual(model.section(for: "env-studio").page?.items.map(\.id), ["dec-store"])
    }

    @MainActor
    func testDecisionHistoryErrorRefreshRecoveryAndKeptPage() async {
        let service = PreviewDecisionHistoryService()
        await service.setFailing(["env-studio"])
        let model = DecisionHistoryViewModel(service: service)
        await model.load()
        var section = model.section(for: "env-studio")
        XCTAssertNil(section.page)
        XCTAssertEqual(section.errorMessage, "Machine env-studio is offline.")
        XCTAssertFalse(section.isPending)

        await service.setFailing([])
        await model.refresh(environmentID: "env-studio")
        section = model.section(for: "env-studio")
        XCTAssertNil(section.errorMessage)
        XCTAssertEqual(section.page?.items.count, 1)

        await service.setFailing(["env-studio"])
        await model.refresh(environmentID: "env-studio")
        section = model.section(for: "env-studio")
        XCTAssertEqual(section.errorMessage, "Machine env-studio is offline.")
        XCTAssertEqual(section.page?.items.count, 1, "A failed refresh keeps the last page")
    }

    @MainActor
    func testDecisionHistoryUnpairedDisconnectedAndEmptyStates() async {
        let unpaired = PreviewDecisionHistoryService(targets: DecisionHistoryTargets(hasPairedMachines: false, environments: []))
        let unpairedModel = DecisionHistoryViewModel(service: unpaired)
        await unpairedModel.load()
        XCTAssertEqual(unpairedModel.screenState, .unpaired)
        let unpairedRequests = await unpaired.requestCount()
        XCTAssertEqual(unpairedRequests, 0)

        let disconnected = PreviewDecisionHistoryService(targets: DecisionHistoryTargets(hasPairedMachines: true, environments: []))
        let disconnectedModel = DecisionHistoryViewModel(service: disconnected)
        await disconnectedModel.load()
        XCTAssertEqual(disconnectedModel.screenState, .disconnected)

        let empty = PreviewDecisionHistoryService(
            targets: DecisionHistoryTargets(
                hasPairedMachines: true,
                environments: [DecisionHistoryEnvironment(id: "a", label: "mac-studio"), DecisionHistoryEnvironment(id: "b", label: "cc-linux-01")]
            ),
            pagesByEnvironment: [
                "b": DecisionHistoryPage(
                    items: [],
                    truncated: true,
                    unavailableHosts: [DecisionHistoryUnavailableHost(host: "pen-cc-03", message: "Update GOAT 2")]
                ),
            ]
        )
        let emptyModel = DecisionHistoryViewModel(service: empty)
        await emptyModel.load()
        XCTAssertEqual(emptyModel.section(for: "a").page?.items, [])
        XCTAssertEqual(emptyModel.section(for: "b").page?.truncated, true)
        XCTAssertEqual(emptyModel.section(for: "b").page?.unavailableHosts.first?.host, "pen-cc-03")
        let requests = await empty.requestCount()
        XCTAssertEqual(requests, 2, "One query per selected machine")
    }

    @MainActor
    func testDecisionHistoryIgnoresAStaleResponse() async {
        let gated = Wave12EGatedDecisionService()
        let model = DecisionHistoryViewModel(service: gated)
        let firstLoad = Task { await model.load() }
        let firstStarted = await gated.waitUntilFirstLoadStarted()
        XCTAssertTrue(firstStarted, "The first load never reached the service")
        XCTAssertTrue(model.section(for: "env-studio").isPending)
        await model.toggleIncludeClosed()
        XCTAssertEqual(model.section(for: "env-studio").page?.items.count, 3)
        await gated.releaseFirstLoad()
        await firstLoad.value
        XCTAssertEqual(model.section(for: "env-studio").page?.items.count, 3, "The open-only answer arrived late and is dropped")
        XCTAssertFalse(model.section(for: "env-studio").isPending)
    }
}
