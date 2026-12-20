package si.goat.mobile.features.pullrequests.files

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
import si.goat.mobile.features.prs.files.ChangedFileKind
import si.goat.mobile.features.prs.files.PullRequestDiffPage
import si.goat.mobile.features.prs.files.PullRequestDiffRow
import si.goat.mobile.features.prs.files.PullRequestFileSheetItem
import si.goat.mobile.features.prs.files.PullRequestParsedDiff
import si.goat.mobile.features.prs.files.annotatePullRequestDiff
import si.goat.mobile.features.prs.files.buildPullRequestDiffRows
import si.goat.mobile.features.prs.files.classifyChangedFile
import si.goat.mobile.features.prs.files.combinePullRequestDiffPages
import si.goat.mobile.features.prs.files.discussionCommentCountLabel
import si.goat.mobile.features.prs.files.fileDirectory
import si.goat.mobile.features.prs.files.filterPullRequestTestFiles
import si.goat.mobile.features.prs.files.groupByDirectory
import si.goat.mobile.features.prs.files.isPullRequestTestFile
import si.goat.mobile.features.prs.files.orderDiffFilesForReview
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
    fun classifyChangedFileMatchesRnRules() {
        assertEquals(ChangedFileKind.GENERATED, classifyChangedFile("pnpm-lock.yaml"))
        assertEquals(ChangedFileKind.GENERATED, classifyChangedFile("src/api/schema.generated.ts"))
        assertEquals(ChangedFileKind.GENERATED, classifyChangedFile("src/__generated__/types.ts"))
        assertEquals(ChangedFileKind.MOCKS, classifyChangedFile("src/__fixtures__/pr.json"))
        assertEquals(ChangedFileKind.MOCKS, classifyChangedFile("src/MockClock.ts"))
        assertEquals(ChangedFileKind.CODE, classifyChangedFile("src/Mockup.ts"))
        assertEquals(ChangedFileKind.TESTS, classifyChangedFile("app/src/test/java/FooTest.kt"))
        assertEquals(ChangedFileKind.TESTS, classifyChangedFile("src/Foo.test.tsx"))
        assertEquals(ChangedFileKind.CODE, classifyChangedFile("src/Latest.java"))
        assertEquals(ChangedFileKind.DOCS, classifyChangedFile("docs/README.md"))
        assertEquals(ChangedFileKind.CODE, classifyChangedFile("requirements.txt"))
        assertEquals(ChangedFileKind.CODE, classifyChangedFile("CMakeLists.txt"))

        assertTrue(isPullRequestTestFile("src/Foo.test.ts"))
        assertTrue(isPullRequestTestFile("src/MockClock.ts"))
        assertFalse(isPullRequestTestFile("src/Foo.kt"))
    }

    @Test
    fun groupByDirectoryPreservesOrderAndResumesDirectoryHeaders() {
        val parsed = parsePullRequestUnifiedPatch(
            listOf(
                "diff --git a/a/one.kt b/a/one.kt\n--- a/a/one.kt\n+++ b/a/one.kt\n@@ -1,1 +1,2 @@\n a\n+b\n",
                "diff --git a/a/sub/two.kt b/a/sub/two.kt\n--- a/a/sub/two.kt\n+++ b/a/sub/two.kt\n@@ -1,1 +1,2 @@\n a\n+b\n",
                "diff --git a/a/three.kt b/a/three.kt\n--- a/a/three.kt\n+++ b/a/three.kt\n@@ -1,1 +1,2 @@\n a\n+b\n",
            ).joinToString(""),
            scope = "test",
        ) as PullRequestParsedDiff.Files

        val expanded = groupByDirectory(parsed.files, collapsed = emptySet())
        assertEquals(
            listOf("dir:a", "file:a/one.kt", "dir:a/sub", "file:a/sub/two.kt", "dir:a", "file:a/three.kt"),
            expanded.map {
                when (it) {
                    is PullRequestFileSheetItem.Directory -> "dir:${it.directory}"
                    is PullRequestFileSheetItem.FileItem -> "file:${it.file.path}"
                }
            },
        )

        val collapsedA = groupByDirectory(parsed.files, collapsed = setOf("a"))
        assertEquals(
            listOf("dir:a", "dir:a/sub", "file:a/sub/two.kt", "dir:a"),
            collapsedA.map {
                when (it) {
                    is PullRequestFileSheetItem.Directory -> "dir:${it.directory}"
                    is PullRequestFileSheetItem.FileItem -> "file:${it.file.path}"
                }
            },
        )
        assertEquals("", fileDirectory("README.md"))
        assertEquals("a/b", fileDirectory("a/b/c.kt"))
    }

    @Test
    fun filterPullRequestTestFilesHidesTestsUnlessExplicitlyIncluded() {
        val parsed = parsePullRequestUnifiedPatch(samplePatch, scope = "s") as PullRequestParsedDiff.Files
        assertEquals(2, parsed.fileCount)

        val filtered = filterPullRequestTestFiles(parsed, hideTestFiles = true) as PullRequestParsedDiff.Files
        assertEquals(1, filtered.fileCount)
        assertEquals(listOf("app/src/main/java/Foo.kt"), filtered.files.map { it.path })
        assertEquals(2, filtered.additions)
        assertEquals(1, filtered.deletions)

        val withIncluded = filterPullRequestTestFiles(
            parsed,
            hideTestFiles = true,
            includePath = "app/src/test/java/FooTest.kt",
        ) as PullRequestParsedDiff.Files
        assertEquals(2, withIncluded.fileCount)
    }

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
    fun orderDiffFilesForReviewOrdersDependenciesBeforeDependentsAndTestsAfterSource() {
        val patch = listOf(
            "diff --git a/src/consumer.ts b/src/consumer.ts\n--- a/src/consumer.ts\n+++ b/src/consumer.ts\n@@ -1,1 +1,2 @@\n+import { x } from \"./dep\"\n export const y = 1\n",
            "diff --git a/src/dep.test.ts b/src/dep.test.ts\n--- a/src/dep.test.ts\n+++ b/src/dep.test.ts\n@@ -1,1 +1,2 @@\n+test('dep', () => {})\n",
            "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml\n--- a/pnpm-lock.yaml\n+++ b/pnpm-lock.yaml\n@@ -1,1 +1,2 @@\n+lock: 1\n",
            "diff --git a/src/dep.ts b/src/dep.ts\n--- a/src/dep.ts\n+++ b/src/dep.ts\n@@ -1,1 +1,2 @@\n+export const x = 1\n",
        ).joinToString("")
        val parsed = parsePullRequestUnifiedPatch(patch, scope = "ord") as PullRequestParsedDiff.Files
        val ordered = orderDiffFilesForReview(parsed.files).map { it.path }
        assertEquals(
            listOf("src/dep.ts", "src/consumer.ts", "src/dep.test.ts", "pnpm-lock.yaml"),
            ordered,
        )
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
