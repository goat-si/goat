import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadReviewPass7Tests: XCTestCase {
    private let sampleThread = GoatThreadRef(environmentId: "env-local", threadId: "thr-review-pass7")

    private func makePreferences() -> SettingsPreferences {
        SettingsPreferences(storage: MemoryPreferenceStorage())
    }

    // MARK: - P7T2a-03: Review Git Menu Gating, Compact Formatting & Trailing Toolbar Order

    func testReviewGitMenuGatingCompactFormattingAndTrailingToolbarOrder() async throws {
        let client = PreviewGoatCoreClient()
        let vm = ThreadReviewViewModel(
            thread: sampleThread,
            client: client,
            preferences: makePreferences(),
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )

        // 1. Not a git repo
        client.configurePreviewGitStatus(
            ThreadGitStatusSnapshot(isRepo: false, refName: nil),
            for: sampleThread.threadId
        )
        await vm.load()
        XCTAssertFalse(vm.isGitRepo)
        XCTAssertEqual(vm.gitStatusSummary, "Not a repo")
        XCTAssertEqual(vm.quickGitAction.label, "Git unavailable")
        XCTAssertTrue(vm.quickGitAction.disabled)
        XCTAssertEqual(vm.quickGitAction.hint, "This workspace is not a git repository.")

        // 2. Behind upstream with gitPullSupported == false
        client.configurePreviewGitStatus(
            ThreadGitStatusSnapshot(
                isRepo: true,
                refName: "feature/very-long-branch-name-for-truncation-check",
                behindCount: 3,
                capabilities: ThreadGitCapabilities(canWriteSourceControl: true, gitPullSupported: false)
            ),
            for: sampleThread.threadId
        )
        await vm.refresh()
        XCTAssertTrue(vm.isGitRepo)
        XCTAssertEqual(vm.gitBranchLabel.count, 24)
        XCTAssertTrue(vm.gitBranchLabel.contains("…"))
        XCTAssertEqual(vm.gitStatusSummary, "3 behind")
        XCTAssertTrue(vm.quickGitAction.disabled)
        XCTAssertEqual(vm.quickGitAction.hint, ThreadGitActionsLogic.pullUnavailableHint)

        // 3. Read-only source control gates commit/push quick actions
        client.configurePreviewGitStatus(
            ThreadGitStatusSnapshot(
                isRepo: true,
                refName: "feat/readonly",
                hasWorkingTreeChanges: true,
                workingTreeFiles: [
                    ThreadGitWorkingTreeFile(path: "A.swift", insertions: 2, deletions: 0),
                    ThreadGitWorkingTreeFile(path: "B.swift", insertions: 1, deletions: 1),
                ],
                aheadCount: 1,
                pr: ThreadGitPullRequestInfo(number: 12, state: "open", url: "https://github.com/goat-si/goat/pull/12"),
                capabilities: ThreadGitCapabilities(canWriteSourceControl: false, gitPullSupported: true)
            ),
            for: sampleThread.threadId
        )
        await vm.refresh()
        XCTAssertEqual(vm.gitStatusSummary, "2 changed · 1 ahead · PR #12")
        XCTAssertTrue(vm.quickGitAction.disabled)
        XCTAssertEqual(vm.quickGitAction.hint, ThreadGitActionsLogic.readOnlySourceControlReason)

        // 4. Trailing toolbar declares selectDiffMenu (ellipsis) before gitControlsMenu (git)
        let screenURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/DevTools/Diff/ThreadReviewScreen.swift")
        let source = try String(contentsOf: screenURL, encoding: .utf8)
        let toolbarRange = try XCTUnwrap(source.range(of: "private var toolbarContent"))
        let toolbarSource = String(source[toolbarRange.lowerBound...])
        let selectDiffIndex = try XCTUnwrap(toolbarSource.range(of: "selectDiffMenu")?.lowerBound)
        let gitMenuIndex = try XCTUnwrap(toolbarSource.range(of: "gitControlsMenu")?.lowerBound)
        XCTAssertLessThan(selectDiffIndex, gitMenuIndex)
    }

    // MARK: - P7T2a-04: Split-View Back to Chat & Per-File Viewed Toggle (Auto-Collapse)

    func testPerFileViewedToggleAutoCollapsesAndSplitViewBackToChatNavigatesToThread() async throws {
        let client = PreviewGoatCoreClient()
        let selectionStore = ThreadReviewSelectionStore()
        let vm = ThreadReviewViewModel(
            thread: sampleThread,
            client: client,
            preferences: makePreferences(),
            reviewSelection: ThreadReviewSelection(),
            selectionStore: selectionStore,
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await vm.load()
        let firstFile = try XCTUnwrap(vm.visibleFiles.first)

        XCTAssertFalse(vm.isFileViewed(firstFile.id))
        XCTAssertTrue(vm.isFileExpanded(firstFile.id))

        // Marking a file viewed sets viewed=true AND auto-collapses it (RN reviewFileVisibility.ts:118-128).
        vm.toggleFileViewed(firstFile.id)
        XCTAssertTrue(vm.isFileViewed(firstFile.id))
        XCTAssertFalse(vm.isFileExpanded(firstFile.id))

        // Unmarking viewed keeps collapsed state until user expands manually.
        vm.toggleFileViewed(firstFile.id)
        XCTAssertFalse(vm.isFileViewed(firstFile.id))
        XCTAssertFalse(vm.isFileExpanded(firstFile.id))

        // Split-view Back to chat: pops when stack has a previous entry, else selects `.thread(.existing(thread))`.
        let registry = GoatDestinationRegistry()
        registry.register(.thread) { _ in EmptyView() }
        registry.register(.threadReview) { _ in EmptyView() }
        let nav = GoatNavigator(registry: registry)
        nav.usesColumns = true
        nav.selectDetail(.threadReview(sampleThread))
        XCTAssertEqual(nav.path, [.threadReview(sampleThread)])
        vm.returnToThread(navigator: nav)
        XCTAssertEqual(nav.path, [.thread(.existing(sampleThread))])

        // When pushed onto a thread, returnToThread pops back to that thread.
        nav.navigate(.threadReview(sampleThread))
        XCTAssertEqual(nav.path, [.thread(.existing(sampleThread)), .threadReview(sampleThread)])
        vm.returnToThread(navigator: nav)
        XCTAssertEqual(nav.path, [.thread(.existing(sampleThread))])
    }

    // MARK: - P7T2a-05: Review Comment Auto-Focus, Add Image Strip & Paste

    func testReviewCommentViewModelAttachmentsPasteAndSubmitAndSheetAutoFocus() async throws {
        let client = PreviewGoatCoreClient()
        let vm = ThreadReviewCommentViewModel(thread: sampleThread, client: client)
        let target = ReviewCommentTarget(
            sectionId: "turn:1",
            sectionTitle: "Turn 1",
            filePath: "Sources/App.swift",
            lines: [ReviewRenderableLineRow(id: "r1", change: .add, oldLineNumber: nil, newLineNumber: 5, content: "let x = 1")],
            startIndex: 0,
            endIndex: 0
        )

        XCTAssertFalse(vm.canSubmit(target: target))
        let pngHeader = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x01])
        let jpegHeader = Data([0xFF, 0xD8, 0xFF, 0xE0, 0x01])
        vm.pasteImages([pngHeader, jpegHeader])
        XCTAssertEqual(vm.attachments.count, 2)
        XCTAssertEqual(vm.attachments[0].mimeType, "image/png")
        XCTAssertEqual(vm.attachments[1].mimeType, "image/jpeg")

        vm.removeAttachment(id: vm.attachments[0].id)
        XCTAssertEqual(vm.attachments.count, 1)

        vm.commentText = "Looks good with screenshot"
        XCTAssertTrue(vm.canSubmit(target: target))
        let submitted = await vm.submit(target: target)
        XCTAssertTrue(submitted)
        XCTAssertTrue(vm.attachments.isEmpty)
        XCTAssertEqual(client.previewReviewDraftAttachments(for: sampleThread.threadId).count, 1)

        let sheetURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/DevTools/Diff/ThreadReviewCommentSheet.swift")
        let source = try String(contentsOf: sheetURL, encoding: .utf8)
        XCTAssertTrue(source.contains("@FocusState"))
        XCTAssertTrue(source.contains("Add image"))

        // Empty explicit paste sets error instead of silently ignoring.
        vm.pasteImages([])
        XCTAssertEqual(vm.errorMessage, "Could not paste image")

        // Unknown / HEIC magic bytes are not mislabeled as image/png.
        let fakeHeic = Data([0x00, 0x00, 0x00, 0x18, 0x66, 0x74, 0x79, 0x70, 0x68, 0x65, 0x69, 0x63])
        XCTAssertNil(ThreadReviewCommentViewModel.detectImageFormat(fakeHeic))
    }

    func testViewedAndCollapsedFileStateIsIsolatedPerThreadAndConfirmActionGated() async throws {
        let client = PreviewGoatCoreClient()
        let sharedStore = ThreadReviewSelectionStore()
        let threadA = GoatThreadRef(environmentId: "env-local", threadId: "thr-a")
        let threadB = GoatThreadRef(environmentId: "env-local", threadId: "thr-b")
        let vmA = ThreadReviewViewModel(
            thread: threadA,
            client: client,
            preferences: makePreferences(),
            reviewSelection: ThreadReviewSelection(),
            selectionStore: sharedStore,
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        let vmB = ThreadReviewViewModel(
            thread: threadB,
            client: client,
            preferences: makePreferences(),
            reviewSelection: ThreadReviewSelection(),
            selectionStore: sharedStore,
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await vmA.load()
        await vmB.load()
        let fileA = try XCTUnwrap(vmA.visibleFiles.first)
        let fileB = try XCTUnwrap(vmB.visibleFiles.first)
        XCTAssertEqual(fileA.id, fileB.id)

        vmA.toggleFileViewed(fileA.id)
        XCTAssertTrue(vmA.isFileViewed(fileA.id))
        XCTAssertFalse(vmA.isFileExpanded(fileA.id))
        XCTAssertFalse(vmB.isFileViewed(fileB.id))
        XCTAssertTrue(vmB.isFileExpanded(fileB.id))

        // Default-branch push quick action is hidden if `.gitConfirm` is unregistered.
        client.configurePreviewGitStatus(
            ThreadGitStatusSnapshot(
                isRepo: true,
                refName: "main",
                isDefaultRef: true,
                hasPrimaryRemote: true,
                aheadCount: 2
            ),
            for: threadA.threadId
        )
        await vmA.refresh()
        XCTAssertFalse(vmA.showsQuickGitAction(canOpenPullRequest: false, canOpenGitConfirm: false))
        XCTAssertTrue(vmA.showsQuickGitAction(canOpenPullRequest: false, canOpenGitConfirm: true))
    }

    // MARK: - P9T2-01: Tapping Attached Image Thumbnail Opens Image Preview

    func testReviewCommentAttachmentPreviewOpenDismissAndRemoveClearsPreview() async throws {
        let client = PreviewGoatCoreClient()
        let vm = ThreadReviewCommentViewModel(thread: sampleThread, client: client)
        let first = ThreadReviewCommentImageAttachment(
            id: "att-1",
            filename: "first.png",
            mimeType: "image/png",
            data: Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        )
        let second = ThreadReviewCommentImageAttachment(
            id: "att-2",
            filename: "second.png",
            mimeType: "image/png",
            data: Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        )
        vm.addImages([first, second])
        XCTAssertNil(vm.previewedAttachment)

        // Unknown ID is ignored.
        vm.openAttachmentPreview(id: "missing")
        XCTAssertNil(vm.previewedAttachment)

        // Tapping thumbnail opens preview for that attachment.
        vm.openAttachmentPreview(id: first.id)
        XCTAssertEqual(vm.previewedAttachment?.id, first.id)
        XCTAssertEqual(vm.previewedAttachment?.filename, "first.png")

        // Removing the currently previewed attachment clears the preview cleanly.
        vm.removeAttachment(id: first.id)
        XCTAssertNil(vm.previewedAttachment)

        // Opening the second attachment and dismissing clears preview state.
        vm.openAttachmentPreview(id: second.id)
        XCTAssertEqual(vm.previewedAttachment?.id, second.id)
        vm.dismissAttachmentPreview()
        XCTAssertNil(vm.previewedAttachment)

        // Submitting clears any active preview alongside attachments.
        vm.openAttachmentPreview(id: second.id)
        vm.commentText = "See screenshot"
        let target = ReviewCommentTarget(
            sectionId: "git:branch-range",
            sectionTitle: "Changes",
            filePath: "Sources/A.swift",
            lines: [ReviewRenderableLineRow(id: "l1", change: .add, oldLineNumber: nil, newLineNumber: 1, content: "let x = 1")],
            startIndex: 0,
            endIndex: 0
        )
        let submitted = await vm.submit(target: target)
        XCTAssertTrue(submitted)
        XCTAssertNil(vm.previewedAttachment)

        let sheetURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/DevTools/Diff/ThreadReviewCommentSheet.swift")
        let source = try String(contentsOf: sheetURL, encoding: .utf8)
        XCTAssertTrue(source.contains("viewModel.openAttachmentPreview(id: attachment.id)"))
        XCTAssertTrue(source.contains("reviewCommentImagePreview("))
    }
}
