package si.goat.mobile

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
class Beta9ThreadsNotesBotsFixesTest {

    private class MemorySecretStore : SecureSecretStore {
        val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }

    private fun mainSource(relativeUnderMobile: String): String {
        val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
        val file = listOf(
            File(relative),
            File("app/$relative"),
            File("apps/mobile-android/app/$relative"),
        ).firstOrNull { it.isFile } ?: error("Missing source file: $relative")
        return file.readText()
    }

    private fun makeRuntime(
        bridge: FakeNativeClientBridge = FakeNativeClientBridge(),
        dispatcher: kotlinx.coroutines.CoroutineDispatcher = UnconfinedTestDispatcher(),
        clockMs: () -> Long = { 1_770_000_000_000L },
    ): LiveGoatCoreClientRuntime = LiveGoatCoreClientRuntime(
        penChannel = PenChannel.DEV,
        bridge = bridge,
        workspaceFlow = MutableStateFlow(PreviewGoatCoreClient().workspace.value),
        pairingFlow = MutableStateFlow(PreviewGoatCoreClient().pairingState.value),
        threadFlows = ConcurrentHashMap(),
        streamingDeltaFlows = ConcurrentHashMap(),
        hostLookup = { null },
        allHostsProvider = { emptyList() },
        ioDispatcher = dispatcher,
        clockMs = clockMs,
    )

    // -------------------------------------------------------------------------
    // P0-2a: NewTaskDraftPersistence preserves uriString, mimeType, sizeBytes
    // -------------------------------------------------------------------------

    @Test
    fun p0_2a_newTaskDraftPersistencePreservesAttachmentUriMimeAndSizeBytes() {
        val prefs = RuntimeEnvironment.getApplication()
            .getSharedPreferences("beta9_draft_persistence_test", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        val persistence = SharedPreferencesNewTaskDraftPersistence(prefs)

        val richAttachment = ComposerAttachment(
            id = "att-1",
            name = "screenshot.png",
            kind = AttachmentKind.IMAGE,
            sizeLabel = "24 KB",
            uriString = "content://com.android.providers.media.documents/document/image%3A42",
            mimeType = "image/png",
            sizeBytes = 24_576L,
        )
        val minimalAttachment = ComposerAttachment(
            id = "att-2",
            name = "notes.txt",
            kind = AttachmentKind.FILE,
            sizeLabel = "1 KB",
            uriString = null,
            mimeType = null,
            sizeBytes = null,
        )
        val draft = NewTaskDraftState(
            requestId = "req-persist-1",
            text = "Attach and restore",
            attachments = listOf(richAttachment, minimalAttachment),
            nextAttachmentSeq = 3,
        )

        persistence.save(draft, order = 7L)
        val restored = persistence.load().single().first

        assertEquals(2, restored.attachments.size)
        val first = restored.attachments[0]
        assertEquals(richAttachment.id, first.id)
        assertEquals(richAttachment.name, first.name)
        assertEquals(richAttachment.kind, first.kind)
        assertEquals(richAttachment.sizeLabel, first.sizeLabel)
        assertEquals(richAttachment.uriString, first.uriString)
        assertEquals(richAttachment.mimeType, first.mimeType)
        assertEquals(richAttachment.sizeBytes, first.sizeBytes)

        val second = restored.attachments[1]
        assertNull(second.uriString)
        assertNull(second.mimeType)
        assertNull(second.sizeBytes)
    }

    // -------------------------------------------------------------------------
    // P0-2b: Fleet start partial attachment upload returns Refused (never silent Ignored)
    // -------------------------------------------------------------------------

    @Test
    fun p0_2b_fleetStartWithPartialAttachmentUploadReturnsRefusedNotIgnored() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val studioEnvId = "fleet:host-mac-lan:studio2"
        val startedFleetRequests = mutableListOf<NewTaskFleetStartRequest>()
        val client = object : GoatCoreClient by base {
            override suspend fun prepareFleetStartAttachments(
                transportEnvironmentId: String,
                requestId: String,
                attachments: List<ComposerAttachment>,
            ): CoreValueResult<List<NewTaskUploadedAttachment>> {
                // Only 1 of 2 attachments uploaded.
                return CoreValueResult.Success(listOf(NewTaskUploadedAttachment(attachments.first().id, "upload/att-1")))
            }

            override suspend fun startFleetThread(request: NewTaskFleetStartRequest): NewTaskFleetStartResult {
                startedFleetRequests += request
                return NewTaskFleetStartResult.Started("unexpected-thread")
            }
        }
        val store = NewTaskFlowStore()
        val controller = NewTaskDraftController(client, store, backgroundScope)
        val project = client.newTaskCatalog.value.project(NewTaskProjectRef(studioEnvId, "goat"))!!
        controller.ensureLoaded("req-fleet-partial", project)
        store.update("req-fleet-partial") {
            it.copy(
                text = "Start fleet task with two files",
                attachments = listOf(
                    ComposerAttachment("a1", "one.png", AttachmentKind.IMAGE, "2 KB", "content://1", "image/png", 2048L),
                    ComposerAttachment("a2", "two.png", AttachmentKind.IMAGE, "3 KB", "content://2", "image/png", 3072L),
                ),
            )
        }

        val outcome = controller.start("req-fleet-partial", project)

        assertTrue(
            "Partial attachment upload must surface NewTaskStartOutcome.Refused instead of silent Ignored (got $outcome)",
            outcome is NewTaskStartOutcome.Refused,
        )
        assertTrue(
            "Store startResult must record Refused so the UI displays the refusal",
            store.get("req-fleet-partial").startResult is NewTaskStartOutcome.Refused,
        )
        assertFalse(store.get("req-fleet-partial").submitting)
        assertTrue(startedFleetRequests.isEmpty())
    }

    // -------------------------------------------------------------------------
    // P0-3: JSONObject.NULL must never poison needsYou=true or literal "null" strings
    // -------------------------------------------------------------------------

    @Test
    fun p0_3_liveThreadsTerminalsStoreIgnoresJsonNullBlockedKindAndFields() {
        val store = LiveThreadsTerminalsStore(makeRuntime())

        // 1. terminal_status frame with explicit JSON null fields
        val statusFrame = JSONObject(
            """
            {
              "type": "terminal_status",
              "terminalId": "term-1",
              "threadId": "thr-1",
              "status": "running",
              "programState": {
                "state": "working",
                "blockedKind": null,
                "title": null,
                "message": null
              }
            }
            """.trimIndent(),
        )
        store.handleInboundTerminalFrame("env-1", statusFrame)

        val running = store.threadsTerminals.value.single { it.sessionId == "term-1" }
        assertEquals(TerminalStatus.RUNNING, running.status)
        assertFalse("JSONObject.NULL blockedKind must NOT poison needsYou=true", running.needsYou)
        assertEquals("working", running.programState)
        assertNull("JSONObject.NULL title must decode as null, not \"null\"", running.programStateTitle)
        assertNull("JSONObject.NULL message must decode as null, not \"null\"", running.programStateMessage)
        assertTrue(running.hasRunningSubprocess)

        // 2. terminals_snapshot frame with JSON null blockedKind and null programState fields
        val snapshotFrame = JSONObject(
            """
            {
              "type": "terminals_snapshot",
              "terminals": [
                {
                  "terminalId": "term-2",
                  "threadId": "thr-2",
                  "status": "running",
                  "title": "Build",
                  "cwd": "/repo",
                  "programState": {
                    "state": "idle",
                    "blockedKind": null,
                    "title": null,
                    "message": null
                  }
                },
                {
                  "terminalId": "term-3",
                  "threadId": "thr-3",
                  "status": "running",
                  "title": "Prompt",
                  "cwd": "/repo",
                  "programState": {
                    "state": "blocked",
                    "blockedKind": "approval",
                    "title": "Confirm deploy",
                    "message": "Waiting for y/n"
                  }
                }
              ]
            }
            """.trimIndent(),
        )
        store.handleInboundTerminalFrame("env-1", snapshotFrame)

        val idleTerm = store.threadsTerminals.value.single { it.sessionId == "term-2" }
        assertFalse("terminals_snapshot with blockedKind:null must NOT set needsYou=true", idleTerm.needsYou)
        assertEquals("idle", idleTerm.programState)
        assertNull(idleTerm.programStateTitle)
        assertNull(idleTerm.programStateMessage)

        val blockedTerm = store.threadsTerminals.value.single { it.sessionId == "term-3" }
        assertTrue("Genuine blocked terminal must set needsYou=true", blockedTerm.needsYou)
        assertEquals("Confirm deploy", blockedTerm.programStateTitle)
        assertEquals("Waiting for y/n", blockedTerm.programStateMessage)
    }

    // -------------------------------------------------------------------------
    // P0-7: Mid-flight save cancellation / double-pop in ThreadSheetDestinations & NoteConflictScreen
    // -------------------------------------------------------------------------

    @Test
    fun p0_7_noteConflictAndThreadModelSheetDoNotCancelMidFlightOrDoublePop() = runTest(UnconfinedTestDispatcher()) {
        // 1. ThreadModelPickerPopGuard: onDismiss immediately after onSelect must NOT pop early or cancel RPC,
        // and must pop exactly ONCE after RPC completes.
        val sheetScope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher(testScheduler))
        var sheetPops = 0
        var rpcCompleted = false
        val rpcGate = CompletableDeferred<Unit>()
        val guard = ThreadModelPickerPopGuard(scope = sheetScope) {
            sheetPops++
            sheetScope.cancel()
        }
        guard.onSelect {
            rpcGate.await()
            rpcCompleted = true
        }
        // Simulates ComposerModelPickerSheet.finish() calling onDismiss() immediately after onSelect().
        guard.onDismiss()
        assertEquals("Immediate onDismiss after onSelect must NOT pop before RPC completes", 0, sheetPops)
        assertFalse(rpcCompleted)
        rpcGate.complete(Unit)
        assertTrue("Suspending updateComposerSelection RPC must complete without being cancelled", rpcCompleted)
        assertEquals("Must pop exactly once after RPC finishes (never double-pop)", 1, sheetPops)

        // Dismiss-without-select still pops once.
        var dismissOnlyPops = 0
        val dismissGuard = ThreadModelPickerPopGuard(scope = backgroundScope) { dismissOnlyPops++ }
        dismissGuard.onDismiss()
        dismissGuard.onDismiss()
        assertEquals(1, dismissOnlyPops)

        // 2. resolveNoteConflictAndPop: flush MUST complete before onPop() cancels the composable scope.
        val conflictScope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher(testScheduler))
        val flushGate = CompletableDeferred<Unit>()
        var resolveCompleted = false
        var flushCompleted = false
        var conflictPops = 0
        val job = conflictScope.launch {
            resolveNoteConflictAndPop(
                resolve = { resolveCompleted = true },
                flush = {
                    flushGate.await()
                    flushCompleted = true
                },
                onPop = {
                    conflictPops++
                    conflictScope.cancel()
                },
            )
        }
        assertTrue(resolveCompleted)
        assertEquals("Must NOT pop before flushNotesOutbox finishes", 0, conflictPops)
        assertFalse(flushCompleted)
        flushGate.complete(Unit)
        job.join()
        assertTrue("flushNotesOutbox must complete without being cancelled by pop", flushCompleted)
        assertEquals(1, conflictPops)

        // Verify screens wire to these guards (no fire-and-forget launch or unguarded double-pop).
        val conflictSrc = mainSource("features/notes/NoteConflictScreen.kt")
        assertTrue(conflictSrc.contains("resolveNoteConflictAndPop("))
        val sheetSrc = mainSource("features/threads/detail/ThreadSheetDestinations.kt")
        assertTrue(sheetSrc.contains("ThreadModelPickerPopGuard("))
    }

    // -------------------------------------------------------------------------
    // P0-8: Guard LocalUiOnly remote create_bot & dirty-check/debounce BotRosterPersistence
    // -------------------------------------------------------------------------

    @Test
    fun p0_8a_liveBotRosterBlocksRemoteLocalUiOnlyCreateBotWithoutSendingRpc() = runTest(UnconfinedTestDispatcher()) {
        val secretStore = MemorySecretStore()
        CutoverPairedMachineStore(secretStore).savePairedMachines(
            listOf(
                CutoverPairedMachineRecord(
                    environmentId = "env-sec",
                    label = "Secondary Mac",
                    nodeId = "secnode".padEnd(26, 's'),
                    remoteNoisePubB64 = "k".repeat(43),
                    deviceId = "dev-sec",
                    relays = listOf("wss://relay.example.com"),
                    direct = emptyList(),
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    phoneKeyRef = null,
                ),
            ),
        )
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = secretStore,
            ioDispatcher = dispatcher,
        )
        val secSocket = bridge.openedManagedSockets.single { it.first == "env-sec" }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-sec",
                socketId = secSocket,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame("env-sec", secSocket, """{"type":"phone_hello","environmentId":"env-sec","label":"Secondary Mac","scopes":["orchestration:read","orchestration:operate"]}""")
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            """{"type":"providers","providers":[{"instanceId":"codex","models":[{"id":"gpt-5","name":"GPT-5"}]}]}""",
        )
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            JSONObject()
                .put("type", "host_status")
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "c1")
                        .put("generation", "2")
                        .put("rosterRevision", "3")
                        .put("nodeId", "hub-node-9")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("bot-main", "hub-node-9")),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("nodeId", "hub-node-9")
                            .put("name", "Primary Hub")
                            .put("online", true),
                    ),
                )
                .toString(),
        )
        bridge.rpcResponder = { req ->
            if (req.method == "list_bots") {
                true to """{"bots":[{"botId":"bot-main","role":"main","name":"Hub GOAT","sessionThreadId":"thr-hub-main","face":{"shape":"goat"},"defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}}]}"""
            } else {
                true to "{}"
            }
        }
        assertEquals(CoreActionResult.Accepted, client.selectBotRosterMachine("hub-node-9"))
        assertEquals("Hub GOAT", client.botRoster.value.entries.single().name)

        assertFalse(
            "Remote Pool Hub must NOT advertise botCreationAvailability.canCreate=true (create_bot with machine is LocalUiOnly)",
            client.botCreationAvailability("hub-node-9").canCreate,
        )
        assertEquals(BotCreationCapabilities(), client.botCreationCapabilities("hub-node-9"))
        assertTrue(client.botCreationModels("hub-node-9").isEmpty())
        assertFalse(client.botRoster.value.canCreate)

        val result = client.createBot("hub-node-9", "Illegal Remote Bot", "Should fail locally", "round", "req-remote-1")
        assertTrue("Remote createBot must fail locally", result is CoreValueResult.Failure)
        assertTrue(
            "Must NEVER transmit create_bot RPC for a remote machine (LocalUiOnly on phone sessions)",
            bridge.sentRpcs.none { it.method == "create_bot" },
        )
    }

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
