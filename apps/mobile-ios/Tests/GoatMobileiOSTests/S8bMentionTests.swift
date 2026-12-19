import XCTest
@testable import GoatMobileiOSCore

/// P5B2-03: composer @ mentions through lane 12B's trigger engine (RN ThreadComposer.tsx:209,381).
final class S8bMentionTests: XCTestCase {
    private let tokens = FileSearchMatchItem(
        path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
        name: "GoatTokens.swift",
        kind: .file,
        score: 90
    )

    func testFileCandidatesCarryNameParentAndALinkInsertion() {
        let candidate = ComposerMentionSource.fileCandidates([tokens])[0]
        XCTAssertEqual(candidate.kind, .file)
        XCTAssertEqual(candidate.title, "GoatTokens.swift")
        XCTAssertEqual(candidate.subtitle, "apps/mobile-ios/Sources/DesignSystem")
        XCTAssertEqual(candidate.action, .insert("[GoatTokens.swift](apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift)"))
    }

    func testBareMentionHidesCategoriesWithoutANativeSource() throws {
        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "@", cursorUTF16: 1))
        let ids = ComposerMentionSource.rows(trigger: trigger, candidates: []).map(\.id)
        XCTAssertTrue(ids.contains("category:file"))
        XCTAssertFalse(ids.contains("category:skill") || ids.contains("category:app") || ids.contains("category:thread"))
    }

    func testTypedMentionRanksFilesUnderFilesAndFolders() throws {
        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "look at @goatto", cursorUTF16: 15))
        XCTAssertEqual(ComposerMentionSource.fileQuery(for: trigger), "goatto")
        let rows = ComposerMentionSource.rows(trigger: trigger, candidates: ComposerMentionSource.fileCandidates([tokens]))
        XCTAssertEqual(rows.first?.title, "GoatTokens.swift")
        XCTAssertEqual(rows.first?.section, "Files & folders")
    }

    func testTriggerAndInsertionUseUTF16CaretWithHangulAndEmoji() throws {
        let text = "안녕 😀 @Goa 다음"
        let caret = ("안녕 😀 @Goa" as NSString).length
        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: text, cursorUTF16: caret))
        XCTAssertEqual(trigger.query, "Goa")
        let candidate = ComposerMentionSource.fileCandidates([tokens])[0]
        let applied = applyComposerTriggerAction(candidate.action, trigger: trigger, text: text)
        XCTAssertTrue(applied.text.hasPrefix("안녕 😀 [GoatTokens.swift](apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift)"))
        XCTAssertTrue(applied.text.hasSuffix("다음"))
        let expectedCaret = ("안녕 😀 [GoatTokens.swift](apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift) " as NSString).length
        XCTAssertEqual(applied.cursorUTF16, expectedCaret)
    }

    func testPreviewFileSearchFeedsCandidates() async throws {
        let matches = try await PreviewGoatCoreClient().searchFiles(threadID: "thr-ios-scaffold", query: "Goat", limit: 20)
        XCTAssertFalse(ComposerMentionSource.fileCandidates(matches).isEmpty)
    }

    func testComposerMountsLane12BMenuForMentions() throws {
        let source = try ComposerSourceScan.composerSources()
        XCTAssertTrue(source.contains("ComposerTriggerMenuView("))
        XCTAssertTrue(source.contains("ComposerMentionMenu("))
        XCTAssertTrue(source.contains("textViewDidChangeSelection"))
    }
}
