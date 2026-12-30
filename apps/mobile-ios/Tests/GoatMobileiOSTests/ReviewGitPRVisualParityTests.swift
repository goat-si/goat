import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ReviewGitPRVisualParityTests: XCTestCase {
    private let thread = GoatThreadRef(environmentId: "env-local", threadId: "thr-visual-parity")

    // MARK: - 1. Thread Review Header (+0 · -0), Icons, and Menu Headers

    func testEmptyWorkingTreeSectionFormatsZeroDiffSubtitle() async {
        let client = PreviewGoatCoreClient()
        let emptyWorkingTree = ThreadReviewSectionPayload(
            id: "git:working-tree",
            kind: .workingTree,
            title: "Working tree",
            subtitle: "Staged, unstaged, and untracked files",
            diff: "",
            files: []
        )
        client.configurePreviewReviewSections([emptyWorkingTree], for: thread.threadId)
        let prefs = SettingsPreferences(storage: MemoryPreferenceStorage())

        let vm = ThreadReviewViewModel(
            thread: thread,
            client: client,
            preferences: prefs,
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await vm.load()

        XCTAssertEqual(vm.headerTitle, "Working tree")
        XCTAssertEqual(vm.headerSubtitle, "+0 · -0")
        XCTAssertEqual(vm.visibleParsedDiff, .empty)
    }

    func testEmptyWorkingTreeWithoutFilesArrayStillFormatsZeroDiffSubtitle() async {
        let client = PreviewGoatCoreClient()
        let emptyWorkingTree = ThreadReviewSectionPayload(
            id: "git:working-tree",
            kind: .workingTree,
            title: "Working tree",
            subtitle: "Staged, unstaged, and untracked files",
            diff: nil,
            files: nil
        )
        client.configurePreviewReviewSections([emptyWorkingTree], for: thread.threadId)
        let prefs = SettingsPreferences(storage: MemoryPreferenceStorage())

        let vm = ThreadReviewViewModel(
            thread: thread,
            client: client,
            preferences: prefs,
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await vm.load()

        XCTAssertEqual(vm.headerTitle, "Working tree")
        XCTAssertEqual(vm.headerSubtitle, "+0 · -0")
    }
}
