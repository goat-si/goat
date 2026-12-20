import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Wave2CThreadSheetsParityTests: XCTestCase {
    // MARK: - 1 & 2. ThreadModelPicker & ThreadSettingsSheet

    func testModelFilterMenuCopyLegacyHiddenInertAndFavoritesFirst() {
        XCTAssertEqual(ComposerModelStageView.filterMenuTitle, "Model filters")
        XCTAssertEqual(ComposerModelStageView.showLegacyTitle, "Show legacy models")
        XCTAssertEqual(ComposerModelStageView.manageHiddenTitle, "Manage hidden models")

        let models = [
            ComposerModelOption(id: "gpt-6-luna", displayName: "GPT-6 Luna", providerLabel: "Codex", isDefault: true),
            ComposerModelOption(id: "gpt-5-legacy", displayName: "GPT-5 Legacy", providerLabel: "Codex", isLegacy: true),
            ComposerModelOption(id: "gpt-hidden", displayName: "GPT Hidden", providerLabel: "Codex", isHidden: true),
            ComposerModelOption(id: "gpt-offline", displayName: "GPT Offline", providerLabel: "Codex", isUnavailable: true),
            ComposerModelOption(
                id: "gpt-route",
                displayName: "GPT-6 Luna",
                providerLabel: "Codex",
                subtitle: "OpenRouter"
            ),
        ]
        var state = ComposerPickerState(
            models: models,
            config: ComposerConfiguration(modelID: "gpt-6-luna", modelLabel: "GPT-6 Luna")
        )
        state.expand()

        XCTAssertTrue(state.hasLegacyModels)
        XCTAssertFalse(state.hasActiveModelFilter)
        // By default, legacy and hidden models are excluded; unavailable remains visible (but inert).
        XCTAssertEqual(state.visibleModels.map(\.id), ["gpt-6-luna", "gpt-offline", "gpt-route"])

        // Unavailable model cannot be selected.
        state.selectModel(id: "gpt-offline")
        XCTAssertEqual(state.config.modelID, "gpt-6-luna")

        // Favorites bubble to the top within the tab.
        state.toggleFavorite(modelID: "gpt-route")
        XCTAssertEqual(state.visibleModels.first?.id, "gpt-route")

        // Subtitle matches search query.
        state.searchQuery = "openrouter"
        XCTAssertEqual(state.visibleModels.map(\.id), ["gpt-route"])
        state.searchQuery = ""

        // Show legacy models brings legacy models into view.
        state.showLegacy = true
        XCTAssertTrue(state.hasActiveModelFilter)
        XCTAssertTrue(state.visibleModels.contains(where: { $0.id == "gpt-5-legacy" }))
        XCTAssertFalse(state.visibleModels.contains(where: { $0.id == "gpt-hidden" }))

        // Manage hidden models reveals hidden & legacy models and lets users hide/show rows.
        state.showLegacy = false
        state.manageHidden = true
        XCTAssertTrue(state.hasActiveModelFilter)
        XCTAssertTrue(state.visibleModels.contains(where: { $0.id == "gpt-hidden" }))
        XCTAssertTrue(state.visibleModels.contains(where: { $0.id == "gpt-5-legacy" }))

        // Hidden model cannot be selected while inert.
        state.selectModel(id: "gpt-hidden")
        XCTAssertEqual(state.config.modelID, "gpt-6-luna")

        // Unhiding a catalog-hidden model makes it visible & selectable even after leaving Manage hidden models.
        state.toggleHidden(modelID: "gpt-hidden")
        XCTAssertFalse(state.isHidden(models[2]))
        XCTAssertFalse(state.isInert(models[2]))
        XCTAssertTrue(state.extras.unhiddenModelIDs.contains("gpt-hidden"))
        XCTAssertFalse(state.extras.hiddenModelIDs.contains("gpt-hidden"))

        // Re-hiding a catalog-hidden model clears unhiddenModelIDs without inserting into hiddenModelIDs (no flip on restore).
        state.toggleHidden(modelID: "gpt-hidden")
        XCTAssertTrue(state.isHidden(models[2]))
        XCTAssertFalse(state.extras.unhiddenModelIDs.contains("gpt-hidden"))
        XCTAssertFalse(state.extras.hiddenModelIDs.contains("gpt-hidden"))

        // Unhide again for visibility & selection check below.
        state.toggleHidden(modelID: "gpt-hidden")
        XCTAssertFalse(state.isHidden(models[2]))

        // Toggling hidden on a visible model hides it once Manage hidden models turns off.
        state.toggleHidden(modelID: "gpt-route")
        XCTAssertTrue(state.isHidden(models[4]))
        state.manageHidden = false
        XCTAssertTrue(state.visibleModels.contains(where: { $0.id == "gpt-hidden" }))
        XCTAssertFalse(state.visibleModels.contains(where: { $0.id == "gpt-route" }))
        state.selectModel(id: "gpt-hidden")
        XCTAssertEqual(state.config.modelID, "gpt-hidden")
    }

    func testCatalogParserReadsSubProviderIntoSubtitle() {
        let store = LiveHostCatalogStore()
        store.updateProviders(
            from: [
                "providers": [
                    [
                        "instanceId": "opencode",
                        "driver": "opencode",
                        "displayName": "OpenCode",
                        "models": [
                            [
                                "slug": "openai/gpt-6-luna",
                                "name": "GPT-6 Luna",
                                "subProvider": "OpenRouter",
                                "isLegacy": true,
                                "isHidden": true,
                            ],
                        ],
                    ],
                ],
            ],
            environmentID: "mac-studio"
        )
        let parsed = store.liveModelsByEnvironment()["mac-studio"]?.models ?? []
        XCTAssertEqual(parsed.count, 1)
        XCTAssertEqual(parsed[0].subtitle, "OpenRouter")
        XCTAssertTrue(parsed[0].isLegacy)
        XCTAssertTrue(parsed[0].isHidden)
    }

    func testPickerSessionReconcilePreservesFilterTogglesAndHiddenIDs() {
        let models = [
            ComposerModelOption(id: "replay", displayName: "Replay (dev)", providerLabel: "Replay (dev)", supportsReasoningEffort: false),
            ComposerModelOption(id: "gpt-6-luna", displayName: "GPT-6 Luna", providerLabel: "Codex", isDefault: true),
        ]
        let config = ComposerConfiguration(modelID: "replay", modelLabel: "Replay (dev)")
        var session = ComposerPickerSession(models: models, config: config, stage: .models)
        var edited = session.state
        edited.showLegacy = true
        edited.manageHidden = true
        edited.toggleHidden(modelID: "gpt-6-luna")
        _ = session.update(edited)

        session.reconcile(models: models, config: config, traits: [:], extras: ComposerPickerExtras())
        XCTAssertTrue(session.state.showLegacy)
        XCTAssertTrue(session.state.manageHidden)
        XCTAssertTrue(session.state.extras.hiddenModelIDs.contains("gpt-6-luna"))
    }

    func testShortStepLabelCompactsAtFiveOrMoreSteps() {
        XCTAssertEqual(ComposerEffortSlider.shortStepLabel("Medium", stepCount: 4), "Medium")
        XCTAssertEqual(ComposerEffortSlider.shortStepLabel("Medium", stepCount: 5), "Med")
        XCTAssertEqual(ComposerEffortSlider.shortStepLabel("Extra High", stepCount: 5), "Extra")
        XCTAssertEqual(ComposerEffortSlider.shortStepLabel("Minimal", stepCount: 5), "Min")
    }

    func testReplayEffortAndCodexPickerRenderCleanly() throws {
        let models = [
            ComposerModelOption(id: "replay", displayName: "Replay (dev)", providerLabel: "Replay (dev)", supportsReasoningEffort: false),
            ComposerModelOption(id: "gpt-6-luna", displayName: "GPT-6 Luna", providerLabel: "Codex", isDefault: true),
        ]
        var state = ComposerPickerState(
            models: models,
            config: ComposerConfiguration(modelID: "replay", modelLabel: "Replay (dev)"),
            stage: .effort
        )
        try assertRenders(
            ComposerPickerStagesView(state: .constant(state), onClose: {})
                .frame(width: 390, height: ComposerPickerLayout.effortStageHeight)
        )
        state.expand()
        state.selectTab(.provider("Codex"))
        try assertRenders(
            ComposerPickerStagesView(state: .constant(state), onClose: {})
                .frame(width: 390, height: 720)
        )
    }

    // MARK: - 3. ThreadBrowserPreview

    func testBrowserPreviewTabClosedDockRendersInLightAndDark() throws {
        let service = PreviewRemoteBrowserService()
        let viewModel = RemoteBrowserViewModel(service: service, threadId: "thr-browser-closed")
        let view = RemoteBrowserScreenView(viewModel: viewModel, onClose: {}, managesLifecycle: false)
            .environment(\.remoteBrowserHeadlessRender, true)
            .frame(width: 390, height: 844)
        try assertRenders(view, palette: .light)
        try assertRenders(view, palette: .dark)
    }

    // MARK: - 4. ThreadAgents

    func testThreadAgentsSheetRendersFinishedAgentsWithMetadataAndMemoryLimit() throws {
        let rows = [
            AgentSheetRow(
                model: AgentRowModel(title: "Inspect the demo", detail: "Inspection complete.", statusLabel: "Completed", tone: .completed, live: false),
                openTarget: nil,
                openHint: "",
                metadata: "Codex · 6 Luna",
                elapsedLabel: "5ms",
                stop: nil,
                stopConfirmation: nil
            ),
            AgentSheetRow(
                model: AgentRowModel(title: "Inspect the demo", detail: "Inspection complete.", statusLabel: "Completed", tone: .completed, live: false),
                openTarget: nil,
                openHint: "",
                metadata: "Codex · 6 Luna",
                elapsedLabel: "12ms",
                stop: nil,
                stopConfirmation: nil
            ),
        ]
        let details: [Int: ThreadAgentRowDetails] = [
            0: ThreadAgentRowDetails(providerDriver: "codex", memoryGrantCeiling: "none"),
            1: ThreadAgentRowDetails(providerDriver: "codex", memoryGrantCeiling: "none"),
        ]
        let sheet = ThreadAgentsSheetView(
            rows: rows,
            detailsByIndex: details,
            providerDriverByIndex: [0: "codex", 1: "codex"],
            onClose: {}
        )
        .frame(width: 390, height: 420)
        try assertRenders(sheet, palette: .light)
        try assertRenders(sheet, palette: .dark)
    }

    // MARK: - 5. HistorySearchSheet

    func testHistorySearchWireRequestParamsFollowRNRules() {
        XCTAssertNil(HistorySearchWire.requestParams(query: " a ", scope: .all, threadId: "t-1"))
        XCTAssertNil(HistorySearchWire.requestParams(query: "find", scope: .thread, threadId: nil))
        XCTAssertNil(HistorySearchWire.requestParams(query: "find", scope: .thread, threadId: "goat2-remote:studio:t-1"))
        XCTAssertNil(HistorySearchWire.requestParams(query: "find", scope: .subtree, threadId: "goat2-remote:studio:t-1"))

        let threadReq = HistorySearchWire.requestParams(query: " find bar ", scope: .thread, threadId: "t-1")
        XCTAssertEqual(threadReq?["query"] as? String, "find bar")
        XCTAssertEqual(threadReq?["scope"] as? String, "thread")
        XCTAssertEqual(threadReq?["threadId"] as? String, "t-1")
        XCTAssertEqual(threadReq?["hitsPerThread"] as? Int, 5)
        XCTAssertEqual(threadReq?["contextMessages"] as? Int, 1)
        XCTAssertEqual(threadReq?["limit"] as? Int, 30)

        let allReq = HistorySearchWire.requestParams(query: "검색", scope: .all, threadId: "t-1")
        XCTAssertEqual(allReq?["query"] as? String, "검색")
        XCTAssertEqual(allReq?["scope"] as? String, "all")
        XCTAssertNil(allReq?["threadId"])
    }

    func testHistorySearchWireParsesEnvelopeAndRemoteHits() throws {
        let json = """
        {
          "searchThreads": {
            "matches": [
              {
                "threadId": "t-1",
                "title": "Release readiness",
                "source": "user",
                "snippet": "Review release readiness.",
                "messageId": "m-1",
                "messageCreatedAt": "2026-12-20T01:00:00Z"
              },
              {
                "threadId": "t-2",
                "host": "mac-studio",
                "hostName": "Mac Studio",
                "title": "Build checks",
                "source": "assistant",
                "snippet": "All tests passed."
              }
            ],
            "localOnly": true,
            "truncated": false,
            "indexComplete": true
          }
        }
        """
        let parsed = try HistorySearchWire.parseResponseJSON(json)
        XCTAssertTrue(parsed.localOnly)
        XCTAssertEqual(parsed.hits.count, 2)
        XCTAssertEqual(parsed.hits[0].threadId, "t-1")
        XCTAssertEqual(parsed.hits[0].source, .user)
        XCTAssertEqual(parsed.hits[0].messageId, "m-1")
        XCTAssertEqual(parsed.hits[1].threadId, "goat2-remote:mac-studio:t-2")
        XCTAssertEqual(parsed.hits[1].hostName, "Mac Studio")
        XCTAssertEqual(parsed.hits[1].source, .assistant)
        XCTAssertNil(parsed.hits[1].messageId)
    }

    func testHistorySearchViewModelScopeRetryAndPreviewClient() async throws {
        let preview = PreviewGoatCoreClient()
        let resolvedPreview = try XCTUnwrap(ThreadHistorySearchClientResolver.resolve(preview))
        let previewHits = try await resolvedPreview.searchThreadHistory(
            environmentID: "mac-studio",
            threadID: "thr-ios-scaffold",
            query: "the",
            scope: .all
        )
        XCTAssertFalse(previewHits.hits.isEmpty)

        let hit = HistorySearchHit(
            threadId: "thr-1",
            title: "Release",
            source: .assistant,
            snippet: "Matched snippet",
            messageId: "msg-1"
        )
        let shouldFail = LockedFlag(true)
        let vm = HistorySearchViewModel(
            threadId: "thr-1",
            thisLabel: "This thread",
            debounceNanoseconds: 0
        ) { query, scope in
            if shouldFail.get() {
                throw GoatCoreError.rpcFailure(message: "offline")
            }
            return HistorySearchResult(hits: [hit], localOnly: scope != .all)
        }

        XCTAssertEqual(vm.status, .idle)
        XCTAssertFalse(vm.showsHitTitle)

        // Single character stays idle.
        vm.updateQuery("a")
        XCTAssertEqual(vm.status, .idle)

        // Two characters trigger search -> failed -> retry recovers.
        vm.updateQuery("ab")
        await waitUntilPolled("search failed") { vm.status == .failed }
        XCTAssertEqual(vm.hits, [])

        shouldFail.set(false)
        vm.retry()
        await waitUntilPolled("search done") { vm.status == .done }
        XCTAssertEqual(vm.hits, [hit])
        XCTAssertTrue(vm.localOnly)

        // Switching to All chats re-searches and enables hit titles.
        vm.selectScope(.all)
        XCTAssertTrue(vm.showsHitTitle)
        await waitUntilPolled("all chats done") { vm.status == .done && !vm.localOnly }
        XCTAssertEqual(vm.hits, [hit])

        try assertRenders(
            HistorySearchSheetView(viewModel: vm, onClose: {}, onOpenHit: { _, _ in })
                .environment(\.threadFeedStaticRendering, true)
                .frame(width: 390, height: 640),
            palette: .light
        )
        try assertRenders(
            HistorySearchSheetView(viewModel: vm, onClose: {}, onOpenHit: { _, _ in })
                .environment(\.threadFeedStaticRendering, true)
                .frame(width: 390, height: 640),
            palette: .dark
        )
    }

    // MARK: - 6. Inline Pending Approval & Pending Question Cards

    func testApprovalNoLongerOpenErrorClassificationAndRendering() throws {
        XCTAssertTrue(ThreadDetailViewModel.isApprovalNoLongerOpenError(GoatCoreError.rpcFailure(message: "request_not_found")))
        XCTAssertTrue(ThreadDetailViewModel.isApprovalNoLongerOpenError(GoatCoreError.rpcFailure(message: "Request is no longer open")))
        XCTAssertTrue(ThreadDetailViewModel.isApprovalNoLongerOpenError(GoatCoreError.rpcFailure(message: "request_not_open")))
        XCTAssertFalse(ThreadDetailViewModel.isApprovalNoLongerOpenError(GoatCoreError.rpcFailure(message: "Network timed out")))

        let approval = ThreadInlineApprovalCard(
            decisionID: "dec-app-1",
            title: "App permission",
            summary: "check demo\ncwd /workspace/goat-mobile-demo",
            requiresBiometricApproval: false
        )
        try assertRenders(
            ThreadPendingApprovalCard(approval: approval, isResponding: false, onRespond: { _ in })
                .frame(width: 358),
            palette: .light
        )
        try assertRenders(
            ThreadPendingApprovalCard(approval: approval, isResponding: false, isClosed: true, onRespond: { _ in })
                .frame(width: 358),
            palette: .dark
        )
    }

    func testPendingQuestionCardRendersStopButtonExpandedAndCollapsed() throws {
        let question = ThreadUserInputQuestion(
            id: "layout",
            header: "Choose a layout",
            question: "Which layout should be used?",
            options: [
                ThreadUserInputOption(label: "Compact", description: "Use compact spacing."),
                ThreadUserInputOption(label: "Comfortable", description: "Use relaxed spacing."),
            ],
            allowCustomAnswer: true
        )
        let ask = ThreadAskRequestCard(decisionID: "dec-q-1", questions: [question])
        let expanded = ThreadPendingQuestionCard(
            request: ask,
            isCollapsed: .constant(false),
            isResponding: false,
            drafts: .constant([:]),
            onSubmit: { _ in },
            onDismiss: {},
            onStopThread: {}
        )
        .environment(\.threadFeedStaticRendering, true)
        .frame(width: 358)

        let collapsed = ThreadPendingQuestionCard(
            request: ask,
            isCollapsed: .constant(true),
            isResponding: false,
            drafts: .constant([:]),
            onSubmit: { _ in },
            onDismiss: {},
            onStopThread: {}
        )
        .frame(width: 358)

        try assertRenders(expanded, palette: .light)
        try assertRenders(expanded, palette: .dark)
        try assertRenders(collapsed, palette: .light)
    }

    // MARK: - Render helper

    private func assertRenders<V: View>(
        _ view: V,
        palette: GoatColorPalette = .light,
        file: StaticString = #filePath,
        line: UInt = #line
    ) throws {
        let renderer = ImageRenderer(
            content: view
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, ThreadRNFeedStyle.isDark(palette) ? .dark : .light)
        )
        renderer.scale = 1
        #if os(macOS)
        XCTAssertNotNil(renderer.nsImage, file: file, line: line)
        #else
        XCTAssertNotNil(renderer.uiImage, file: file, line: line)
        #endif
    }
}

private final class LockedFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Bool

    init(_ value: Bool) { self.value = value }
    func get() -> Bool { lock.withLock { value } }
    func set(_ next: Bool) { lock.withLock { value = next } }
}
