import Foundation
import XCTest
@testable import GoatMobileiOSCore

// Wave 12E-iOS: review range selection, markup, PR review rules and the native design gate.
final class Wave12EReviewAndDecisionsTests: XCTestCase, Wave12EFixtures {
    // MARK: - Review positions, range selection and markup

    func testReviewPositionMapsLineRowsAndLabelsTheOldSide() {
        XCTAssertEqual(ReviewPosition.from(line: line(.addition, nil, 43, "x")), .added(newLine: 43))
        XCTAssertEqual(ReviewPosition.from(line: line(.deletion, 43, nil, "x")), .deleted(oldLine: 43))
        XCTAssertEqual(ReviewPosition.from(line: line(.context, 44, 46, "x")), .context(oldLine: 44, newLine: 46, side: .right))
        XCTAssertNil(ReviewPosition.from(line: line(.noNewline, nil, nil, "\\ No newline at end of file")))
        XCTAssertNil(ReviewPosition.from(line: line(.addition, nil, nil, "x")))
        XCTAssertEqual(ReviewPosition.added(newLine: 43).label, "Line 43")
        XCTAssertEqual(ReviewPosition.deleted(oldLine: 7).label, "Old line 7")
        XCTAssertEqual(ReviewPosition.context(oldLine: 4, newLine: 9, side: .left).label, "Old line 4")
        XCTAssertEqual(ReviewPosition.context(oldLine: 4, newLine: 9, side: .right).label, "Line 9")
    }

    func testRangeSelectionKeepsThePendingStartAndOpensTheSheetOnlyForAPlainTap() {
        let lines = [line(.context, 1, 1, "a"), line(.addition, nil, 2, "b"), line(.addition, nil, 3, "c"), line(.noNewline, nil, nil, "\\")]
        let start = ReviewPendingRange(sectionID: "s", sectionTitle: "Changes", filePath: "a.swift", lines: lines, lineIndex: 2)
        var selection = ReviewLineSelection.empty.longPress(start)
        XCTAssertNil(selection.target)
        XCTAssertEqual(selection.actionTitle, "Select range end")

        // Same line: one-line target, pending kept, bar still asks for the range end.
        var tap = selection.tap(sectionID: "s", sectionTitle: "Changes", filePath: "a.swift", lines: lines, lineIndex: 2)
        XCTAssertFalse(tap.opensComposer)
        XCTAssertEqual(tap.selection.pending, start)
        XCTAssertEqual(tap.selection.actionTitle, "Select range end")

        // Another line in the same file: inclusive range in either order, pending kept, no sheet yet.
        tap = selection.tap(sectionID: "s", sectionTitle: "Changes", filePath: "a.swift", lines: lines, lineIndex: 0)
        XCTAssertFalse(tap.opensComposer)
        XCTAssertEqual(tap.selection.target?.startIndex, 0)
        XCTAssertEqual(tap.selection.target?.endIndex, 2)
        XCTAssertNotNil(tap.selection.pending)
        XCTAssertEqual(tap.selection.actionTitle, "Comment on 1 to 3")
        selection = tap.selection

        // A tap in another file drops the range and opens the sheet on that line.
        tap = selection.tap(sectionID: "s", sectionTitle: "Changes", filePath: "b.swift", lines: lines, lineIndex: 1)
        XCTAssertTrue(tap.opensComposer)
        XCTAssertNil(tap.selection.pending)
        XCTAssertEqual(tap.selection.target?.startIndex, 1)
        XCTAssertNil(tap.selection.actionTitle, "A one-line target is not a range")

        // A '\ No newline' row is not a line row.
        let ignored = ReviewLineSelection.empty.tap(sectionID: "s", sectionTitle: "Changes", filePath: "a.swift", lines: lines, lineIndex: 3)
        XCTAssertEqual(ignored.selection, .empty)
        XCTAssertFalse(ignored.opensComposer)
        let ignoredStart = ReviewPendingRange(sectionID: "s", sectionTitle: "Changes", filePath: "a.swift", lines: lines, lineIndex: 3)
        XCTAssertEqual(ReviewLineSelection.empty.longPress(ignoredStart), .empty)
    }

    func testRangeLabelsComposerLabelsAndSelectedHunk() {
        let lines = [
            line(.context, 42, 42, "ctx"),
            line(.deletion, 43, nil, "old"),
            line(.addition, nil, 43, "new1"),
            line(.addition, nil, 44, "new2"),
            line(.addition, nil, 45, "new3"),
        ]
        XCTAssertEqual(ReviewRangeFormatting.rangeLabel(target(lines, 2, 4)), "+43 to +45")
        XCTAssertEqual(ReviewRangeFormatting.rangeLabel(target(lines, 0, 1)), "42 to 43")
        XCTAssertEqual(ReviewRangeFormatting.rangeLabel(target(lines, 1, 1)), "-43")
        XCTAssertEqual(ReviewRangeFormatting.rangeLabel(target(lines, 1, 2)), "43")
        let decreasing = [line(.addition, nil, 10, "a"), line(.deletion, 3, nil, "b")]
        XCTAssertEqual(ReviewRangeFormatting.rangeLabel(target(decreasing, 0, 1)), "2 lines")
        let unnumbered = [line(.context, nil, nil, "x")]
        XCTAssertEqual(ReviewRangeFormatting.rangeLabel(target(unnumbered, 0, 0)), "line")

        XCTAssertEqual(ReviewRangeFormatting.composerLabel(target(lines, 0, 0)), "Line 42")
        XCTAssertEqual(ReviewRangeFormatting.composerLabel(target(unnumbered, 0, 0)), "File comment")
        XCTAssertEqual(ReviewRangeFormatting.composerLabel(target(lines, 2, 4)), "Lines 43-45")
        XCTAssertEqual(ReviewRangeFormatting.composerLabel(target(lines, 1, 2)), "2 lines selected")
        XCTAssertEqual(ReviewRangeFormatting.composerLabel(target(decreasing, 0, 1)), "2 lines selected")

        XCTAssertEqual(
            ReviewRangeFormatting.selectedDiff(target(lines, 1, 3)),
            "@@ -43,1 +43,2 @@\n-old\n+new1\n+new2"
        )
        XCTAssertEqual(ReviewRangeFormatting.selectedDiff(target(lines, 2, 2)), "@@ -0,0 +43,1 @@\n+new1")
        let blank = [line(.context, 5, 5, "")]
        XCTAssertEqual(ReviewRangeFormatting.selectedDiff(target(blank, 0, 0)), "@@ -5,1 +5,1 @@\n ")
    }

    func testReviewCommentPatchWrapsHunksAndKeepsTrailingBlankContext() {
        XCTAssertEqual(
            ReviewRangeFormatting.patch(filePath: "src\\a.swift", diff: "\n@@ -1,2 +1,2 @@\n-a\n+b\n \n"),
            "diff --git a/src/a.swift b/src/a.swift\n--- a/src/a.swift\n+++ b/src/a.swift\n@@ -1,2 +1,2 @@\n-a\n+b\n "
        )
        XCTAssertEqual(
            ReviewRangeFormatting.patch(filePath: "x", diff: "diff --git a/x b/x\n@@ -1 +1 @@\n-a\n+b\n"),
            "diff --git a/x b/x\n@@ -1 +1 @@\n-a\n+b"
        )
        XCTAssertEqual(ReviewRangeFormatting.patch(filePath: "x", diff: "  \n\n"), "")
        XCTAssertEqual(ReviewRangeFormatting.patch(filePath: "x", diff: "@@ -1 +1 @@\n+a", fenceLanguage: "ts"), "")
    }

    func testReviewCommentMarkupEscapesAttributesLengthensTheFenceAndRoundTrips() {
        let fence3 = String(repeating: "\u{60}", count: 3)
        let lines = [line(.addition, nil, 7, "let s = \"\(fence3)\""), line(.addition, nil, 8, "done")]
        let selected = ReviewLineTarget(
            sectionID: "turn:2",
            sectionTitle: "Turn \"2\" <a&b>",
            filePath: "src/q.swift",
            lines: lines,
            startIndex: 0,
            endIndex: 1
        )
        let markup = ReviewCommentMarkup.format(target: selected, comment: "  Quote this?  ")
        XCTAssertTrue(markup.contains("sectionTitle=\"Turn &quot;2&quot; &lt;a&amp;b&gt;\""))
        XCTAssertTrue(markup.contains("rangeLabel=\"+7 to +8\""))
        XCTAssertTrue(markup.contains("\n\(String(repeating: "\u{60}", count: 4))diff\n"), "Fence is one longer than the diff's backtick run")
        XCTAssertTrue(markup.hasSuffix("\n</review_comment>"))

        let parsed = ReviewCommentMarkup.parse("Before\n" + markup + "\nAfter")
        XCTAssertEqual(parsed.count, 1)
        let comment = try? XCTUnwrap(parsed.first)
        XCTAssertEqual(comment?.sectionID, "turn:2")
        XCTAssertEqual(comment?.sectionTitle, "Turn \"2\" <a&b>")
        XCTAssertEqual(comment?.filePath, "src/q.swift")
        XCTAssertEqual(comment?.startIndex, 0)
        XCTAssertEqual(comment?.endIndex, 1)
        XCTAssertEqual(comment?.text, "Quote this?")
        XCTAssertEqual(comment?.fenceLanguage, "diff")
        XCTAssertEqual(comment?.diff, "@@ -0,0 +7,2 @@\n+let s = \"\(fence3)\"\n+done")

        // The last fence is the diff; an earlier fence stays in the prose. Invalid blocks are skipped.
        let prose = "<review_comment sectionId=\"s\" filePath=\"f\" startIndex=\"3\" endIndex=\"1\">Use\n\(fence3)js\nx()\n\(fence3)\nthen\n\(fence3)diff\n+y\n\(fence3)\n</review_comment>"
        let invalid = "<review_comment filePath=\"f\" startIndex=\"1\" endIndex=\"2\">x</review_comment>"
        let negative = "<review_comment sectionId=\"s\" filePath=\"f\" startIndex=\"-1\" endIndex=\"2\">x</review_comment>"
        let both = ReviewCommentMarkup.parse(prose + invalid + negative)
        XCTAssertEqual(both.count, 1)
        XCTAssertEqual(both.first?.text, "Use\n\(fence3)js\nx()\n\(fence3)\nthen")
        XCTAssertEqual(both.first?.diff, "+y")
        XCTAssertEqual(both.first?.startIndex, 1)
        XCTAssertEqual(both.first?.endIndex, 3)
        XCTAssertEqual(both.first?.sectionTitle, "Review")
        XCTAssertEqual(both.first?.rangeLabel, "line")
    }

    // MARK: - PR review rules

    func testCanSubmitMatchesTheReviewSheetRules() {
        let open = PRReviewPermissions()
        let forgejo = PRReviewPermissions(summaryRequiredVerdicts: [.requestChanges])
        let empty = PendingReviewDraft()
        let withComment = PendingReviewDraft(comments: [pending("a")])
        let withSummary = PendingReviewDraft(summary: "  Looks good  ")

        XCTAssertTrue(PRReviewRules.canSubmit(draft: empty, verdict: .approve, headSHA: head, permissions: open))
        XCTAssertFalse(PRReviewRules.canSubmit(draft: empty, verdict: .comment, headSHA: head, permissions: open))
        XCTAssertFalse(PRReviewRules.canSubmit(draft: PendingReviewDraft(summary: "   "), verdict: .comment, headSHA: head, permissions: open))
        XCTAssertTrue(PRReviewRules.canSubmit(draft: withComment, verdict: .comment, headSHA: head, permissions: open))
        XCTAssertTrue(PRReviewRules.canSubmit(draft: withSummary, verdict: .requestChanges, headSHA: head, permissions: open))
        XCTAssertFalse(PRReviewRules.canSubmit(draft: empty, verdict: .requestChanges, headSHA: head, permissions: open))
        XCTAssertTrue(PRReviewRules.canSubmit(draft: withComment, verdict: .requestChanges, headSHA: head, permissions: open))
        // Forgejo needs a summary to request changes, even with line comments; approve stays allowed.
        XCTAssertFalse(PRReviewRules.canSubmit(draft: withComment, verdict: .requestChanges, headSHA: head, permissions: forgejo))
        XCTAssertTrue(PRReviewRules.canSubmit(draft: withSummary, verdict: .requestChanges, headSHA: head, permissions: forgejo))
        XCTAssertTrue(PRReviewRules.canSubmit(draft: empty, verdict: .approve, headSHA: head, permissions: forgejo))
        XCTAssertTrue(PRReviewRules.summaryRequired(.requestChanges, permissions: forgejo))
        XCTAssertFalse(PRReviewRules.summaryRequired(.comment, permissions: forgejo))
        // A stale comment, a lost line-comment permission or no verdict blocks submit.
        let stale = PendingReviewDraft(summary: "x", comments: [pending("a", head: "old")])
        XCTAssertFalse(PRReviewRules.canSubmit(draft: stale, verdict: .approve, headSHA: head, permissions: open))
        let noInline = PRReviewPermissions(canInlineComment: false)
        XCTAssertFalse(PRReviewRules.canSubmit(draft: withComment, verdict: .approve, headSHA: head, permissions: noInline))
        XCTAssertTrue(PRReviewRules.canSubmit(draft: empty, verdict: .approve, headSHA: head, permissions: noInline))
        XCTAssertFalse(PRReviewRules.canSubmit(draft: withSummary, verdict: nil, headSHA: head, permissions: open))

        let approveOnly = PRReviewPermissions(verdicts: [.approve, .comment])
        XCTAssertEqual(PRReviewRules.offeredVerdicts(approveOnly), [.comment, .approve])
        XCTAssertEqual(PRReviewRules.effectiveVerdict(requested: .requestChanges, permissions: approveOnly), .comment)
        XCTAssertNil(PRReviewRules.effectiveVerdict(requested: .comment, permissions: PRReviewPermissions(verdicts: [])))
        XCTAssertEqual(ReviewVerdict.requestChanges.rawValue, "request-changes")
        XCTAssertEqual(ReviewVerdict.requestChanges.prEvent, .requestChanges)
    }

    func testReviewSheetCopyAndEntries() {
        XCTAssertEqual(PRReviewRules.submitTitle(verdict: .approve, isBusy: false), "Approve")
        XCTAssertEqual(PRReviewRules.submitTitle(verdict: .requestChanges, isBusy: false), "Request changes")
        XCTAssertEqual(PRReviewRules.submitTitle(verdict: .comment, isBusy: false), "Submit review")
        XCTAssertEqual(PRReviewRules.submitTitle(verdict: .approve, isBusy: true), "Submitting…")
        XCTAssertEqual(PRReviewRules.summaryPlaceholder(summaryRequired: true), "Summary required to request changes…")
        XCTAssertEqual(PRReviewRules.summaryPlaceholder(summaryRequired: false), "Summarize your review…")
        XCTAssertEqual(PRReviewRules.pendingCountLabel(1), "1 pending line comment")
        XCTAssertEqual(PRReviewRules.pendingCountLabel(3), "3 pending line comments")
        XCTAssertEqual(PRReviewRules.reviewSubtitle(number: 6472, headSHA: head), "#6472 · reviewing 4f1c2a9")
        XCTAssertEqual(PRReviewRules.reviewSubtitle(number: 6472, headSHA: nil), "#6472")
        XCTAssertEqual(PRReviewRules.submitEntryTitle(pendingCount: 2, permissions: PRReviewPermissions()), "Submit review · 2")
        XCTAssertEqual(PRReviewRules.submitEntryTitle(pendingCount: 0, permissions: PRReviewPermissions()), "Submit review")
        XCTAssertNil(PRReviewRules.submitEntryTitle(pendingCount: 2, permissions: PRReviewPermissions(verdicts: [])))
        XCTAssertEqual(PRReviewRules.lineCommentLabel(isReplacingDraft: false), "Add review comment")
        XCTAssertEqual(PRReviewRules.lineCommentLabel(isReplacingDraft: true), "Move draft to this line")
        XCTAssertEqual(
            PRReviewRules.lineCommentsBlockedMessage(changeRequestSingular: "merge request"),
            "You can no longer submit line comments on this merge request. Your drafts are kept here."
        )
        XCTAssertEqual(PRReviewRules.inlineCommentTitle(isEditing: true), "Edit review comment")
        XCTAssertEqual(PRReviewRules.inlineCommentSubtitle(number: 6472, position: .deleted(oldLine: 3)), "#6472 · Old line 3")
        XCTAssertEqual(PRReviewRules.saveTitle(isBusy: false), "Save draft")
    }

    func testClearSubmittedDropsOnlyUnchangedCommentsAndSummary() {
        let a = pending("a")
        let b = pending("b", body: "Second")
        let submitted = PendingReviewDraft(summary: "Ship it", comments: [a, b])
        var edited = b
        edited.body = "Second, edited while sending"
        var moved = a
        moved.oldPath = "old/Inbox.swift"
        let current = PendingReviewDraft(summary: "Ship it now", comments: [moved, edited, pending("c")])
        let cleared = PendingReviewDraft.clearSubmitted(current: current, submitted: submitted)
        XCTAssertEqual(cleared.summary, "Ship it now")
        XCTAssertEqual(cleared.comments.map(\.id), ["a", "b", "c"], "Changed comments (body or oldPath) survive")
        let same = PendingReviewDraft.clearSubmitted(current: submitted, submitted: submitted)
        XCTAssertEqual(same, PendingReviewDraft())
    }

    func testAnnotationsAnchorBySideAndHideOutdatedAndOtherHeadDrafts() {
        let lines = PreviewPRInlineReviewService.sampleContext.files[0].hunks[0].lines
        let threads = [
            ReviewThread(id: "right", path: samplePath, line: 43, side: .right, comments: []),
            ReviewThread(id: "left", path: samplePath, line: 43, side: .left, comments: []),
            ReviewThread(id: "outdated", path: samplePath, line: 42, isOutdated: true, comments: []),
            ReviewThread(id: "file", path: samplePath, line: nil, comments: []),
            ReviewThread(id: "elsewhere", path: "other.swift", line: 43, comments: []),
        ]
        let drafts = [
            pending("deleted", position: .deleted(oldLine: 43)),
            pending("left-context", position: .context(oldLine: 44, newLine: 46, side: .left)),
            pending("old-head", head: "old"),
        ]
        let layout = ReviewAnnotationLayout.annotations(path: samplePath, lines: lines, threads: threads, drafts: drafts, headSHA: head)
        XCTAssertEqual(layout.fileLevel.map(\.id), ["discussion:file"])
        XCTAssertEqual(layout.byLineIndex[2]?.map(\.id), ["discussion:right"])
        XCTAssertEqual(layout.byLineIndex[1]?.map(\.id), ["discussion:left", "draft:deleted"])
        XCTAssertEqual(layout.byLineIndex[5]?.map(\.id), ["draft:left-context"])
        XCTAssertEqual(layout.byLineIndex.values.flatMap { $0 }.count, 4)
    }

    func testDiscussionCopy() {
        let thread = ReviewThread(
            id: "t",
            path: "a.swift",
            line: 9,
            isResolved: true,
            isOutdated: true,
            comments: [ReviewThreadComment(id: "1", authorLogin: "mina", body: "Why?", createdAtMs: 0)],
            commentCount: 4
        )
        XCTAssertEqual(ReviewDiscussionRules.annotationText(thread), "mina · Resolved\nWhy?\n4 comments · Tap to open")
        let anonymous = ReviewThread(id: "u", path: nil, line: nil, comments: [ReviewThreadComment(id: "1", authorLogin: nil, body: "Hi", createdAtMs: 0)])
        XCTAssertEqual(ReviewDiscussionRules.annotationText(anonymous), "Discussion\nHi\n1 comment · Tap to open")
        XCTAssertEqual(ReviewDiscussionRules.annotationLabel(anonymous), "file")
        XCTAssertEqual(ReviewDiscussionRules.statusLabel(thread), "Resolved · Outdated")
        XCTAssertEqual(ReviewDiscussionRules.resolveLabel(isResolved: true), "Unresolve")
        XCTAssertEqual(ReviewDiscussionRules.locationLabel(thread), "a.swift:9")
        XCTAssertNil(ReviewDiscussionRules.locationLabel(anonymous))
        XCTAssertEqual(ReviewDiscussionRules.draftAnnotationText(pending("x", body: "Hold one")), "Pending review · Tap to edit\nHold one")
        XCTAssertEqual(ReviewAndDecisionsFormatting.relativeTime(fromMs: 1_000_000, nowMs: 1_030_000), "<1m")
        XCTAssertEqual(ReviewAndDecisionsFormatting.relativeTime(fromMs: 0, nowMs: 5 * 60_000), "5m")
        XCTAssertEqual(ReviewAndDecisionsFormatting.relativeTime(fromMs: 0, nowMs: 3 * 3_600_000), "3h")
        XCTAssertEqual(ReviewAndDecisionsFormatting.relativeTime(fromMs: 0, nowMs: 50 * 3_600_000), "2d")
        XCTAssertEqual(ReviewAndDecisionsFormatting.relativeTime(fromMs: 10_000, nowMs: 0), "<1m")
    }

    // MARK: - Design gate

    func testWave12EFilesPassTheNativeDesignGate() throws {
        let directory = NativeDesignGateTests.sourcesDirectory.appendingPathComponent("Features", isDirectory: true)
        let names = [
            "PRs/ReviewAndDecisionsModels.swift",
            "PRs/ReviewAndDecisionsViewModel.swift",
            "PRs/PRInlineReviewView.swift",
            "Inbox/DecisionHistoryScreenView.swift",
            "PRs/PromptLinksResolver.swift",
        ]
        var violations: [String] = []
        for name in names {
            let url = directory.appendingPathComponent(name)
            let text = try String(contentsOf: url, encoding: .utf8)
            violations += try NativeDesignGateTests.violations(in: text, path: name)
        }
        XCTAssertEqual(violations, [], violations.joined(separator: "\n"))
    }
}
