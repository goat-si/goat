package si.goat.mobile.features.threads

import java.io.File
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.notes.LiveNotesHostCalls
import si.goat.mobile.features.threads.board.MobileWireBoardProjector
import si.goat.mobile.features.threads.board.ProjectedBoardUpdate
import si.goat.mobile.features.threads.detail.AttachmentRejectionReason
import si.goat.mobile.features.threads.detail.DraftPhotoAttachment
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PhotoAttachmentDraftState
import si.goat.mobile.features.threads.detail.PhotoPickerLaunchMode
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadFeedLoadState
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.resolvePhotoPickerLaunchMode
import si.goat.mobile.features.threads.detail.resolvePickerDeliveryDecision

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WaveArchAndroidThreadsSlimTest {

    private fun resolveMainPackageRoot(): File {
        val relative = "src/main/java/si/goat/mobile"
        return listOf(File(relative), File("app/$relative"), File("apps/mobile-android/app/$relative"))
            .firstOrNull { it.isDirectory }
            ?: error("Could not locate $relative from ${File(".").absolutePath}")
    }

    @Test
    fun allOwnedFeatureFilesStrictlyBelow800LinesWithZeroReflection() {
        val root = resolveMainPackageRoot()
        val ownedDirs = listOf("features/threads", "features/inbox", "features/notes")
            .map { File(root, it) }
        val offenders = mutableListOf<String>()
        val reflectionOffenders = mutableListOf<String>()
        var totalFiles = 0

        for (dir in ownedDirs) {
            assertTrue("Expected directory ${dir.path}", dir.isDirectory)
            dir.walkTopDown()
                .filter { it.isFile && it.extension == "kt" }
                .forEach { file ->
                    totalFiles += 1
                    val lines = file.readLines()
                    if (lines.size >= 800) {
                        offenders += "${file.relativeTo(root).path}: ${lines.size} lines (>= 800)"
                    }
                    val text = lines.joinToString("\n")
                    if (text.contains("java.lang.reflect") || text.contains("Class.forName")) {
                        reflectionOffenders += file.relativeTo(root).path
                    }
                }
        }

        assertTrue("Expected non-empty owned Kotlin tree", totalFiles > 50)
        assertTrue(
            "Every Kotlin file in features/threads, features/inbox, features/notes must be < 800 lines, found:\n${offenders.joinToString("\n")}",
            offenders.isEmpty(),
        )
        assertTrue(
            "Zero direct java.lang.reflect / Class.forName allowed in owned features:\n${reflectionOffenders.joinToString("\n")}",
            reflectionOffenders.isEmpty(),
        )
    }

    @Test
    fun threadControlOperationsAdapterRoutesFleetPeerAndValidatesParams() = runTest {
        val recordedCalls = mutableListOf<Triple<String?, String, JSONObject>>()
        val fakeClient = FakeLiveViewCoreClient(
            onRpc = { envId, method, params ->
                recordedCalls += Triple(envId, method, params)
                if (method == "get_turn_item") {
                    CoreValueResult.Success(JSONObject().put("id", "item-1").put("kind", "tool").toString())
                } else {
                    CoreValueResult.Success(JSONObject().put("ok", true).toString())
                }
            },
        )
        val control = resolveThreadControlOperationsClient(fakeClient)
        assertNotNull("LiveViewHostRpc client must resolve ThreadControlOperationsClient", control)

        val scopedThread = "peer-node::thr-42"
        assertEquals(CoreActionResult.Accepted, control!!.goalControl(scopedThread, GoalControlAction.PAUSE))
        assertEquals(
            CoreActionResult.Accepted,
            control.reorderQueuedInputs(scopedThread, listOf("in-1", "in-2"), expectedQueueRevision = 7L),
        )
        assertEquals(
            CoreActionResult.Accepted,
            control.setMachineInterest(null, "peer-node", "Studio Peer", MachineInterestLevel.FOCUS),
        )
        val itemRes = control.getTurnItem(scopedThread, "item-1", runId = "run-9")
        assertTrue(itemRes is CoreValueResult.Success)
        assertEquals("item-1", (itemRes as CoreValueResult.Success).value.getString("id"))

        // Invalid parameters must reject before hitting RPC.
        val badRes = control.goalControl("   ", GoalControlAction.RESUME)
        assertTrue(badRes is CoreActionResult.Rejected)

        // Verify fleet relay routing attached machine ref and dispatched via hub-1.
        assertEquals(4, recordedCalls.size)
        val (goalEnv, goalMethod, goalParams) = recordedCalls[0]
        assertEquals("hub-1", goalEnv)
        assertEquals("goal_control", goalMethod)
        assertEquals("thr-42", goalParams.getString("threadId"))
        assertEquals("pause", goalParams.getString("action"))
        assertEquals("peer-node", goalParams.getJSONObject("machine").getString("nodeId"))

        val (interestEnv, interestMethod, interestParams) = recordedCalls[2]
        assertEquals("hub-1", interestEnv)
        assertEquals("set_machine_interest", interestMethod)
        assertEquals("focus", interestParams.getString("level"))
    }

    @Test
    fun boardWireProjectorDelegatesToMobileWireFfiAndParsesIsoTimestamps() {
        var readInvoked = false
        var updateInvoked = false
        MobileWireFfi.setTestAdapter(
            object : MobileWireFfi.Adapter {
                override fun projectBoardReadResultJson(rawJson: String): String {
                    readInvoked = true
                    return rawJson
                }

                override fun projectBoardUpdateJson(rawJson: String): String {
                    updateInvoked = true
                    return rawJson
                }
            },
        )
        try {
            val readPayload = JSONObject()
                .put("boardId", "brd-1")
                .put("epoch", "ep-1")
                .put("highWater", 3L)
                .put(
                    "events",
                    JSONArray().put(
                        JSONObject()
                            .put("seq", 3L)
                            .put("eventId", "ev-3")
                            .put("kind", "progress")
                            .put("text", "Slimming threads")
                            .put("createdAt", "2026-12-20T12:00:00Z"),
                    ),
                )
                .toString()
            val projected = MobileWireBoardProjector.projectBoardReadResult(readPayload)
            assertTrue("Expected MobileWireFfi board read delegation", readInvoked)
            assertNotNull(projected)
            assertEquals("brd-1", projected!!.boardId)
            assertEquals(1, projected.events.size)
            assertTrue("ISO timestamp must parse to positive epoch millis", projected.events[0].createdAtMs > 0L)

            val updatePayload = JSONObject()
                .put("boardId", "brd-1")
                .put("machine", JSONObject().put("nodeId", "node-A"))
                .put("type", "resync")
                .put("requiresFullReload", true)
                .toString()
            val wrongScope = MobileWireBoardProjector.projectBoardUpdate(updatePayload, expectedMachineNodeId = "node-B")
            assertNull("Mismatched machine scope must be dropped", wrongScope)
            val matched = MobileWireBoardProjector.projectBoardUpdate(updatePayload, expectedMachineNodeId = "node-A")
            assertTrue("Expected MobileWireFfi board update delegation", updateInvoked)
            assertTrue(matched is ProjectedBoardUpdate.Resync)
        } finally {
            MobileWireFfi.resetTestAdapter()
        }
    }

    @Test
    fun modelPickerStateAndPhotoDraftContractsHoldAfterDecomposition() {
        val models = listOf(
            ComposerModelOption(
                id = "gemini-4-neon",
                label = "Gemini 4 Neon",
                provider = "Google",
                efforts = listOf("Low", "Medium", "High", "Extra High"),
                modes = listOf("Standard", "Fast", "Persistent"),
                defaultEffort = "High",
            ),
        )
        val initial = ComposerSelection(
            modelId = "gemini-4-neon",
            modelLabel = "Gemini 4 Neon",
            effort = "High",
            mode = "Standard",
        )
        val state = ModelPickerState.open(initial)
        assertEquals("High", state.effortTitle(models.first()))
        assertTrue(state.isDefaultEffort(models.first()))
        val persistent = state.togglePersistent(models.first())
        assertEquals("Persistent", persistent.effortTitle(models.first()))
        assertEquals("Standard", persistent.togglePersistent(models.first()).draft.mode)

        val draftState = PhotoAttachmentDraftState(maxCount = 2)
        val addRes = draftState.addAll(
            listOf(
                DraftPhotoAttachment("p1", "one.jpg", "content://1", "image/jpeg", 1024L),
                DraftPhotoAttachment("p2", "bad.bmp", "content://2", "image/bmp", 512L),
            ),
        )
        assertEquals(1, addRes.added.size)
        assertEquals(1, addRes.rejections.size)
        assertEquals(AttachmentRejectionReason.UNSUPPORTED_MIME, addRes.rejections[0].reason)
        assertEquals(PhotoPickerLaunchMode.Single, resolvePhotoPickerLaunchMode(addRes.nextState.remainingSlots))
        val decision = resolvePickerDeliveryDecision(addRes, hasExternalRejectionSink = false)
        assertFalse("Inline feedback must keep sheet visible when no external sink is wired", decision.shouldDismiss)
        assertNotNull(decision.inlineFeedback)
    }

    @Test
    fun threadViewModelReservedActionsAndSubagentRevealRemainAtomic() = runTest(UnconfinedTestDispatcher()) {
        val fakeClient = FakeLiveViewCoreClient(onRpc = { _, _, _ -> CoreValueResult.Success("{}") })
        val snapshot = ThreadDetailSnapshot(
            threadId = "thr-1",
            title = "Slim thread",
            environmentName = "Mac Studio",
            modelLabel = "Neon",
            isStreaming = false,
            items = listOf(
                ThreadFeedItem(
                    id = "sa-1",
                    kind = ThreadMessageKind.SUBAGENT,
                    authorLabel = "Agent",
                    body = "Running subagent",
                    timestampLabel = "now",
                    runId = "run-1",
                    subagent = SubagentCallPayload(
                        subagentId = "sa-1",
                        title = "Codebase Reviewer",
                        status = SubagentRunStatus.COMPLETED,
                        durationLabel = "1.2s",
                    ),
                ),
            ),
            outbox = listOf(
                OutboxMessageItem(
                    id = "ob-1",
                    threadId = "thr-1",
                    text = "queued follow-up",
                    status = OutboxStatus.FAILED,
                ),
            ),
        )
        fakeClient.threadFlow.value = snapshot

        val vm = ThreadViewModel(
            threadId = "thr-1",
            coreClient = fakeClient,
            scope = backgroundScope,
            draftStore = ThreadDraftStore(),
        )
        advanceUntilIdle()
        assertEquals(ThreadFeedLoadState.Ready, vm.uiState.value.feedLoadState)

        val key = vm.revealLatestSubagents()
        assertEquals("subagent-group:sub:sa-1", key)
        assertTrue("sub:sa-1" in vm.uiState.value.expandedSubagentGroupIds)

        vm.editPending("ob-1")
        advanceUntilIdle()
        assertEquals("queued follow-up", vm.uiState.value.draftText)
        assertEquals(listOf("ob-1"), fakeClient.cancelledOutboxIds)
    }

    @Test
    fun liveNotesHostCallsPreservesNoManualDiskFileContract() {
        val fileFields = LiveNotesHostCalls::class.java.declaredFields.filter {
            it.type == File::class.java || it.name.contains("outboxFile", ignoreCase = true)
        }
        assertTrue("LiveNotesHostCalls must not own manual disk outbox File fields", fileFields.isEmpty())
    }

    private class FakeLiveViewCoreClient(
        private val onRpc: suspend (String?, String, JSONObject) -> CoreValueResult<String>,
        private val delegate: UnboundGoatCoreClient = UnboundGoatCoreClient(),
    ) : GoatCoreClient by delegate, LiveViewHostRpc {
        val threadFlow = MutableStateFlow<ThreadDetailSnapshot?>(null)
        val cancelledOutboxIds = mutableListOf<String>()

        override val workspace: StateFlow<WorkspaceSnapshot> = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Connected("hub-1", "Hub", "direct"),
                activeEnvironmentName = "Hub",
                accountInitial = "J",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = listOf(
                    HostConnectionSummary("hub-1", "Hub", ConnectionRouteKind.DIRECT_LAN, "direct", isActive = true, isOnline = true),
                    HostConnectionSummary("peer-node", "Studio Peer", ConnectionRouteKind.PEN_RELAY, "relay", isActive = false, isOnline = true),
                ),
            ),
        )

        override val newTaskCatalog: StateFlow<NewTaskCatalog> = MutableStateFlow(
            NewTaskCatalog(
                attached = true,
                environments = listOf(
                    NewTaskEnvironment(
                        environmentId = "peer-node",
                        label = "Studio Peer",
                        phase = NewTaskConnectionPhase.CONNECTED,
                        fleet = NewTaskFleetMachine(
                            transportEnvironmentId = "hub-1",
                            status = NewTaskFleetStatus.ONLINE,
                        ),
                    ),
                ),
            ),
        )

        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = threadFlow
        override fun observeStreamingDelta(threadId: String): StateFlow<String> = MutableStateFlow("")
        override suspend fun cancelOutboxItem(threadId: String, outboxId: String): CoreActionResult {
            cancelledOutboxIds += outboxId
            return CoreActionResult.Accepted
        }
        override suspend fun performLiveViewRpc(
            environmentId: String?,
            method: String,
            params: JSONObject,
            clientRequestId: String?,
        ): CoreValueResult<String> = onRpc(environmentId, method, params)

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }
}
