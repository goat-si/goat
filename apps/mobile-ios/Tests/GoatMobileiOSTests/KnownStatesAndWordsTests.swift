import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// What a screen says while a computer is away, and that it says it in the language of the app.
@MainActor
final class KnownStatesAndWordsTests: XCTestCase {
    private static let sources = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Sources")

    private func inLanguage<T>(_ language: String, _ body: () -> T) -> T {
        let before = GoatL10n.activeLocale
        GoatL10n.setActiveLocale(Locale(identifier: language))
        defer { GoatL10n.setActiveLocale(before) }
        return body()
    }

    private func machine(_ status: MachineConnectionStatus) -> MachineSummary {
        MachineSummary(id: "m", name: "Studio", transportLabel: "", status: status, activeThreadCount: 0)
    }

    // MARK: Saved threads

    func testASavedThreadKeepsWhatItWaitsFor() {
        func status(_ card: [String: Any]) -> ThreadListStatus? {
            var record = NativeShellCardRecord(
                environmentID: "env", threadID: "t", title: "", projectName: "", previewText: "", status: "needs_you",
                running: false, needsYou: true, archived: false, pinned: false, ownedAgent: false, unreadCount: 0, updatedAtMs: 1
            )
            record.readFold(from: card.merging(["id": "t", "status": "needs_you"]) { $1 })
            return LiveGoatCoreClient(bridge: FakeNativeClientBridge(), identity: .preview, enableNetworkMonitor: false)
                .savedThreads([record]).first?.status
        }
        XCTAssertEqual(status(["needsYou": ["kind": "question"]]), .input, "It waited for an answer, and it still does")
        XCTAssertEqual(status(["needsYou": ["kind": "approval"]]), .approval)
        XCTAssertEqual(status(["needsYou": ["kind": "secret"]]), .request)
        XCTAssertEqual(status(["needsYou": ["kind": "usage_limit"]]), .limited)
        XCTAssertEqual(status([:]), .approval, "A card that does not say more")
    }

    // MARK: Not known is not none

    func testNotesAreOnlyNoneAfterTheHubAnswered() async {
        let hub = NotesHubOption(id: "hub", label: "Hub", isConnected: false, canEdit: true)
        let model = NotesRouteViewModel(hubs: [hub])
        await model.loadSelectedHubNotes(client: PreviewGoatCoreClient())
        XCTAssertEqual(model.listState, .unknown)
        model.hubs = [NotesHubOption(id: "hub", label: "Hub", isConnected: true, canEdit: true)]
        XCTAssertEqual(model.listState, .loading)
        model.hostError = "No answer"
        XCTAssertEqual(model.listState, .unknown)
    }

    func testThreadsAreOnlyNoneWhileAComputerIsConnected() {
        func title(_ status: MachineConnectionStatus) -> String {
            let snapshot = WorkspaceSnapshot(
                accountInitials: "G", activeMachine: nil, machines: [machine(status)], bots: [], threads: [], inboxItems: [], librarySections: []
            )
            return ThreadsEmptyState.derive(loadState: .loaded(snapshot), locale: Locale(identifier: "en")).title
        }
        XCTAssertEqual(title(.offline), "Your machines are offline")
        XCTAssertEqual(title(.online), "No threads yet")
        func picked(away: Bool) -> String? {
            ThreadsListEmptyState.derive(
                query: "", searchPending: false, searchFailed: false, projectTitle: nil, machineLabel: "Studio", isMachineAway: away,
                locale: Locale(identifier: "en")
            )?.title
        }
        XCTAssertEqual(picked(away: true), "Studio is offline")
        XCTAssertEqual(picked(away: false), "No threads in Studio")
    }

    // MARK: Layout and gestures

    func testPinnedBotsStandBesideEachOtherAsFarAsTheWidthHolds() {
        XCTAssertEqual(BotsRosterColumn.pinnedPerRow(width: 350), 3)
        XCTAssertEqual(BotsRosterColumn.pinnedPerRow(width: 288), 3)
        XCTAssertEqual(BotsRosterColumn.pinnedPerRow(width: 260), 2)
        XCTAssertEqual(BotsRosterColumn.pinnedPerRow(width: 90), 1)
        XCTAssertEqual(BotsRosterColumn.pinnedPerRow(width: 0), 3, "Not measured yet")
    }

    func testAChartLeavesAnUpOrDownMoveToTheScrollView() throws {
        XCTAssertTrue(ChartInspectDirection.isSideways(CGPoint(x: 80, y: 20)))
        XCTAssertFalse(ChartInspectDirection.isSideways(CGPoint(x: 20, y: -80)))
        let folder = Self.sources.appendingPathComponent("Features/RichContent/Renderers")
        for name in try FileManager.default.contentsOfDirectory(atPath: folder.path) where name.hasPrefix("NativeChart") {
            let text = try String(contentsOf: folder.appendingPathComponent(name), encoding: .utf8)
            XCTAssertFalse(text.contains("DragGesture"), "\(name): a drag with no direction takes the scroll, use inspectsChart")
        }
    }

    // MARK: Words

    func testAnApprovalReadsTheLanguageOfTheApp() {
        let card = ThreadInlineApprovalCard(decisionID: "d", title: "Run a command", summary: "ls", requiresBiometricApproval: false)
        let korean = inLanguage("ko") { ThreadApprovalPresentation.resolve(card) }
        XCTAssertEqual([korean.badge, korean.title], ["승인 필요", "명령 실행"])
        XCTAssertEqual(korean.fallbackOptions.map(\.label), ["이번만 허용", "이 세션 동안 허용", "거절"])
        let english = inLanguage("en") { ThreadApprovalPresentation.resolve(card) }
        XCTAssertEqual([english.badge, english.title], ["Approval needed", "Run a command"])
        let own = ThreadInlineApprovalCard(decisionID: "d", title: "deploy.sh", summary: "", requiresBiometricApproval: false)
        XCTAssertEqual(inLanguage("ko") { ThreadApprovalPresentation.resolve(own) }.title, "deploy.sh", "A name stays as it is")
    }

    func testTheNewChatQuestionIsAWholeSentence() {
        func hero(_ language: String) -> [String?] {
            let hero = NewTaskDraftPresentation.hero(isScratch: false, projectTitle: "goat", locale: Locale(identifier: language))
            return [hero.headline, hero.projectPrefix, hero.projectButtonLabel, hero.projectSuffix, hero.fullSummary]
        }
        XCTAssertEqual(hero("en"), ["What should we build", "in", "goat", "?", "What should we build in goat?"])
        XCTAssertEqual(hero("ko"), ["무엇을 만들까요?", nil, "goat", nil, "goat에서 무엇을 만들까요?"])
    }

    func testRemovingAProjectAsksInTheLanguageOfTheApp() {
        let member = ManagedProjectMember(projectId: "p", environmentId: "env", title: "goat", workspaceRoot: "~/goat", isOnline: true)
        func question(_ language: String, _ count: ProjectUnloadedThreadCount) -> String? {
            inLanguage(language) {
                planProjectRemoval(
                    members: [member], groupMemberCount: 1, hasOtherMembers: false, displayName: "goat", threads: [], unloadedThreadCount: count
                ).confirmationMessage.split(separator: "\n").first.map(String.init)
            }
        }
        XCTAssertEqual(question("en", .known(1)), "Remove project \"goat\" and delete its 1 thread?")
        XCTAssertEqual(question("en", .known(3)), "Remove project \"goat\" and delete its 3 threads?")
        XCTAssertEqual(question("ko", .known(3)), "“goat” 프로젝트를 제거하고 스레드 3개를 삭제할까요?")
    }

    /// SwiftUI looks a plain literal up in the app's own bundle, where these words are not, and shows it in English.
    func testTheScreensThatWereEnglishLookTheirWordsUp() throws {
        let screens = [
            "Threads/Detail/ThreadPendingRequestsView.swift", "Threads/Detail/ThreadPendingQuestionCard.swift", "Threads/Detail/ThreadQueueSheetView.swift",
            "Settings/Bot/SettingsBotSettingsPages.swift", "Settings/Bot/SettingsBotMembersSection.swift", "Settings/Bot/SettingsBotMemorySection.swift",
            "Settings/Bot/SettingsBotModelsSection.swift", "Settings/Bot/SettingsBotProactiveSection.swift", "Settings/Bot/SettingsBotProfileSection.swift",
            "Settings/Bot/SettingsBotAvatarGeneration.swift", "Settings/Bot/SettingsBotAlertsSection.swift", "Settings/Machines/SettingsMachineDetailPage.swift",
            "Settings/Pages/SettingsLiveVoiceByokSection.swift", "Settings/ProjectOverview/SettingsProjectOverviewPage.swift",
            "Settings/Archive/SettingsArchivedThreadsPage.swift",
        ]
        let literal = try NSRegularExpression(
            pattern: #"\b(?:Text|Button|Toggle|Section|Label|Picker|Menu|TextField|SecureField|DisclosureGroup|navigationTitle|accessibilityLabel)\("[A-Z][^"]*[a-z ][^"]*""#
        )
        let names: Set<String> = ["Text(\"GOAT Bot\"", "navigationTitle(\"GOAT Bot\"", "Label(\"GOAT Bot\""]
        for screen in screens {
            let text = try String(contentsOf: Self.sources.appendingPathComponent("Features/\(screen)"), encoding: .utf8)
            let found = literal.matches(in: text, range: NSRange(text.startIndex..., in: text)).compactMap { Range($0.range, in: text).map { String(text[$0]) } }
            XCTAssertEqual(found.filter { !names.contains($0) }, [], screen)
        }
    }
}
