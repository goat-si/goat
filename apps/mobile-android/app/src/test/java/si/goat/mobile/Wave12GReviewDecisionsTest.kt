package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.reviewdecisions.DecisionEnvironment
import si.goat.mobile.features.reviewdecisions.DecisionHistoryFormat
import si.goat.mobile.features.reviewdecisions.DecisionHistoryPage
import si.goat.mobile.features.reviewdecisions.DecisionHistoryQuery
import si.goat.mobile.features.reviewdecisions.DecisionOption
import si.goat.mobile.features.reviewdecisions.DecisionRecord
import si.goat.mobile.features.reviewdecisions.DecisionStatus
import si.goat.mobile.features.reviewdecisions.LinkedDraftAction
import si.goat.mobile.features.reviewdecisions.PromptLinkParse
import si.goat.mobile.features.reviewdecisions.PromptLinksResolver
import si.goat.mobile.features.reviewdecisions.ReviewAndDecisionsViewModel
import si.goat.mobile.features.reviewdecisions.ReviewChange
import si.goat.mobile.features.reviewdecisions.ReviewCommentFormat
import si.goat.mobile.features.reviewdecisions.ReviewCommentTarget
import si.goat.mobile.features.reviewdecisions.ReviewDecisionsRepository
import si.goat.mobile.features.reviewdecisions.ReviewDiffParser
import si.goat.mobile.features.reviewdecisions.ReviewFilePreview
import si.goat.mobile.features.reviewdecisions.ReviewPreviewPolicy
import si.goat.mobile.features.reviewdecisions.ReviewRow
import si.goat.mobile.features.reviewdecisions.ReviewSuppressReason
import si.goat.mobile.features.reviewdecisions.ReviewWordDiff

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12GReviewDecisionsTest {

    @Before
    fun setUpMain() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDownMain() {
        Dispatchers.resetMain()
    }

    // ---------------------------------------------------------------------------------------------
    // 2. PR inline review (apps/mobile/src/features/review)
    // ---------------------------------------------------------------------------------------------

    private val samplePatch = listOf(
        "diff --git a/src/App.kt b/src/App.kt",
        "index 1111111..2222222 100644",
        "--- a/src/App.kt",
        "+++ b/src/App.kt",
        "@@ -1,4 +1,5 @@ fun main()",
        " line one",
        "-old two",
        "-old three",
        "+new two",
        "+new three",
        "+new four",
        " line four",
    ).joinToString("\n")

    @Test
    fun parserEmitsHunkRowsDeletesBeforeAddsPairsAndPreviewPolicy() {
        val file = ReviewDiffParser.parseFilePatch("f1", "src/App.kt", samplePatch)
        val hunk = file.rows.first() as ReviewRow.Hunk
        assertEquals("@@ -1,4 +1,5 @@", hunk.header)
        assertEquals("fun main()", hunk.context)
        assertEquals("f1:hunk:0", hunk.id)
        val lines = file.lines
        assertEquals(
            listOf(ReviewChange.CONTEXT, ReviewChange.DELETE, ReviewChange.DELETE, ReviewChange.ADD, ReviewChange.ADD, ReviewChange.ADD, ReviewChange.CONTEXT),
            lines.map { it.change },
        )
        assertEquals(1 to 1, lines[0].oldLineNumber to lines[0].newLineNumber)
        assertEquals(2 to null, lines[1].oldLineNumber to lines[1].newLineNumber)
        assertEquals(null to 2, lines[3].oldLineNumber to lines[3].newLineNumber)
        assertEquals(4 to 5, lines[6].oldLineNumber to lines[6].newLineNumber)
        assertEquals("new two", lines[3].content)
        assertEquals(3, lines[1].comparisonIndex)
        assertEquals(1, lines[3].comparisonIndex)
        assertNull(lines[5].comparisonIndex)
        assertNull(lines[0].comparisonIndex)

        val (oldRanges, newRanges) = ReviewWordDiff.ranges("old two", "new two")
        assertEquals(listOf(0..2), oldRanges)
        assertEquals(listOf(0..2), newRanges)
        assertEquals(emptyList<IntRange>() to emptyList<IntRange>(), ReviewWordDiff.ranges("a".repeat(1_001), "b"))

        assertEquals(ReviewFilePreview.Render, ReviewPreviewPolicy.previewState(file))
        val image = ReviewPreviewPolicy.previewState(file.copy(path = "assets/logo.png")) as ReviewFilePreview.Suppressed
        assertEquals(ReviewSuppressReason.NON_TEXT, image.reason)
        assertEquals("Non-text file", image.title)
        assertEquals("Diff preview is not available for this file format.", image.message)
        assertNull(image.actionLabel)
        val bigPatch = "@@ -1,500 +1,500 @@\n" + (1..500).joinToString("\n") { " line $it" }
        val big = ReviewDiffParser.parseFilePatch("f2", "big.kt", bigPatch)
        val large = ReviewPreviewPolicy.previewState(big) as ReviewFilePreview.Suppressed
        assertEquals(ReviewSuppressReason.LARGE, large.reason)
        assertEquals("Large diff", large.title)
        assertEquals("Load diff", large.actionLabel)
        assertEquals(ReviewFilePreview.Render, ReviewPreviewPolicy.previewState(big, revealed = true))
    }

    @Test
    fun rangeLabelsSelectedDiffContextBlockRoundTripAndFailClosedParse() {
        val lines = ReviewDiffParser.parseFilePatch("f1", "src/App.kt", samplePatch).lines
        fun target(s: Int, e: Int) = ReviewCommentTarget("git:branch-range", "Changes", "src/App.kt", lines, s, e)
        assertEquals("+2 to +4", ReviewCommentFormat.rangeLabel(target(3, 5)))
        assertEquals("-2", ReviewCommentFormat.rangeLabel(target(1, 1)))
        // unified number = newLineNumber ?? oldLineNumber (reviewCommentSelection.ts:181-183)
        assertEquals("1 to 5", ReviewCommentFormat.rangeLabel(target(0, 6)))
        assertEquals("Line 2", ReviewCommentFormat.selectionLabel(target(3, 3)))
        assertEquals("Lines 2-4", ReviewCommentFormat.selectionLabel(target(3, 5)))
        assertEquals("No selection", ReviewCommentFormat.selectionLabel(null))
        assertEquals("@@ -2,2 +2,1 @@\n-old two\n-old three\n+new two", ReviewCommentFormat.selectedDiff(target(1, 3)))

        assertEquals("a &amp; &quot;b&quot; &lt;c&gt;", ReviewCommentFormat.escapeAttribute("a & \"b\" <c>"))
        assertEquals("a & \"b\" <c>", ReviewCommentFormat.unescapeAttribute("a &amp; &quot;b&quot; &lt;c&gt;"))
        assertEquals("&amp;lt;", ReviewCommentFormat.unescapeAttribute("&amp;amp;lt;"))

        val block = ReviewCommentFormat.formatContext(target(3, 4), "  Rename this  ")
        assertTrue(block.startsWith("<review_comment sectionId=\"git:branch-range\" sectionTitle=\"Changes\" filePath=\"src/App.kt\" startIndex=\"3\" endIndex=\"4\" rangeLabel=\"+2 to +3\">\nRename this\n```diff\n"))
        assertTrue(block.endsWith("```\n</review_comment>"))
        val parsed = ReviewCommentFormat.parse(block)!!
        assertEquals("src/App.kt", parsed.filePath)
        assertEquals(3, parsed.startIndex)
        assertEquals(4, parsed.endIndex)
        assertEquals("Rename this", parsed.comment)
        assertEquals("diff", parsed.fenceLanguage)
        assertNull(ReviewCommentFormat.parse("<review_comment sectionId=\"s\" startIndex=\"1\" endIndex=\"2\">x</review_comment>"))
        assertNull(ReviewCommentFormat.parse("<review_comment sectionId=\"s\" filePath=\"a\" startIndex=\"-1\" endIndex=\"2\">x</review_comment>"))

        val backticks = lines.toMutableList().also { it[0] = it[0].copy(content = "a ```` b") }
        val fenced = ReviewCommentFormat.formatContext(ReviewCommentTarget("s", "T", "p", backticks, 0, 0), "c")
        assertTrue(fenced.contains("`````diff\n"))
    }

    private class FakeDecisionRepo(var result: Result<DecisionHistoryPage>) : ReviewDecisionsRepository {
        val pending = mutableMapOf<String, CompletableDeferred<Result<DecisionHistoryPage>>>()
        val queries = mutableListOf<DecisionHistoryQuery>()
        override suspend fun loadDecisions(query: DecisionHistoryQuery): Result<DecisionHistoryPage> {
            queries += query
            return pending[query.status ?: "all"]?.await() ?: result
        }
    }

    @Test
    fun staleHistoryResponseCannotOverwriteNewFilter() {
        for (oldCompletesFirst in listOf(true, false)) {
            val repo = FakeDecisionRepo(Result.success(DecisionHistoryPage(emptyList())))
            val old = CompletableDeferred<Result<DecisionHistoryPage>>()
            val latest = CompletableDeferred<Result<DecisionHistoryPage>>()
            repo.pending["all"] = old
            repo.pending["open"] = latest
            val vm = ReviewAndDecisionsViewModel(repo, listOf(DecisionEnvironment("e1", "mbp")))
            vm.setIncludeClosed(true)
            vm.setIncludeClosed(false)
            val oldPage = Result.success(DecisionHistoryPage(listOf(decision(DecisionStatus.ANSWERED))))
            val newPage = Result.success(DecisionHistoryPage(listOf(decision(DecisionStatus.OPEN))))
            if (oldCompletesFirst) { old.complete(oldPage); latest.complete(newPage) }
            else { latest.complete(newPage); old.complete(oldPage) }
            assertEquals(DecisionStatus.OPEN, vm.uiState.value.history.sections.single().page!!.items.single().status)
        }
    }

    private fun decision(status: DecisionStatus, answer: String? = null) = DecisionRecord(
        id = "d1", environmentId = "e1", host = "mbp", title = "Ship it?", context = "Release cut",
        options = listOf(DecisionOption("yes", "Yes", "Deploys now"), DecisionOption("no", "No")), recommended = "yes",
        requiredProfile = "readonly", expiresAtMs = null, status = status, answer = answer, answeredBy = "jun",
        answeredByLabel = null, createdAtMs = 1, updatedAtMs = 2, humanRequired = true,
    )

    @Test
    fun reviewViewModelSelectionGesturesInsertCommentAtCaretAndHistoryToggle() {
        val repo = FakeDecisionRepo(Result.success(DecisionHistoryPage(listOf(decision(DecisionStatus.OPEN)))))
        val vm = ReviewAndDecisionsViewModel(repo, listOf(DecisionEnvironment("e1", "mbp")))
        assertTrue(vm is androidx.lifecycle.ViewModel)
        val file = ReviewDiffParser.parseFilePatch("f1", "src/App.kt", samplePatch)
        vm.loadReview("git:branch-range", "Changes", listOf(file))

        vm.longPressLine("src/App.kt", 3)
        assertNotNull(vm.uiState.value.pendingRange)
        assertNull(vm.uiState.value.target)
        assertFalse(vm.uiState.value.composerOpen)
        vm.tapLine("src/App.kt", 5)
        assertEquals(3 to 5, vm.uiState.value.target?.startIndex to vm.uiState.value.target?.endIndex)
        assertNotNull(vm.uiState.value.pendingRange)
        vm.tapLine("src/App.kt", 1)
        assertEquals(1 to 3, vm.uiState.value.target?.startIndex to vm.uiState.value.target?.endIndex)

        vm.openComposer()
        vm.updateComment("   ")
        assertFalse(vm.uiState.value.canSubmitComment)
        vm.updateComment("Please split this")
        assertTrue(vm.uiState.value.canSubmitComment)
        vm.setComposerDraft("Look:", caret = 5)
        vm.submitComment()
        val draft = vm.uiState.value.composerDraft
        assertTrue(draft.startsWith("Look: <review_comment "))
        assertTrue(draft.endsWith("</review_comment> "))
        assertTrue(draft.contains("Please split this"))
        assertEquals(draft.length, vm.uiState.value.composerCaret)
        assertEquals(1, vm.uiState.value.contextRecordCount)
        assertNull(vm.uiState.value.target)
        assertFalse(vm.uiState.value.composerOpen)
        assertEquals("", vm.uiState.value.commentDraft)

        // a second comment at the caret needs no extra leading space
        vm.loadReview("git:branch-range", "Changes", listOf(file))
        vm.tapLine("src/App.kt", 0)
        assertTrue(vm.uiState.value.composerOpen)
        vm.updateComment("ctx")
        vm.submitComment()
        assertEquals(2, Regex("<review_comment ").findAll(vm.uiState.value.composerDraft).count())
        assertTrue(vm.uiState.value.composerDraft.contains("</review_comment> <review_comment "))

        // COMPOSER_CONTEXT_MAX_RECORDS = 200: the 201st record is refused with an alert
        repeat(198) {
            vm.tapLine("src/App.kt", 0)
            vm.updateComment("c$it")
            vm.submitComment()
        }
        assertEquals(200, vm.uiState.value.contextRecordCount)
        assertNull(vm.uiState.value.alert)
        val before = vm.uiState.value.composerDraft
        vm.tapLine("src/App.kt", 0)
        vm.updateComment("one too many")
        vm.submitComment()
        assertEquals(before, vm.uiState.value.composerDraft)
        assertEquals(200, vm.uiState.value.contextRecordCount)
        assertEquals("Too many context items", vm.uiState.value.alert?.title)
        assertEquals("Remove some context from the draft and try again.", vm.uiState.value.alert?.message)
        vm.dismissAlert()
        assertNull(vm.uiState.value.alert)

        vm.refreshHistory()
        assertEquals(DecisionHistoryQuery(environmentId = "e1", status = "open", limit = 100), repo.queries.last())
        assertEquals(1, vm.uiState.value.history.sections.single().page!!.items.size)
        vm.setIncludeClosed(true)
        assertEquals(DecisionHistoryQuery(environmentId = "e1", status = null, limit = 100), repo.queries.last())
        repo.result = Result.failure(IllegalStateException("boom"))
        vm.refreshHistory()
        assertEquals("boom", vm.uiState.value.history.sections.single().error)
        assertFalse(vm.uiState.value.history.sections.single().loading)
        repo.result = Result.failure(IllegalStateException("ECONNRESET"))
        vm.refreshHistory()
        assertEquals("Could not load decisions. Try Refresh.", vm.uiState.value.history.sections.single().error)
    }

    @Test
    fun decisionHistoryCopyMatchesSettingsDecisionInboxScreen() {
        assertEquals("Decision inbox", DecisionHistoryFormat.SCREEN_TITLE)
        assertEquals("Decision history", DecisionHistoryFormat.CLOCK_ACCESSIBILITY_LABEL)
        assertEquals("Decisions your agents asked for. Answer open decisions in the Inbox tab.", DecisionHistoryFormat.INTRO)
        assertEquals("Show answered and expired", DecisionHistoryFormat.toggleLabel(false))
        assertEquals("Show open only", DecisionHistoryFormat.toggleLabel(true))
        assertEquals(DecisionHistoryQuery("e1", "open", 100), DecisionHistoryQuery.of("e1", false))
        assertEquals(DecisionHistoryQuery("e1", null, 100), DecisionHistoryQuery.of("e1", true))
        assertEquals("Read-only", DecisionHistoryFormat.profileLabel("readonly"))
        assertEquals("Read-only", DecisionHistoryFormat.profileLabel("read-only"))
        assertEquals("Owner", DecisionHistoryFormat.profileLabel("owner"))
        assertEquals("Answer as: pilot", DecisionHistoryFormat.profileLabel("pilot"))
        assertEquals("Open · Read-only · Human response required · mbp", DecisionHistoryFormat.metaLine(decision(DecisionStatus.OPEN)))
        assertEquals(listOf("Yes (recommended): Deploys now", "No"), DecisionHistoryFormat.optionLines(decision(DecisionStatus.OPEN)))
        assertNull(DecisionHistoryFormat.answerLine(decision(DecisionStatus.OPEN)))
        assertEquals("Answered: Yes · jun", DecisionHistoryFormat.answerLine(decision(DecisionStatus.ANSWERED, answer = "yes")))
        assertEquals("Answered: custom · jun", DecisionHistoryFormat.answerLine(decision(DecisionStatus.ANSWERED, answer = "custom")))
        assertEquals("No open decisions.", DecisionHistoryFormat.emptyTitle(false))
        assertEquals("No decisions yet.", DecisionHistoryFormat.emptyTitle(true))
        assertEquals("When an agent needs a choice or approval, it appears here and in the Inbox tab.", DecisionHistoryFormat.emptyBody(false))
        assertEquals("Decisions requested by agents on this machine will appear here.", DecisionHistoryFormat.emptyBody(true))
    }

    // packages/shared/src/promptLinks.ts + promptLinks.test.ts, prompt-link-model.ts, usePromptLinkResolver.ts
    @Test
    fun promptLinksAcceptAppSchemesResolveOutcomesAndRefuseUnsafeInput() {
        assertEquals("/new", PromptLinksResolver.appPath("goat2://new?prompt=hi")?.path)
        assertEquals("hi", PromptLinksResolver.appPath("goat2-dev://new?prompt=hi")?.query?.get("prompt"))
        assertEquals("/env1/thr1", PromptLinksResolver.appPath("t3code://threads/env1/thr1?prompt=x")?.path)
        assertEquals("/new", PromptLinksResolver.appPath("goat://new?prompt=x")?.path)
        assertEquals("/new", PromptLinksResolver.appPath("https://app.t3.codes/new?prompt=x")?.path)
        assertNull(PromptLinksResolver.appPath("https://evil.test/new?prompt=x"))
        assertNull(PromptLinksResolver.appPath("goat2://app/index.html"))
        assertNull(PromptLinksResolver.appPath("goat3://new"))
        assertNull(PromptLinksResolver.appPath("goat2://threads/a/b/c"))

        val ok = PromptLinksResolver.resolve("goat2://new?prompt=Fix%20the%20bug&repo=jun/goat&provider=Codex") as PromptLinkParse.NewThread
        assertEquals("Fix the bug", ok.prompt.text)
        assertEquals("jun/goat", ok.repository)
        assertEquals("codex", ok.provider)
        assertEquals("This prompt came from a link. Read it before you send.", PromptLinksResolver.promptNotice(ok.prompt))
        val thread = PromptLinksResolver.resolve("goat2://threads/env1/thr1?prompt=hello") as PromptLinkParse.ThreadPrompt
        assertEquals("env1" to "thr1", thread.environmentId to thread.threadId)
        assertEquals("hello", thread.prompt.text)
        val missing = PromptLinksResolver.resolve("goat2://new?prompt=x&repo=jun/goat", hasRepository = { false }) as PromptLinkParse.MissingRepository
        assertEquals("You don't have jun/goat", missing.title)
        assertEquals(listOf("Cancel", "Use without project", "Clone"), missing.choices)
        val missingPr = PromptLinksResolver.resolve("goat2://new?pr=jun/goat%2342", hasRepository = { false }) as PromptLinkParse.MissingRepository
        assertEquals(listOf("Cancel", "Clone"), missingPr.choices)

        assertEquals("Could not open link", (PromptLinksResolver.resolve("goat2://new") as PromptLinkParse.Refused).title)
        assertEquals("This link has no prompt.", (PromptLinksResolver.resolve("goat2://new") as PromptLinkParse.Refused).message)
        assertNull(PromptLinksResolver.resolve("https://example.com/new?prompt=x"))
        assertEquals(
            "This link names a repository GOAT cannot read.",
            (PromptLinksResolver.parseNewThreadLink(mapOf("prompt" to "x", "repo" to "../etc")) as PromptLinkParse.Refused).message,
        )
        assertEquals(
            "This prompt is longer than 8,000 characters, so GOAT did not open it.",
            (PromptLinksResolver.parseNewThreadLink(mapOf("prompt" to "a".repeat(8_001))) as PromptLinkParse.Refused).message,
        )
        assertEquals(
            "This prompt had only hidden characters, so it may be malicious. GOAT did not open it.",
            (PromptLinksResolver.parseNewThreadLink(mapOf("prompt" to "\u200B\u200E")) as PromptLinkParse.Refused).message,
        )
        val pr = PromptLinksResolver.parseNewThreadLink(mapOf("pr" to "https://github.com/jun/goat/pull/42")) as PromptLinkParse.PullRequest
        assertEquals(42, pr.pullRequest.number)
        assertNull(pr.prompt)
        assertEquals(
            "This link names a pull request GOAT cannot read.",
            (PromptLinksResolver.parseNewThreadLink(mapOf("pr" to "jun/goat#0")) as PromptLinkParse.Refused).message,
        )
        assertEquals("jun/goat", PromptLinksResolver.parseRepository("https://github.com/jun/goat.git"))
        assertNull(PromptLinksResolver.parseRepository("a/.."))
        val hidden = PromptLinksResolver.sanitizePrompt("\u200Bhi\u200B")
        assertEquals("hi", hidden.text)
        assertEquals(2, hidden.removedHiddenCount)
        assertEquals(
            "This prompt had hidden characters, it may be malicious. They were removed. Read it before you send.",
            PromptLinksResolver.promptNotice(hidden),
        )
        assertEquals(LinkedDraftAction.FILL, PromptLinksResolver.linkedDraftAction("  ", "x"))
        assertEquals(LinkedDraftAction.KEEP, PromptLinksResolver.linkedDraftAction("x", "x"))
        assertEquals(LinkedDraftAction.ASK, PromptLinksResolver.linkedDraftAction("other", "x"))
    }
}
