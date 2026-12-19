import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S12PullRequestsPass14Tests: XCTestCase {
    private func sourcesRoot() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)
    }

    /// P14C-05: PR list & Thread linked PR context menus title with `#number · repository` (RN `PullRequestListRow.tsx:68`, `LinkedPullRequestList.tsx:171`),
    /// while row headers keep `{repository} #{number}` (RN `PullRequestListRow.tsx:113`, `LinkedPullRequestList.tsx:116-119`).
    func testPullRequestAndLinkedRowContextMenusUseTargetSubtitle() throws {
        let root = sourcesRoot()
        let listComponents = try String(
            contentsOf: root.appendingPathComponent("Features/PullRequests/PullRequestsComponents.swift"),
            encoding: .utf8
        )
        let linkedSheet = try String(
            contentsOf: root.appendingPathComponent("Features/PullRequests/ThreadPullRequestsSheetView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(
            listComponents.contains("Section(PullRequestNumberFormatting.targetSubtitle(number: entry.number, repository: entry.repository))")
        )
        XCTAssertTrue(
            linkedSheet.contains("Section(PullRequestNumberFormatting.targetSubtitle(number: link.number, repository: link.repository))")
        )
    }

    /// P14C-06: Stack card rows show layer title (or headBranch) as title and `#number · i of n` as detail (RN `PullRequestStackCard.tsx:68-73`).
    func testStackCardRowShowsLayerTitleAndPositionDetail() throws {
        XCTAssertEqual(
            PullRequestNumberFormatting.stackLayerPrimaryTitle(title: "Thread chrome & Git menu", headBranch: "feat/chrome"),
            "Thread chrome & Git menu"
        )
        XCTAssertEqual(
            PullRequestNumberFormatting.stackLayerPrimaryTitle(title: nil, headBranch: "feat/chrome"),
            "feat/chrome"
        )
        XCTAssertEqual(
            PullRequestNumberFormatting.stackLayerDetail(number: 6528, position: 2, total: 3),
            "#6528 \u{00B7} 2 of 3"
        )
        let overview = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Features/PullRequests/PullRequestOverviewContentView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(overview.contains("PullRequestNumberFormatting.stackLayerPrimaryTitle(title: layer.title, headBranch: layer.headBranch)"))
        XCTAssertTrue(overview.contains("PullRequestNumberFormatting.stackLayerDetail(number: layer.number, position: index + 1, total: stack.layers.count)"))
        XCTAssertTrue(overview.contains("PullRequestNumberFormatting.stackLayerStatusLabel(state: layer.state, isDraft: layer.isDraft)"))
    }

    /// P15B-04: Non-current stack layers display their trailing status label (`Open`, `Draft`, `Merged`, `Closed`, RN `PullRequestStackCard.tsx:72`).
    func testStackLayerStatusLabelCoversAllStates() {
        XCTAssertEqual(PullRequestNumberFormatting.stackLayerStatusLabel(state: .open, isDraft: false), "Open")
        XCTAssertEqual(PullRequestNumberFormatting.stackLayerStatusLabel(state: .open, isDraft: true), "Draft")
        XCTAssertEqual(PullRequestNumberFormatting.stackLayerStatusLabel(state: .draft, isDraft: false), "Draft")
        XCTAssertEqual(PullRequestNumberFormatting.stackLayerStatusLabel(state: .merged, isDraft: false), "Merged")
        XCTAssertEqual(PullRequestNumberFormatting.stackLayerStatusLabel(state: .closed, isDraft: false), "Closed")
    }

    /// P14C-07: Submit review sheet subtitle falls back to `#number · repository` when `headSHA` is missing (RN `PullRequestReviewSheet.tsx:148`).
    func testSubmitReviewSubtitleFallsBackToRepositoryWhenHeadSHAMissing() {
        XCTAssertEqual(
            PRReviewRules.reviewSubtitle(number: 6599, headSHA: nil, repository: "goat-si/goat"),
            "#6599 \u{00B7} goat-si/goat"
        )
        XCTAssertEqual(
            PRReviewRules.reviewSubtitle(number: 6599, headSHA: "", repository: "goat-si/goat"),
            "#6599 \u{00B7} goat-si/goat"
        )
        XCTAssertEqual(
            PRReviewRules.reviewSubtitle(number: 6599, headSHA: "4f1c2a9e", repository: "goat-si/goat"),
            "#6599 \u{00B7} reviewing 4f1c2a9"
        )
    }

    /// P10O1-05: Conflicting PR shows `"Resolve conflicts to merge"` (RN `pullRequestActions.ts:146-147`) instead of `"Merge (<method>)"`.
    func testConflictingPullRequestShowsResolveConflictsToMergeLabel() {
        let conflicting = PullRequestMergeButtonPresentation.resolve(
            mergeability: .conflicting,
            autoMergeMethod: nil,
            method: .squash,
            stackCount: 1
        )
        XCTAssertEqual(conflicting.title, "Resolve conflicts to merge")
        XCTAssertEqual(conflicting.systemImage, "exclamationmark.triangle.fill")

        // Conflicts also take precedence over pending auto-merge (matching RN `mergeControlStatus`).
        let conflictingWithAutoMerge = PullRequestMergeButtonPresentation.resolve(
            mergeability: .conflicting,
            autoMergeMethod: .squash,
            method: .squash,
            stackCount: 1
        )
        XCTAssertEqual(conflictingWithAutoMerge.title, "Resolve conflicts to merge")

        let autoMerge = PullRequestMergeButtonPresentation.resolve(
            mergeability: .mergeable,
            autoMergeMethod: .squash,
            method: .squash,
            stackCount: 1
        )
        XCTAssertEqual(autoMerge.title, "Auto-merge pending (Squash)")
        XCTAssertEqual(autoMerge.systemImage, "clock")

        let stacked = PullRequestMergeButtonPresentation.resolve(
            mergeability: .mergeable,
            autoMergeMethod: nil,
            method: .squash,
            stackCount: 2
        )
        XCTAssertEqual(stacked.title, "Squash stack (2)")
        XCTAssertEqual(stacked.systemImage, "arrow.triangle.merge")
    }
}
