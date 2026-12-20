package si.goat.mobile.features.pullrequests.activity

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.prs.data.PullRequestReviewGuide
import si.goat.mobile.features.prs.data.PullRequestReviewGuideAttentionKind
import si.goat.mobile.features.prs.data.PullRequestReviewGuideExcerpt
import si.goat.mobile.features.prs.data.PullRequestReviewGuideFile
import si.goat.mobile.features.prs.data.PullRequestReviewGuideNote
import si.goat.mobile.features.prs.data.PullRequestReviewGuideResult
import si.goat.mobile.features.prs.data.PullRequestReviewGuideRun
import si.goat.mobile.features.prs.data.PullRequestReviewGuideStop
import si.goat.mobile.features.prs.activity.GuideDiffFocus
import si.goat.mobile.features.prs.activity.GuideDiffRowKind
import si.goat.mobile.features.prs.activity.GuideFocusableRow
import si.goat.mobile.features.prs.activity.GuideNoticeKind
import si.goat.mobile.features.prs.activity.computeGuideNoticeState
import si.goat.mobile.features.prs.activity.deriveReviewGuideState
import si.goat.mobile.features.prs.activity.extractGuideExcerptRows
import si.goat.mobile.features.prs.activity.guideAttentionLabel
import si.goat.mobile.features.prs.activity.guideFocusedRows
import si.goat.mobile.features.prs.activity.letterStopNotes
import si.goat.mobile.features.prs.activity.parseUnifiedPatchFiles
import si.goat.mobile.features.prs.activity.stepTourPosition
import si.goat.mobile.features.prs.activity.stopFilePaths

class PullRequestGuideLogicTest {
    private val samplePatch = """
        diff --git a/src/tray.ts b/src/tray.ts
        --- a/src/tray.ts
        +++ b/src/tray.ts
        @@ -10,5 +10,6 @@ function tray()
         const a = 1;
        -const size = pick();
        +const size = "xs";
        +const variant = "tray";
         const b = 2;
         const c = 3;
         const d = 4;
        @@ -40,3 +41,2 @@ function footer()
         keep();
        -dropped();
         tail();
    """.trimIndent() + "\n"

    private val sampleGuide = PullRequestReviewGuide(
        headSha = "sha-old",
        generatedAt = "2026-12-18T23:00:00Z",
        modelLabel = "Claude Sonnet 4",
        stops = listOf(
            PullRequestReviewGuideStop(
                title = "Tray",
                summary = "Updated tray size.",
                attention = PullRequestReviewGuideStop.Attention(
                    PullRequestReviewGuideAttentionKind.CONTRACT,
                    "Check callers.",
                ),
                excerpts = listOf(PullRequestReviewGuideExcerpt("src/tray.ts", "new", 11, 12, "Size change")),
                files = listOf(
                    PullRequestReviewGuideFile("src/tray.ts", "Main file"),
                    PullRequestReviewGuideFile("src/extra.ts", null),
                ),
                notes = listOf(
                    PullRequestReviewGuideNote("src/tray.ts", 11, "First", "Body A"),
                    PullRequestReviewGuideNote("src/tray.ts", 12, "Second", "Body B"),
                ),
                questions = listOf("Is xs right?"),
            ),
        ),
    )

    @Test
    fun parsesPatchRowsAndExtractsExcerptIncludingReplacedDeletions() {
        val byPath = parseUnifiedPatchFiles(samplePatch)
        val rows = byPath["src/tray.ts"]!!
        assertEquals(10, rows.size)
        assertEquals(GuideDiffRowKind.CONTEXT to Pair(10, 10), rows[0].kind to Pair(rows[0].oldLine, rows[0].newLine))
        assertEquals(GuideDiffRowKind.DELETION to Pair(11, null), rows[1].kind to Pair(rows[1].oldLine, rows[1].newLine))
        assertEquals(GuideDiffRowKind.ADDITION to Pair(null, 11), rows[2].kind to Pair(rows[2].oldLine, rows[2].newLine))
        assertEquals(GuideDiffRowKind.ADDITION to Pair(null, 12), rows[3].kind to Pair(rows[3].oldLine, rows[3].newLine))

        val newSlice = extractGuideExcerptRows(rows, PullRequestReviewGuideExcerpt("src/tray.ts", "new", 11, 12, ""))
        assertEquals(
            listOf(GuideDiffRowKind.DELETION, GuideDiffRowKind.ADDITION, GuideDiffRowKind.ADDITION),
            newSlice.map { it.kind },
        )

        val oldSlice = extractGuideExcerptRows(rows, PullRequestReviewGuideExcerpt("src/tray.ts", "old", 41, 41, ""))
        assertEquals(listOf(GuideDiffRowKind.DELETION to 41), oldSlice.map { it.kind to it.oldLine })
    }

    @Test
    fun focusesRangeAcrossDiffSidesInEitherDirection() {
        val rows = listOf(
            GuideFocusableRow(id = "file", fileId = "f", isLine = false),
            GuideFocusableRow(id = "a", fileId = "f", isLine = true, oldLineNumber = 12),
            GuideFocusableRow(id = "b", fileId = "f", isLine = true, oldLineNumber = 13),
            GuideFocusableRow(id = "c", fileId = "f", isLine = true, newLineNumber = 12),
            GuideFocusableRow(id = "d", fileId = "f", isLine = true, newLineNumber = 13),
            GuideFocusableRow(id = "other", fileId = "other", isLine = true, newLineNumber = 13),
        )
        assertEquals(
            listOf("a", "b", "c", "d"),
            guideFocusedRows(rows, "f", GuideDiffFocus(side = "old", start = 12, end = 13, endSide = "new")).map { it.id },
        )
        assertEquals(
            listOf("a", "b", "c", "d"),
            guideFocusedRows(rows, "f", GuideDiffFocus(side = "new", start = 13, end = 12, endSide = "old")).map { it.id },
        )
        assertEquals(
            listOf("a", "b"),
            guideFocusedRows(rows, "f", GuideDiffFocus(side = "old", start = 12, end = 13)).map { it.id },
        )
        assertEquals(
            emptyList<String>(),
            guideFocusedRows(rows, "f", GuideDiffFocus(side = "old", start = 99, end = 13, endSide = "new")).map { it.id },
        )
    }

    @Test
    fun derivesStaleRunningFailedAndNoticeStatesMatchingRnCopy() {
        val staleData = PullRequestReviewGuideResult(guide = sampleGuide, run = null, currentHeadSha = "sha-new")
        val derivedStale = deriveReviewGuideState(staleData)
        assertTrue(derivedStale.stale)
        assertFalse(derivedStale.running)
        assertNull(derivedStale.failure)

        val staleNotice = computeGuideNoticeState(staleData, isPending = false, running = false, startError = null, error = null)
        assertEquals(GuideNoticeKind.STALE, staleNotice.kind)
        assertEquals("New changes since this guide", staleNotice.title)
        assertEquals("Rewrite guide", staleNotice.action)

        val failedData = PullRequestReviewGuideResult(
            guide = null,
            run = PullRequestReviewGuideRun.Failed("sha-new", "2026-12-19T00:00:00Z", "Rate limit"),
            currentHeadSha = "sha-new",
        )
        val failedNotice = computeGuideNoticeState(failedData, isPending = false, running = false, startError = null, error = null)
        assertEquals(GuideNoticeKind.FAILED, failedNotice.kind)
        assertEquals("Could not write guide", failedNotice.title)
        assertEquals("Rate limit", failedNotice.description)
        assertEquals("Try again", failedNotice.action)

        val writingEmpty = computeGuideNoticeState(
            PullRequestReviewGuideResult(null, PullRequestReviewGuideRun.Running("sha-new", "2026-12-19T00:00:00Z"), "sha-new"),
            isPending = false,
            running = true,
            startError = null,
            error = null,
        )
        assertEquals(GuideNoticeKind.WRITING, writingEmpty.kind)
        assertEquals("Writing guide…", writingEmpty.action)

        val writingWithGuide = computeGuideNoticeState(staleData, isPending = false, running = true, startError = null, error = null)
        assertEquals("Rewriting…", writingWithGuide.action)

        val emptyNotice = computeGuideNoticeState(
            PullRequestReviewGuideResult(null, null, "sha-new"),
            isPending = false,
            running = false,
            startError = null,
            error = null,
        )
        assertEquals(GuideNoticeKind.EMPTY, emptyNotice.kind)
        assertEquals("Write guide", emptyNotice.action)

        val loadingNotice = computeGuideNoticeState(null, isPending = true, running = false, startError = null, error = null)
        assertEquals(GuideNoticeKind.LOADING, loadingNotice.kind)
        assertEquals("Loading guide…", loadingNotice.action)
    }

    @Test
    fun tourHelpersLetterNotesCollectPathsAndClampStep() {
        val stop = sampleGuide.stops.first()
        assertEquals(listOf("src/tray.ts", "src/extra.ts"), stopFilePaths(stop))
        assertEquals(listOf("A", "B"), letterStopNotes(stop).map { it.marker })
        assertEquals(0, stepTourPosition(0, -1, 3))
        assertEquals(2, stepTourPosition(1, 1, 3))
        assertEquals(2, stepTourPosition(2, 1, 3))
        assertEquals("A contract to check", guideAttentionLabel(PullRequestReviewGuideAttentionKind.CONTRACT))
        assertEquals("An accessibility call", guideAttentionLabel(PullRequestReviewGuideAttentionKind.ACCESSIBILITY))

        val manyNotes = (1..27).map { i ->
            PullRequestReviewGuideNote("src/tray.ts", i, "Note $i", "Body $i")
        }
        val lettered = letterStopNotes(stop.copy(notes = manyNotes))
        assertEquals("A", lettered.first().marker)
        assertEquals("Z", lettered[25].marker)
        assertEquals("27", lettered[26].marker)
    }

    @Test
    fun parsesRenamedFilesAndOldSideReplacementAdditions() {
        val renamedPatch = """
            diff --git a/old/name.kt b/new/name.kt
            --- a/old/name.kt
            +++ b/new/name.kt
            @@ -5,2 +5,2 @@
            -val before = 1
            +val after = 2
             val keep = 3
        """.trimIndent() + "\n"
        val parsed = parseUnifiedPatchFiles(renamedPatch)
        assertTrue("new/name.kt" in parsed)
        assertTrue("old/name.kt" in parsed)

        val oldSlice = extractGuideExcerptRows(
            parsed["new/name.kt"]!!,
            PullRequestReviewGuideExcerpt("new/name.kt", "old", 5, 5, ""),
        )
        assertEquals(
            listOf(GuideDiffRowKind.DELETION, GuideDiffRowKind.ADDITION),
            oldSlice.map { it.kind },
        )
    }

    @Test
    fun ignoresFailedRunForOlderHeadShaAndReportsUnavailableError() {
        val oldFailure = PullRequestReviewGuideResult(
            guide = sampleGuide.copy(headSha = "sha-current"),
            run = PullRequestReviewGuideRun.Failed("sha-other", "2026-12-19T00:00:00Z", "Old error"),
            currentHeadSha = "sha-current",
        )
        val derived = deriveReviewGuideState(oldFailure)
        assertNull(derived.failure)
        val ready = computeGuideNoticeState(oldFailure, isPending = false, running = false, startError = null, error = null)
        assertEquals(GuideNoticeKind.READY, ready.kind)

        val unavailable = computeGuideNoticeState(null, isPending = false, running = false, startError = null, error = "Network down")
        assertEquals(GuideNoticeKind.UNAVAILABLE, unavailable.kind)
        assertEquals("Could not refresh guide", unavailable.title)
        assertEquals("Network down", unavailable.description)
    }
}
