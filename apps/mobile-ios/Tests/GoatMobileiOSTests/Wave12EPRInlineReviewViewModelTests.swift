import Foundation
import XCTest
@testable import GoatMobileiOSCore

// Wave 12E-iOS: PR inline review view model (inline comments, submit batch, discussion).
final class Wave12EPRInlineReviewViewModelTests: XCTestCase, Wave12EFixtures {
    // MARK: - PR inline review view model

    @MainActor
    func testTapOpensTheInlineCommentAndSaveAttachesAPendingComment() async throws {
        let model = PRInlineReviewViewModel(prID: "pr-6472", service: PreviewPRInlineReviewService())
        XCTAssertFalse(model.canCommentOnDiff, "No commenting before the diff loads")
        model.tapLine(path: samplePath, lineIndex: 2)
        XCTAssertNil(model.composer)

        await model.load()
        XCTAssertEqual(model.loadState, .loaded)
        XCTAssertEqual(model.selectedFilePath, samplePath)
        XCTAssertEqual(model.lines(for: samplePath).count, 7)
        XCTAssertTrue(model.canCommentOnDiff)
        XCTAssertEqual(model.submitEntryTitle, "Submit review")

        model.tapLine(path: samplePath, lineIndex: 2)
        XCTAssertEqual(model.selectedLine, ReviewSelectedLine(path: samplePath, lineIndex: 2))
        let composer = try XCTUnwrap(model.composer)
        XCTAssertEqual(composer.position, .added(newLine: 43))
        XCTAssertEqual(composer.headSHA, head)
        XCTAssertEqual(composer.code, "        guard busyItemIDs.insert(itemID).inserted else {")
        XCTAssertFalse(composer.isEditing)

        XCTAssertFalse(model.canSaveComment)
        XCTAssertFalse(model.saveComment(), "A blank body cannot save")
        model.updateComposerBody("   ")
        XCTAssertFalse(model.saveComment())
        model.updateComposerBody("Hold one request per item.")
        XCTAssertTrue(model.saveComment())
        XCTAssertNil(model.composer)
        XCTAssertEqual(model.draft.comments.count, 1)
        let saved = try XCTUnwrap(model.draft.comments.first)
        XCTAssertEqual(saved.path, samplePath)
        XCTAssertEqual(saved.position, .added(newLine: 43))
        XCTAssertEqual(saved.headSHA, head)
        XCTAssertEqual(saved.body, "Hold one request per item.")
        XCTAssertEqual(model.submitEntryTitle, "Submit review · 1")
        XCTAssertEqual(model.annotations(for: samplePath).byLineIndex[2]?.map(\.id), ["discussion:thread-1", "draft:\(saved.id)"])
    }

    @MainActor
    func testEditAndDeleteAPendingCommentFromItsAnnotation() async throws {
        let model = await loadedReviewModel()
        model.tapLine(path: samplePath, lineIndex: 5)
        model.updateComposerBody("First")
        XCTAssertTrue(model.saveComment())
        let saved = try XCTUnwrap(model.draft.comments.first)

        model.openAnnotation(.draft(saved))
        let editor = try XCTUnwrap(model.composer)
        XCTAssertTrue(editor.isEditing)
        XCTAssertEqual(editor.commentID, saved.id)
        XCTAssertEqual(editor.body, "First")
        model.updateComposerBody("First, edited")
        XCTAssertTrue(model.saveComment())
        XCTAssertEqual(model.draft.comments.map(\.body), ["First, edited"])
        XCTAssertEqual(model.draft.comments.map(\.id), [saved.id])

        model.openAnnotation(.draft(model.draft.comments[0]))
        model.cancelComposer()
        XCTAssertNil(model.composer)
        XCTAssertEqual(model.draft.comments.count, 1)

        model.openAnnotation(.draft(model.draft.comments[0]))
        model.deleteComposerDraft()
        XCTAssertNil(model.composer)
        XCTAssertTrue(model.draft.comments.isEmpty)
    }

    @MainActor
    func testLongPressSelectsWithoutOpeningAndCopiesTheLine() async throws {
        let model = await loadedReviewModel()
        model.longPressLine(path: samplePath, lineIndex: 5)
        XCTAssertEqual(model.selectedLine, ReviewSelectedLine(path: samplePath, lineIndex: 5))
        XCTAssertNil(model.composer)
        XCTAssertEqual(model.lineCommentLabel, "Add review comment")
        XCTAssertEqual(model.copySelectedLine(), "        defer { busyItemIDs.remove(itemID) }")
        XCTAssertEqual(model.lastCopiedLine, "        defer { busyItemIDs.remove(itemID) }")
        model.commentOnSelectedLine()
        XCTAssertEqual(model.composer?.position, .context(oldLine: 44, newLine: 46, side: .right))

        model.selectFile("apps/mobile-ios/README.md")
        XCTAssertEqual(model.selectedFilePath, "apps/mobile-ios/README.md")
        XCTAssertNil(model.selectedLine)
    }

    @MainActor
    func testCommentingNeedsTheInlinePermission() async {
        var context = PreviewPRInlineReviewService.sampleContext
        context = PRInlineReviewContext(
            prID: context.prID,
            number: context.number,
            repository: context.repository,
            title: context.title,
            headSHA: context.headSHA,
            files: context.files,
            threads: context.threads,
            permissions: PRReviewPermissions(canInlineComment: false)
        )
        let model = await loadedReviewModel(service: PreviewPRInlineReviewService(context: context))
        XCTAssertFalse(model.canCommentOnDiff)
        model.tapLine(path: samplePath, lineIndex: 2)
        XCTAssertEqual(model.selectedLine, ReviewSelectedLine(path: samplePath, lineIndex: 2))
        XCTAssertNil(model.composer)
    }

    @MainActor
    func testStaleDraftBlocksSubmitAndMovesToTheCurrentLine() async throws {
        let outdated = pending("draft-old", head: "0000000aaaa", body: "Old note")
        let model = await loadedReviewModel(draft: PendingReviewDraft(summary: "Ready", comments: [outdated]))
        model.selectVerdict(.approve)
        XCTAssertTrue(model.isStale)
        XCTAssertFalse(model.canSubmit)
        XCTAssertNil(model.annotations(for: samplePath).byLineIndex.values.flatMap { $0 }.first { $0.id == "draft:draft-old" })

        model.presentSubmitSheet()
        XCTAssertTrue(model.isSubmitSheetPresented)
        model.openPendingComment(id: "draft-old")
        XCTAssertFalse(model.isSubmitSheetPresented)
        XCTAssertEqual(model.replacingDraftID, "draft-old")
        XCTAssertEqual(model.selectedFilePath, samplePath)
        XCTAssertEqual(model.lineCommentLabel, "Move draft to this line")

        model.tapLine(path: samplePath, lineIndex: 3)
        let composer = try XCTUnwrap(model.composer)
        XCTAssertEqual(composer.commentID, "draft-old")
        XCTAssertTrue(composer.isEditing)
        XCTAssertEqual(composer.body, "Old note")
        XCTAssertEqual(composer.position, .added(newLine: 44))
        XCTAssertEqual(composer.headSHA, head)
        XCTAssertTrue(model.saveComment())
        XCTAssertNil(model.replacingDraftID)
        XCTAssertEqual(model.draft.comments.count, 1)
        XCTAssertEqual(model.draft.comments[0].id, "draft-old")
        XCTAssertEqual(model.draft.comments[0].headSHA, head)
        XCTAssertEqual(model.draft.comments[0].position, .added(newLine: 44))
        XCTAssertFalse(model.isStale)
        XCTAssertTrue(model.canSubmit)
    }

    @MainActor
    func testComposerRefusesToSaveAfterTheHeadMoves() async throws {
        let service = PreviewPRInlineReviewService()
        let model = await loadedReviewModel(service: service)
        model.tapLine(path: samplePath, lineIndex: 2)
        model.updateComposerBody("Note")
        var moved = PreviewPRInlineReviewService.sampleContext
        moved = PRInlineReviewContext(
            prID: moved.prID,
            number: moved.number,
            repository: moved.repository,
            title: moved.title,
            headSHA: "ffffffffffff",
            files: moved.files,
            threads: moved.threads,
            permissions: moved.permissions
        )
        await service.setContext(moved)
        await model.load()
        XCTAssertNotNil(model.composer)
        XCTAssertFalse(model.canSaveComment)
        XCTAssertFalse(model.saveComment())
        XCTAssertTrue(model.draft.comments.isEmpty)
    }

    @MainActor
    func testSubmitReviewSendsTheBatchAndClearsWhatWasSent() async throws {
        let service = PreviewPRInlineReviewService()
        let model = await loadedReviewModel(service: service)
        model.tapLine(path: samplePath, lineIndex: 1)
        model.updateComposerBody("Why drop the busy flag?")
        XCTAssertTrue(model.saveComment())
        model.setSummary("Two notes.")
        model.selectVerdict(.requestChanges)
        model.presentSubmitSheet()
        XCTAssertEqual(model.effectiveVerdict, .requestChanges)
        XCTAssertTrue(model.canSubmit)

        let sent = await model.submitReview()
        XCTAssertTrue(sent)
        let submissions = await service.submissions
        XCTAssertEqual(submissions.count, 1)
        let submission = try XCTUnwrap(submissions.first)
        XCTAssertEqual(submission.verdict, .requestChanges)
        XCTAssertEqual(submission.body, "Two notes.")
        XCTAssertEqual(submission.expectedHeadSHA, head)
        XCTAssertEqual(
            submission.comments,
            [PRReviewSubmissionComment(path: samplePath, oldPath: nil, position: .deleted(oldLine: 43), body: "Why drop the busy flag?")]
        )
        XCTAssertEqual(model.draft, PendingReviewDraft())
        XCTAssertFalse(model.isSubmitSheetPresented)
        XCTAssertNil(model.submitError)
        XCTAssertFalse(model.isSubmitting)
    }

    @MainActor
    func testSubmitFailureKeepsDraftsAndShowsTheProviderMessage() async {
        let service = PreviewPRInlineReviewService()
        let model = await loadedReviewModel(service: service)
        model.tapLine(path: samplePath, lineIndex: 2)
        model.updateComposerBody("Nit")
        XCTAssertTrue(model.saveComment())
        model.presentSubmitSheet()

        await service.setForcedError(.rpcFailure(message: "The head moved. Reload the pull request."))
        var sent = await model.submitReview()
        XCTAssertFalse(sent)
        XCTAssertEqual(model.submitError, "The head moved. Reload the pull request.")
        XCTAssertEqual(model.draft.comments.count, 1)
        XCTAssertTrue(model.isSubmitSheetPresented)

        await service.setForcedError(.rpcFailure(message: "  "))
        sent = await model.submitReview()
        XCTAssertFalse(sent)
        XCTAssertEqual(model.submitError, "The provider could not complete this action. Try again.")

        await service.setForcedError(nil)
        sent = await model.submitReview()
        XCTAssertTrue(sent)
        XCTAssertNil(model.submitError)
    }

    @MainActor
    func testSubmitWithNothingToSendNeverCallsTheProvider() async {
        let service = PreviewPRInlineReviewService()
        let model = await loadedReviewModel(service: service)
        model.selectVerdict(.comment)
        XCTAssertFalse(model.canSubmit)
        let sent = await model.submitReview()
        XCTAssertFalse(sent)
        XCTAssertEqual(model.submitError, "Add your feedback and check your permissions before submitting.")
        let submissions = await service.submissions
        XCTAssertTrue(submissions.isEmpty)
    }

    @MainActor
    func testDoubleSubmitSendsOnceWhileTheFirstIsInFlight() async throws {
        let gated = Wave12EGatedReviewService(gating: .submit)
        let model = await loadedReviewModel(service: gated)
        model.selectVerdict(.approve)
        model.presentSubmitSheet()

        let first = Task { await model.submitReview() }
        let gateOpened = await gated.waitUntilGatedCallStarted()
        XCTAssertTrue(gateOpened, "The gated call never reached the service")
        XCTAssertTrue(model.isSubmitting)
        let second = await model.submitReview()
        XCTAssertFalse(second, "A second tap while sending is ignored")
        model.selectVerdict(.comment)
        XCTAssertEqual(model.effectiveVerdict, .approve, "The verdict is locked while sending")
        await gated.release()
        let firstResult = await first.value
        XCTAssertTrue(firstResult)
        let calls = await gated.calls(.submit)
        XCTAssertEqual(calls, 1)
        let submissions = await gated.inner.submissions
        XCTAssertEqual(submissions.map(\.verdict), [.approve])
        XCTAssertFalse(model.isSubmitting)
    }

    @MainActor
    func testReplyAndResolveShareOneInFlightGuard() async throws {
        let gated = Wave12EGatedReviewService(gating: .reply)
        let model = await loadedReviewModel(service: gated)
        model.openDiscussion(id: "thread-1")
        XCTAssertEqual(model.openDiscussion?.id, "thread-1")

        model.replyBody = "   "
        var posted = await model.postReply()
        XCTAssertFalse(posted, "A blank reply is not sent")

        model.replyBody = "Yes, a second tap waits."
        let reply = Task { await model.postReply() }
        let gateOpened = await gated.waitUntilGatedCallStarted()
        XCTAssertTrue(gateOpened, "The gated call never reached the service")
        XCTAssertTrue(model.isDiscussionBusy)
        let resolvedWhileBusy = await model.toggleResolved()
        XCTAssertFalse(resolvedWhileBusy)
        let secondReply = await model.postReply()
        XCTAssertFalse(secondReply)
        await gated.release()
        posted = await reply.value
        XCTAssertTrue(posted)
        let replyCalls = await gated.calls(.reply)
        XCTAssertEqual(replyCalls, 1)
        let resolveCalls = await gated.calls(.resolve)
        XCTAssertEqual(resolveCalls, 0)
        XCTAssertEqual(model.discussionNotice, "Reply posted.")
        XCTAssertEqual(model.replyBody, "")
        XCTAssertEqual(model.openDiscussion?.comments.map(\.body).last, "Yes, a second tap waits.")

        let resolved = await model.toggleResolved()
        XCTAssertTrue(resolved)
        XCTAssertEqual(model.openDiscussion?.isResolved, true)
        XCTAssertEqual(ReviewDiscussionRules.resolveLabel(isResolved: model.openDiscussion?.isResolved ?? false), "Unresolve")
        let annotation = model.annotations(for: samplePath).byLineIndex[2]?.first
        if case .discussion(let thread) = annotation {
            XCTAssertTrue(thread.isResolved)
        } else {
            XCTFail("The resolved discussion stays anchored")
        }
    }

    @MainActor
    func testDiscussionErrorsAndPermissions() async {
        let service = PreviewPRInlineReviewService()
        let model = await loadedReviewModel(service: service)
        model.openDiscussion(id: "thread-1")
        await service.setForcedError(.rpcFailure(message: "Comment rejected by the forge."))
        model.replyBody = "Hello"
        var posted = await model.postReply()
        XCTAssertFalse(posted)
        XCTAssertEqual(model.discussionError, "Comment rejected by the forge.")
        XCTAssertEqual(model.replyBody, "Hello", "A failed reply keeps the text")
        await service.setForcedError(.rpcFailure(message: ""))
        let resolved = await model.toggleResolved()
        XCTAssertFalse(resolved)
        XCTAssertEqual(model.discussionError, "The provider could not complete this action.")

        let base = PreviewPRInlineReviewService.sampleContext
        let readOnly = PRInlineReviewContext(
            prID: base.prID,
            number: base.number,
            repository: base.repository,
            title: base.title,
            headSHA: base.headSHA,
            files: base.files,
            threads: base.threads,
            permissions: PRReviewPermissions(canReply: false, canResolve: false)
        )
        let readOnlyService = PreviewPRInlineReviewService(context: readOnly)
        let locked = await loadedReviewModel(service: readOnlyService)
        locked.openDiscussion(id: "thread-1")
        locked.replyBody = "Hello"
        posted = await locked.postReply()
        XCTAssertFalse(posted)
        let lockedResolve = await locked.toggleResolved()
        XCTAssertFalse(lockedResolve)
        XCTAssertNil(locked.discussionError)

        model.openDiscussion(id: "missing")
        XCTAssertNil(model.openDiscussion)
        model.closeDiscussion()
        XCTAssertNil(model.openDiscussionID)
    }

    @MainActor
    func testLoadFailureShowsTheMessage() async {
        let service = PreviewPRInlineReviewService()
        await service.setForcedError(.environmentOffline(environmentID: "mac-studio"))
        let model = PRInlineReviewViewModel(prID: "pr-6472", service: service)
        await model.load()
        XCTAssertEqual(model.loadState, .failed("Machine mac-studio is offline."))
        XCTAssertFalse(model.canCommentOnDiff)
        XCTAssertNil(model.context)
    }

    @MainActor
    func testFailedRefreshKeepsTheLoadedDiffAndShowsTheError() async {
        let service = PreviewPRInlineReviewService()
        let model = await loadedReviewModel(service: service)
        let files = model.files.map(\.summary.path)
        await service.setForcedError(.rpcFailure(message: "The host is restarting."))
        await model.load()
        XCTAssertEqual(model.loadState, .loaded, "A refresh failure keeps the diff on screen")
        XCTAssertEqual(model.files.map(\.summary.path), files)
        XCTAssertEqual(model.refreshError, "The host is restarting.")
        XCTAssertTrue(model.canCommentOnDiff)
        await service.setForcedError(nil)
        await model.load()
        XCTAssertNil(model.refreshError)
    }

    @MainActor
    func testFirstLoadFailureWithABlankMessageHasNoSubmitSentence() async {
        let service = PreviewPRInlineReviewService()
        await service.setForcedError(.rpcFailure(message: " "))
        let model = PRInlineReviewViewModel(prID: "pr-6472", service: service)
        await model.load()
        XCTAssertEqual(model.loadState, .failed(""))
    }

    @MainActor
    func testSubmitSuccessReloadsTheReview() async {
        let service = PreviewPRInlineReviewService()
        let model = await loadedReviewModel(service: service)
        let loadsBefore = await service.loadCount
        model.selectVerdict(.approve)
        model.presentSubmitSheet()
        let sent = await model.submitReview()
        XCTAssertTrue(sent)
        let loadsAfter = await service.loadCount
        XCTAssertEqual(loadsAfter, loadsBefore + 1, "RN refreshes detail and activity after submitting")
    }

    @MainActor
    func testDiscussionResultLandsOnlyOnTheThreadThatStartedIt() async throws {
        let base = PreviewPRInlineReviewService.sampleContext
        let second = ReviewThread(
            id: "thread-2",
            path: samplePath,
            line: 46,
            comments: [ReviewThreadComment(id: "c-2", authorLogin: "jun", body: "Is defer enough?", createdAtMs: 1)]
        )
        let context = PRInlineReviewContext(
            prID: base.prID,
            number: base.number,
            repository: base.repository,
            title: base.title,
            headSHA: base.headSHA,
            files: base.files,
            threads: base.threads + [second],
            permissions: base.permissions
        )
        let gated = Wave12EGatedReviewService(inner: PreviewPRInlineReviewService(context: context), gating: .reply)
        let model = await loadedReviewModel(service: gated)
        model.openDiscussion(id: "thread-1")
        model.replyBody = "Same words"
        let reply = Task { await model.postReply() }
        let gateOpened = await gated.waitUntilGatedCallStarted()
        XCTAssertTrue(gateOpened, "The gated call never reached the service")
        model.openDiscussion(id: "thread-2")
        model.replyBody = "Same words"
        await gated.release()
        let posted = await reply.value
        XCTAssertTrue(posted)
        XCTAssertEqual(model.openDiscussionID, "thread-2")
        XCTAssertEqual(model.openDiscussion?.comments.count, 1, "The other thread gets no reply")
        XCTAssertNil(model.discussionNotice, "The notice belongs to the thread that posted")
        XCTAssertEqual(model.replyBody, "Same words", "The other thread keeps its text")
        let first = model.context?.threads.first { $0.id == "thread-1" }
        XCTAssertEqual(first?.comments.last?.body, "Same words")
    }

}
