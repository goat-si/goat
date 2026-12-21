package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.library.BotNotes
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.library.MemoryDocument
import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.MemoryStatus
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeShellCardRecord
import si.goat.mobile.features.notes.NoteDocumentItem
import si.goat.mobile.features.notes.NoteOutboxRow
import si.goat.mobile.features.notes.NoteRevocationReason
import si.goat.mobile.features.notes.NoteRevokedEnvironmentTombstone
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient
import si.goat.mobile.features.library.memory.MemoryController
import si.goat.mobile.features.library.memory.MemoryLoad
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.app.CutoverMigrationState

@OptIn(ExperimentalCoroutinesApi::class)
class AndroidBeta6IntegrationAndBurstSafeguardsTest {

    @Test
    fun dualLanePerKeySerializingExecutorDrainsUrgentBeforeBulkFrames() {
        val pendingPoolTasks = ArrayDeque<Runnable>()
        val manualPool = Executor { task -> pendingPoolTasks.addLast(task) }
        val serial = UniFFIPenSocketProxy.PerKeySerializingExecutor(manualPool, maxTasksPerQuantum = 64)
        val executed = CopyOnWriteArrayList<String>()

        repeat(5) { idx ->
            serial.executeBulk { executed.add("bulk-$idx") }
        }
        serial.executeUrgent { executed.add("urgent-rpc-response") }
        serial.executeUrgent { executed.add("urgent-memory-status") }

        while (pendingPoolTasks.isNotEmpty()) {
            pendingPoolTasks.removeFirst().run()
        }

        assertEquals(
            listOf(
                "urgent-rpc-response",
                "urgent-memory-status",
                "bulk-0",
                "bulk-1",
                "bulk-2",
                "bulk-3",
                "bulk-4",
            ),
            executed,
        )
        assertTrue(UniFFIPenSocketProxy.isBulkInboundFrameType("card_changed"))
        assertFalse(UniFFIPenSocketProxy.isBulkInboundFrameType("bot_changed"))
        assertFalse(UniFFIPenSocketProxy.isBulkInboundFrameType("rpc_response"))
        assertFalse(UniFFIPenSocketProxy.isBulkInboundFrameType("memory_status"))
        assertFalse(UniFFIPenSocketProxy.isBulkInboundFrameType("text_append"))
    }

    @Test
    fun reconnectWavePrioritizesActiveEnvironmentAtIndexZeroAcross20Hosts() = runTest {
        val hosts = (1..20).map { i ->
            PersistedPairedHost(
                environmentId = "env-$i",
                label = "Host $i",
                deviceId = "dev-$i",
                nodeId = "node-$i",
                remoteNoisePubB64 = "pub-$i",
                relays = listOf("wss://relay.example"),
                direct = emptyList(),
                routeKind = ConnectionRouteKind.PEN_RELAY,
            )
        }
        val dialed = mutableListOf<String>()
        val reconnect = LiveGoatCoreClientReconnect(
            scope = this,
            hostLookup = { id -> hosts.firstOrNull { it.environmentId == id } },
            allHostsProvider = { hosts },
            isConnected = { false },
            hasPendingSocket = { false },
            reconnectHost = { dialed.add(it.environmentId) },
            activeEnvironmentIdProvider = { "env-17" },
        )

        reconnect.retryOfflineHostsImmediately("foreground")
        advanceTimeBy(1L)

        assertTrue("Expected wave 0 to dial active env-17 immediately, got $dialed", dialed.isNotEmpty())
        assertEquals("env-17", dialed.first())
        advanceUntilIdle()
        assertTrue(
            "1-hop mobile socket governor must cap simultaneous reconnect dials to <= ${LiveGoatCoreClientReconnect.MAX_ACTIVE_MOBILE_SOCKETS} (got ${dialed.size})",
            dialed.size <= LiveGoatCoreClientReconnect.MAX_ACTIVE_MOBILE_SOCKETS,
        )
    }

    @Test
    fun memoryControllerOverlapsMemoryStatusAndMemoryListFilesWithout3sStall() = runTest {
        val statusStarted = CompletableDeferred<Unit>()
        val listFilesStartedBeforeStatusFinished = CompletableDeferred<Boolean>()
        val statusFinished = CompletableDeferred<Boolean>()
        val memoryClient = object : GoatMemoryClient {
            override suspend fun memoryStatus(environmentId: String): MemoryStatus? {
                statusStarted.complete(Unit)
                delay(2_500L)
                statusFinished.complete(true)
                return MemoryStatus(fileCount = 1, conflictCount = 0, syncEnabled = true)
            }

            override suspend fun memoryListFiles(environmentId: String): List<MemoryFile> {
                listFilesStartedBeforeStatusFinished.complete(!statusFinished.isCompleted)
                delay(50L)
                return listOf(MemoryFile(path = "notes/today.md", bytes = 42L, hasConflict = false))
            }

            override suspend fun memoryReadFile(environmentId: String, path: String): MemoryDocument =
                MemoryDocument(path = path, content = "hello", bytes = 5L)

            override suspend fun listBotNotes(environmentId: String): BotNotes = BotNotes(emptyList())
        }

        val controller = MemoryController(memoryClient, "env-active", this)
        controller.load()
        advanceTimeBy(400L)

        assertTrue("memoryListFiles must start concurrently without waiting 3s for memoryStatus", listFilesStartedBeforeStatusFinished.await())
        val ready = controller.state as? MemoryLoad.Ready
        assertTrue("Expected Ready state within 400ms (post-files 250ms grace), got ${controller.state}", ready != null)
        assertEquals(1, ready!!.files.size)
        assertEquals("notes/today.md", ready.files.first().path)
    }

    @Test
    fun cutoverGatedClientForwardsResyncItemAndAll10NotesOutboxMethods() = runBlocking {
        val recordedCalls = CopyOnWriteArrayList<String>()
        val preview = PreviewGoatCoreClient()
        val fakeUnderlying = object : GoatCoreClient by preview, ThreadControlOperationsClient {
            override suspend fun goalControl(threadId: String, action: si.goat.mobile.features.threads.GoalControlAction) = CoreActionResult.Accepted
            override suspend fun persistenceControl(threadId: String, action: si.goat.mobile.features.threads.PersistenceControlAction, expectedRunId: String) = CoreActionResult.Accepted
            override suspend fun mergeBack(threadId: String, targetThreadId: String, runId: String?) = CoreActionResult.Accepted
            override suspend fun restoreThreadWorkspace(threadId: String, mode: si.goat.mobile.features.threads.WorkspaceRestoreMode) = CoreActionResult.Accepted
            override suspend fun changeThreadWorkspace(
                threadId: String,
                workspaceStrategy: si.goat.mobile.features.threads.ThreadWorkspaceStrategy,
                expectedWorktreePath: si.goat.mobile.features.threads.NullableGuard<String>,
                expectedBranch: si.goat.mobile.features.threads.NullableGuard<String>,
            ) = CoreActionResult.Accepted
            override suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>, expectedQueueRevision: Long?) = CoreActionResult.Accepted
            override suspend fun promoteQueuedToSteer(threadId: String, inputId: String) = CoreActionResult.Accepted
            override suspend fun stopHeldTurn(threadId: String, nativeTurnId: String) = CoreActionResult.Accepted
            override suspend fun revertCheckpoint(threadId: String, restoreFiles: Boolean, turn: Int?, undo: Boolean) = CoreActionResult.Accepted
            override suspend fun approveWorktreeScript(threadId: String, expectedRunId: String, expectedDigest: String) = CoreActionResult.Accepted
            override suspend fun resyncItem(environmentId: String?, subId: String, itemId: String): CoreActionResult {
                recordedCalls.add("resyncItem:$environmentId:$subId:$itemId")
                return CoreActionResult.Accepted
            }
            override suspend fun editQueuedInput(threadId: String, inputId: String, text: String, expectedQueueRevision: Long?) = CoreActionResult.Accepted
            override suspend fun resumeQueue(threadId: String, expectedQueueRevision: Long?) = CoreActionResult.Accepted
            override suspend fun stopAgents(threadId: String, targets: List<si.goat.mobile.features.threads.StopAgentTargetSpec>) = CoreActionResult.Accepted
            override suspend fun getTurnItem(threadId: String, itemId: String, runId: String?) = CoreValueResult.Success(org.json.JSONObject())
            override suspend fun setMachineInterest(environmentId: String?, machineNodeId: String, machineName: String, level: si.goat.mobile.features.threads.MachineInterestLevel) = CoreActionResult.Accepted

            override suspend fun enqueueNoteOutboxRow(
                environmentId: String,
                path: String,
                body: String,
                status: NoteStatus?,
                baseRevision: String?,
                nowMs: Long,
                title: String?,
                tags: List<String>,
            ): CoreValueResult<NoteOutboxRow> {
                recordedCalls.add("enqueueNoteOutboxRow")
                return CoreValueResult.Success(NoteOutboxRow(environmentId, path, body, status, baseRevision, nowMs))
            }

            override suspend fun listNoteOutboxRows(environmentId: String?): CoreValueResult<List<NoteOutboxRow>> {
                recordedCalls.add("listNoteOutboxRows")
                return CoreValueResult.Success(emptyList())
            }

            override suspend fun markNoteOutboxInFlight(environmentId: String, path: String): CoreValueResult<NoteOutboxRow> {
                recordedCalls.add("markNoteOutboxInFlight")
                return CoreValueResult.Success(NoteOutboxRow(environmentId, path, "", null, null, 1L))
            }

            override suspend fun ackNoteOutboxRow(environmentId: String, path: String, sentUpdatedAtMs: Long, newRevision: String): CoreValueResult<NoteOutboxRow?> {
                recordedCalls.add("ackNoteOutboxRow")
                return CoreValueResult.Success(null)
            }

            override suspend fun markNoteOutboxConflict(environmentId: String, path: String, current: NoteDocumentItem): CoreValueResult<NoteOutboxRow> {
                recordedCalls.add("markNoteOutboxConflict")
                return CoreValueResult.Success(NoteOutboxRow(environmentId, path, "", null, null, 1L))
            }

            override suspend fun resolveNoteOutboxConflict(environmentId: String, path: String, keepMine: Boolean, newBaseRevision: String?): CoreValueResult<NoteOutboxRow?> {
                recordedCalls.add("resolveNoteOutboxConflict")
                return CoreValueResult.Success(null)
            }

            override suspend fun clearNoteOutboxInFlight(environmentId: String, path: String): CoreValueResult<NoteOutboxRow?> {
                recordedCalls.add("clearNoteOutboxInFlight")
                return CoreValueResult.Success(null)
            }

            override suspend fun revokeNotesEnvironment(environmentId: String, reason: NoteRevocationReason, nowMs: Long): CoreValueResult<NoteRevokedEnvironmentTombstone> {
                recordedCalls.add("revokeNotesEnvironment")
                return CoreValueResult.Success(NoteRevokedEnvironmentTombstone(environmentId, reason, nowMs, true, 1L))
            }

            override suspend fun reinstateNotesEnvironment(environmentId: String): CoreValueResult<NoteRevokedEnvironmentTombstone?> {
                recordedCalls.add("reinstateNotesEnvironment")
                return CoreValueResult.Success(null)
            }

            override suspend fun isNotesEnvironmentRevoked(environmentId: String): CoreValueResult<Boolean> {
                recordedCalls.add("isNotesEnvironmentRevoked")
                return CoreValueResult.Success(true)
            }
        }

        val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            cutoverState = cutoverState,
            underlyingProvider = { fakeUnderlying },
            ioDispatcher = Dispatchers.Unconfined,
        )

        assertTrue(resolveThreadControlOperationsClient(gated) === gated)
        assertEquals(CoreActionResult.Accepted, gated.resyncItem("env-1", "sub-1", "item-1"))
        assertTrue(gated.enqueueNoteOutboxRow("env-1", "a.md", "hi", null, null, 1L) is CoreValueResult.Success)
        assertTrue(gated.listNoteOutboxRows("env-1") is CoreValueResult.Success)
        assertTrue(gated.markNoteOutboxInFlight("env-1", "a.md") is CoreValueResult.Success)
        assertTrue(gated.ackNoteOutboxRow("env-1", "a.md", 1L, "rev-2") is CoreValueResult.Success)
        assertTrue(
            gated.markNoteOutboxConflict(
                "env-1",
                "a.md",
                NoteDocumentItem(
                    path = "a.md",
                    title = "A",
                    folder = "",
                    status = NoteStatus.entries.first(),
                    updatedAt = "2026-12-20T00:00:00Z",
                    body = "server",
                    revision = "rev-2",
                ),
            ) is CoreValueResult.Success,
        )
        assertTrue(gated.resolveNoteOutboxConflict("env-1", "a.md", true, "rev-2") is CoreValueResult.Success)
        assertTrue(gated.clearNoteOutboxInFlight("env-1", "a.md") is CoreValueResult.Success)
        assertTrue(gated.revokeNotesEnvironment("env-1", NoteRevocationReason.WS_4401, 10L) is CoreValueResult.Success)
        assertTrue(gated.reinstateNotesEnvironment("env-1") is CoreValueResult.Success)
        val revokedRes = gated.isNotesEnvironmentRevoked("env-1") as CoreValueResult.Success
        assertTrue(revokedRes.value)

        assertEquals(
            listOf(
                "resyncItem:env-1:sub-1:item-1",
                "enqueueNoteOutboxRow",
                "listNoteOutboxRows",
                "markNoteOutboxInFlight",
                "ackNoteOutboxRow",
                "markNoteOutboxConflict",
                "resolveNoteOutboxConflict",
                "clearNoteOutboxInFlight",
                "revokeNotesEnvironment",
                "reinstateNotesEnvironment",
                "isNotesEnvironmentRevoked",
            ),
            recordedCalls,
        )
    }

    @Test
    fun runtimeDrainCoalescesBurstWorkspaceInvalidationsIntoSingleCachePaint() = runTest {
        val baseBridge = FakeNativeClientBridge()
        repeat(25) {
            baseBridge.queuedChanges.add(NativeClientChange(kind = NativeChangeKind.WORKSPACE_INVALIDATED))
        }
        val queryCount = AtomicInteger(0)
        val countingBridge = object : NativeClientBridge by baseBridge {
            override fun queryShellCards(environmentId: String?, limit: Int): List<NativeShellCardRecord> {
                queryCount.incrementAndGet()
                return emptyList()
            }
        }

        val dispatcher = StandardTestDispatcher(testScheduler)
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.RELEASE,
            bridge = countingBridge,
            workspaceFlow = MutableStateFlow(
                WorkspaceSnapshot(
                    connectionState = CoreConnectionState.Disconnected,
                    activeEnvironmentName = null,
                    accountInitial = "G",
                    needsYouCount = 0,
                    bots = emptyList(),
                    threads = emptyList(),
                    inboxItems = emptyList(),
                    librarySections = emptyList(),
                    hosts = emptyList(),
                    cacheSummary = ClientCacheSummary(),
                ),
            ),
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { null },
            allHostsProvider = { emptyList() },
            ioDispatcher = dispatcher,
            clockMs = { 1_000L },
        )

        runtime.scheduleDrain()
        advanceUntilIdle()

        assertEquals(1, queryCount.get())
    }
}
