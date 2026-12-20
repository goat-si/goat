package si.goat.mobile.features.pullrequests.files

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestDiffInput
import si.goat.mobile.features.prs.data.PullRequestDiffResult
import si.goat.mobile.features.prs.data.PullRequestDiffRevision
import si.goat.mobile.features.prs.data.PullRequestFileViewedChange
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.files.PullRequestDiffRow
import si.goat.mobile.features.prs.files.PullRequestFileDiffStateHolder
import si.goat.mobile.features.prs.files.PullRequestFileFilterPreferences
import si.goat.mobile.features.prs.files.PullRequestFilesStateHolder
import si.goat.mobile.features.prs.files.PullRequestParsedDiff

@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestFilesStateHolderTest {

    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val offlineTarget = PullRequestTarget("host-cc03-ts", "proj-goat", "goat-si/goat", 6537)

    @Test
    fun filesSheetLoadsFilesFiltersTestsAndTogglesViewedWithRollbackOnError() = runTest(UnconfinedTestDispatcher()) {
        val base = previewClientWithOfflineMachine()
        var failViewed = false
        val client = object : GoatCoreClient by base {
            override suspend fun setPullRequestFilesViewed(
                ref: PullRequestRef,
                files: List<PullRequestFileViewedChange>,
            ): CoreValueResult<Unit> = if (failViewed) {
                CoreValueResult.Failure("Host refused viewed toggle")
            } else {
                base.setPullRequestFilesViewed(ref, files)
            }
        }
        val prefs = PullRequestFileFilterPreferences()
        val holder = PullRequestFilesStateHolder(
            target = target6537,
            commit = null,
            coreClient = client,
            preferences = prefs,
            scope = backgroundScope,
        )
        holder.load()

        val initial = holder.uiState.value
        assertFalse(initial.isLoading)
        assertNull(initial.error)
        val parsed = initial.parsed as PullRequestParsedDiff.Files
        assertEquals(2, parsed.fileCount)
        assertTrue(initial.viewedSupported)
        assertTrue(initial.canToggleViewed)
        assertEquals("2 changed files · 0 viewed · Test files included", initial.summaryDescription)

        // Hide test files hides ReviewWordDiffTest.kt
        holder.toggleHideTestFiles()
        val hidden = holder.uiState.value
        assertEquals(1, (hidden.parsed as PullRequestParsedDiff.Files).fileCount)
        assertEquals(1, hidden.hiddenTestFileCount)
        assertEquals("1 visible file · 0 viewed · 1 test file hidden", hidden.summaryDescription)

        // Toggle viewed succeeds
        val path = "app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt"
        holder.toggleViewed(path)
        assertTrue(holder.uiState.value.isViewed(path))

        // Rollback on failure
        failViewed = true
        holder.toggleViewed(path)
        assertTrue("Failed unview must roll back to viewed", holder.uiState.value.isViewed(path))
        assertEquals("Host refused viewed toggle", holder.uiState.value.viewedError)
    }

    @Test
    fun filesSheetSupportsPagedDiffAndRetryOnSecondPageError() = runTest(UnconfinedTestDispatcher()) {
        val base = previewClientWithOfflineMachine()
        var failSecondPage = true
        val client = object : GoatCoreClient by base {
            override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> {
                if (input.cursor == null) {
                    return CoreValueResult.Success(
                        PullRequestDiffResult(
                            patch = "diff --git a/a.kt b/a.kt\n--- a/a.kt\n+++ b/a.kt\n@@ -1,1 +1,2 @@\n a\n+b\n",
                            truncated = false,
                            nextCursor = "page-2",
                            revision = PullRequestDiffRevision("base1", "head1"),
                        ),
                    )
                }
                if (failSecondPage) {
                    return CoreValueResult.Failure("Page 2 timed out")
                }
                return CoreValueResult.Success(
                    PullRequestDiffResult(
                        patch = "diff --git a/b.kt b/b.kt\n--- a/b.kt\n+++ b/b.kt\n@@ -1,1 +1,2 @@\n c\n+d\n",
                        truncated = false,
                        nextCursor = null,
                        revision = PullRequestDiffRevision("base1", "head1"),
                    ),
                )
            }
        }
        val holder = PullRequestFilesStateHolder(
            target = target6537,
            commit = null,
            coreClient = client,
            preferences = PullRequestFileFilterPreferences(),
            scope = backgroundScope,
        )
        holder.load()
        assertEquals(1, (holder.uiState.value.parsed as PullRequestParsedDiff.Files).fileCount)
        assertEquals("page-2", holder.uiState.value.nextCursor)

        holder.loadMore()
        assertEquals("Page 2 timed out", holder.uiState.value.error)
        assertEquals("page-2", holder.uiState.value.nextCursor)

        failSecondPage = false
        holder.retry()
        assertNull(holder.uiState.value.error)
        assertNull(holder.uiState.value.nextCursor)
        assertEquals(2, (holder.uiState.value.parsed as PullRequestParsedDiff.Files).fileCount)
    }

    @Test
    fun filesSheetSurfacesOfflineEnvironmentAndCapabilityUnavailable() = runTest(UnconfinedTestDispatcher()) {
        val base = previewClientWithOfflineMachine()
        val offlineHolder = PullRequestFilesStateHolder(
            target = offlineTarget,
            commit = null,
            coreClient = base,
            preferences = PullRequestFileFilterPreferences(),
            scope = backgroundScope,
        )
        offlineHolder.load()
        assertNotNull(offlineHolder.uiState.value.error)
        assertFalse(offlineHolder.uiState.value.canToggleViewed)

        val noDiffClient = object : GoatCoreClient by base {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                val res = base.loadPullRequestDetail(ref) as CoreValueResult.Success
                return CoreValueResult.Success(res.value.copy(capabilities = res.value.capabilities.copy(diff = false)))
            }
        }
        val noDiffHolder = PullRequestFilesStateHolder(
            target = target6537,
            commit = null,
            coreClient = noDiffClient,
            preferences = PullRequestFileFilterPreferences(),
            scope = backgroundScope,
        )
        noDiffHolder.load()
        assertEquals("Changed files aren't available on this host.", noDiffHolder.uiState.value.unavailableMessage)
    }

    @Test
    fun fileDiffDetectsStaleBranchBlocksLineCommentsAndReloadsCleanly() = runTest(UnconfinedTestDispatcher()) {
        val base = previewClientWithOfflineMachine()
        var headSha = "sha-v1"
        val client = object : GoatCoreClient by base {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                val res = base.loadPullRequestDetail(ref) as CoreValueResult.Success
                return CoreValueResult.Success(res.value.copy(headSha = headSha))
            }
        }
        val drafts = PullRequestReviewDraftStore()
        val holder = PullRequestFileDiffStateHolder(
            target = target6537,
            initialPath = "app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
            commit = null,
            replacingDraftId = null,
            coreClient = client,
            drafts = drafts,
            preferences = PullRequestFileFilterPreferences(),
            scope = backgroundScope,
        )
        holder.load()
        assertFalse(holder.uiState.value.staleDiff)
        assertTrue(holder.uiState.value.canCommentOnDiff)
        assertEquals("Changes", holder.uiState.value.title)

        // Branch advances on remote; detail refresh flags staleDiff and disables line comments.
        headSha = "sha-v2"
        holder.refreshDetail()
        assertTrue(holder.uiState.value.staleDiff)
        assertFalse(holder.uiState.value.canCommentOnDiff)

        // Reload changes syncs diffHeadSha to sha-v2 and re-enables line comments.
        holder.reloadChanges()
        assertFalse(holder.uiState.value.staleDiff)
        assertTrue(holder.uiState.value.canCommentOnDiff)
        assertEquals("sha-v2", holder.uiState.value.diffHeadSha)
    }

    @Test
    fun fileDiffSelectsLinesTogglesWordWrapAndHandlesCommitMode() = runTest(UnconfinedTestDispatcher()) {
        val base = previewClientWithOfflineMachine()
        val drafts = PullRequestReviewDraftStore()
        val prefs = PullRequestFileFilterPreferences()
        val holder = PullRequestFileDiffStateHolder(
            target = target6537,
            initialPath = "app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
            commit = null,
            replacingDraftId = null,
            coreClient = base,
            drafts = drafts,
            preferences = prefs,
            scope = backgroundScope,
        )
        holder.load()

        val firstLine = holder.uiState.value.rows.filterIsInstance<PullRequestDiffRow.Line>().first()
        holder.selectRow(firstLine.id)
        assertEquals(firstLine.id, holder.uiState.value.selectedRowId)
        assertNotNull(holder.selectedLineCommentRequest())

        assertFalse(holder.uiState.value.wordWrap)
        holder.toggleWordWrap()
        assertTrue(holder.uiState.value.wordWrap)

        // Commit mode titles "Commit changes" and disables PR inline commenting.
        val commitHolder = PullRequestFileDiffStateHolder(
            target = target6537,
            initialPath = "app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
            commit = "1f2e3d4c",
            replacingDraftId = null,
            coreClient = base,
            drafts = drafts,
            preferences = prefs,
            scope = backgroundScope,
        )
        commitHolder.load()
        assertEquals("Commit changes", commitHolder.uiState.value.title)
        assertFalse(commitHolder.uiState.value.canCommentOnDiff)
    }

    @Test
    fun fileDiffAutoPagesToRequestedPathAndTogglesViewedAutoCollapsing() = runTest(UnconfinedTestDispatcher()) {
        val base = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by base {
            override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> {
                return if (input.cursor == null) {
                    CoreValueResult.Success(
                        PullRequestDiffResult(
                            patch = "diff --git a/first.kt b/first.kt\n--- a/first.kt\n+++ b/first.kt\n@@ -1,1 +1,2 @@\n a\n+b\n",
                            truncated = false,
                            nextCursor = "p2",
                            revision = PullRequestDiffRevision("b1", "h1"),
                        ),
                    )
                } else {
                    CoreValueResult.Success(
                        PullRequestDiffResult(
                            patch = "diff --git a/second.kt b/second.kt\n--- a/second.kt\n+++ b/second.kt\n@@ -1,1 +1,2 @@\n c\n+d\n",
                            truncated = false,
                            nextCursor = null,
                            revision = PullRequestDiffRevision("b1", "h1"),
                        ),
                    )
                }
            }
        }
        val holder = PullRequestFileDiffStateHolder(
            target = target6537,
            initialPath = "second.kt",
            commit = null,
            coreClient = client,
            drafts = PullRequestReviewDraftStore(),
            preferences = PullRequestFileFilterPreferences(),
            scope = backgroundScope,
        )
        holder.load()
        assertEquals("second.kt", holder.uiState.value.targetFile?.path)
        assertEquals(2, holder.uiState.value.files.size)

        val fileId = holder.uiState.value.files.first { it.path == "second.kt" }.id
        holder.toggleViewedFile(fileId)
        assertTrue(holder.uiState.value.isFileViewed("second.kt"))
        assertTrue(fileId in holder.uiState.value.collapsedFileIds)

        holder.toggleViewedFile(fileId)
        assertFalse(holder.uiState.value.isFileViewed("second.kt"))
        assertFalse(fileId in holder.uiState.value.collapsedFileIds)
    }

    @Test
    fun filesSheetHidesViewedWhenHostReportsUnsupportedMethod() = runTest(UnconfinedTestDispatcher()) {
        val base = previewClientWithOfflineMachine()
        val unsupportedClient = object : GoatCoreClient by base {
            override suspend fun loadPullRequestFilesViewed(ref: PullRequestRef) =
                CoreValueResult.Failure("""Method "pullRequests.filesViewed" is not supported by this host.""")
        }
        val holder = PullRequestFilesStateHolder(
            target = target6537,
            commit = null,
            coreClient = unsupportedClient,
            preferences = PullRequestFileFilterPreferences(),
            scope = backgroundScope,
        )
        holder.load()
        assertFalse(holder.uiState.value.viewedSupported)
        assertFalse(holder.uiState.value.canToggleViewed)
        assertNull(holder.uiState.value.viewedError)
    }

    @Test
    fun filesSectionLoadsChangeBreakdownAndWithheldFileLoadsOnDemand() = runTest(UnconfinedTestDispatcher()) {
        val base = previewClientWithOfflineMachine()
        val withheldClient = object : GoatCoreClient by base {
            override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> {
                if (input.path == "big.kt") {
                    return CoreValueResult.Success(
                        PullRequestDiffResult(
                            patch = "diff --git a/big.kt b/big.kt\n--- a/big.kt\n+++ b/big.kt\n@@ -1,1 +1,2 @@\n a\n+loaded\n",
                            truncated = false,
                            nextCursor = null,
                        ),
                    )
                }
                return CoreValueResult.Success(
                    PullRequestDiffResult(
                        patch = "diff --git a/big.kt b/big.kt\n--- a/big.kt\n+++ b/big.kt\n",
                        truncated = false,
                        nextCursor = null,
                        omittedFileStats = listOf(si.goat.mobile.features.prs.data.PullRequestOmittedFileStat("big.kt", 10, 2)),
                    ),
                )
            }
        }
        val holder = PullRequestFilesStateHolder(
            target = target6537,
            commit = null,
            coreClient = withheldClient,
            preferences = PullRequestFileFilterPreferences(),
            scope = backgroundScope,
            includeBreakdown = true,
        )
        holder.load()
        assertNotNull(holder.uiState.value.breakdown)
        val initialBig = (holder.uiState.value.parsed as PullRequestParsedDiff.Files).files.single()
        assertTrue(initialBig.withheld)
        assertEquals("Diff too large to display. Tap to load it.", initialBig.notice)

        holder.loadWithheldFile("big.kt")
        val loadedBig = (holder.uiState.value.parsed as PullRequestParsedDiff.Files).files.single()
        assertFalse(loadedBig.withheld)
        assertTrue(loadedBig.rows.isNotEmpty())
    }
}
