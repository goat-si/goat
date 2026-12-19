import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

/// Opt-in headless 2x Light and Dark PNG renders of every Lane S12 Pull Requests screen & state for PR evidence.
/// Run on an Xcode Mac with:
/// `cd apps/mobile-ios && GOAT_SNAPSHOT_DIR=/tmp/s12-pr-evidence swift test --filter S12PullRequestsSnapshotTests`
/// Without `GOAT_SNAPSHOT_DIR`, the test skips and writes nothing.
@MainActor
final class S12PullRequestsSnapshotTests: XCTestCase {
    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write Lane S12 Pull Requests evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    func testWriteS12PullRequestsHeadlessSnapshots() async throws {
        let directory = try outputDirectory()
        let client = PreviewGoatCoreClient()
        let preferences = PullRequestPreferencesStore(
            storage: MemoryPullRequestStorage(),
            settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        let coordinator = PullRequestCoordinatorStore(client: client, preferences: preferences)
        let target = GoatPullRequestTarget(
            environmentId: "mac-studio",
            projectId: "proj-goat",
            repository: "goat-si/goat",
            number: 6528
        )

        // 1. PR List (loaded)
        let listVM = PullRequestsViewModel(coordinator: coordinator)
        await listVM.load()

        // 2. PR Detail (Overview with ready 2-layer stacked merge, Guide, Activity) + Draft-in-stack PR (#6540)
        let detailVM = PullRequestDetailViewModel(target: target, coordinator: coordinator)
        await detailVM.loadAll()

        let draftTarget = GoatPullRequestTarget(
            environmentId: "cc-linux-01",
            projectId: "proj-pen",
            repository: "goat-si/pen",
            number: 6540
        )
        let draftDetailVM = PullRequestDetailViewModel(target: draftTarget, coordinator: coordinator)
        await draftDetailVM.loadAll()

        // 3. Guide stop + diff
        let guideEnvelope = try await client.loadPullRequestReviewGuide(target: target)
        let diffPage = try await client.loadPullRequestDiff(target: target, commit: nil, cursor: nil)
        let viewedPaths = try await client.loadPullRequestFilesViewed(target: target)
        let activity = try await client.loadPullRequestActivity(target: target)
        let reviewerCandidates = try await client.loadPullRequestReviewerCandidates(target: target, query: nil)
        let labelCandidates = try await client.loadPullRequestLabelCandidates(target: target)
        let threadLinks = try await client.loadThreadLinkedPullRequests(
            thread: GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")
        )

        // 4. Inline review diff (12E + word wrap / viewed)
        let reviewVM = PRInlineReviewViewModel(
            prID: target.storageKey,
            service: GoatCorePRInlineReviewService(client: client, target: target)
        )
        await reviewVM.load()
        reviewVM.longPressLine(path: "apps/mobile-ios/Sources/Features/Inbox/InboxViewModel.swift", lineIndex: 2)

        let guideStopParams = GoatPullRequestGuideStopParams(
            target: target,
            position: 0,
            guideHeadSha: guideEnvelope.guide?.headSha ?? target.repository,
            guideGeneratedAt: guideEnvelope.guide?.generatedAt ?? ""
        )

        var written: [String] = []
        for (theme, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let shots: [(String, AnyView)] = [
                ("s12-pr-list", AnyView(PullRequestsListContentView(viewModel: listVM))),
                ("s12-pr-filter-search", AnyView(PullRequestFilterSearchContentView(
                    kind: .labels,
                    choices: ["ios", "parity", "bug", "design", "docs"],
                    selectedValues: ["ios", "parity"],
                    labelColorsByLowercasedName: ["ios": "0E8A16", "parity": "5319E7", "bug": "D73A4A", "design": "FBCA04", "docs": "1D76DB"],
                    isLoading: false,
                    hasError: false,
                    query: .constant(""),
                    onSelect: { _ in }
                ))),
                ("s12-thread-pull-requests", AnyView(ThreadPullRequestsContentView(links: threadLinks))),
                ("s12-pr-overview", AnyView(PullRequestOverviewContentView(viewModel: detailVM))),
                ("s12-pr-draft-stack-overview", AnyView(PullRequestOverviewContentView(viewModel: draftDetailVM))),
                ("s12-pr-activity", AnyView(PullRequestActivityContentView(viewModel: detailVM))),
                ("s12-pr-guide-outline", AnyView(PullRequestGuideTabContentView(
                    target: target,
                    coordinator: coordinator,
                    envelope: guideEnvelope,
                    isBusy: false,
                    errorMessage: nil,
                    onRefresh: {},
                    onGenerate: {}
                ))),
                ("s12-pr-guide-stop", AnyView(PullRequestGuideStopContentView(
                    target: target,
                    params: guideStopParams,
                    envelope: guideEnvelope,
                    diffFiles: diffPage.files
                ))),
                ("s12-pr-files-sheet", AnyView(PullRequestFilesSheetContentView(
                    files: diffPage.files,
                    viewedPaths: viewedPaths,
                    supportsViewed: true,
                    hideTestFiles: false,
                    nextCursor: diffPage.nextCursor
                ))),
                ("s12-pr-file-diff", AnyView(PRInlineReviewDiffContent(
                    viewModel: reviewVM,
                    wordWrap: true,
                    collapsedPaths: [],
                    viewedPaths: viewedPaths,
                    canToggleViewed: true,
                    onToggleCollapse: { _ in },
                    onToggleViewed: { _ in }
                ))),
                ("s12-pr-review-sheet", AnyView(PullRequestReviewSheetContentView(
                    mode: .review,
                    number: target.number,
                    repository: target.repository,
                    headSha: diffPage.headSha,
                    selectedVerdict: .approve,
                    bodyText: "Verified route detents and filter persistence.",
                    pendingComments: [
                        PendingReviewComment(
                            id: "d-1",
                            path: "apps/mobile-ios/Sources/Features/Inbox/InboxViewModel.swift",
                            position: .added(newLine: 43),
                            headSHA: diffPage.headSha,
                            code: "guard busyItemIDs.insert(itemID).inserted else {",
                            body: "Good per-item guard."
                        ),
                    ]
                ))),
                ("s12-pr-comment-sheet", AnyView(PullRequestReviewSheetContentView(
                    mode: .comment,
                    number: target.number,
                    repository: target.repository,
                    bodyText: "Looks good once hosted CI is green."
                ))),
                ("s12-pr-discussion", AnyView(PullRequestDiscussionContentView(
                    thread: activity.discussions.first?.thread,
                    comments: activity.discussions.first?.thread.orderedComments ?? [],
                    metadataByID: activity.discussions.first?.commentMetadataByID ?? [:],
                    canReact: true,
                    hasMoreReplies: activity.discussions.first?.nextCommentsCursor != nil
                ))),
                ("s12-pr-reviewers", AnyView(PullRequestReviewersContentView(
                    number: target.number,
                    repository: target.repository,
                    candidates: reviewerCandidates.reviewers
                ))),
                ("s12-pr-labels", AnyView(PullRequestLabelsContentView(
                    number: target.number,
                    repository: target.repository,
                    candidates: labelCandidates.labels
                ))),
                ("s12-pr-inline-comment", AnyView(PullRequestInlineCommentContentView(
                    number: target.number,
                    path: "apps/mobile-ios/Sources/Features/Inbox/InboxViewModel.swift",
                    position: .added(newLine: 43),
                    code: "guard busyItemIDs.insert(itemID).inserted else {",
                    bodyText: "Looks good — consider adding a unit test for concurrent taps.",
                    isEditing: true
                ))),
                ("s12-pr-edit", AnyView(PullRequestEditContentView(
                    field: .body,
                    number: target.number,
                    repository: target.repository,
                    draftText: detailVM.detail?.body ?? "Updates pull request routes and parity controls."
                ))),
            ]

            for (name, content) in shots {
                let rendered = content
                    .frame(width: 390, alignment: .top)
                    .background(palette.screen.color)
                    .environment(\.goatPalette, palette)
                    .environment(\.colorScheme, scheme)
                    .environment(\.reviewForceMaterialFallback, true)
                let file = directory.appendingPathComponent("\(name)-\(theme)-headless@2x.png")
                try write(rendered, to: file)
                written.append(file.lastPathComponent)
            }
        }
        XCTAssertEqual(written.count, 34)
    }

    private func write<V: View>(_ view: V, to url: URL) throws {
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        renderer.proposedSize = ProposedViewSize(width: 390, height: nil)
        let image = try XCTUnwrap(renderer.cgImage, "ImageRenderer produced no image for \(url.lastPathComponent)")
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination), "PNG write failed: \(url.lastPathComponent)")
    }
}
