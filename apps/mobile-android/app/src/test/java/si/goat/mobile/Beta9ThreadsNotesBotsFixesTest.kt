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
class Beta9ThreadsNotesBotsFixesTest : Beta9ThreadsNotesBotsFixtures() {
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
        bridge.rpcResponder = { req ->
            if (req.method == "list_bots") {
                true to """{"bots":[{"botId":"bot-main","role":"main","name":"Hub GOAT","sessionThreadId":"thr-hub-main","face":{"shape":"goat"},"defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}}]}"""
            } else {
                true to "{}"
            }
        }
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

}
