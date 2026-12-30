package si.goat.mobile.features.pullrequests.files

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PendingReviewComment
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestDiffResult
import si.goat.mobile.features.prs.data.PullRequestDiffRevision
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestOmittedFileStat
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestReviewThread
import si.goat.mobile.features.prs.data.PullRequestThreadComment
import si.goat.mobile.features.prs.files.PullRequestDiffPage
import si.goat.mobile.features.prs.files.PullRequestDiffRow
import si.goat.mobile.features.prs.files.PullRequestParsedDiff
import si.goat.mobile.features.prs.files.annotatePullRequestDiff
import si.goat.mobile.features.prs.files.buildPullRequestDiffRows
import si.goat.mobile.features.prs.files.combinePullRequestDiffPages
import si.goat.mobile.features.prs.files.discussionCommentCountLabel
import si.goat.mobile.features.prs.files.parsePullRequestUnifiedPatch
import si.goat.mobile.features.prs.files.retainPullRequestDiffPage
import si.goat.mobile.features.prs.files.reviewPosition
import si.goat.mobile.features.prs.files.reviewPositionLabel
import si.goat.mobile.features.prs.files.shownPatchIndices
import si.goat.mobile.features.prs.files.withWithheldFiles

class PullRequestFilesLogicTest {

    private val samplePatch = listOf(
        "diff --git a/app/src/main/java/Foo.kt b/app/src/main/java/Foo.kt",
        "--- a/app/src/main/java/Foo.kt",
        "+++ b/app/src/main/java/Foo.kt",
        "@@ -10,4 +10,5 @@ class Foo {",
        "     fun bar() {",
        "-        return 1",
        "+        val x = 2",
        "+        return x",
        "     }",
        "diff --git a/app/src/test/java/FooTest.kt b/app/src/test/java/FooTest.kt",
        "new file mode 100644",
        "--- /dev/null",
        "+++ b/app/src/test/java/FooTest.kt",
        "@@ -0,0 +1,3 @@",
        "+class FooTest {",
        "+    fun testBar() {}",
        "+}",
    ).joinToString("\n", postfix = "\n")

    @Test
    fun combinePagesAppliesOmittedStatsOrdersReviewFilesAndBuildsTruncatedNotice() {
        val page1 = PullRequestDiffPage(
            cursor = null,
            result = PullRequestDiffResult(
                patch = samplePatch + "diff --git a/big.json b/big.json\n--- a/big.json\n+++ b/big.json\n",
                truncated = true,
                nextCursor = "c2",
                omittedFileStats = listOf(PullRequestOmittedFileStat("big.json", additions = 500, deletions = 20)),
                revision = PullRequestDiffRevision("base1", "head1"),
            ),
        )
        val combined = combinePullRequestDiffPages(
            pages = listOf(page1),
            scope = "scope",
            terminology = ChangeRequestTerminology.forProvider("github"),
        ) as PullRequestParsedDiff.Files

        val big = combined.files.first { it.path == "big.json" }
        assertTrue(big.withheld)
        assertEquals(500, big.additions)
        assertEquals(20, big.deletions)
        assertEquals(
            "Some file contents are unavailable. Open the pull request on its provider to see the full changes.",
            combined.notice,
        )

        val withNotices = withWithheldFiles(combined, emptyMap(), canLoad = true, scope = "scope") as PullRequestParsedDiff.Files
        val withheldBig = withNotices.files.first { it.path == "big.json" }
        assertEquals("Diff too large to display. Tap to load it.", withheldBig.notice)
        assertTrue(withheldBig.noticeActionable)
    }

    @Test
    fun retainPullRequestDiffPageInvalidatesLaterPagesWhenAPageChanges() {
        val r1 = PullRequestDiffResult("diff --git a/a.kt b/a.kt\n@@ -1 +1 @@\n-a\n+b\n", false, "c2")
        val r2 = PullRequestDiffResult("diff --git a/b.kt b/b.kt\n@@ -1 +1 @@\n-c\n+d\n", false, null)
        val p1 = retainPullRequestDiffPage(emptyList(), null, r1)
        val p2 = retainPullRequestDiffPage(p1, "c2", r2)
        assertEquals(2, p2.size)

        // Identical page 1 keeps page 2.
        val same = retainPullRequestDiffPage(p2, null, r1.copy())
        assertEquals(2, same.size)

        // Changed page 1 drops page 2.
        val changed = retainPullRequestDiffPage(p2, null, r1.copy(patch = "diff --git a/a.kt b/a.kt\n@@ -1 +1 @@\n-a\n+z\n"))
        assertEquals(1, changed.size)
    }

    @Test
    fun annotatePullRequestDiffAttachesThreadsAndMatchingDraftsAndComputesPositions() {
        val parsed = parsePullRequestUnifiedPatch(samplePatch, scope = "s") as PullRequestParsedDiff.Files
        val baseRows = buildPullRequestDiffRows(parsed)

        val lineRow = baseRows.filterIsInstance<PullRequestDiffRow.Line>().first { it.line.newLineNumber == 11 }
        val pos = reviewPosition(lineRow)
        assertEquals(PullRequestReviewPosition.Added(11), pos)
        assertEquals("Line 11", reviewPositionLabel(pos!!))
        assertEquals("Old line 11", reviewPositionLabel(PullRequestReviewPosition.Deleted(11)))
        assertEquals("1 comment", discussionCommentCountLabel(1))
        assertEquals("3 comments", discussionCommentCountLabel(3))

        val thread = PullRequestReviewThread(
            id = "th-1",
            path = "app/src/main/java/Foo.kt",
            line = 11,
            side = PullRequestDiffSide.RIGHT,
            isResolved = true,
            isOutdated = false,
            comments = listOf(
                PullRequestThreadComment("c1", PullRequestActor("mina"), "Rename x", "2026-12-18T10:00:00Z", null),
            ),
            commentCount = 2,
        )
        val outdatedThread = thread.copy(id = "th-old", isOutdated = true)
        val matchingDraft = PendingReviewComment(
            id = "d-1",
            path = "app/src/main/java/Foo.kt",
            position = PullRequestReviewPosition.Added(12),
            body = "Consider returning directly",
            headSha = "sha-current",
            code = "        return x",
        )
        val staleDraft = matchingDraft.copy(id = "d-stale", headSha = "sha-old")

        val annotated = annotatePullRequestDiff(
            rows = baseRows,
            files = parsed.files,
            threads = listOf(thread, outdatedThread),
            drafts = listOf(matchingDraft, staleDraft),
            headSha = "sha-current",
        )

        val comments = annotated.filterIsInstance<PullRequestDiffRow.Comment>()
        assertEquals(2, comments.size)
        val threadComment = comments.first { it.discussionId == "th-1" }
        assertEquals("mina · Resolved\nRename x\n2 comments · Tap to open", threadComment.commentText)
        assertEquals("11", threadComment.commentRangeLabel)

        val draftComment = comments.first { it.draftId == "d-1" }
        assertEquals("Pending review · Tap to edit\nConsider returning directly", draftComment.commentText)
        assertEquals("12", draftComment.commentRangeLabel)
        assertNull(comments.firstOrNull { it.discussionId == "th-old" })
        assertNull(comments.firstOrNull { it.draftId == "d-stale" })
        assertNotNull(annotated.firstOrNull { it is PullRequestDiffRow.FileHeader && it.file.path == "app/src/main/java/Foo.kt" })
    }

    @Test
    fun shownPatchIndicesSkipsHiddenTestFilesAndParsesRenamedFiles() {
        val paths = listOf("src/a.kt", "src/aTest.kt", "src/b.kt", "src/c.kt", "src/d.kt")
        assertEquals(listOf(0, 2, 3), shownPatchIndices(paths, hideTestFiles = true, index = null))
        assertEquals(listOf(2, 3, 4), shownPatchIndices(paths, hideTestFiles = true, index = 2))

        val renamePatch = listOf(
            "diff --git a/old/Name.kt b/new/Name.kt",
            "similarity index 95%",
            "rename from old/Name.kt",
            "rename to new/Name.kt",
            "--- a/old/Name.kt",
            "+++ b/new/Name.kt",
            "@@ -1,1 +1,2 @@",
            " class Name",
            "+// renamed",
        ).joinToString("\n", postfix = "\n")
        val parsed = parsePullRequestUnifiedPatch(renamePatch, scope = "ren") as PullRequestParsedDiff.Files
        assertEquals("new/Name.kt", parsed.files.single().path)
        assertEquals("old/Name.kt", parsed.files.single().previousPath)
    }
}
