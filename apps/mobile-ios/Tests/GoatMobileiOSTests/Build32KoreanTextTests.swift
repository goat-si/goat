import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 32, lane 1: the English the Build 30 check found, in every language of the app. That each text of the code is in the
/// catalog, and each entry has nine languages, is checked in Build29KoreanTextTests.
final class Build32KoreanTextTests: XCTestCase {
    private static let translated = GoatSupportedLocale.allCases.filter { $0 != .en }
    private let t0 = Date(timeIntervalSince1970: 1_800_000_000)

    /// Texts without a locale of their own follow the language of the app.
    private func inLanguage<T>(_ language: String, _ body: () throws -> T) rethrows -> T {
        let before = GoatL10n.activeLocale
        GoatL10n.setActiveLocale(Locale(identifier: language))
        defer { GoatL10n.setActiveLocale(before) }
        return try body()
    }

    /// The text differs from the English in every other language.
    private func assertTranslated(_ name: String, file: StaticString = #filePath, line: UInt = #line, _ text: () -> String) {
        let english = inLanguage("en", text)
        for language in Self.translated {
            XCTAssertNotEqual(inLanguage(language.rawValue, text), english, "\(name) in \(language.rawValue)", file: file, line: line)
        }
    }

    // MARK: - Work log

    private func activity(
        _ id: String, _ action: ThreadFeedToolAction, kind: ThreadFeedItemKind = .dynamicTool, label: String = "",
        lifecycle: ThreadFeedLifecycle = .completed, command: String? = nil, files: [String] = [], at seconds: Double = 1
    ) -> ThreadFeedActivity {
        ThreadFeedActivity(
            id: id, createdAt: t0.addingTimeInterval(seconds), runID: "r1", kind: kind, lifecycle: lifecycle, action: action,
            label: label, callText: command, changedFiles: files
        )
    }

    private func summary(_ activities: ThreadFeedActivity...) -> String { ThreadWorkGroupSummarizer.summary(for: activities).summary }

    func testWorkLogSummariesReadKorean() {
        inLanguage("ko") {
            XCTAssertEqual(summary(activity("1", .edit, files: ["a"])), "파일 1개 변경")
            XCTAssertEqual(summary(activity("1", .edit, files: ["a", "b"])), "파일 2개 변경")
            XCTAssertEqual(summary(activity("1", .search)), "웹 검색 1회")
            XCTAssertEqual(summary(activity("1", .command), activity("2", .command)), "명령 2개 실행")
            XCTAssertEqual(summary(activity("1", .other), activity("2", .other), activity("3", .other)), "도구 3개 사용")
            XCTAssertEqual(summary(activity("1", .command), activity("2", .command), activity("3", .edit, files: ["a"])), "명령 2개 실행, 파일 1개 변경")
            XCTAssertEqual(summary(activity("1", .read, files: ["a"]), activity("2", .codeSearch), activity("3", .list)), "탐색: 파일 1개, 검색 1회, 목록 1개")
            XCTAssertEqual(summary(activity("1", .other, kind: .reasoning), activity("2", .other, kind: .reasoning)), "생각함 (×2)")
        }
        inLanguage("ja") {
            XCTAssertEqual(summary(activity("1", .command), activity("2", .edit, files: ["a"])), "1件のコマンドを実行、1件のファイルを変更")
        }
        inLanguage("ru") {
            XCTAssertEqual(summary(activity("1", .command), activity("2", .edit, files: ["a"])), "Выполнено команд: 1, изменено файлов: 1")
        }
        inLanguage("de") {
            XCTAssertEqual(summary(activity("1", .command), activity("2", .browser)), "1 Befehl ausgeführt, Browser 1-mal verwendet")
        }
        XCTAssertEqual(
            summary(activity("1", .command), activity("2", .edit), activity("3", .search), activity("4", .other), activity("5", .update)),
            "Ran 1 command, changed 1 file, searched the web 1 time, and performed 2 other actions"
        )
    }

    func testEveryWorkLogSummaryIsTranslated() {
        let actions: [ThreadFeedToolAction] = [
            .read, .list, .edit, .command, .threadCreate, .device, .browser, .search, .codeSearch, .other, .update,
        ]
        for action in actions {
            assertTranslated("one \(action)") { ThreadWorkGroupSummarizer.actionLabel(action, count: 1) }
            assertTranslated("three \(action)") { ThreadWorkGroupSummarizer.actionLabel(action, count: 3) }
        }
    }

    func testRowLabelsReadKoreanAndNamesStayAsTheyAre() {
        inLanguage("ko") {
            XCTAssertEqual(activity("1", .command, kind: .commandExecution, command: "ls -la").displayLabel, "ls -la 실행")
            XCTAssertEqual(activity("1", .command, kind: .commandExecution, lifecycle: .failed, command: "make").displayLabel, "실패: make")
            XCTAssertEqual(activity("1", .edit, kind: .fileChange, files: ["Sources/App.swift"]).displayLabel, "App.swift 변경")
            XCTAssertEqual(activity("1", .edit, kind: .fileChange, files: ["a", "b"]).displayLabel, "파일 2개 변경")
            XCTAssertEqual(activity("1", .search, kind: .webSearch).displayLabel, "웹 검색")
            XCTAssertEqual(activity("1", .search, kind: .webSearch, label: "Searched the web").displayLabel, "웹 검색", "The computer's own title")
            XCTAssertEqual(activity("1", .read, files: ["a", "b", "c"]).displayLabel, "a 외 2개 읽음")
            XCTAssertEqual(activity("1", .other, label: "Deploy the site").displayLabel, "Deploy the site")
            XCTAssertEqual(activity("1", .other, kind: .subagent, label: "Activity").displayLabel, "Activity", "An agent's own title")
        }
        XCTAssertEqual(activity("1", .read, files: ["a", "b", "c"]).displayLabel, "Read a +2 more")
    }

    private func finishedTurn(status: ThreadFeedRunStatus = .completed, seconds: Double = 75) -> ThreadFeedSourceResolver.Resolved {
        func message(_ id: String, _ role: ThreadMessageRole, at offset: Double) -> ThreadFeedSourceEntry {
            .message(ThreadFeedMessage(
                item: ThreadMessageItem(id: id, role: role, authorLabel: "", body: id, timestampLabel: "", isStreaming: false),
                runID: "r1", createdAt: t0.addingTimeInterval(offset)
            ))
        }
        return ThreadFeedSourceResolver.Resolved(
            source: ThreadFeedSource(
                entries: [
                    message("u1", .user, at: 0),
                    .activity(activity("a", .command, kind: .commandExecution, command: "ls")),
                    .activity(activity("b", .command, kind: .commandExecution, command: "ls", at: 2)),
                    message("f", .assistant, at: seconds),
                ],
                latestRun: ThreadFeedRun(runID: "r1", status: status, startedAt: t0, completedAt: t0.addingTimeInterval(seconds))
            ),
            timingKnown: true
        )
    }

    private func foldLabels(_ rows: [ThreadFeedRow]) -> [String] {
        rows.compactMap { if case .runFold(let fold) = $0 { fold.label } else { nil } }
    }

    /// The rows are kept between draws. The language of the app is part of what they were made for.
    @MainActor
    func testTheSameFeedFollowsTheLanguageOfTheApp() {
        let state = ThreadFeedState(), turn = finishedTurn()
        XCTAssertEqual(foldLabels(state.rows(for: turn)), ["Worked for 1m 15s"])
        inLanguage("ko") { XCTAssertEqual(foldLabels(state.rows(for: turn)), ["1분 15초 동안 작업함"]) }
        XCTAssertEqual(foldLabels(state.rows(for: turn)), ["Worked for 1m 15s"])
        inLanguage("ko") { XCTAssertEqual(foldLabels(ThreadFeedState().rows(for: finishedTurn(status: .interrupted))), ["1분 15초 후 중지함"]) }
    }

    /// The rows keep the English, because the feed tells its states apart by it.
    func testTheLiveRowReadsEveryLanguageAndTheRowsStayEnglish() {
        inLanguage("ko") {
            let running = ThreadFeedSource(
                entries: [.message(ThreadFeedMessage(
                    item: ThreadMessageItem(id: "u1", role: .user, authorLabel: "", body: "Hi", timestampLabel: "", isStreaming: false),
                    runID: "r1", createdAt: t0
                ))],
                latestRun: ThreadFeedRun(runID: "r1", status: .running, startedAt: t0), activeWorkStartedAt: t0
            )
            let live = ThreadFeedPresenter.rows(for: running, disclosure: ThreadFeedDisclosure(), timingKnown: true).compactMap {
                if case .thinking(_, let label) = $0 { label } else { nil }
            }
            XCTAssertEqual(live, ["Thinking"])
            XCTAssertEqual(live.map { ThreadWorkLogL10n.liveRow($0) }, ["생각 중"])
            XCTAssertEqual(ThreadWorkLogL10n.liveRow("Waiting on a subagent"), "서브에이전트를 기다리는 중")
            XCTAssertEqual(ThreadWorkLogL10n.liveRow("Waiting on 2 subagents"), "서브에이전트 2개를 기다리는 중")
            XCTAssertEqual(ThreadWorkLogL10n.liveRow("Waiting on the build"), "Waiting on the build", "The agent's own line in Zen")
        }
        for label in ["Thinking", "Waiting on a subagent", "Waiting on 3 subagents"] {
            XCTAssertEqual(ThreadWorkLogL10n.liveRow(label), label)
            assertTranslated(label) { ThreadWorkLogL10n.liveRow(label) }
        }
    }

    func testTheReasonForAMissingOutputIsTranslatedWhereItIsDrawn() {
        inLanguage("ko") {
            XCTAssertEqual(ThreadWorkLogL10n.detailState("Output is no longer available."), "출력을 더 이상 볼 수 없습니다.")
            XCTAssertEqual(ThreadWorkLogL10n.detailState("Couldn't load diff: HTTP 500"), "diff를 불러오지 못했습니다: HTTP 500")
            XCTAssertEqual(ThreadWorkLogL10n.detailState("Something else."), "Something else.")
        }
        for message in ["Cancelled.", "Couldn't load output.", "Couldn't load diff.", "The diff appears when this turn finishes.",
                        "No net change to this file by the end of the turn.", "Couldn't load output: x"] {
            XCTAssertEqual(ThreadWorkLogL10n.detailState(message), message)
            assertTranslated(message) { ThreadWorkLogL10n.detailState(message) }
        }
    }

    // MARK: - Model picker

    /// The rows were made once and kept the language of their first use.
    func testPermissionModesFollowTheLanguageOfTheApp() {
        XCTAssertEqual(ComposerRuntimeOptions.all.map(\.label), ["Supervised", "Auto-accept edits", "Auto", "Full access"])
        inLanguage("ko") {
            XCTAssertEqual(ComposerRuntimeOptions.all.map(\.label), ["감독", "편집 자동 승인", "자동", "전체 접근"])
            XCTAssertEqual(ComposerRuntimeOptions.choices(for: nil).last?.description, "묻지 않고 명령 실행과 편집을 허용합니다.")
            XCTAssertEqual(ServerRuntimeMode.allCases.map(\.label), ["전체 접근", "위험한 작업 시 묻기"])
        }
        for mode in ComposerRuntimeMode.allCases {
            assertTranslated(mode.rawValue) { mode.label }
            assertTranslated(mode.rawValue) { mode.detail }
        }
        XCTAssertEqual(ComposerRuntimeMode.fullAccess.rawValue, "full-access")
    }

    private func pickerState(effort: ReasoningEffortLevel) -> ComposerPickerState {
        ComposerPickerState(
            models: [ComposerModelOption(id: "m", displayName: "Opus", providerLabel: "Claude")],
            config: ComposerConfiguration(modelID: "m", modelLabel: "Opus", effort: effort)
        )
    }

    @MainActor
    func testEffortNamesReadKorean() {
        inLanguage("ko") {
            XCTAssertEqual(ReasoningEffortLevel.allCases.map { pickerState(effort: $0).effortTitle }, ["낮음", "보통", "높음", "최대"])
            let phrase = ComposerRailPhrase(config: ComposerConfiguration(modelID: "m", modelLabel: "Opus", effort: .high), supportsEffort: true)
            XCTAssertEqual(phrase.accessibilityLabel, "모델 Opus, 추론 강도 높음")
            XCTAssertEqual(ComposerEffortSlider.shortStepLabel("Extra High", stepCount: 5), "매우 높음")
            XCTAssertEqual(ComposerEffortSliderAccessibility.resolve(steps: [.low, .max], index: 1, isInteractive: true).value, "최대")
        }
        XCTAssertEqual(ReasoningEffortLevel.allCases.map(\.rawValue), ["Low", "Medium", "High", "Max"], "What the computer reads stays English")
    }

    func testNamesTheAppDoesNotKnowStayAsTheComputerSentThem() {
        inLanguage("ko") {
            XCTAssertEqual(ComposerPickerL10n.hostLabel("Ultracode"), "Ultracode")
            XCTAssertEqual(ComposerPickerL10n.hostLabel("extra high"), "매우 높음")
            XCTAssertEqual(ComposerPickerL10n.hostLabel("Read-only"), "읽기 전용")
            XCTAssertEqual(ComposerSpeedTier.from(label: "Fast"), .fast, "The picker still compares the English name")
        }
        XCTAssertEqual(ComposerPickerL10n.hostLabel("extra high"), "extra high", "English is drawn as it came")
        for name in ["Low", "Medium", "High", "Extra High", "Max"] { assertTranslated(name) { ComposerPickerL10n.hostLabel(name) } }
    }

    // MARK: - Settings

    func testTheSetupChecklistReadsKorean() throws {
        func item(_ step: SettingsChecklistStep) -> SettingsChecklistItem {
            SettingsChecklistItem(step: step, status: .pending, request: SettingsRouteRequest(.settings))
        }
        inLanguage("ko") {
            XCTAssertEqual(item(.pairMachine).description, "컴퓨터의 GOAT에서 QR 코드를 스캔하거나 링크를 붙여넣으세요.")
            XCTAssertEqual(item(.verifyConnection).description, "연결한 컴퓨터가 온라인이고 접속 가능한지 확인하세요.")
            XCTAssertEqual(item(.notifications).description, "에이전트가 작업을 마치거나 입력이 필요할 때 알림을 받습니다.")
            XCTAssertEqual(item(.computerUse).localizedTitle(), "컴퓨터 사용 설정")
        }
        for step in [SettingsChecklistStep.pairMachine, .verifyConnection, .notifications, .account, .providers, .computerUse] {
            assertTranslated("\(step)") { item(step).description }
        }
        assertTranslated("resume") { SettingsChecklistRecoveryAction.resume.message ?? "" }
        assertTranslated("escape") { SettingsChecklistRecoveryAction.escapeHatch.message ?? "" }
    }

    @MainActor
    private final class OneMachine: SettingsMachinesClienting {
        func loadMachines() async throws -> [SettingsMachineRecord] {
            [SettingsMachineRecord(id: "hub", label: "Studio", status: .online), SettingsMachineRecord(id: "mini", label: "Mini", status: .online)]
        }
        func removeMachine(id: String) async throws {}
        func reconnectMachine(id: String) async throws -> SettingsMachineRecord { try await loadMachines()[0] }
    }

    @MainActor
    func testTheComputerPageReadsKorean() async {
        let model = SettingsMachineDetailViewModel(environmentID: "mini", client: OneMachine(), onSetAsHub: { _ in })
        await model.load()
        inLanguage("ko") {
            XCTAssertEqual(model.reconnectTitle, "환경 다시 연결")
            XCTAssertEqual(model.addRouteTitle, "경로 추가")
            model.requestSetAsHub()
            XCTAssertEqual(model.setAsHubPrompt?.title, "Mini을(를) 허브로 설정할까요?")
            model.cancelSetAsHub()
            model.addDirectAddress()
            XCTAssertEqual(model.directAddressError, "IP 주소 또는 호스트 이름을 입력하세요.")
            XCTAssertEqual(SettingsDirectMode.allCases.map(\.label), ["끔(릴레이만)", "Tailnet 직접 연결", "LAN + Tailnet"])
        }
    }

    @MainActor
    func testAnAddressSavedInOneLanguageReadsInAnother() async throws {
        let suite = "build32.addresses.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = SettingsMachineDeviceOverridesStore(defaults: defaults, notificationCenter: NotificationCenter())
        let model = SettingsMachineDetailViewModel(environmentID: "mini", client: OneMachine(), overridesStore: store)
        await model.load()
        model.directAddressInput = "100.64.0.2"
        inLanguage("ko") { model.addDirectAddress() }
        let saved = try XCTUnwrap(store.directAddresses(for: "mini").first)
        XCTAssertEqual(saved.subtitle, "Tailnet · Added on this phone")
        XCTAssertEqual(saved.displaySubtitle(locale: Locale(identifier: "ko")), "Tailnet · 이 휴대폰에서 추가됨")
        XCTAssertEqual(saved.displaySubtitle(locale: Locale(identifier: "en")), "Tailnet · Added on this phone")
    }

    func testComputerUseReadsKorean() {
        func info(_ permissions: [String: Any], _ language: String = "ko") -> SettingsComputerUseReadinessInfo {
            SettingsComputerUseReadinessInfo(permissions: permissions, locale: Locale(identifier: language))
        }
        XCTAssertEqual(info(["state": "ready", "screenRecording": "granted"]).summary, "이 컴퓨터에서 컴퓨터 사용이 준비되었습니다.")
        XCTAssertEqual(info(["enabled": false]).summary, "이 컴퓨터에서 컴퓨터 사용이 꺼져 있습니다.")
        XCTAssertEqual(info(["screenRecordingGranted": false, "accessibility": "restricted"]).steps, ["화면 기록: 거부됨", "손쉬운 사용: restricted"])
        XCTAssertEqual(info(["screenRecordingGranted": false], "en").steps, ["Screen Recording: denied"])
        XCTAssertEqual(info(["driverState": "missing", "nextStep": "Open GOAT"], "en").steps, ["Open GOAT", "Computer Use driver is unavailable on this computer."])
        for state in ["driver_unavailable", "helper_unreachable", "identity_unverified", "permission_missing", "other"] {
            XCTAssertNotEqual(info(["state": state]).summary, info(["state": state], "en").summary, state)
        }
    }

    // MARK: - Composer menus

    private func commands() -> [String: String] {
        let rows = composerSlashCommandCandidates(
            query: "", atMessageStart: true, hasThread: true, offersSideChat: true, offersFork: true, offersClear: true, offersBoard: true,
            allowInteractionMode: true, providerShowsInteractionModeToggle: true, planModeEnabled: true
        )
        return Dictionary(uniqueKeysWithValues: rows.map { ($0.title, $0.subtitle ?? "") })
    }

    func testSlashCommandsReadKorean() {
        inLanguage("ko") {
            XCTAssertEqual(commands()["/model"], "모델 전환")
            XCTAssertEqual(commands()["/status"], "세션 상태 보기")
            XCTAssertEqual(commands()["/clear"], "컨텍스트를 비우고 새 세션 시작")
            var context = ComposerSlashContext()
            context.canOpenStatus = true
            XCTAssertEqual(ComposerSlashCommandCatalog.commands(context).prefix(2).map(\.description), ["모델 전환", "세션 상태 보기"])
        }
        XCTAssertEqual(commands().count, 9)
        for name in commands().keys { assertTranslated(name) { commands()[name] ?? "" } }
    }

    func testMentionsReadKoreanAndInsertTheSameLinks() {
        XCTAssertEqual(composerBareMentionCategories.map(\.title), ["Skills", "Apps", "Files", "Threads"])
        let links = ComposerMentionSource.capabilityCandidates().map(\.action)
        inLanguage("ko") {
            XCTAssertEqual(composerBareMentionCategories.map(\.title), ["스킬", "앱", "파일", "스레드"])
            XCTAssertEqual(composerBareMentionCategories.first?.subtitle, "사용할 수 있는 스킬 보기")
            for rows in [ComposerMentionSource.capabilityCandidates(), NewTaskComposerTriggerLogic.capabilityCandidates()] {
                XCTAssertEqual(rows.map(\.title), ["컴퓨터", "브라우저", "휴대폰"])
                XCTAssertEqual(rows[1].subtitle, "이번 턴에서 내장 브라우저 사용")
                XCTAssertTrue(rows[0].aliases.contains("computer"), "The English word still finds it")
            }
            XCTAssertEqual(ComposerMentionSource.capabilityCandidates().map(\.action), links)
            XCTAssertEqual(composerTriggerEmptyMessage(kind: .slashCommand, isLoading: false, query: "zz"), "“/zz”와 일치하는 명령이나 스킬이 없습니다.")
        }
        for kind in [ComposerTriggerKind.pullRequest, .path, .skill, .slashCommand] {
            assertTranslated("\(kind)") { composerTriggerEmptyMessage(kind: kind, isLoading: false, query: "") }
            assertTranslated("\(kind) query") { composerTriggerEmptyMessage(kind: kind, isLoading: false, query: "x") }
            assertTranslated("\(kind) loading") { composerTriggerEmptyMessage(kind: kind, isLoading: true, query: "") }
        }
    }

    // MARK: - Git, pull requests and the bot name

    func testADetachedHeadReadsEveryLanguage() {
        assertTranslated("overview") { GitL10n.detachedHead() }
        assertTranslated("commit") { GitL10n.detachedHeadParenthesized() }
        assertTranslated("push") { GitL10n.detachedHeadBeforePush() }
        assertTranslated("PR") { GitL10n.detachedHeadBeforePR("a PR") }
        assertTranslated("MR") { GitL10n.detachedHeadBeforePR("an MR") }
        let detached = ThreadChromeSnapshot(threadID: "t", gitStatus: ThreadGitStatusSummary(refName: nil))
        XCTAssertEqual(ThreadGitMenuLogic.branchLabel(detached), "Detached HEAD")
        inLanguage("ko") {
            XCTAssertEqual(ThreadGitMenuLogic.branchLabel(detached), "분리된 HEAD")
            XCTAssertEqual(GitL10n.detachedHeadBeforePR("an MR"), "분리된 HEAD: MR을 만들려면 먼저 브랜치를 체크아웃하세요.")
        }
    }

    func testPullRequestErrorsReadKoreanAndUnknownTextStays() {
        func shown(_ error: any Error) -> String { ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: "fallback") }
        let missing = GoatCoreError.rpcFailure(message: "Pull request or repository not found.")
        XCTAssertEqual(shown(missing), "Pull request or repository not found.")
        inLanguage("ko") {
            XCTAssertEqual(shown(missing), "풀 리퀘스트 또는 저장소를 찾을 수 없습니다.")
            XCTAssertEqual(shown(GoatCoreError.rpcFailure(message: "forge rate limit reached")), "코드 호스팅 요청 한도에 도달했습니다.")
            XCTAssertEqual(shown(GoatCoreError.rpcFailure(message: "HTTP 422: base must be a branch")), "HTTP 422: base must be a branch")
            XCTAssertEqual(shown(GoatCoreError.rpcFailure(message: " ")), "fallback")
            XCTAssertEqual(PRReviewRules.loadErrorTitle(changeRequestSingular: "merge request"), "이 머지 리퀘스트를 불러오지 못했습니다")
        }
        for error in [missing, .remoteOutdated, .transportBackpressure, .environmentOffline(environmentID: "gone"), .authExpired(environmentID: "gone")] {
            assertTranslated("\(error)") { shown(error) }
        }
        // Whether a computer is offline is read from the English, in any language.
        inLanguage("ko") {
            XCTAssertTrue(PullRequestEnvironmentFallback.isOfflineError(GoatCoreError.rpcFailure(message: "socket closed")))
            XCTAssertFalse(PullRequestEnvironmentFallback.isOfflineError(missing))
        }
    }

    func testEveryKnownPullRequestSentenceIsTranslated() {
        for sentence in PullRequestErrorText.knownSentences {
            assertTranslated(sentence) { PullRequestErrorText.message(GoatCoreError.rpcFailure(message: sentence)) }
        }
        inLanguage("ko") {
            let late = GoatCoreError.rpcFailure(message: "The environment Mac Studio did not respond to the PR request.")
            XCTAssertEqual(PullRequestErrorText.message(late), "Mac Studio이(가) PR 요청에 응답하지 않았습니다.")
        }
    }

    func testANewBotIsNamedInTheLanguageOfTheApp() {
        XCTAssertEqual(NewBotNaming.generatedName(taken: ["New bot"]), "New bot 2")
        inLanguage("ko") {
            XCTAssertEqual(NewBotNaming.generatedName(taken: ["New bot"]), "새 봇")
            XCTAssertEqual(NewBotNaming.generatedName(taken: ["새 봇", "새 봇 2"]), "새 봇 3")
        }
        assertTranslated("name") { NewBotNaming.generatedName(taken: []) }
    }
}
