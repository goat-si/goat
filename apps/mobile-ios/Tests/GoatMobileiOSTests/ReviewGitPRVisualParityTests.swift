import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ReviewGitPRVisualParityTests: XCTestCase {
    private let thread = GoatThreadRef(environmentId: "env-local", threadId: "thr-visual-parity")

    private func sourcesRoot() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)
    }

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

    func testThreadReviewScreenUsesCanonicalGitSymbolAndTitledMenus() throws {
        let source = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Features/DevTools/Diff/ThreadReviewScreen.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(
            source.contains("arrow.triangle.branch"),
            "ThreadReviewScreen must use RN's point.topleft.down.curvedto.point.bottomright.up symbol"
        )
        XCTAssertTrue(source.contains("point.topleft.down.curvedto.point.bottomright.up"))
        XCTAssertTrue(source.contains("Section(GoatL10n.sourceText(\"Git controls\"))"))
        XCTAssertTrue(source.contains("Section(GoatL10n.sourceText(\"Select diff\"))"))
        XCTAssertTrue(source.contains("ToolbarItemGroup(placement: trailingToolbarPlacement)"))
    }

    // MARK: - 2. Git Sheets Visual Parity (Overview, Branches, Commit, Confirm)

    func testGitOverviewMatchesBorderlessHairlineFreeGroupedCard() throws {
        let source = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Features/Git/GitOverviewSheetView.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(
            source.contains("rowHairline"),
            "GitOverviewSheetView must match RN GitOverview--sheet-default without internal row hairlines"
        )
        XCTAssertTrue(source.contains("RoundedRectangle(cornerRadius: 24, style: .continuous)"))
        XCTAssertTrue(source.contains("Text(GitL10n.worktree(locale: effectiveLocale))"))
        XCTAssertEqual(GitL10n.worktree(locale: Locale(identifier: "en")), "Worktree")
        XCTAssertTrue(source.contains("struct GitSheetActionButton"))
    }

    func testGitBranchesAndCommitUseBorderlessTonalSheetActionButtons() throws {
        let branchesSource = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Features/Git/GitBranchesSheetView.swift"),
            encoding: .utf8
        )
        let commitSource = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Features/Git/GitCommitSheetView.swift"),
            encoding: .utf8
        )
        let confirmSource = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Features/Git/GitConfirmSheetView.swift"),
            encoding: .utf8
        )

        XCTAssertTrue(branchesSource.contains("GitSheetActionButton"))
        XCTAssertFalse(branchesSource.contains("GoatPrimaryButton("))
        XCTAssertTrue(commitSource.contains("GitSheetActionButton"))
        XCTAssertTrue(commitSource.contains("tone: .text"))
        XCTAssertFalse(commitSource.contains("GoatPrimaryButton("))
        XCTAssertFalse(commitSource.contains("GoatSecondaryButton("))
        XCTAssertTrue(confirmSource.contains("GitSheetActionButton"))
    }

    // MARK: - 3. Pull Requests Filter Chips & Plain Empty State Parity

    func testPullRequestFiltersChipOmitsTrailingChevronWhenLeadingIconPresent() {
        let filtersChip = PullRequestFilterMenuChipLabel(
            title: "Filters",
            leadingSystemImage: "line.3.horizontal.decrease",
            isActive: false
        )
        let viewsChip = PullRequestFilterMenuChipLabel(title: "Views", isActive: false)
        let stateChip = PullRequestFilterMenuChipLabel(title: "Open", isActive: false)

        XCTAssertFalse(filtersChip.showsTrailingChevron)
        XCTAssertTrue(viewsChip.showsTrailingChevron)
        XCTAssertTrue(stateChip.showsTrailingChevron)
    }

    func testPullRequestsEmptyViewUsesPlainIconlessLayoutAndDrawerSearchable() throws {
        let viewSource = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Features/PRs/PullRequestsView.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(
            viewSource.contains("GoatEmptyStateView("),
            "PullRequestsView empty state must match RN plain iconless layout (PullRequests--empty-no-remote)"
        )
        XCTAssertTrue(viewSource.contains(".navigationBarDrawer(displayMode: .automatic)"))
    }
}
