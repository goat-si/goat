package si.goat.mobile.features

import java.io.File
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.diff.DiffViewerViewModel
import si.goat.mobile.features.devtools.diff.FfiDiffFileStatus
import si.goat.mobile.features.devtools.diff.FfiDiffLineKind
import si.goat.mobile.features.devtools.diff.FfiDiffParseConfig
import si.goat.mobile.features.devtools.diff.FfiDiffScope
import si.goat.mobile.features.devtools.diff.RustWave2DiffReadStoreAdapter
import si.goat.mobile.features.git.FfiGitFileStatus
import si.goat.mobile.features.git.FfiGitRepoSnapshot
import si.goat.mobile.features.git.FfiGitWorkingFile
import si.goat.mobile.features.git.FfiGitWriteAction
import si.goat.mobile.features.git.GitActionStateStore
import si.goat.mobile.features.git.GitChangedFile
import si.goat.mobile.features.git.GitThreadStatusSnapshot
import si.goat.mobile.features.git.RustWave2GitWriteStoreAdapter
import si.goat.mobile.features.prs.data.FfiPrCheckConclusion
import si.goat.mobile.features.prs.data.FfiPrCheckRollupState
import si.goat.mobile.features.prs.data.FfiPrCheckRun
import si.goat.mobile.features.prs.data.FfiPrCheckStatus
import si.goat.mobile.features.prs.data.FfiPrDetailInput
import si.goat.mobile.features.prs.data.FfiPrFilter
import si.goat.mobile.features.prs.data.FfiPrMergeableState
import si.goat.mobile.features.prs.data.FfiPrReviewComment
import si.goat.mobile.features.prs.data.FfiPrReviewEvent
import si.goat.mobile.features.prs.data.FfiPrState
import si.goat.mobile.features.prs.data.RustWave2PrStoreAdapter
import si.goat.mobile.features.prs.files.PullRequestParsedDiff
import si.goat.mobile.features.prs.files.parsePullRequestUnifiedPatch
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.preview.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
class WaveArchAndroidMig04Test {

    @After
    fun tearDown() {
        RustWave2PrStoreAdapter.resetBindingFactoryForTests()
        RustWave2DiffReadStoreAdapter.resetBindingFactoryForTests()
        RustWave2GitWriteStoreAdapter.resetBindingFactoryForTests()
        GitActionStateStore.clearAllForTest()
    }

    @Test
    fun prStoreAdapter_computesCheckRollup_guardsStaleObservation_andFiltersDeterministically() {
        val store = RustWave2PrStoreAdapter.create()

        val created = store.upsertPr(
            FfiPrDetailInput(
                prId = "goat-si/goat#6888",
                repo = "goat-si/goat",
                number = 6888L,
                title = "Wave 2 Rust FFI",
                body = "PR body",
                author = "jun",
                url = "https://github.com/goat-si/goat/pull/6888",
                state = FfiPrState.OPEN,
                mergeable = FfiPrMergeableState.MERGEABLE,
                headRef = "goat2_rust_wave2_base",
                baseRef = "goat2",
                headSha = "1d50f532b6",
                observedSeq = 2L,
                watched = true,
                checks = listOf(
                    FfiPrCheckRun("c2", "clippy", FfiPrCheckStatus.COMPLETED, FfiPrCheckConclusion.SUCCESS),
                    FfiPrCheckRun("c1", "android", FfiPrCheckStatus.IN_PROGRESS, FfiPrCheckConclusion.PENDING),
                ),
                reviewComments = listOf(
                    FfiPrReviewComment("r2", "alice", "nit", "a.kt", 10, resolved = true, createdAtMs = 200L, event = FfiPrReviewEvent.COMMENT),
                    FfiPrReviewComment("r1", "bob", "fix", "b.kt", 4, resolved = false, createdAtMs = 100L, event = FfiPrReviewEvent.REQUEST_CHANGES),
                ),
                updatedAtMs = 1000L,
            ),
        ).getOrThrow()

        assertEquals(FfiPrCheckRollupState.PENDING, created.summary.checkRollup.state)
        assertEquals(2, created.summary.commentCount)
        assertEquals(1, created.summary.unresolvedCommentCount)
        assertEquals("r1", created.reviewComments.first().commentId)
        assertTrue(created.summary.watched)

        // Stale observedSeq must be rejected.
        val staleSeq = store.upsertPr(
            FfiPrDetailInput(
                prId = "goat-si/goat#6888",
                repo = "goat-si/goat",
                number = 6888L,
                title = "Old",
                body = "",
                author = "jun",
                url = null,
                state = FfiPrState.OPEN,
                mergeable = FfiPrMergeableState.UNKNOWN,
                headRef = "goat2_rust_wave2_base",
                baseRef = "goat2",
                headSha = "1d50f532b6",
                observedSeq = 1L,
                watched = null,
                checks = emptyList(),
                reviewComments = emptyList(),
                updatedAtMs = 900L,
            ),
        )
        assertTrue(staleSeq.isFailure)

        // Stale head SHA check update must fail; matching SHA succeeds and flips rollup to FAILING.
        assertTrue(store.upsertChecks("goat-si/goat#6888", "wrong-sha", emptyList()).isFailure)
        val rollup = store.upsertChecks(
            "goat-si/goat#6888",
            "1d50f532b6",
            listOf(FfiPrCheckRun("c1", "android", FfiPrCheckStatus.COMPLETED, FfiPrCheckConclusion.FAILURE)),
        ).getOrThrow()
        assertEquals(FfiPrCheckRollupState.FAILING, rollup.state)
        assertEquals(1, rollup.failed)

        val filtered = store.setFilter(
            FfiPrFilter(state = FfiPrState.OPEN, watchedOnly = true, searchQuery = "#6888"),
        ).getOrThrow()
        assertEquals(1, filtered.size)
        assertEquals("goat-si/goat#6888", filtered.first().prId)

        val snap = store.snapshot().getOrThrow()
        assertEquals(1, snap.totalCount)
        assertEquals(1, snap.watchedCount)
        val drained = store.drainChanges(65_536L).getOrThrow()
        assertTrue(drained.changes.isNotEmpty())
        assertEquals(0L, store.pendingChanges().getOrThrow())
    }

    @Test
    fun diffReadStoreAdapter_parsesUnifiedDiff_preservesReviewedFlags_andPowersPrDiffParser() {
        val store = RustWave2DiffReadStoreAdapter.create(
            FfiDiffParseConfig(maxTotalBytes = 1_048_576L, maxFileBytes = 262_144L, maxLinesPerFile = 500),
        )
        val sampleDiff = """
            diff --git a/src/Main.kt b/src/Main.kt
            index 1111111..2222222 100644
            --- a/src/Main.kt
            +++ b/src/Main.kt
            @@ -1,2 +1,3 @@ fun main()
             fun main() {
            -    println("old")
            +    println("new")
            +    println("extra")
             }
            diff --git a/assets/icon.png b/assets/icon.png
            Binary files a/assets/icon.png and b/assets/icon.png differ
        """.trimIndent()

        val summaries = store.loadUnifiedDiff(FfiDiffScope.WORKING_TREE, sampleDiff).getOrThrow()
        assertEquals(2, summaries.size)
        val ktSummary = summaries.first { it.path == "src/Main.kt" }
        assertEquals("kotlin", ktSummary.syntaxHint)
        assertEquals(2, ktSummary.additions)
        assertEquals(1, ktSummary.deletions)
        val binSummary = summaries.first { it.path == "assets/icon.png" }
        assertTrue(binSummary.isBinary)
        assertEquals(FfiDiffFileStatus.BINARY, binSummary.status)

        assertTrue(store.toggleReviewed(FfiDiffScope.WORKING_TREE, "src/Main.kt").getOrThrow())
        // Reloading same scope preserves reviewed flag for surviving paths.
        val reloaded = store.loadUnifiedDiff(FfiDiffScope.WORKING_TREE, sampleDiff).getOrThrow()
        assertTrue(reloaded.first { it.path == "src/Main.kt" }.reviewed)

        val fileDetail = store.fileDiff(FfiDiffScope.WORKING_TREE, "src/Main.kt").getOrThrow()
        assertEquals(1, fileDetail.hunks.size)
        assertEquals(FfiDiffLineKind.ADDITION, fileDetail.hunks.first().lines[2].kind)

        // PR unified patch parser routes cleanly through RustWave2DiffReadStoreAdapter.
        val parsedPr = parsePullRequestUnifiedPatch(sampleDiff, scope = "mig04") as PullRequestParsedDiff.Files
        assertEquals(2, parsedPr.fileCount)
        assertEquals(2, parsedPr.additions)
        assertEquals(1, parsedPr.deletions)
    }

    @Test
    fun diffViewerViewModel_tracksReviewedStateThroughDiffReadStoreAdapter() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val vm = DiffViewerViewModel(
            threadId = "env-1::thr-1",
            initialScope = DiffScope.WORKING_TREE,
            coreClient = PreviewGoatCoreClient(),
            scope = TestScope(dispatcher),
        )
        vm.load()
        advanceUntilIdle()
        val firstPath = vm.uiState.value.snapshot?.files?.firstOrNull()?.path
        assertNotNull(firstPath)
        vm.toggleReviewed(firstPath!!)
        advanceUntilIdle()
        assertTrue(vm.uiState.value.snapshot?.files?.first { it.path == firstPath }?.reviewed == true)
    }

    @Test
    fun gitWriteStoreAdapter_validatesPathsBranchesWorktrees_andEnforcesSingleUseConfirmation() {
        val store = RustWave2GitWriteStoreAdapter.create("env-1", "/repo/goat")
        store.applySnapshot(
            FfiGitRepoSnapshot(
                environmentId = "env-1",
                repoPath = "/repo/goat",
                currentBranch = "goat2",
                hasMergeConflicts = false,
                files = listOf(
                    FfiGitWorkingFile("src/App.kt", FfiGitFileStatus.MODIFIED, staged = false, unstaged = true, untracked = false, conflicted = false),
                ),
                branches = listOf("goat2"),
                worktrees = emptyList(),
            ),
        ).getOrThrow()

        // Validation guards matching crates/goat2-client-core/src/domains/git_write/validation.rs
        assertTrue(store.selectForStage(listOf("../escape.kt")).isFailure)
        assertTrue(store.selectForStage(listOf("/abs/path.kt")).isFailure)
        assertTrue(store.buildCreateBranchRequest("-bad-start", null, true).isFailure)
        assertTrue(store.buildCreateBranchRequest("bad..ref", null, true).isFailure)
        assertTrue(store.buildCreateWorktreeRequest("feat/ok", "../outside", null).isFailure)

        // Valid stage + commit flow
        store.selectForStage(listOf("src/App.kt")).getOrThrow()
        val stageReq = store.buildStageRequest().getOrThrow()
        assertEquals("git_stage", stageReq.method)
        store.setCommitDraft("feat: wire git store", "details", amend = false).getOrThrow()
        assertEquals("feat: wire git store", store.commitDraft().getOrThrow().subject)
        val commitReq = store.buildCommitRequest().getOrThrow()
        assertEquals("git_commit", commitReq.method)

        // Single-use confirmation challenge fence with TTL
        assertTrue(store.buildDiscardRequest(listOf("src/App.kt"), null, 1_000L).isFailure)
        val challenge = store.requestConfirmation(FfiGitWriteAction.DISCARD_CHANGES, listOf("src/App.kt"), 1_000L).getOrThrow()
        assertTrue(challenge.token.startsWith("gitc_"))
        // Expired token rejected
        assertTrue(store.buildDiscardRequest(listOf("src/App.kt"), challenge.token, 100_000L).isFailure)
        // Fresh token succeeds once, replay rejected
        val fresh = store.requestConfirmation(FfiGitWriteAction.DISCARD_CHANGES, listOf("src/App.kt"), 2_000L).getOrThrow()
        val discardReq = store.buildDiscardRequest(listOf("src/App.kt"), fresh.token, 2_500L).getOrThrow()
        assertEquals("git_discard_changes", discardReq.method)
        assertTrue(store.buildDiscardRequest(listOf("src/App.kt"), fresh.token, 2_600L).isFailure)

        // GitActionStateStore hydrates per-thread GitWriteStoreAdapter on recordLatestStatus
        val ref = GoatThreadRef("env-1", "thr-1")
        GitActionStateStore.recordLatestStatus(
            ref,
            GitThreadStatusSnapshot(
                isRepo = true,
                refName = "feat/mig04",
                cwd = "/repo/goat",
                hasWorkingTreeChanges = true,
                workingTreeFiles = listOf(GitChangedFile("src/App.kt", 10, 2)),
            ),
        )
        assertNotNull(GitActionStateStore.writeStoreFor(ref))
        assertNull(GitActionStateStore.latestStatusFor(GoatThreadRef("env-1", "missing")))
    }

    @Test
    fun wave2Adapters_areZeroReflectionAndCarryBeta7DirectBindMarkers() {
        val cwd = File(System.getProperty("user.dir") ?: ".")
        val mainJavaDir = listOf(
            File(cwd, "src/main/java"),
            File(cwd, "app/src/main/java"),
            File(cwd, "apps/mobile-android/app/src/main/java"),
        ).firstOrNull { it.isDirectory }
        assertNotNull("Could not locate app/src/main/java from ${cwd.absolutePath}", mainJavaDir)
        val adapters = listOf(
            File(mainJavaDir!!, "si/goat/mobile/features/prs/data/RustWave2PrStoreAdapter.kt"),
            File(mainJavaDir, "si/goat/mobile/features/devtools/diff/RustWave2DiffReadStoreAdapter.kt"),
            File(mainJavaDir, "si/goat/mobile/features/git/RustWave2GitWriteStoreAdapter.kt"),
        )
        for (file in adapters) {
            assertTrue("Adapter missing: ${file.path}", file.isFile)
            val content = file.readText()
            assertTrue("Missing BETA7_DIRECT_UNIFFI_BIND in ${file.name}", "BETA7_DIRECT_UNIFFI_BIND" in content)
            assertFalse("Reflection forbidden in ${file.name}", "java.lang.reflect" in content)
            assertFalse("Class.forName forbidden in ${file.name}", "Class.forName" in content)
        }
    }
}
