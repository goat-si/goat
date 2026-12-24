import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 L5, composer and thread search slice.
@MainActor
final class Build23ThreadDetailSteerSyncComposerTests: XCTestCase {

    // MARK: - 1. `#` suggests the project's pull requests

    func testHashSuggestsTheProjectsPullRequestsAndInsertsALink() async throws {
        let project = NewTaskProjectOption(id: "p1", environmentId: "env", title: "goat", workspaceRoot: "/repo")
        let search = ComposerPullRequestSearch(
            resolveProject: { project },
            load: { _, _, _ in [Self.pullRequest(number: 12, title: "Fix steer"), Self.pullRequest(number: 40, title: "Docs")] },
            debounce: .zero
        )
        await search.load(query: "12", refresh: false)
        let trigger = try XCTUnwrap(detectComposerTrigger(text: "see #12", cursorUTF16: 7))
        let rows = search.rows(for: trigger)
        XCTAssertEqual(rows.map(\.title), ["#12"])
        XCTAssertEqual(rows.first?.action, .insert("[#12](https://github.com/o/r/pull/12)"))
    }

    func testPullRequestProjectIsNewTasksProjectForThisThreadAndMachine() {
        let projects = [
            NewTaskProjectOption(id: "p1", environmentId: "other", title: "a", workspaceRoot: "/a"),
            NewTaskProjectOption(id: "p1", environmentId: "env", title: "b", workspaceRoot: "/b"),
        ]
        let context = NewTaskContextSnapshot(environments: [], projects: projects, modelsByEnvironment: [:], supportsAttachmentImport: true, maxAttachments: 10)
        XCTAssertEqual(ComposerPullRequestSearch.project(in: context, projectID: "p1", environmentID: "env")?.title, "b")
        XCTAssertNil(ComposerPullRequestSearch.project(in: context, projectID: "missing", environmentID: "env"))
    }

    func testAThreadWithoutAGitProjectSaysPullRequestsAreUnavailable() async {
        let search = ComposerPullRequestSearch(resolveProject: { nil }, load: { _, _, _ in [] }, debounce: .zero)
        await search.load(query: "", refresh: false)
        XCTAssertEqual(search.errorMessage, NewTaskComposerTriggerLogic.pullRequestsUnavailable)
    }

    func testThreadComposerMountsThePullRequestMenu() throws {
        XCTAssertTrue(try detail("ThreadComposerBarView.swift").contains("ComposerPullRequestMenu("))
    }

    // MARK: - 2. `@model` mentions

    func testAtModelOffersReadyModelsAndInsertsTheReactNativeForm() throws {
        let candidates = ComposerModelMentions.candidates(query: "opus", models: Self.models, accounts: Self.accounts())
        let trigger = try XCTUnwrap(detectComposerTrigger(text: "ask @opus", cursorUTF16: 9))
        let rows = rankComposerTriggerRows(trigger: trigger, candidates: candidates)
        XCTAssertEqual(rows.map(\.title), ["Claude Opus 5"])
        XCTAssertEqual(rows.first?.section, "Models")
        XCTAssertEqual(rows.first?.action, .insert("model:claude/claude-opus-5"))
    }

    func testModelMentionsSkipUnreadyHiddenAndLegacyModelsAndOneLetterQueries() {
        let unready = ComposerModelMentions.candidates(query: "gpt", models: Self.models, accounts: Self.accounts(codexStatus: "error"))
        XCTAssertTrue(unready.isEmpty)
        let ready = ComposerModelMentions.candidates(query: "gpt", models: Self.models, accounts: Self.accounts())
        XCTAssertEqual(ready.map(\.title), ["GPT 6"])
        XCTAssertTrue(ComposerModelMentions.candidates(query: "o", models: Self.models, accounts: Self.accounts()).isEmpty)
    }

    func testModelMentionsAcceptColonSeparatedQueries() throws {
        let candidates = ComposerModelMentions.candidates(query: "gpt:codex", models: Self.models, accounts: Self.accounts())
        let trigger = try XCTUnwrap(detectComposerTrigger(text: "@gpt:codex", cursorUTF16: 10))
        XCTAssertEqual(rankComposerTriggerRows(trigger: trigger, candidates: candidates).map(\.title), ["GPT 6"])
    }

    func testTheAtMenuIncludesModelMentions() throws {
        XCTAssertTrue(try detail("ComposerMentionSource.swift").contains("ComposerModelMentions.candidates("))
    }

    // MARK: - 3. Long paste becomes a text attachment

    func testPasteThresholdsAndNamingMatchReactNative() {
        func plan(_ text: String, draft: String = "", canAttach: Bool = true) -> ComposerPastePlan {
            ComposerPasteAttachment.plan(text: text, draft: draft, selectionLength: 0, canAttach: { _ in canAttach })
        }
        let lines24 = Array(repeating: "a", count: 24).joined(separator: "\n")
        XCTAssertEqual(plan(lines24), .inline)
        XCTAssertEqual(plan(lines24 + "\n"), .inline, "a trailing newline is not another line")
        XCTAssertEqual(plan(lines24 + "\nb"), .attach(lines24 + "\nb"))
        XCTAssertEqual(plan(String(repeating: "x", count: 5119)), .inline)
        XCTAssertEqual(plan(String(repeating: "x", count: 5120)), .attach(String(repeating: "x", count: 5120)))
        XCTAssertEqual(plan(String(repeating: "한", count: 1707)), .attach(String(repeating: "한", count: 1707)), "5121 UTF-8 bytes")
        XCTAssertEqual(plan("https://example.com/" + String(repeating: "q", count: 6000)), .inline, "a single link stays text")
        XCTAssertEqual(plan("tail", draft: String(repeating: "d", count: 119_999)), .attach("tail"), "over the send limit")
        XCTAssertEqual(plan("tail", draft: String(repeating: "d", count: 119_999), canAttach: false), .tooLarge)
        XCTAssertEqual(plan(String(repeating: "x", count: 6000), canAttach: false), .inline)
        let messy = String(repeating: "a\r\n", count: 26) + "\u{202E}z"
        XCTAssertEqual(plan(messy), .attach(String(repeating: "a\n", count: 26) + "z"))
        XCTAssertEqual(ComposerPasteAttachment.nextFileName([]), "pasted-text.txt")
        XCTAssertEqual(ComposerPasteAttachment.nextFileName(["Pasted-Text.txt", "pasted-text-2.txt"]), "pasted-text-3.txt")
    }

    func testALongPasteStagesATextFileAndKeepsTheDraft() throws {
        let (vm, cleanup) = makeViewModelWithDraftStore()
        defer { cleanup() }
        vm.draftText = "읽어 줘"
        let long = String(repeating: "긴 붙여넣기 줄\n", count: 30)
        XCTAssertEqual(vm.handlePastedText(long, selectionLength: 0), .attached)
        XCTAssertEqual(vm.handlePastedText(long, selectionLength: 0), .attached)
        XCTAssertEqual(vm.stagedAttachments.map(\.fileName), ["pasted-text.txt", "pasted-text-2.txt"])
        XCTAssertEqual(vm.stagedAttachments.first?.mimeType, "text/plain;charset=utf-8")
        let uri = try XCTUnwrap(vm.stagedAttachments.first?.localURI)
        let url = try XCTUnwrap(URL(string: uri) ?? URL(fileURLWithPath: uri))
        XCTAssertEqual(try String(contentsOf: url.isFileURL ? url : URL(fileURLWithPath: uri), encoding: .utf8), long)
        XCTAssertEqual(vm.draftText, "읽어 줘")
        XCTAssertEqual(vm.handlePastedText("짧은 글", selectionLength: 0), .insert, "the text view pastes short text itself")
    }

    func testTheTextViewRoutesPastedTextThroughTheViewModel() throws {
        XCTAssertTrue(try detail("ComposerKeyTextView.swift").contains("onPasteText"))
        XCTAssertTrue(try detail("ThreadComposerBarView.swift").contains("handlePastedText("))
    }

    // MARK: - 4. Unavailable model blocks Send

    func testModelAvailabilityRuleMatchesReactNative() {
        func unavailable(_ instance: String, _ model: String, _ env: SettingsProviderEnvironment?) -> Bool {
            ComposerModelAvailability.isUnavailable(instanceID: instance, modelID: model, environment: env, models: Self.models)
        }
        XCTAssertFalse(unavailable("codex", "gpt-6", Self.accounts()))
        XCTAssertTrue(unavailable("codex", "gpt-6", Self.accounts(codexEnabled: false)))
        XCTAssertFalse(unavailable("codex", "gpt-6", nil), "unknown providers never block")
        XCTAssertTrue(unavailable("anti", "gemini", Self.accounts(antigravityAuth: "unauthenticated")))
        XCTAssertTrue(unavailable("anti", "gone", Self.accounts()))
        XCTAssertFalse(unavailable("anti", "default", Self.accounts()))
    }

    func testSendIsDisabledWhileTheSelectedModelIsUnavailableAndTheDraftStays() async {
        let client = SteerSyncSpyClient()
        client.environments = [Self.accounts(codexEnabled: false)]
        let vm = ThreadDetailViewModel(threadID: "thr", machineID: "env", client: client)
        await vm.load()
        vm.draftText = "keep me"
        await vm.watchModelAvailability()
        XCTAssertTrue(vm.isSelectedModelUnavailable)
        XCTAssertFalse(vm.canSendDraft)
        XCTAssertEqual(vm.draftText, "keep me")

        client.environments = [Self.accounts()]
        await vm.watchModelAvailability()
        XCTAssertFalse(vm.isSelectedModelUnavailable)
        XCTAssertTrue(vm.canSendDraft)
    }

    func testTheComposerSaysWhySendIsBlocked() throws {
        XCTAssertTrue(try detail("ThreadComposerBarView.swift").contains("ComposerModelUnavailableNotice {"))
    }

    // MARK: - 5. Editing a queued message keeps and shows its attachments

    func testDraftFilesAreNotShownAsPartOfTheQueuedMessageAndComeBack() async {
        let vm = ThreadDetailViewModel(threadID: "thr", machineID: "env", client: SteerSyncSpyClient())
        await vm.load()
        vm.stagedAttachments = [Self.file("mine")]
        vm.draftText = "next"
        vm.beginEditingHostQueuedInput(ThreadQueuedInputSummary(inputID: "in-1", text: "queued"))
        XCTAssertEqual(vm.composerAttachments, [])
        XCTAssertEqual(vm.stagedAttachments.map(\.id), ["mine"], "kept, only not shown")
        let saved = await vm.saveEditedQueuedMessage()
        XCTAssertTrue(saved)
        XCTAssertEqual(vm.composerAttachments.map(\.id), ["mine"])
        XCTAssertEqual(vm.draftText, "next")
    }

    func testAHostQueuedMessagesFilesAreShownWhileEditing() async {
        let client = SteerSyncSpyClient()
        client.queuedAttachments = [Self.file("host-pdf")]
        let vm = ThreadDetailViewModel(threadID: "thr", machineID: "env", client: client)
        await vm.load()
        vm.beginEditingHostQueuedInput(ThreadQueuedInputSummary(inputID: "in-1", text: "queued"))
        let model = ComposerQueuedEditAttachmentsModel()
        await model.load(vm)
        XCTAssertEqual(model.state, .loaded([Self.file("host-pdf")]))
        XCTAssertEqual(client.queuedLookups, ["in-1"])
    }

    func testALocalQueuedMessageShowsItsOwnFilesAndALookupFailureIsVisible() async {
        let client = SteerSyncSpyClient()
        client.queuedError = GoatCoreError.rpcFailure(message: "boom")
        let vm = ThreadDetailViewModel(threadID: "thr", machineID: "env", client: client)
        await vm.load()
        let model = ComposerQueuedEditAttachmentsModel()
        vm.beginEditingQueuedMessage(OutboxMessageEntry(id: "local-1", threadID: "thr", text: "q", attachments: [Self.file("own")]))
        await model.load(vm)
        XCTAssertEqual(model.state, .loaded([Self.file("own")]))
        vm.beginEditingHostQueuedInput(ThreadQueuedInputSummary(inputID: "in-2", text: "queued"))
        await model.load(vm)
        guard case .failed(let message) = model.state else { return XCTFail("expected a visible failure, got \(model.state)") }
        XCTAssertTrue(message.contains("boom"))
    }

    func testEditingAQueuedMessageTakesNoNewFilesAndSaysSo() async {
        let vm = ThreadDetailViewModel(threadID: "thr", machineID: "env", client: SteerSyncSpyClient())
        await vm.load()
        vm.beginEditingHostQueuedInput(ThreadQueuedInputSummary(inputID: "in-1", text: "queued"))
        XCTAssertEqual(vm.handlePastedText(String(repeating: "x\n", count: 40), selectionLength: 0), .insert)
        XCTAssertEqual(vm.stageComposerPastedImages([ComposerPastedImagePayload(data: Data([1]), mimeType: "image/png", fileExtension: "png")]), 0)
        XCTAssertTrue(vm.stagedAttachments.isEmpty)
        XCTAssertNotNil(vm.sendErrorMessage)
    }

    func testTheComposerShowsQueuedFilesAndLocksAttachWhileEditing() throws {
        let bar = try detail("ThreadComposerBarView.swift")
        XCTAssertTrue(bar.contains("ComposerQueuedEditAttachmentsView("))
        XCTAssertTrue(bar.contains("viewModel.editingQueuedEntry != nil,\n"))
    }

    // MARK: - 6. Edit on generated videos

    func testFinishedVideosOfferEditAndOpenTheStudioWithTheirSettings() throws {
        let video = try XCTUnwrap(ThreadMediaGenCardModel(
            item: ["status": "completed", "outputMeta": ["mediaGen": [
                "kind": "video", "model": "vid-1", "prompt": "goat runs", "aspectRatio": "16:9", "attachmentId": "a",
            ]]],
            itemID: "v", toolName: "media.generate_video"
        ))
        XCTAssertTrue(ThreadMediaGenFeedItemView.offersEdit(video))
        let draft = ThreadMediaGenStudio.draft(MediaStudioDraft(), from: video, intent: .edit, source: nil)
        XCTAssertEqual(draft.mode, .video)
        XCTAssertEqual(draft.prompt, "goat runs")
        XCTAssertEqual(draft.modelId, "vid-1")
    }

    // MARK: - 7. A search hit is loaded and jumped to

    func testAPendingHitBelongsToItsThreadAndExpires() {
        let jump = ThreadHistoryJump()
        let start = Date(timeIntervalSince1970: 1_000)
        jump.request(threadID: "goat2-remote:node:thr-9", messageID: "m1", query: "goat", now: start)
        XCTAssertNil(jump.take(threadID: "env::thr-other", now: start))
        XCTAssertEqual(jump.take(threadID: "env::goat2-remote:node:thr-9", now: start)?.messageID, "m1")
        XCTAssertNil(jump.take(threadID: "thr-9", now: start), "taken once")
        jump.request(threadID: "thr-9", messageID: "m1", query: "goat", now: start)
        XCTAssertNil(jump.take(threadID: "thr-9", now: start.addingTimeInterval(31)))
    }

    func testOlderPagesLoadUntilTheHitIsThere() async {
        let pages = FakePages(foundAfter: 3)
        let outcome = await ThreadHistoryJumpLoader.run(pages.source, pause: .zero)
        XCTAssertEqual(outcome, .found)
        XCTAssertEqual(pages.loads, 3)
    }

    func testLoadingForAHitIsBoundedAndFailuresAreNamed() async {
        let endless = FakePages(foundAfter: .max)
        let bounded = await ThreadHistoryJumpLoader.run(endless.source, pause: .zero)
        XCTAssertEqual(bounded, .notFound(.pageLimit))
        XCTAssertEqual(endless.loads, ThreadHistoryJumpLoader.maxPages)

        let failing = FakePages(foundAfter: .max)
        failing.failure = "offline"
        let failed = await ThreadHistoryJumpLoader.run(failing.source, pause: .zero)
        XCTAssertEqual(failed, .notFound(.loadFailed("offline")))

        let short = FakePages(foundAfter: .max)
        short.pageCount = 2
        let exhausted = await ThreadHistoryJumpLoader.run(short.source, pause: .zero)
        XCTAssertEqual(exhausted, .notFound(.notInHistory))
        XCTAssertEqual(short.loads, 2)

        let folded = FakePages(foundAfter: .max)
        folded.pageCount = 0
        folded.deferredRuns = ["r1", "r2"]
        folded.foundInRun = "r2"
        let unfolded = await ThreadHistoryJumpLoader.run(folded.source, pause: .zero)
        XCTAssertEqual(unfolded, .found)
    }

    func testCancellingAJumpStopsLoading() async {
        let pages = FakePages(foundAfter: .max)
        let controller = ThreadHistoryJumpController()
        pages.onLoad = { if pages.loads == 2 { controller.cancel() } }
        var revealed = false
        controller.start(source: pages.source) { revealed = true }
        await controller.waitForCompletion()
        XCTAssertEqual(pages.loads, 2)
        XCTAssertEqual(controller.phase, .idle)
        XCTAssertFalse(revealed)
    }

    func testAJumpThatCannotReachItsMessageSaysSoAndOneThatCanReveals() async {
        let missing = FakePages(foundAfter: .max)
        missing.pageCount = 1
        let controller = ThreadHistoryJumpController()
        controller.start(source: missing.source, locale: Locale(identifier: "en_US")) {}
        await controller.waitForCompletion()
        guard case .failed(let message) = controller.phase else { return XCTFail("\(controller.phase)") }
        XCTAssertFalse(message.isEmpty)

        var revealed = false
        controller.start(source: FakePages(foundAfter: 1).source) { revealed = true }
        await controller.waitForCompletion()
        XCTAssertTrue(revealed)
        XCTAssertEqual(controller.phase, .idle)
    }

    func testAHitOnAnOlderPageIsReachedThroughTheViewModel() async {
        let client = SteerSyncSpyClient()
        client.olderPages = [[Self.message("m-2")], [Self.message("m-1")]]
        let vm = ThreadDetailViewModel(threadID: "thr", machineID: "env", client: client)
        await vm.load()
        let outcome = await ThreadHistoryJumpLoader.run(ThreadHistoryJumpSource(viewModel: vm, messageID: "m-1"), pause: .zero)
        XCTAssertEqual(outcome, .found)
        XCTAssertEqual(client.olderLoads, 2)
    }

    func testOpeningAHitRequestsTheJumpAndTheScreenServesIt() throws {
        let screen = try detail("ThreadDetailView.swift")
        XCTAssertTrue(screen.contains("ThreadHistoryJump.shared.request("))
        XCTAssertTrue(screen.contains("ThreadHistoryJumpModifier("))
    }

    // MARK: - Fixtures

    private func detail(_ name: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/Features/Threads/Detail/\(name)"), encoding: .utf8)
    }

    private func makeViewModelWithDraftStore() -> (ThreadDetailViewModel, () -> Void) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("build23-l5-\(UUID().uuidString)")
        let store = ComposerDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let vm = ThreadDetailViewModel(threadID: "thr", machineID: "env", client: SteerSyncSpyClient(), draftStore: store)
        return (vm, { try? FileManager.default.removeItem(at: directory) })
    }

    nonisolated static func pullRequest(number: Int, title: String) -> PullRequestListEntry {
        PullRequestListEntry(
            environmentId: "env", projectId: "p1", repository: "o/r", number: number, title: title,
            url: "https://github.com/o/r/pull/\(number)", state: .open, headBranch: "b\(number)", baseBranch: "main", headSha: "s"
        )
    }

    nonisolated static func file(_ id: String) -> ComposerAttachmentItem {
        ComposerAttachmentItem(id: id, fileName: "\(id).pdf", mimeType: "application/pdf", sizeLabel: "1 KB", localURI: "")
    }

    nonisolated static func message(_ id: String) -> ThreadMessageItem {
        ThreadMessageItem(id: id, role: .assistant, authorLabel: "GOAT", body: "body \(id)", timestampLabel: "", isStreaming: false)
    }

    nonisolated static let models: [ComposerModelOption] = [
        ComposerModelOption(id: "claude-opus-5", displayName: "Claude Opus 5", providerLabel: "Claude", providerInstanceID: "claude"),
        ComposerModelOption(id: "gpt-6", displayName: "GPT 6", providerLabel: "Codex", providerInstanceID: "codex"),
        ComposerModelOption(id: "gpt-5", displayName: "GPT 5", providerLabel: "Codex", providerInstanceID: "codex", isLegacy: true),
        ComposerModelOption(id: "gpt-h", displayName: "GPT Hidden", providerLabel: "Codex", providerInstanceID: "codex", isHidden: true),
        ComposerModelOption(id: "gemini", displayName: "Gemini", providerLabel: "Antigravity", providerInstanceID: "anti"),
    ]

    nonisolated static func accounts(
        codexEnabled: Bool = true, codexStatus: String = "ready", antigravityAuth: String = "authenticated"
    ) -> SettingsProviderEnvironment {
        func account(_ id: String, _ driver: String, enabled: Bool = true, status: String = "ready", auth: String = "authenticated") -> SettingsProviderAccount {
            SettingsProviderAccount(
                instanceID: id, driver: driver, displayName: nil, enabled: enabled, installed: true, authStatus: auth,
                authType: nil, email: nil, canLogout: nil, canAuthenticate: nil, documentationURL: nil, modelRoute: nil, status: status
            )
        }
        return SettingsProviderEnvironment(
            id: "env", label: "Mac", canManageProviders: false, canMutateProviderInstance: false, canRefreshProviders: false,
            canRemoveAuthMethod: false, supportsProviderInstancePreconditions: false, providerInstances: [:],
            providers: [
                account("claude", "claudeAgent"),
                account("codex", "codex", enabled: codexEnabled, status: codexStatus),
                account("anti", "antigravity", auth: antigravityAuth),
            ]
        )
    }
}

/// Counts the older-page loads a jump makes and says when its message has arrived.
@MainActor
private final class FakePages {
    var loads = 0
    var pageCount = Int.max
    var failure: String?
    var deferredRuns: [String] = []
    var foundInRun: String?
    var onLoad: () -> Void = {}
    private let foundAfter: Int
    private var openedRuns: Set<String> = []

    init(foundAfter: Int) { self.foundAfter = foundAfter }

    var source: ThreadHistoryJumpSource {
        ThreadHistoryJumpSource(
            isPresent: { self.loads >= self.foundAfter || self.foundInRun.map(self.openedRuns.contains) == true },
            hasMore: { self.loads < self.pageCount },
            isBusy: { false },
            loadOlder: {
                self.loads += 1
                self.onLoad()
                return self.failure == nil
            },
            errorMessage: { self.failure },
            deferredRunIDs: { self.deferredRuns },
            loadDeferred: { self.openedRuns.insert($0) }
        )
    }
}

/// Preview client with the lookups and paging this slice drives.
private final class SteerSyncSpyClient: GoatCoreClientForwarding, ComposerThreadLookupProviding,
    ThreadSessionActionsClient, ThreadHistoryPaginationClient, @unchecked Sendable {
    let base = PreviewGoatCoreClient()
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    var environments: [SettingsProviderEnvironment] = []
    var queuedAttachments: [ComposerAttachmentItem] = []
    var queuedError: (any Error)?
    var queuedLookups: [String] = []
    var olderPages: [[ThreadMessageItem]] = []
    var olderLoads = 0

    private func snapshot(_ messages: [ThreadMessageItem], older: Int) -> ThreadDetailSnapshot {
        ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: "thr", title: "T", projectName: "goat", machineName: "Mac", previewText: "", runState: .idle,
                unreadCount: 0, isPinned: false, isArchived: false, machineID: "env", projectID: "p1", updatedAt: Date()
            ),
            messages: messages,
            activeModelLabel: "GPT 6",
            composerConfig: ComposerConfiguration(modelID: "gpt-6", modelLabel: "GPT 6", providerInstanceID: "codex"),
            availableModels: Build23ThreadDetailSteerSyncComposerTests.models.filter { $0.providerInstanceID != "codex" },
            hasMoreHistory: older > 0,
            oldestHistorySeq: older > 0 ? UInt64(older * 100) : 1
        )
    }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        snapshot([Build23ThreadDetailSteerSyncComposerTests.message("m-3")], older: olderPages.count)
    }

    var supportsThreadHistoryPagination: Bool { true }
    func loadOlderThreadHistory(threadID: String, machineID: String?, beforeSeq: UInt64, limit: Int) async throws -> ThreadHistoryPageResult {
        olderLoads += 1
        let loaded = Array(olderPages.prefix(olderLoads).reversed().joined())
        let remaining = olderPages.count - olderLoads
        let detail = snapshot(loaded + [Build23ThreadDetailSteerSyncComposerTests.message("m-3")], older: remaining)
        return ThreadHistoryPageResult(detail: detail, loadedLineCount: 1, hasMoreHistory: remaining > 0, oldestHistorySeq: detail.oldestHistorySeq)
    }

    func watchComposerProviders(threadID: String, machineID: String?) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error>? {
        let values = environments
        return AsyncThrowingStream { continuation in
            values.forEach { continuation.yield($0) }
            continuation.finish()
        }
    }

    func queuedInputAttachments(threadID: String, inputID: String) async throws -> [ComposerAttachmentItem]? {
        queuedLookups.append(inputID)
        if let queuedError { throw queuedError }
        return queuedAttachments
    }

    var supportsThreadSessionActions: Bool { true }
    func forkThread(threadID: String, runID: String?, title: String?) async throws -> ThreadSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "forkThread")
    }
    func clearThreadSession(threadID: String) async throws -> ThreadDetailSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "clearThreadSession")
    }
    func editQueuedMessage(threadID: String, entryID: String, newText: String) async throws -> OutboxMessageEntry {
        OutboxMessageEntry(id: entryID, threadID: threadID, text: newText)
    }
}
