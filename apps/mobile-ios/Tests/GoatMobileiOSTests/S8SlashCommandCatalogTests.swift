import XCTest
@testable import GoatMobileiOSCore

/// TICKET-09: the composer `/` catalog order, gates, ranking and actions (RN `use-composer-command-menu.ts:155-313`).
final class S8SlashCommandCatalogTests: XCTestCase {
    private func fullContext() -> ComposerSlashContext {
        var context = ComposerSlashContext()
        context.canOpenStatus = true
        context.canOpenBoard = true
        context.sideChatAllowed = true
        context.offersFork = true
        context.canClear = true
        context.providerCommands = [
            ComposerProviderSlashCommand(name: "compact", description: "Summarize"),
            ComposerProviderSlashCommand(name: "clear", description: "Provider clear"),
            ComposerProviderSlashCommand(name: "board", description: "Provider board"),
            ComposerProviderSlashCommand(name: "review", description: "Review the current changes"),
        ]
        return context
    }

    func testEmptyQueryOrderPutsModelAndStatusFirstThenGatedBuiltInsThenProviderCommands() {
        let names = ComposerSlashCommandCatalog.commands(fullContext()).map(\.name)
        XCTAssertEqual(names, ["model", "status", "board", "side", "btw", "fork", "clear", "compact", "review"])
        let rows = ComposerSlashCommandCatalog.commands(fullContext())
        XCTAssertEqual(rows.first { $0.name == "model" }?.description, "Switch model")
        XCTAssertEqual(rows.first { $0.name == "status" }?.description, "Show session status")
        XCTAssertEqual(rows.first { $0.name == "board" }?.description, "Open the board")
        XCTAssertEqual(rows.first { $0.name == "side" }?.description, "Ask a side question")
        XCTAssertEqual(rows.first { $0.name == "btw" }?.description, "Same as /side")
        XCTAssertEqual(rows.first { $0.name == "fork" }?.description, "Fork this thread")
        XCTAssertEqual(rows.first { $0.name == "clear" }?.description, "Clear context and start a fresh session")
    }

    func testGatesHidePlanWhileFlagOffAndMessageStartOnlyCommandsMidDraft() {
        var context = fullContext()
        context.providerOffersPlan = true
        XCTAssertFalse(ComposerPlanMode.isEnabled)
        XCTAssertFalse(ComposerSlashCommandCatalog.commands(context).contains { $0.name == "plan" || $0.name == "default" })

        context.atMessageStart = false
        let names = ComposerSlashCommandCatalog.commands(context).map(\.name)
        XCTAssertFalse(names.contains("side") || names.contains("btw") || names.contains("fork"))
        XCTAssertEqual(names, ["model", "status", "board"], "Mid-message only GOAT commands remain; providers expand at message start")

        var bare = ComposerSlashContext()
        bare.providerCommands = [ComposerProviderSlashCommand(name: "compact", description: "Summarize")]
        bare.hasCompactableConversation = false
        XCTAssertEqual(ComposerSlashCommandCatalog.commands(bare).map(\.name), ["model"])
    }

    func testQueryRankingUsesNameThenWeightedDescription() {
        let context = fullContext()
        XCTAssertEqual(ComposerSlashCommandCatalog.matches(context, query: "mo").first?.name, "model")
        XCTAssertEqual(ComposerSlashCommandCatalog.matches(context, query: "/rev").first?.name, "review")
        XCTAssertEqual(ComposerSlashCommandCatalog.score(name: "model", description: "", query: "model"), 1.0)
        XCTAssertEqual(ComposerSlashCommandCatalog.score(name: "model", description: "", query: "mod"), 0.92)
        let viaDescription = ComposerSlashCommandCatalog.score(name: "clear", description: "Clear context and start a fresh session", query: "fresh")
        XCTAssertEqual(viaDescription ?? 0, 0.82 * 0.45, accuracy: 0.0001)
        XCTAssertNil(ComposerSlashCommandCatalog.score(name: "fork", description: "Fork this thread", query: "z"))
        XCTAssertEqual(ComposerSlashCommandCatalog.score(name: "리뷰", description: "", query: "ㄹㅂ"), 0.92)
    }

    @MainActor
    func testViewModelSlashActionsAndNoFixtureRows() async throws {
        let client = PreviewGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()

        vm.draftText = "Please inspect @rev"
        XCTAssertEqual(vm.activeAutocompleteToken?.trigger, .mention)
        XCTAssertTrue(vm.autocompleteSuggestions.isEmpty, "@ rows belong to lane 12B; no fixture rows ship")

        vm.draftText = "/mo"
        XCTAssertEqual(vm.autocompleteSuggestions.first?.title, "/model")
        vm.applyAutocompleteItem(vm.autocompleteSuggestions[0])
        XCTAssertEqual(vm.draftText, "")
        XCTAssertTrue(vm.isModelPickerPresented)

        vm.isModelPickerPresented = false
        vm.draftText = "/rev"
        XCTAssertEqual(vm.autocompleteSuggestions.first?.title, "/review")
        vm.applyAutocompleteItem(vm.autocompleteSuggestions[0])
        XCTAssertEqual(vm.draftText, "/review ")

        let fixtures = try String(
            contentsOf: URL(fileURLWithPath: #filePath)
                .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
                .appendingPathComponent("Sources/Protocols/PreviewGoatCoreFixtures.swift"),
            encoding: .utf8
        )
        for fixture in ["@reviewer", "@GoatTokens.swift", "@goat\"", "sampleAutocompleteItems"] {
            XCTAssertFalse(fixtures.contains(fixture), "Fixture row \(fixture) must not ship")
        }
    }

    // MARK: P8B1-05

    @MainActor
    func testP8B105DetectsAndAppliesSlashCommandsAtUTF16Caret() async throws {
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient())
        vm.canOpenSideChat = true
        await vm.load()

        // Mid-message slash with Hangul + emoji keeps message-start-only commands hidden.
        vm.draftText = "안녕 😀 / 다음"
        let bareMidCaret = ("안녕 😀 /" as NSString).length
        let bareMidContext = vm.slashContext(
            canOpenStatus: true,
            canOpenBoard: true,
            offersFork: true,
            canClear: true,
            cursorUTF16: bareMidCaret
        )
        XCTAssertFalse(bareMidContext.atMessageStart)
        XCTAssertEqual(
            vm.slashSuggestions(bareMidContext, cursorUTF16: bareMidCaret).map(\.name),
            ["model", "status", "board"]
        )

        // Picking /model mid-message clears only the token at the caret and returns the new UTF-16 caret.
        vm.draftText = "안녕 😀 /mo 다음"
        let midCaret = ("안녕 😀 /mo" as NSString).length
        let midContext = vm.slashContext(
            canOpenStatus: true,
            canOpenBoard: true,
            offersFork: true,
            canClear: true,
            cursorUTF16: midCaret
        )
        let midMatches = vm.slashSuggestions(midContext, cursorUTF16: midCaret)
        XCTAssertEqual(midMatches.map(\.name), ["model"])
        let modelCommand = try XCTUnwrap(midMatches.first)
        let midApplied = vm.applySlashCommand(modelCommand, cursorUTF16: midCaret)
        XCTAssertEqual(vm.draftText, "안녕 😀 다음")
        XCTAssertEqual(midApplied.cursorUTF16, ("안녕 😀 " as NSString).length)
        XCTAssertTrue(vm.isModelPickerPresented)

        // Start-of-message slash with trailing text still qualifies for message-start provider commands.
        vm.isModelPickerPresented = false
        vm.draftText = "/rev later words"
        let startCaret = ("/rev" as NSString).length
        let startContext = vm.slashContext(
            canOpenStatus: false,
            canOpenBoard: false,
            offersFork: true,
            canClear: true,
            cursorUTF16: startCaret
        )
        XCTAssertTrue(startContext.atMessageStart)
        let startMatches = vm.slashSuggestions(startContext, cursorUTF16: startCaret)
        XCTAssertEqual(startMatches.first?.name, "review")
        let reviewCommand = try XCTUnwrap(startMatches.first)
        let startApplied = vm.applySlashCommand(reviewCommand, cursorUTF16: startCaret)
        XCTAssertEqual(vm.draftText, "/review later words")
        XCTAssertEqual(startApplied.cursorUTF16, ("/review " as NSString).length)

        // A file path token never triggers slash suggestions even when the caret sits before the second slash.
        vm.draftText = "check /Users/jun/file"
        let pathCaret = ("check /Users" as NSString).length
        let pathContext = vm.slashContext(
            canOpenStatus: true,
            canOpenBoard: true,
            offersFork: true,
            canClear: true,
            cursorUTF16: pathCaret
        )
        XCTAssertTrue(vm.slashSuggestions(pathContext, cursorUTF16: pathCaret).isEmpty)
    }

    func testP8B105SlashMenuUsesComposerTriggerMenuViewAndRemovesAutocompletePanel() throws {
        let source = try ComposerSourceScan.composerSources()
        XCTAssertFalse(
            source.contains("ComposerAutocompletePanel"),
            "ComposerAutocompletePanel must be removed once / uses ComposerTriggerMenuView"
        )
        XCTAssertTrue(
            source.contains("ComposerSlashMenu("),
            "ThreadComposerBarView must mount ComposerSlashMenu"
        )
        XCTAssertTrue(
            source.contains("kind: .slashCommand"),
            "ComposerSlashMenu must render through ComposerTriggerMenuView with .slashCommand"
        )
        let panelURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Thread/ComposerAutocompletePanel.swift")
        XCTAssertFalse(FileManager.default.fileExists(atPath: panelURL.path), "ComposerAutocompletePanel.swift must be removed")
    }
}
