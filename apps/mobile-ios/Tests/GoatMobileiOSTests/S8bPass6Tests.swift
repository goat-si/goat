import XCTest
@testable import GoatMobileiOSCore

/// iOS parity pass 6 on #6567: P6G3-08 (the bare-@ Files row lists files at once), P6G3-09 (a failing file search
/// shows its error with Retry, never "No matching mentions"), P6G3-07 (/side refusal copy and local-command parsing).
@MainActor
final class S8bPass6Tests: XCTestCase {
    private let tokens = FileSearchMatchItem(path: "Sources/GoatTokens.swift", name: "GoatTokens.swift", kind: .file, score: 90)

    private final class SearchSpy: @unchecked Sendable {
        let lock = NSLock()
        var queries: [String] = []
        var failure: (any Error)?
        var result: [FileSearchMatchItem] = []

        func search(_ query: String) throws -> [FileSearchMatchItem] {
            try lock.withLock {
                queries.append(query)
                if let failure { throw failure }
                return result
            }
        }
    }

    private func trigger(_ text: String) throws -> ComposerTrigger {
        try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: text, cursorUTF16: (text as NSString).length))
    }

    // MARK: P6G3-08

    func testFilePrefixSearchesWithAnEmptyQueryAndBareAtDoesNot() throws {
        // RN searches as soon as the prefix is file (use-composer-command-menu.ts:575-582, 615-620).
        XCTAssertEqual(ComposerMentionSource.fileSearchQuery(for: try trigger("@file:")), "")
        XCTAssertEqual(ComposerMentionSource.fileSearchQuery(for: try trigger("see @file:Goat")), "Goat")
        XCTAssertEqual(ComposerMentionSource.fileSearchQuery(for: try trigger("see @Goat")), "Goat")
        XCTAssertNil(ComposerMentionSource.fileSearchQuery(for: try trigger("@")), "bare @ shows the categories, no search")
        XCTAssertNil(ComposerMentionSource.fileSearchQuery(for: try trigger("@skill:x")))
    }

    func testTappingTheFilesCategoryListsWorkspaceFiles() async throws {
        let bare = try trigger("@")
        let filesRow = try XCTUnwrap(ComposerMentionSource.rows(trigger: bare, candidates: []).first { $0.id == "category:file" })
        let applied = applyComposerTriggerAction(filesRow.action, trigger: bare, text: "@")
        XCTAssertEqual(applied.text, "@file:")

        let spy = SearchSpy()
        spy.result = [tokens]
        let search = ComposerMentionSearch { try spy.search($0) }
        let fileTrigger = try trigger(applied.text)
        await search.load(ComposerMentionSource.fileSearchQuery(for: fileTrigger))
        XCTAssertEqual(spy.queries, [""], "the empty file query reaches the host")
        let rows = ComposerMentionSource.rows(trigger: fileTrigger, candidates: search.candidates)
        XCTAssertEqual(rows.map(\.title), ["GoatTokens.swift"], "the Files row is no longer a dead end")
    }

    // MARK: P6G3-09

    func testFailingSearchShowsTheErrorWithRetry() async throws {
        let spy = SearchSpy()
        spy.failure = GoatCoreError.rpcFailure(message: "Search is not available on this host.")
        let search = ComposerMentionSearch { try spy.search($0) }
        let fileTrigger = try trigger("@Goat")
        await search.load("Goat")
        XCTAssertTrue(search.candidates.isEmpty)
        XCTAssertEqual(search.errorMessage, "Search is not available on this host.")
        XCTAssertEqual(search.emptyMessage(for: fileTrigger), "Search is not available on this host.")
        XCTAssertTrue(search.canRetry)

        spy.failure = nil
        spy.result = [tokens]
        await search.retry()
        XCTAssertEqual(spy.queries, ["Goat", "Goat"], "Retry runs the same search again")
        XCTAssertNil(search.errorMessage)
        XCTAssertEqual(search.candidates.count, 1)
    }

    func testUnattachedClientReadsAsNotAttached() async throws {
        let client = UnconfiguredGoatCoreClient()
        let search = ComposerMentionSearch { try await client.searchFiles(threadID: "thr-1", query: $0, limit: 20) }
        await search.load("Goat")
        let message = try XCTUnwrap(search.errorMessage)
        XCTAssertTrue(message.contains("not attached"), message)
        XCTAssertNotEqual(search.emptyMessage(for: try trigger("@Goat")), "No matching mentions for \"@Goat\".")
    }

    func testBareAtClearsAnEarlierError() async throws {
        let spy = SearchSpy()
        spy.failure = GoatCoreError.rpcFailure(message: "boom")
        let search = ComposerMentionSearch { try spy.search($0) }
        await search.load("x")
        await search.load(nil)
        XCTAssertNil(search.errorMessage)
        XCTAssertFalse(search.canRetry)
    }

    // MARK: P6G3-07

    func testLocalCommandUsesTheSideChatParser() {
        // RN sideChatCommand.ts:5-8: case-insensitive, prompt after any whitespace.
        XCTAssertTrue(ComposerLocalCommand.isLocal("/SIDE hi"))
        XCTAssertTrue(ComposerLocalCommand.isLocal("/side\nhi"))
        XCTAssertTrue(ComposerLocalCommand.isLocal("  /btw  "))
        XCTAssertFalse(ComposerLocalCommand.isLocal("/sidecar"))
        XCTAssertFalse(ComposerLocalCommand.isLocal("hello /side"))
    }

    func testSideWithoutAnOpenerExplainsTheRefusal() async {
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: nil, client: PreviewGoatCoreClient().settlingPendingQuestions())
        await vm.load()
        vm.canOpenSideChat = false
        vm.draftText = "/side what changed?"
        await vm.sendDraft()
        XCTAssertEqual(vm.sideChatAlert?.title, "Side chat unavailable")
        XCTAssertFalse(vm.sideChatAlert?.message.isEmpty ?? true, "the refusal says why")
        XCTAssertEqual(vm.draftText, "/side what changed?", "nothing is sent into the parent thread")
    }
}
