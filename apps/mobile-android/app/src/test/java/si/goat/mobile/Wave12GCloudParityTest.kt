package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.library.projects.*

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12GCloudParityTest {
    private val dispatcher = UnconfinedTestDispatcher()

    @Before fun setup() = Dispatchers.setMain(dispatcher)
    @After fun teardown() = Dispatchers.resetMain()

    /** apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:324-334,484-491 */
    @Test fun expiresWhileReviewIsIdle() {
        val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository(), nowMs = {
            1_000_000L + dispatcher.scheduler.currentTime
        })
        val hash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"
        vm.scanQr("goat2-approve:mesh/v1?c=${"A".repeat(22)}&p=$hash&m=mesh-1&a=studio&r=${"C".repeat(16)}&e=1002")
        vm.updateCode("123456")
        assertEquals(QrApprovalPhase.REVIEW, vm.uiState.value.qr.phase)
        dispatcher.scheduler.advanceTimeBy(1000)
        dispatcher.scheduler.runCurrent()
        assertEquals(1_001_000L, vm.uiState.value.qr.nowMs)
        assertEquals("1s", vm.uiState.value.qr.expiresLabel)
        assertTrue(vm.uiState.value.qr.approveEnabled)
        dispatcher.scheduler.advanceTimeBy(1000)
        dispatcher.scheduler.runCurrent()
        assertEquals(1_002_000L, vm.uiState.value.qr.nowMs)
        assertEquals("Expired", vm.uiState.value.qr.expiresLabel)
        assertFalse(vm.uiState.value.qr.approveEnabled)
        vm.closeQr()
    }

    /** apps/mobile/src/features/sharing/incoming-share-inbox.ts:47-49 */
    @Test fun refreshCannotRaceConsumptionAndRestoreRemovedDraft() {
        val draft = IncomingShareDraft("id", 1, "text", emptyList(), emptyList())
        val gate = CompletableDeferred<Unit>()
        var consumed = false
        val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun pendingShares(ingestNative: Boolean): Result<List<IncomingShareDraft>> {
                gate.await()
                return Result.success(listOf(draft))
            }
            override suspend fun consumeShare(id: String): Result<Unit> {
                consumed = true
                return Result.success(Unit)
            }
        }
        val vm = CloudAndProjectsViewModel(repo)
        vm.loadShares()
        vm.consumeShare(draft.id)
        assertFalse(consumed)
        gate.complete(Unit)
        assertTrue(consumed)
        assertTrue(vm.uiState.value.shares.isEmpty())
    }

    /** apps/mobile/src/features/threads/ThreadRouteScreen.tsx:1066-1075 */
    @Test fun failedPhaseAloneCannotAuthorizeRetry() {
        var attempts = 0
        val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun latestCloudRun(threadId: String) = Result.success<CloudRunCard?>(
                CloudRunCard("Codex", CloudRunPhase.FAILED, "Codex stopped with an error", null,
                    emptyList(), null, null, null, null),
            )
            override suspend fun retryCloudRun(threadId: String): Result<Unit> {
                attempts++
                return Result.success(Unit)
            }
        }
        val vm = CloudAndProjectsViewModel(repo)
        vm.loadCloudRun("thread")
        vm.retryCloudRun("thread")
        assertEquals(0, attempts)
    }

    /** apps/mobile/src/features/sharing/incoming-share-model.ts:59-64 */
    @Test fun onlyFullFileSchemeCanImportOrDeleteSharedCopies() {
        val cache = "file:///data/data/app/cache/"
        val path = "///data/data/app/cache/shared-0f8fad5b-d9cb-469f-a165-70867728950e/notes.txt"
        for (scheme in listOf("f", "fi", "fil", "filex", "file+", "", "file ")) {
            assertFalse(scheme, IncomingShareModel.isAcceptedFileUri("$scheme:$path"))
            assertFalse(scheme, IncomingShareModel.canDeleteSharedFile("$scheme:$path", cache))
            assertFalse(scheme, IncomingShareModel.canDeleteSharedFile("file:$path", "$scheme:" + cache.substringAfter(':')))
        }
        assertTrue(IncomingShareModel.isAcceptedFileUri("FiLe:$path"))
        assertTrue(IncomingShareModel.canDeleteSharedFile("FILE:$path", cache))
    }

    /** apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:324-334,615. */
    @Test fun webCountdownUsesInspectedMillisAndStopsOnClose() {
        val preview = PreviewCloudProjectsRepository()
        val repo = object : CloudProjectsRepository by preview {
            override suspend fun inspectTempWeb(payload: ApproveQrPayload.TempWeb) =
                preview.inspectTempWeb(payload).map { it.copy(expiresAtMs = 1_001_250L) }
        }
        val vm = CloudAndProjectsViewModel(repo, nowMs = { 1_000_000L + dispatcher.scheduler.currentTime })
        val hash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"
        val url = "goat2-approve:web/v1?s=${"C".repeat(16)}&n=${"A".repeat(22)}&p=$hash&o=https%3A%2F%2Fapp.trygoat.ai&e=1060"
        vm.scanQr(url)
        vm.updateCode("42")
        assertEquals("2s", vm.uiState.value.qr.expiresLabel)
        assertTrue(vm.uiState.value.qr.approveEnabled)
        dispatcher.scheduler.advanceTimeBy(1249)
        assertEquals("1s", vm.uiState.value.qr.expiresLabel)
        dispatcher.scheduler.advanceTimeBy(1)
        dispatcher.scheduler.runCurrent()
        assertEquals("Expired", vm.uiState.value.qr.expiresLabel)
        assertFalse(vm.uiState.value.qr.approveEnabled)
        vm.closeQr()
        dispatcher.scheduler.advanceTimeBy(2000)
        assertEquals(QrApprovalUiState(), vm.uiState.value.qr)
    }

    /** apps/mobile/src/Stack.tsx:548-562 and features/sharing/incoming-share-presentation.ts:16-60. */
    @Test fun handoffWaitsForTheDraftAndDoesNotReopenOnRefresh() {
        val older = IncomingShareDraft("a", 2, "draft", emptyList(), emptyList())
        val newer = older.copy(id = "b", createdAtMs = 3)
        var inbox = listOf(newer, older.copy(createdAtMs = 1, text = "obsolete"), older)
        val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun pendingShares(ingestNative: Boolean) = Result.success(inbox)
            override suspend fun consumeShare(id: String): Result<Unit> {
                inbox = inbox.filterNot { it.id == id }
                return Result.success(Unit)
            }
        }
        val vm = CloudAndProjectsViewModel(repo)
        val routed = mutableListOf<IncomingShareDraft>()
        vm.loadShares()
        assertEquals(newer, vm.uiState.value.pendingShare)
        vm.handOffShare(true) { fail("A draft is already open") }
        vm.handOffShare(false) { routed += it }
        vm.loadShares()
        vm.handOffShare(false) { fail("A refresh cannot reopen the dismissed share") }
        assertEquals(listOf(newer), routed)
        assertEquals(newer, vm.uiState.value.pendingShare)
        vm.consumeShare(newer.id)
        assertEquals(older, vm.uiState.value.pendingShare)
        vm.handOffShare(false) { routed += it }
        vm.consumeShare(older.id)
        assertNull(vm.uiState.value.pendingShare)
        inbox = listOf(newer)
        vm.loadShares()
        vm.handOffShare(false) { routed += it }
        assertEquals(listOf(newer, older, newer), routed)
    }

    /** apps/mobile/src/features/sharing/IncomingShareProvider.tsx:55-74,105-119. */
    @Test fun failedImportKeepsPersistedDraftDismissDoesNotConsumeAndRetryRefreshes() {
        val saved = IncomingShareDraft("a", 1, "saved", emptyList(), emptyList())
        val attempts = mutableListOf<Boolean>()
        var failure = true
        val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun pendingShares(ingestNative: Boolean): Result<List<IncomingShareDraft>> {
                attempts += ingestNative
                if (ingestNative && failure) return Result.failure(IllegalStateException("Unsupported"))
                return Result.success(listOf(saved))
            }
        }
        val vm = CloudAndProjectsViewModel(repo)
        vm.loadShares()
        assertEquals("Unsupported", vm.uiState.value.shareImportError)
        vm.dismissShareError()
        assertNull(vm.uiState.value.shareImportError)
        assertEquals(saved, vm.uiState.value.pendingShare)
        assertEquals(listOf(true, false), attempts)
        vm.loadShares()
        failure = false
        vm.retryShareImport()
        assertNull(vm.uiState.value.shareImportError)
        assertEquals(listOf(true, false, true, false, true), attempts)
        assertEquals(saved, vm.uiState.value.pendingShare)
    }

    private val eligible = CloudRunCard(
        "Codex", CloudRunPhase.FAILED, "Codex stopped with an error", null,
        emptyList(), null, null, null, null, hasRetryMetadata = true, canOperate = true, retryAllowed = true,
    )

    /** apps/mobile/src/features/threads/ThreadRouteScreen.tsx:1066-1095. */
    @Test fun everyRetryConditionGuardsTheActionAndCommand() {
        var current = eligible
        var attempts = 0
        val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun latestCloudRun(threadId: String) = Result.success<CloudRunCard?>(current)
            override suspend fun retryCloudRun(threadId: String): Result<Unit> {
                attempts++
                return Result.success(Unit)
            }
        }
        val vm = CloudAndProjectsViewModel(repo)
        for (card in listOf(eligible.copy(hasRetryMetadata = false), eligible.copy(canOperate = false),
            eligible.copy(retryAllowed = false), eligible.copy(phase = CloudRunPhase.RUNNING))) {
            current = card
            vm.loadCloudRun("a")
            assertFalse(vm.uiState.value.canRetryCloudRun("a"))
            vm.retryCloudRun("a")
        }
        current = eligible.copy(phase = CloudRunPhase.CANCELLED)
        vm.loadCloudRun("a")
        assertTrue(vm.uiState.value.canRetryCloudRun("a"))
        vm.retryCloudRun("b")
        vm.retryCloudRun("")
        assertEquals(0, attempts)
    }

    /** apps/mobile/src/features/threads/ThreadRouteScreen.tsx:1071-1095. */
    @Test fun concurrentRetryIsIgnoredAndFailureReleasesGuard() {
        val gate = CompletableDeferred<Result<Unit>>()
        var attempts = 0
        val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun latestCloudRun(threadId: String) = Result.success<CloudRunCard?>(
                if (attempts == 2) eligible.copy(phase = CloudRunPhase.RUNNING) else eligible,
            )
            override suspend fun retryCloudRun(threadId: String): Result<Unit> {
                attempts++
                return if (attempts == 1) gate.await() else Result.success(Unit)
            }
        }
        val vm = CloudAndProjectsViewModel(repo)
        vm.loadCloudRun("a")
        vm.retryCloudRun("a")
        assertFalse(vm.uiState.value.canRetryCloudRun("a"))
        vm.retryCloudRun("a")
        assertEquals(1, attempts)
        gate.complete(Result.failure(IllegalStateException("Provider unavailable")))
        assertEquals("Provider unavailable", vm.uiState.value.cloudRetryError)
        assertTrue(vm.uiState.value.canRetryCloudRun("a"))
        vm.retryCloudRun("a")
        assertNull(vm.uiState.value.cloudRetryError)
        assertEquals(2, attempts)
        assertEquals(CloudRunPhase.RUNNING, vm.uiState.value.cloudRun?.phase)
        assertFalse(vm.uiState.value.canRetryCloudRun("a"))
    }

    @Test fun lateRetryFailureDoesNotReplaceAnotherThreadStatus() {
        val gate = CompletableDeferred<Result<Unit>>()
        val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun latestCloudRun(threadId: String) = Result.success<CloudRunCard?>(eligible.copy(title = threadId))
            override suspend fun retryCloudRun(threadId: String) = gate.await()
        }
        val vm = CloudAndProjectsViewModel(repo)
        vm.loadCloudRun("a")
        vm.retryCloudRun("a")
        vm.loadCloudRun("b")
        gate.complete(Result.failure(IllegalStateException("stale")))
        assertEquals("b", vm.uiState.value.cloudRun?.title)
        assertNull(vm.uiState.value.cloudRetryError)
        assertTrue(vm.uiState.value.canRetryCloudRun("b"))
    }
}
