package si.goat.mobile

import si.goat.mobile.testsupport.mainSource
import android.content.Context
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustNotesStoreBackend
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskUploadedAttachment
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.BotCreationCapabilities
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPersistence
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FileSearchMatchItem
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.files.FilesBrowserViewModel
import si.goat.mobile.features.notes.LiveNotesHostCalls
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.notes.resolveNoteConflictAndPop
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadModelPickerPopGuard
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.SharedPreferencesNewTaskDraftPersistence
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta9ThreadsNotesBotsAdditionalTest : Beta9ThreadsNotesBotsFixtures() {
    @Test
    fun p0_8b_botRosterPersistenceDirtyChecksAndDebouncesPrefsWrites() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val debounceScope = CoroutineScope(SupervisorJob() + dispatcher)
        var nowMs = 1_770_000_000_000L
        var putCalls = 0
        val backing = LinkedHashMap<String, String>()
        val store = object : FleetKeyValueStore {
            override fun get(key: String): String? = backing[key]
            override fun put(key: String, value: String) {
                putCalls++
                backing[key] = value
            }
        }
        val persistence = BotRosterPersistence(clockMs = { nowMs })
        persistence.attachStore(store)

        val baseEntry = BotRosterEntry(
            id = "bot-1",
            name = "GOAT",
            isMain = true,
            avatar = "goat",
            latestAnswer = "Ready",
        )

        // 1. First save writes immediately (Frame-0 cold-start guarantee)
        persistence.save("env-1", "Mac Studio", listOf(baseEntry), debounceScope = debounceScope)
        assertEquals(1, putCalls)

        // 2. Repeated saves with identical persisted fields (even changing transient working/waiting/ownedAsks) -> 0 extra writes
        repeat(5) { idx ->
            nowMs += 50L
            persistence.save(
                "env-1",
                "Mac Studio",
                listOf(baseEntry.copy(working = idx % 2 == 0, waiting = idx % 2 == 1, ownedAsks = idx)),
                debounceScope = debounceScope,
            )
        }
        assertEquals("Unchanged persisted payload must NOT rewrite prefs", 1, putCalls)

        // 3. Rapidly mutating latestAnswer within debounce window coalesces into a single trailing flush
        repeat(5) { idx ->
            nowMs += 20L
            persistence.save(
                "env-1",
                "Mac Studio",
                listOf(baseEntry.copy(latestAnswer = "Token $idx")),
                debounceScope = debounceScope,
            )
        }
        assertEquals("Rapid writes within debounce window must be throttled", 1, putCalls)

        // 4. Advance virtual time past debounce interval -> trailing flush persists latest answer once
        nowMs += 2_000L
        advanceTimeBy(2_100L)
        runCurrent()
        assertEquals(2, putCalls)
        assertEquals("Token 4", persistence.load("env-1")?.entries?.single()?.latestAnswer)

        // 5. Pending trailing flush MUST be cancelled on clear() so cleared/auth-expired host cannot resurrect
        nowMs += 20L
        persistence.save(
            "env-1",
            "Mac Studio",
            listOf(baseEntry.copy(latestAnswer = "Should be cancelled")),
            debounceScope = debounceScope,
        )
        persistence.clear("env-1")
        val putsAfterClear = putCalls
        nowMs += 2_500L
        advanceTimeBy(2_500L)
        runCurrent()
        assertEquals("Cancelled trailing flush must not overwrite cleared store", putsAfterClear, putCalls)
        assertNull(persistence.load("env-1"))

        // 6. Clearing an already-absent environment must NOT spam prefs puts
        persistence.clear("env-never-saved")
        assertEquals(putsAfterClear, putCalls)
        debounceScope.cancel()
    }

    // -------------------------------------------------------------------------
    // P0-9a: GoatBotFullViewModel loadGeneration race must not discard load() or loadOlderHistory()
    // -------------------------------------------------------------------------

    @Test
    fun p0_9a_goatBotFullViewModelLoadAndOlderHistorySurviveConcurrentLiveUpdates() = runTest(UnconfinedTestDispatcher()) {
        val updates = MutableSharedFlow<Unit>(extraBufferCapacity = 8)
        val initialSnap = GoatBotFullSnapshot(
            botName = "GOAT",
            machineName = "Mac Studio",
            isOnline = true,
            entries = listOf(
                GoatBotEntry.User("u-2", "Second", 2_000L, GoatBotDelivery.SENT),
                GoatBotEntry.Bot("b-2", "Reply 2", 2_500L),
            ),
            routines = emptyList(),
            hasMoreHistory = true,
        )
        var localSnap = initialSnap
        var loadGate: CompletableDeferred<M4CResult<GoatBotFullSnapshot>>? = null
        var olderGate: CompletableDeferred<M4CResult<GoatBotFullSnapshot>>? = null

        val service = object : GoatBotFullService by PreviewGoatBotFullService(initialSnap) {
            override fun observeUpdates(): Flow<Unit> = updates
            override suspend fun refreshFromLocalState(): M4CResult<GoatBotFullSnapshot> = M4CResult.Success(localSnap)
            override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> =
                loadGate?.await() ?: M4CResult.Success(localSnap)
            override suspend fun loadOlderHistory(): M4CResult<GoatBotFullSnapshot> =
                olderGate?.await() ?: M4CResult.Success(localSnap)
        }

        val vm = GoatBotFullViewModel(service = service, clock = { 3_000L })
        vm.load()
        assertEquals(2, vm.uiState.value.snapshot?.entries?.size)

        // Case 1: Concurrent observeUpdates() while load() is in flight must NOT discard load() result.
        val refreshedSnap = initialSnap.copy(botName = "GOAT Refreshed")
        loadGate = CompletableDeferred()
        vm.load()
        updates.emit(Unit)
        loadGate.complete(M4CResult.Success(refreshedSnap))
        assertEquals(
            "In-flight load() must NOT be discarded by passive observeUpdates() tick",
            "GOAT Refreshed",
            vm.uiState.value.snapshot?.botName,
        )
        loadGate = null
        localSnap = refreshedSnap

        // Case 2: Concurrent observeUpdates() while loadOlderHistory() is in flight must NOT discard older page.
        val withOlderSnap = refreshedSnap.copy(
            entries = listOf(
                GoatBotEntry.User("u-1", "First older", 1_000L, GoatBotDelivery.SENT),
                GoatBotEntry.Bot("b-1", "Older reply", 1_500L),
            ) + refreshedSnap.entries,
            hasMoreHistory = false,
        )
        olderGate = CompletableDeferred()
        vm.loadOlderHistory()
        assertTrue(vm.uiState.value.isLoadingOlderHistory)
        updates.emit(Unit)
        olderGate.complete(M4CResult.Success(withOlderSnap))
        assertFalse(vm.uiState.value.isLoadingOlderHistory)
        assertEquals(
            "In-flight loadOlderHistory() must NOT be discarded by passive observeUpdates() tick",
            4,
            vm.uiState.value.snapshot?.entries?.size,
        )
        assertFalse(vm.uiState.value.snapshot!!.hasMoreHistory)
    }

    // -------------------------------------------------------------------------
    // P0-9b: LiveNotesOutboxBridge executes sync SQLite FFI on Dispatchers.IO (off caller thread)
    // -------------------------------------------------------------------------

    @Test
    fun p0_9b_liveNotesOutboxBridgeRunsSqliteFfiOffCallerThreadOnDispatchersIo() = runTest {
        val observedThreads = CopyOnWriteArrayList<String>()
        val fakeHandle = object : RustNotesStoreBackend {
            override fun listNoteOutbox(environmentId: String?): List<si.goat.mobile.features.notes.NoteOutboxRow> {
                observedThreads += Thread.currentThread().name
                return emptyList()
            }

            override fun enqueueNoteOutbox(
                environmentId: String,
                path: String,
                title: String?,
                body: String,
                status: si.goat.mobile.features.notes.NoteStatus?,
                tags: List<String>,
                baseRevision: String?,
                nowMs: Long,
            ): si.goat.mobile.features.notes.NoteOutboxRow = error("unused")

            override fun markNoteOutboxInFlight(environmentId: String, path: String) = error("unused")
            override fun ackNoteOutbox(environmentId: String, path: String, sentUpdatedAtMs: Long, newRevision: String) = null
            override fun markNoteOutboxConflict(environmentId: String, path: String, remoteJson: String) = error("unused")
            override fun resolveNoteOutboxConflict(environmentId: String, path: String, keepMine: Boolean, newBaseRevision: String?) = null

            override fun removeNoteOutbox(environmentId: String, path: String) {
                observedThreads += Thread.currentThread().name
            }

            override fun revokeEnvironment(
                environmentId: String,
                reason: si.goat.mobile.features.notes.NoteRevocationReason,
                nowMs: Long,
            ) = error("unused")

            override fun reinstateEnvironment(environmentId: String) = null

            override fun isEnvironmentRevoked(environmentId: String): Boolean {
                observedThreads += Thread.currentThread().name
                return false
            }
        }
        val notesCalls = LiveNotesHostCalls(makeRuntime())
        notesCalls.attachRustNotesStoreForTest(backend = fakeHandle)

        val callerThread = Thread.currentThread().name
        assertTrue(notesCalls.listNoteOutboxRows("env-1") is CoreValueResult.Success)
        assertTrue(notesCalls.removeNoteOutboxRow("env-1", "plan.md") is CoreValueResult.Success)
        assertTrue(notesCalls.isNotesEnvironmentRevoked("env-1") is CoreValueResult.Success)

        assertEquals(3, observedThreads.size)
        for (threadName in observedThreads) {
            assertNotEquals(
                "LiveNotesOutboxBridge SQLite FFI must run on Dispatchers.IO, not caller thread ($callerThread)",
                callerThread,
                threadName,
            )
        }
    }

    // -------------------------------------------------------------------------
    // P1-a: ThreadFeedController clears respondingRequestId in try/finally on CancellationException
    // -------------------------------------------------------------------------

    @Test
    fun p1_a_threadFeedControllerClearsRespondingFlagOnCancellation() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val snapshots = MutableStateFlow(base.observeThread("thread-m3b").value)
        var attempt = 0
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = snapshots
            override suspend fun respondToApproval(
                threadId: String,
                requestId: String,
                decision: ProviderApprovalDecision,
            ): CoreActionResult {
                attempt++
                if (attempt == 1) throw CancellationException("cancelled mid-flight")
                return CoreActionResult.Accepted
            }
        }
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
        assertNotNull(controller.uiState.value.approval)

        controller.respondToApproval("appr-release-1", ProviderApprovalDecision.ACCEPT)
        assertNull(
            "respondingRequestId must be cleared in finally when call() throws CancellationException",
            controller.uiState.value.respondingRequestId,
        )

        // Subsequent tap must NOT be permanently wedged.
        controller.respondToApproval("appr-release-1", ProviderApprovalDecision.ACCEPT)
        assertEquals(2, attempt)
        assertNull(controller.uiState.value.respondingRequestId)
    }

    // -------------------------------------------------------------------------
    // P1-b: FilesBrowserViewModel debounces rapid search queries
    // -------------------------------------------------------------------------

    @Test
    fun p1_b_filesBrowserViewModelDebouncesRapidSearchQueries() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val searchScope = CoroutineScope(SupervisorJob() + dispatcher)
        val recordedQueries = mutableListOf<String>()
        val base = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by base {
            override suspend fun searchFiles(
                threadId: String?,
                query: String,
                limit: Int,
            ): CoreValueResult<List<FileSearchMatchItem>> {
                recordedQueries += query
                return CoreValueResult.Success(
                    listOf(FileSearchMatchItem("Found.kt", "src/Found.kt", FileEntryKind.FILE, 128)),
                )
            }
        }
        val vm = FilesBrowserViewModel(threadId = "thread-m3b", coreClient = client, scope = searchScope)

        vm.updateSearchQuery("g")
        advanceTimeBy(50)
        vm.updateSearchQuery("go")
        advanceTimeBy(50)
        vm.updateSearchQuery("goa")
        advanceTimeBy(50)
        vm.updateSearchQuery("goat")
        advanceTimeBy(150)
        runCurrent()

        assertTrue(
            "Rapid keystrokes within debounce window must not fire intermediate search RPCs (got $recordedQueries)",
            recordedQueries.isEmpty(),
        )
        assertTrue(vm.uiState.value.isSearching)

        advanceTimeBy(200)
        runCurrent()

        assertEquals(listOf("goat"), recordedQueries)
        assertFalse(vm.uiState.value.isSearching)
        assertEquals(1, vm.uiState.value.searchResults.size)
    }
}
