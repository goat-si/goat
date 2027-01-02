// discipline-allow: test-bloat-ratio covers Sources/Features/Threads/ and Sources/Core/RPC/ capability projection and picker rendering (separate tree from Tests/)
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Wave2CThreadSheetsParityTests: XCTestCase {
    // MARK: - 1 & 2. ThreadModelPicker & ThreadSettingsSheet

    func testModelFilterMenuCopyLegacyHiddenInertAndFavoritesFirst() {
        let en = Locale(identifier: "en")
        XCTAssertEqual(ComposerPickerL10n.modelFilters(en), "Model filters")
        XCTAssertEqual(ComposerPickerL10n.showLegacy(en), "Show legacy models")
        XCTAssertEqual(ComposerPickerL10n.manageHidden(en), "Manage hidden models")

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

    func testCatalogParserProjectsCapabilitiesAndExactDescriptorEfforts() throws {
        let store = LiveHostCatalogStore()
        store.updateProviders(
            from: [
                "providers": [
                    [
                        "instanceId": "codex",
                        "driver": "codex",
                        "displayName": "Codex",
                        "probe": [
                            "installed": true,
                            "status": "ready",
                            "auth": ["status": "authenticated"],
                            "models": [
                                [
                                    "slug": "model-rich",
                                    "name": "Model Rich",
                                    "capabilities": [
                                        "contextWindowTokens": 1_048_576,
                                        "maxOutputTokens": 65_536,
                                        "inputModalities": ["image": true, "pdf": true],
                                        "videoInput": ["maxBytes": 1024],
                                        "audioInput": ["maxBytes": 1024],
                                        "supportsWebSearch": true,
                                        "supportsMultiAgent": true,
                                        "retirementAt": "2027-06-01T00:00:00Z",
                                        "upgradeTargetSlug": "model-v2",
                                        "optionDescriptors": [
                                            [
                                                "id": "reasoningEffort",
                                                "label": "Reasoning",
                                                "type": "select",
                                                "role": "reasoning",
                                                "options": [
                                                    ["id": "low", "label": "Low"],
                                                    ["id": "medium", "label": "Medium", "isDefault": true],
                                                    ["id": "ultrathink", "label": "Ultrathink"],
                                                    ["id": "persistent", "label": "Persistent"],
                                                ],
                                                "promptInjectedValues": ["ultrathink"],
                                            ],
                                            [
                                                "id": "fastMode",
                                                "label": "Fast Mode",
                                                "type": "boolean",
                                                "currentValue": false,
                                            ],
                                        ],
                                    ],
                                ],
                                [
                                    "slug": "model-explicit-empty",
                                    "name": "Model No Efforts",
                                    "capabilities": [
                                        "supportsReasoning": true,
                                        "optionDescriptors": [],
                                    ],
                                ],
                            ],
                        ],
                    ],
                ],
            ],
            environmentID: "mac-studio"
        )
        let env = try XCTUnwrap(store.liveModelsByEnvironment()["mac-studio"])
        XCTAssertEqual(env.models.count, 2)
        let rich = env.models[0]
        XCTAssertEqual(rich.capabilities.contextLabel, "1M")
        XCTAssertEqual(rich.capabilities.maxOutputLabel, "64K")
        XCTAssertEqual(rich.capabilities.modalities, ["image", "video", "audio", "pdf"])
        XCTAssertTrue(rich.capabilities.hasReasoning)
        XCTAssertTrue(rich.capabilities.hasFast)
        XCTAssertTrue(rich.capabilities.hasWebSearch)
        XCTAssertTrue(rich.capabilities.hasMultiAgent)
        XCTAssertTrue(rich.capabilities.isRetiring)
        XCTAssertEqual(rich.capabilities.upgradeTargetSlug, "model-v2")
        XCTAssertEqual(rich.capabilities.effortOptions.map(\.id), ["low", "medium"])
        XCTAssertEqual(rich.capabilities.defaultEffortID, "medium")

        let richTraits = try XCTUnwrap(env.traits[rich.selectionKey])
        XCTAssertEqual(richTraits.effortLevels, [.low, .medium], "must derive exact efforts, not blanket allCases")
        XCTAssertEqual(richTraits.defaultEffort, .medium)

        let emptyModel = env.models[1]
        let emptyTraits = try XCTUnwrap(env.traits[emptyModel.selectionKey])
        XCTAssertEqual(emptyTraits.effortLevels, [], "explicit empty optionDescriptors must not fall back to allCases")
        XCTAssertNil(emptyTraits.defaultEffort)

        let pickerState = ComposerPickerState(
            models: env.models,
            config: ComposerConfiguration(modelID: rich.id, modelLabel: rich.displayName, providerInstanceID: "codex"),
            traits: env.traits,
            stage: .models
        )
        try assertRenders(
            ComposerModelStageView(state: .constant(pickerState), onCollapse: nil, onClose: {})
                .frame(width: 390, height: 640)
                .background(ThreadRNFeedStyle.threadCanvas(for: .light).color),
            palette: .light,
            evidenceName: "ios-model-picker-capabilities-light"
        )
        try assertRenders(
            ComposerModelStageView(state: .constant(pickerState), onCollapse: nil, onClose: {})
                .frame(width: 390, height: 640)
                .background(ThreadRNFeedStyle.threadCanvas(for: .dark).color),
            palette: .dark,
            evidenceName: "ios-model-picker-capabilities-dark"
        )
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

    // MARK: - Render helper

    private func assertRenders<V: View>(
        _ view: V,
        palette: GoatColorPalette = .light,
        evidenceName: String? = nil,
        file: StaticString = #filePath,
        line: UInt = #line
    ) throws {
        let content = view
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, ThreadRNFeedStyle.isDark(palette) ? .dark : .light)
        let scale: CGFloat = evidenceName == nil ? 1 : 2
        let image = try XCTUnwrap(paritySnapshot(content, scale: scale), file: file, line: line)
        if let evidenceName, let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
            let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-\(evidenceName).png")
            let dest = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil), file: file, line: line)
            CGImageDestinationAddImage(dest, image, nil)
            XCTAssertTrue(CGImageDestinationFinalize(dest), file: file, line: line)
        }
    }
}

private final class LockedFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Bool

    init(_ value: Bool) { self.value = value }
    func get() -> Bool { lock.withLock { value } }
    func set(_ next: Bool) { lock.withLock { value = next } }
}
