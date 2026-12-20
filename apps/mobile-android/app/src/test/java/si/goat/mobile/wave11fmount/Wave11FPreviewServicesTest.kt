package si.goat.mobile.wave11fmount

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.threads.find.HistoryHitSource
import si.goat.mobile.features.threads.find.HistorySearchRequest
import si.goat.mobile.features.threads.find.HistorySearchScope
import si.goat.mobile.features.liveview.devicepreview.DeviceHardwareButton
import si.goat.mobile.features.liveview.devicepreview.DeviceHostStatus
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DevicePlatform
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKind
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.devicepreview.threadDevicePreviews
import si.goat.mobile.features.liveview.remotebrowser.AutomationStripViewModel
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.liveview.remotebrowser.findActiveThreadAutomation
import si.goat.mobile.features.threads.board.BOARD_PLAN_CONFLICT_CODE
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardPostKind
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardRescueResult
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.board.boardPlanWithOutcome
import si.goat.mobile.features.voice.GlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.features.voice.VoiceInputViewModel
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.liveview.overlay.Wave11FServices
import si.goat.mobile.preview.liveview.previewWave11FServices
import si.goat.mobile.features.liveview.overlay.wave11fServicesFor

@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FPreviewServicesTest {

    private val testDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(testDispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
        si.goat.mobile.features.liveview.overlay.Wave11FShowcase.dictation = false
    }

    @Test
    fun servicesFactoryServesPreviewClientOnly() {
        assertSame(Wave11FServices.None, wave11fServicesFor(UnboundGoatCoreClient()))

        val previewClient = PreviewGoatCoreClient()
        val services = wave11fServicesFor(previewClient)
        assertSame(services, wave11fServicesFor(previewClient))
        assertNotNull(services.remoteBrowserSource)
        assertNotNull(services.devicePreviewSource)
        assertNotNull(services.thread)
    }

    @Test
    fun demoThreadReceivesAllWave11FDataAndNonDemoThreadGetsEmptyFlowsAndNullBoard() {
        val services = previewWave11FServices()
        val browserSource = requireNotNull(services.remoteBrowserSource)
        val deviceSource = requireNotNull(services.devicePreviewSource)
        val threadServices = requireNotNull(services.thread)

        // Demo thread: 2 browser tabs, 1 active computer-use activity, non-null board, 1 Android emulator on lidge.
        val demoTabs = threadServices.browserTabs(DEMO_ENV, DEMO_THREAD_ID).value
        assertEquals(2, demoTabs.size)
        assertEquals(2, demoTabs.map { it.tabId }.distinct().size)

        val demoFeed = threadServices.automationFeed(DEMO_ENV, DEMO_THREAD_ID).value
        val activeAutomation = findActiveThreadAutomation(demoFeed)
        assertTrue("demo thread should have active computer-use automation", activeAutomation.active)
        assertEquals("Safari", activeAutomation.target)
        assertNotNull(threadServices.computerUseStop)

        val demoBoard = threadServices.board(DEMO_ENV, DEMO_THREAD_ID).value
        assertNotNull(demoBoard)
        assertTrue(demoBoard!!.canWrite)
        assertNotNull(demoBoard.rescueClient)
        assertEquals(1, demoBoard.summary.value.needsYou)
        assertEquals(2, demoBoard.summary.value.active)

        val devices = requireNotNull(deviceSource.devices.value)
        assertNull(deviceSource.loadError.value)
        val demoDevices = threadDevicePreviews(devices, DEMO_THREAD_ID)
        assertEquals(1, demoDevices.size)
        val emulator = demoDevices.single()
        assertEquals("goat-dev", emulator.name)
        assertEquals("lidge", emulator.hostId)
        assertEquals("lidge", emulator.hostLabel)
        assertEquals(DevicePlatform.ANDROID, emulator.platform)
        assertFalse(emulator.physical)
        assertEquals(DevicePreviewKind.ANDROID_EMULATOR, emulator.kind)

        val hostState = deviceSource.hostState.value
        assertTrue(hostState.supportsHostRetry)
        assertTrue(hostState.supportsToolInspection)
        assertTrue(hostState.hosts.any { it.id == "lidge" && it.tools != null })
        assertEquals(DeviceHostStatus.READY, hostState.hostStatuses["lidge"]?.status)

        // Non-demo threads get empty flows and null board so their surfaces stay hidden.
        for (otherThreadId in listOf("thread-pen-relay", "thread-fleet-sync", "thread-unknown")) {
            assertTrue(threadServices.browserTabs(DEMO_ENV, otherThreadId).value.isEmpty())
            assertTrue(threadServices.automationFeed(DEMO_ENV, otherThreadId).value.isEmpty())
            assertNull(threadServices.board(DEMO_ENV, otherThreadId).value)
            assertTrue(threadDevicePreviews(devices, otherThreadId).isEmpty())

            val otherBrowserVm = RemoteBrowserViewModel(
                client = browserSource.client,
                initialControl = RemoteBrowserControlState(
                    threadId = otherThreadId,
                    surface = RemoteBrowserSurface.BROWSER,
                ),
            )
            browserSource.connect(otherThreadId, otherBrowserVm).use {
                assertTrue(otherBrowserVm.uiState.value.tabs.isEmpty())
                assertTrue(otherBrowserVm.uiState.value.ownersReady)
                assertNull(otherBrowserVm.uiState.value.frame)
                assertEquals("windowGone", otherBrowserVm.uiState.value.unavailableReason)
            }

            val otherDeviceVm = DevicePreviewViewModel(
                client = deviceSource.client,
                threadId = otherThreadId,
            )
            otherDeviceVm.setDevices(devices)
            deviceSource.connect(otherThreadId, otherDeviceVm).use {
                assertNull(otherDeviceVm.uiState.value.frame)
                assertNull(otherDeviceVm.uiState.value.selected)
            }
        }
    }

    @Test
    fun remoteBrowserConnectAndClientActionsBehaveConsistently() = runTest {
        val services = previewWave11FServices()
        val browserSource = requireNotNull(services.remoteBrowserSource)
        val threadServices = requireNotNull(services.thread)
        val expectedTabIds = threadServices.browserTabs(DEMO_ENV, DEMO_THREAD_ID).value.map { it.tabId }

        val vm = RemoteBrowserViewModel(
            client = browserSource.client,
            initialControl = RemoteBrowserControlState(
                threadId = DEMO_THREAD_ID,
                surface = RemoteBrowserSurface.BROWSER,
                tabId = expectedTabIds.first(),
            ),
            releaseScope = this,
        )

        browserSource.connect(DEMO_THREAD_ID, vm).use {
            val initial = vm.uiState.value
            assertTrue(initial.ownersReady)
            assertEquals(expectedTabIds, initial.tabs.map { it.tabId })
            assertEquals(expectedTabIds.first(), initial.selectedTabId)
            assertTrue(initial.phoneMayOperate)
            assertTrue(initial.hostAdvertisesControl)
            assertTrue(initial.hostAdvertisesStop)
            assertTrue(initial.canTakeControl)

            val initialFrame = requireNotNull(initial.frame)
            assertEquals("image/jpeg", initialFrame.mime)
            assertTrue(initialFrame.width > 0 && initialFrame.height > 0)
            assertValidJpeg(initialFrame.bytes)

            // Take control grants lease and enables interaction.
            val granted = browserSource.client.takeControl(
                threadId = DEMO_THREAD_ID,
                surface = RemoteBrowserSurface.BROWSER,
                tabId = expectedTabIds.first(),
            )
            assertEquals(RemoteBrowserController.YOU, granted.controller)
            assertTrue(granted.canOperate)
            assertTrue(granted.generation > 0)
            vm.onControlState(granted)
            assertTrue(vm.uiState.value.canInteract)

            // Sending input advances the frame sequence cleanly.
            val seqBeforeInput = requireNotNull(vm.uiState.value.frame).seq
            browserSource.client.sendInput(
                threadId = DEMO_THREAD_ID,
                surface = RemoteBrowserSurface.BROWSER,
                tabId = expectedTabIds.first(),
                generation = granted.generation,
                input = RemoteBrowserInput.Reload,
            )
            val seqAfterInput = requireNotNull(vm.uiState.value.frame).seq
            assertTrue("Reload should emit a newer frame", seqAfterInput > seqBeforeInput)

            // Open address navigates and returns consistent control & tab id.
            val openResult = browserSource.client.openAddress(
                threadId = DEMO_THREAD_ID,
                tabId = expectedTabIds.first(),
                url = "https://kotlinlang.org/",
            )
            assertEquals(expectedTabIds.first(), openResult.openedTabId)
            assertEquals(RemoteBrowserController.YOU, openResult.control.controller)
            assertTrue(openResult.control.canOperate)
            val seqAfterOpen = requireNotNull(vm.uiState.value.frame).seq
            assertTrue("openAddress should emit a newer frame", seqAfterOpen > seqAfterInput)

            // Switching tabs pushes a frame for the newly selected tab.
            vm.selectTab(expectedTabIds[1])
            assertEquals(expectedTabIds[1], vm.uiState.value.selectedTabId)
            assertNotNull("Selecting tab 2 should feed a frame", vm.uiState.value.frame)

            // Release control drops the lease.
            browserSource.client.releaseControl(
                threadId = DEMO_THREAD_ID,
                surface = RemoteBrowserSurface.BROWSER,
                tabId = expectedTabIds.first(),
            )
            vm.onControlState(
                granted.copy(controller = RemoteBrowserController.NONE, canOperate = false),
            )
            assertFalse(vm.uiState.value.hasControlLease)

            // Emergency stop releases control and marks stopped cleanly.
            browserSource.client.emergencyStop(
                threadId = DEMO_THREAD_ID,
                surface = RemoteBrowserSurface.BROWSER,
                reason = "Test emergency stop",
            )
            assertFalse(
                "Emergency stop should also clear active demo automation",
                findActiveThreadAutomation(threadServices.automationFeed(DEMO_ENV, DEMO_THREAD_ID).value).active,
            )
        }
    }

    @Test
    fun devicePreviewConnectFeedsPhoneFrameAndClientHandlesActions() = runTest {
        val services = previewWave11FServices()
        val deviceSource = requireNotNull(services.devicePreviewSource)
        val devices = requireNotNull(deviceSource.devices.value)
        val emulator = devices.single()

        val vm = DevicePreviewViewModel(
            client = deviceSource.client,
            threadId = DEMO_THREAD_ID,
        )
        vm.setDevices(devices)
        vm.setHostState(deviceSource.hostState.value)

        deviceSource.connect(DEMO_THREAD_ID, vm).use {
            val state = vm.uiState.value
            val frame = requireNotNull(state.frame)
            assertValidJpeg(frame)
            assertTrue(state.frameWidth > 0 && state.frameHeight > 0)
            assertTrue(state.inputConnected)
            assertTrue(state.canControl)

            // Client input, retryHost, retryLoad, and inspectDeviceTools execute cleanly.
            deviceSource.retryLoad()
            assertNull(deviceSource.loadError.value)
            deviceSource.client.sendInput(emulator.key, DeviceInput.Button(DeviceHardwareButton.HOME))
            deviceSource.client.retryHost(emulator.hostId)
            deviceSource.client.inspectDeviceTools()
            assertEquals(DeviceHostStatus.READY, deviceSource.hostState.value.hostStatuses[emulator.hostId]?.status)
            assertNotNull(deviceSource.hostState.value.hosts.first { it.id == emulator.hostId }.tools)

            // Shutdown removes the device from the host device list.
            deviceSource.client.shutdown(emulator.key)
            assertTrue(threadDevicePreviews(deviceSource.devices.value.orEmpty(), DEMO_THREAD_ID).isEmpty())
        }
    }

    @Test
    fun computerUseStopClearsDemoThreadAutomation() = runTest {
        val services = previewWave11FServices()
        val threadServices = requireNotNull(services.thread)
        val stopClient = requireNotNull(threadServices.computerUseStop)

        assertTrue(findActiveThreadAutomation(threadServices.automationFeed(DEMO_ENV, DEMO_THREAD_ID).value).active)

        // Stopping an unrelated non-null thread id leaves thread-m3b active.
        stopClient.stop(DEMO_ENV, machine = null, threadId = "thread-pen-relay", reason = "Ignore other")
        assertTrue(findActiveThreadAutomation(threadServices.automationFeed(DEMO_ENV, DEMO_THREAD_ID).value).active)

        // Local stop through AutomationStripViewModel passes threadId = null when machine == null.
        val stripVm = AutomationStripViewModel(stopClient)
        stripVm.stop(environmentId = DEMO_ENV, machine = null, threadId = DEMO_THREAD_ID)

        val feedAfterStop = threadServices.automationFeed(DEMO_ENV, DEMO_THREAD_ID).value
        assertFalse(findActiveThreadAutomation(feedAfterStop).active)
        assertTrue(feedAfterStop.isEmpty())
    }

    @Test
    fun boardWritesAndRescueActionsUpdateSnapshotAndSummary() = runTest {
        val services = previewWave11FServices()
        val threadServices = requireNotNull(services.thread)
        val binding = requireNotNull(threadServices.board(DEMO_ENV, DEMO_THREAD_ID).value)
        val rescueClient = requireNotNull(binding.rescueClient)

        val vm = ThreadBoardViewModel(
            client = binding.client,
            boardId = binding.boardId,
            canWrite = binding.canWrite,
            threadId = DEMO_THREAD_ID,
            rescueClient = rescueClient,
        )

        binding.connect(vm).use {
            val initial = vm.uiState.value
            assertNotNull(initial.plan.goal)
            assertTrue(initial.plan.outcomes.isNotEmpty())
            assertEquals(2, initial.activeMembers.size)
            assertEquals(1, initial.needsYou)
            assertEquals(1, binding.summary.value.needsYou)
            assertEquals(2, binding.summary.value.active)
            assertTrue(initial.showsRescueSection)

            val runningRow = initial.rescueRows.firstOrNull { it.activeRunId != null }
            assertNotNull("One active member must have an active run", runningRow)
            assertTrue("Running member must allow Stop", runningRow!!.canStop)
            assertTrue("Running member must allow Force stop", runningRow.canForceStop)

            // 1. Acking the Needs-you ask resolves it and updates both VM and summary count.
            val askEntry = initial.liveAttention.single().entries.single()
            assertEquals(
                BoardWriteResult.Ok,
                binding.client.ack(binding.boardId, askEntry.eventId, BoardReceiptState.RESOLVED),
            )
            assertEquals(BoardReceiptState.RESOLVED, vm.uiState.value.receipts[askEntry.eventId])
            assertEquals(0, vm.uiState.value.needsYou)
            assertEquals(0, binding.summary.value.needsYou)

            // 2. Posting an instruction updates the snapshot and deduplicates by clientRequestId.
            val beforeEventCount = vm.uiState.value.events.size
            val postInput = BoardPostInput(
                kind = BoardPostKind.INSTRUCTION,
                text = "Focus on tablet portrait layout next.",
                to = listOf(initial.activeMemberIds.first()),
            )
            assertEquals(BoardWriteResult.Ok, binding.client.post(binding.boardId, postInput, "req-post-1"))
            assertEquals(BoardWriteResult.Ok, binding.client.post(binding.boardId, postInput, "req-post-1"))
            assertEquals(beforeEventCount + 1, vm.uiState.value.events.size)
            val posted = vm.uiState.value.events.last()
            assertEquals(BoardAuthor.Person, posted.author)
            assertEquals(BoardEventKind.INSTRUCTION, posted.kind)
            assertEquals("Focus on tablet portrait layout next.", posted.text)

            // 3. Updating the plan increments revision, appends outcome, and rejects stale revision.
            val oldRevision = vm.uiState.value.plan.revision
            val planUpdate = boardPlanWithOutcome(vm.uiState.value.plan, "out-new", "Capture light/dark screenshots")
            assertEquals(BoardWriteResult.Ok, binding.client.updatePlan(binding.boardId, planUpdate))
            assertEquals(oldRevision + 1, vm.uiState.value.plan.revision)
            assertTrue(vm.uiState.value.plan.outcomes.any { it.id == "out-new" && it.text == "Capture light/dark screenshots" })

            val staleAttempt = binding.client.updatePlan(binding.boardId, planUpdate)
            assertTrue(staleAttempt is BoardWriteResult.Refused && staleAttempt.code == BOARD_PLAN_CONFLICT_CODE)

            // 4. Rescue Stop clears the active run and updates rescueRows in connected VM.
            val stopResult = rescueClient.stop(runningRow.threadId, runningRow.activeRunId!!)
            assertEquals(BoardRescueResult.Ok, stopResult)
            val updatedRow = vm.uiState.value.rescueRows.first { it.memberId == runningRow.memberId }
            assertNull(updatedRow.activeRunId)
            assertFalse(updatedRow.canStop)
            assertFalse(updatedRow.canForceStop)
        }
    }

    @Test
    fun historySearchHonorsThreadSubtreeAndAllScopes() = runTest {
        val services = previewWave11FServices()
        val historySearch = requireNotNull(services.thread?.historySearch)

        // Short queries (< 2 code points) return no hits.
        assertTrue(
            historySearch.search(HistorySearchRequest("a", HistorySearchScope.ALL, DEMO_THREAD_ID)).hits.isEmpty(),
        )

        // Message only in thread-m3b ("48dp" in msg-6) matches THREAD, SUBTREE, and ALL.
        val threadHits = historySearch.search(
            HistorySearchRequest("48dp", HistorySearchScope.THREAD, DEMO_THREAD_ID),
        ).hits
        assertTrue(threadHits.isNotEmpty())
        assertTrue(threadHits.all { it.threadId == DEMO_THREAD_ID })
        assertTrue(threadHits.any { it.source == HistoryHitSource.ASSISTANT && it.messageId == "msg-6" })

        // Message only in unrelated thread-pen-relay ("backoff") is excluded from THREAD and SUBTREE, included in ALL.
        assertTrue(
            historySearch.search(HistorySearchRequest("backoff", HistorySearchScope.THREAD, DEMO_THREAD_ID)).hits.isEmpty(),
        )
        assertTrue(
            historySearch.search(HistorySearchRequest("backoff", HistorySearchScope.SUBTREE, DEMO_THREAD_ID)).hits.isEmpty(),
        )
        val allBackoffHits = historySearch.search(
            HistorySearchRequest("backoff", HistorySearchScope.ALL, DEMO_THREAD_ID),
        ).hits
        assertTrue(allBackoffHits.isNotEmpty())
        assertTrue(allBackoffHits.any { it.threadId == "thread-pen-relay" })

        // Review r2 P2: only user and assistant messages are indexed, so every hit in this thread is one Find can
        // jump to (RN conversationFindMatches.ts:98-106); tool, diff, approval and ask rows are not messages.
        val demoItems = requireNotNull(si.goat.mobile.preview.PreviewFixtures.initialThreadDetails()[DEMO_THREAD_ID]).items
        for (query in listOf("Gradle", "unsigned", "adaptive", "preview")) {
            historySearch.search(HistorySearchRequest(query, HistorySearchScope.THREAD, DEMO_THREAD_ID)).hits.forEach { hit ->
                val id = hit.messageId ?: return@forEach
                assertTrue(
                    "hit ${hit.messageId} for '$query' must be a message Find can reveal",
                    si.goat.mobile.features.liveview.overlay.wave11fFindScrollIndex(demoItems, id) >= 0,
                )
            }
        }

        // Message in thread-m3b's child thread ("goat-dev") is excluded from THREAD, included in SUBTREE and ALL.
        assertTrue(
            historySearch.search(HistorySearchRequest("goat-dev", HistorySearchScope.THREAD, DEMO_THREAD_ID)).hits.isEmpty(),
        )
        val subtreeHits = historySearch.search(
            HistorySearchRequest("goat-dev", HistorySearchScope.SUBTREE, DEMO_THREAD_ID),
        ).hits
        assertTrue(subtreeHits.isNotEmpty())
        assertTrue(subtreeHits.none { it.threadId == "thread-pen-relay" })
    }

    @Test
    fun demoVoiceTranscriberCompletesFullDictationFlow() = runTest {
        // N13-201: the demo transcriber is served only to the render and showcase harness.
        si.goat.mobile.features.liveview.overlay.Wave11FShowcase.dictation = true
        val services = previewWave11FServices()
        val transcriber = requireNotNull(services.thread?.voiceTranscriber)

        // Direct contract check.
        val permission = transcriber.requestPermission()
        assertTrue(permission.granted)
        transcriber.prepare("en-US")
        transcriber.record(60)
        val uri = transcriber.stop()
        assertNotNull(uri)
        val transcript = transcriber.transcribe(uri!!, "en-US")
        assertTrue(transcript.isNotBlank())
        transcriber.release(uri)

        // End-to-end VoiceInputViewModel flow: start -> RECORDING -> stopAndCommit -> IDLE + committed text.
        val draft = TestDraftBinding(ownerKey = DEMO_THREAD_ID, text = "Note:")
        val registry = GlobalVoiceInputRegistry()
        val vm = VoiceInputViewModel(
            transcriber = transcriber,
            draft = draft,
            locale = "en-US",
            teardownScope = TestScope(testDispatcher),
            registry = registry,
        )

        vm.start()
        advanceUntilIdle()
        assertEquals(VoicePhase.RECORDING, vm.state.value.phase)

        vm.stopAndCommit()
        advanceUntilIdle()
        assertEquals(VoicePhase.IDLE, vm.state.value.phase)
        assertTrue(
            "Committed draft should include the canned transcript",
            draft.text.startsWith("Note: ") && draft.text.length > "Note: ".length,
        )
    }

    private fun assertValidJpeg(bytes: ByteArray) {
        assertTrue("JPEG bytes must be non-empty", bytes.size >= 4)
        assertEquals(0xFF.toByte(), bytes[0])
        assertEquals(0xD8.toByte(), bytes[1])
        assertEquals(0xFF.toByte(), bytes[bytes.size - 2])
        assertEquals(0xD9.toByte(), bytes[bytes.size - 1])
    }

    private class TestDraftBinding(
        private val ownerKey: String,
        var text: String = "",
        var caret: Int = text.length,
        var revision: Long = 1L,
    ) : VoiceDraftBinding {
        override fun capture(): VoiceDraftSnapshot = VoiceDraftSnapshot(
            ownerKey = ownerKey,
            text = text,
            selectionStart = caret,
            selectionEnd = caret,
            revision = revision,
        )

        override fun commit(text: String, caret: Int) {
            this.text = text
            this.caret = caret
            this.revision += 1L
        }
    }

    private companion object {
        const val DEMO_ENV = "host-mac-lan"
        const val DEMO_THREAD_ID = "thread-m3b"
    }
}
