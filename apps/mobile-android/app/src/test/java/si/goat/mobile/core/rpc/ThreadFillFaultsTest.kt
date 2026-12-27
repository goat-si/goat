package si.goat.mobile.core.rpc

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.MINI
import si.goat.mobile.ZeroIdleHost
import si.goat.mobile.ZeroIdleHost.Companion.MACMINI
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.persistence.HotShellColdStartCoordinator
import si.goat.mobile.core.persistence.HotShellDiskSnapshotStore
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.transport.PenChannel

/** What may not happen to a list while its computer is read in the background: threads that vanish, stay for ever, or a wait without end. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadFillFaultsTest {
    private val ZeroIdleHost.titles get() = computer.client.workspace.value.threads.map { it.title }.toSet()

    private fun TestScope.host(isMacminiPaired: Boolean = false, fill: ZeroIdleHost.() -> Unit) = ZeroIdleHost(this, isMacminiPaired).apply(fill)

    /** Every state of the list from now on. */
    private fun TestScope.watch(host: ZeroIdleHost) = ArrayList<Set<String>>().also { states ->
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { host.computer.client.workspace.collect { states += host.titles } }
    }

    private fun all(count: Int) = List(count) { "t$it" }.toSet()

    @Test
    fun theFirstPageOfAGroupStaysWhenTheSecondOneFailedAndIsAskedAgain() = runTest(UnconfinedTestDispatcher()) {
        val host = host { repeat(150) { thread("t$it", minute = it) } }
        host.answer()
        host.disconnect()
        host.reconnect()
        host.refusesPage = { !it.isNull("before") }
        host.answer()
        assertTrue(host.fill.status.hasFailed)
        assertEquals(all(150), host.titles)
        host.refusesPage = { false }
        host.runtime.threadFill.retry()
        host.serve()
        assertTrue(host.fill.status.isComplete)
        assertEquals(all(150), host.titles)
    }

    @Test
    fun theLastThreadOfAProjectThatWasDeletedMeanwhileLeaves() = runTest(UnconfinedTestDispatcher()) {
        val host = host { thread("only", project = "p1"); thread("other", project = "p2") }
        host.answer()
        host.disconnect()
        host.cards.getValue(null).remove("only")
        host.reconnect()
        host.answer()
        assertEquals(setOf("other"), host.titles)
        assertTrue(host.fill.status.isComplete)
    }

    @Test
    fun aThreadThatChangesBetweenTwoPagesOfItsGroupStays() = runTest(UnconfinedTestDispatcher()) {
        for (isLate in listOf(false, true)) {
            val host = host { repeat(150) { thread("t$it", minute = it) } }
            host.answer()
            host.disconnect()
            host.reconnect()
            val states = watch(host)
            host.beforePage = { page ->
                if (!page.isNull("before")) {
                    val card = host.cards.getValue(null).getValue("t0").put("updatedAt", "2026-12-26T00:00:00Z").put("appliedSeq", 9_000)
                    if (isLate) backgroundScope.launch { delay(500); host.send(listOf(card)) } else host.send(listOf(card))
                }
            }
            host.answer()
            assertTrue("late=$isLate", states.all { "t0" in it })
            assertEquals(all(150), host.titles)
            host.disconnect()
        }
    }

    @Test
    fun aCardFromAnotherComputerCountsBetweenTwoSlowPages() = runTest(UnconfinedTestDispatcher()) {
        val host = host(isMacminiPaired = true) { repeat(150) { thread("t$it", node = MACMINI, minute = it) } }
        host.connectMacmini()
        host.answer(MINI)
        host.answer()
        host.disconnect(MINI)
        host.reconnect(MINI)
        val states = watch(host)
        host.beforePage = { page ->
            if (!page.isNull("before")) {
                advanceTimeBy(5_000)
                // Only the computer it is linked to has the change so far.
                host.send(listOf(host.cards.getValue(MACMINI).getValue("t0").put("updatedAt", "2026-12-26T00:00:00Z").put("appliedSeq", 9_000)))
                advanceTimeBy(5_000)
            }
        }
        host.answer(MINI)
        advanceTimeBy(5_000)
        assertTrue(states.all { "t0" in it })
        assertEquals(all(150), host.titles)
    }

    @Test
    fun aLostConnectionEndsTheLoading() = runTest(UnconfinedTestDispatcher()) {
        val host = host { repeat(150) { thread("t$it", minute = it) } }
        host.isSilent = true
        host.answer()
        assertTrue(host.fill.status.isLoading)
        host.disconnect()
        assertFalse(host.fill.status.isLoading)
        assertFalse(host.fill.scope().isLoading)
        advanceTimeBy(30_000)
        assertFalse("and nothing failed either", host.fill.status.isLoading || host.fill.status.hasFailed)
    }

    @Test
    fun aThreadDeletedOnAComputerThatIsPairedAndLinkedLeavesBothTimes() = runTest(UnconfinedTestDispatcher()) {
        for (isHubFirst in listOf(true, false)) {
            val host = host(isMacminiPaired = true) {
                thread("here")
                repeat(3) { thread("t$it", node = MACMINI, minute = it) }
            }
            host.connectMacmini()
            host.answer()
            host.answer(MINI)
            assertEquals(all(3) + "here", host.titles)
            host.disconnect()
            host.disconnect(MINI)
            host.cards.getValue(MACMINI).remove("t1")
            host.reconnect()
            host.reconnect(MINI)
            for (env in if (isHubFirst) listOf(ENV, MINI) else listOf(MINI, ENV)) host.answer(env)
            assertEquals("hub first=$isHubFirst", setOf("here", "t0", "t2"), host.titles)
            host.cards.getValue(MACMINI).remove("t2")
            host.computer.emit(JSONObject().put("type", "card_removed").put("subId", host.subId(MINI)).put("threadId", "t2").put("cardSeq", 99), MINI)
            advanceTimeBy(2_000)
            assertEquals("its own word counts for the linked copy too", setOf("here", "t0"), host.titles)
            host.disconnect()
            host.disconnect(MINI)
        }
    }

    @Test
    fun theSavedListStaysUntilTheComputerWasRead() = runTest(UnconfinedTestDispatcher()) {
        val before = host { repeat(30) { thread("t$it", minute = it) }; thread("busy", minute = 90) { put("status", "running") } }
        before.answer()
        val saved = MutableStateFlow(before.computer.client.workspace.value)
        assertEquals(31, saved.value.threads.size)
        before.disconnect()

        val host = host { repeat(30) { if (it != 7) thread("t$it", minute = it) }; thread("busy", minute = 90) }
        val client = host.computer.client
        host.disconnect()
        host.reconnect()
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val app = HotShellOverlayGoatCoreClient(
            gated = CutoverGatedGoatCoreClient(
                PenChannel.DEV, cutoverState = cutover, underlyingProvider = { client }, scope = backgroundScope, ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            ),
            cutoverState = cutover, hotShellWorkspace = saved, scope = backgroundScope, dispatcher = UnconfinedTestDispatcher(testScheduler),
        )
        val sizes = ArrayList<Int>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { app.workspace.collect { sizes += it.threads.size } }
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { app.loadPaletteProjects() }
        testScheduler.runCurrent()
        assertTrue(app.workspace.value.connectionState is CoreConnectionState.Connected)
        assertEquals("connected, and nothing has come yet", 31, app.workspace.value.threads.size)
        host.isSilent = true
        host.answer()
        assertEquals("only the active threads have come", 31, app.workspace.value.threads.size)
        assertFalse("what the answer does not name has ended", app.workspace.value.threads.single { it.title == "busy" }.isRunning)
        host.disconnect()
        assertEquals("the connection is lost before the list was read", 31, app.workspace.value.threads.size)
        host.reconnect()
        host.answer()
        host.isSilent = false
        host.serve()
        assertEquals(all(30) - "t7" + "busy", app.workspace.value.threads.map { it.title }.toSet())
        assertTrue("the list never got shorter than it is", sizes.all { it >= 30 })
        host.computer.emit(JSONObject().put("type", "card_removed").put("subId", host.subId()).put("threadId", "t3").put("cardSeq", 99))
        advanceTimeBy(2_000)
        assertFalse("a thread that left does not come back", app.workspace.value.threads.any { it.title == "t3" })
    }

    @Test
    fun aListThatCouldNotBeReadWholeDoesNotReplaceTheSavedOne() = runTest(UnconfinedTestDispatcher()) {
        val before = host { repeat(20) { thread("t$it", project = "p${it % 2}") } }
        before.answer()
        val file = java.io.File.createTempFile("shell", ".json").apply { deleteOnExit() }
        val store = si.goat.mobile.core.persistence.HotShellDiskSnapshotStore(fileProvider = { file })
        store.saveFromWorkspaceSync(before.computer.client.workspace.value)
        before.disconnect()

        val io = UnconfinedTestDispatcher(testScheduler)
        val host = host { repeat(20) { thread("t$it", project = "p${it % 2}") } }
        val client = host.computer.client
        host.disconnect()
        host.reconnect()
        val coordinator = si.goat.mobile.core.persistence.HotShellColdStartCoordinator(store, saveDebounceMs = 50L)
        coordinator.preloadAsync(backgroundScope, io)
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val app = HotShellOverlayGoatCoreClient(
            gated = CutoverGatedGoatCoreClient(PenChannel.DEV, cutoverState = cutover, underlyingProvider = { client }, scope = backgroundScope, ioDispatcher = io),
            cutoverState = cutover, hotShellWorkspace = coordinator.hotShellWorkspace, scope = backgroundScope, dispatcher = io,
        )
        backgroundScope.launch(io) { app.loadPaletteProjects() }
        coordinator.attachLiveClient(client, backgroundScope, io) { app.workspace }
        host.refused += "project:p1"
        host.answer()
        advanceTimeBy(5_000)
        assertTrue(host.fill.status.hasFailed)
        assertEquals("the rows of the project that failed stay", all(20), app.workspace.value.threads.map { it.title }.toSet())
        assertEquals(20, store.loadSync()!!.cards.size)
    }

    /** The app as a person sees it, with [saved] from the last start. */
    private fun TestScope.shown(
        host: ZeroIdleHost, saved: StateFlow<WorkspaceSnapshot?>, merges: CoroutineDispatcher = UnconfinedTestDispatcher(testScheduler),
    ): HotShellOverlayGoatCoreClient {
        val io = UnconfinedTestDispatcher(testScheduler)
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val client = host.computer.client
        // A new connection that has not answered yet.
        host.disconnect()
        host.reconnect()
        val app = HotShellOverlayGoatCoreClient(
            gated = CutoverGatedGoatCoreClient(PenChannel.DEV, cutoverState = cutover, underlyingProvider = { client }, scope = backgroundScope, ioDispatcher = io),
            cutoverState = cutover, hotShellWorkspace = saved, scope = backgroundScope, dispatcher = merges,
        )
        backgroundScope.launch(io) { app.loadPaletteProjects() }
        return app
    }

    @Test
    fun aPartOfTheListIsNotSavedBeforeTheSavedOneWasRead() = runTest(UnconfinedTestDispatcher()) {
        for (isInBackground in listOf(false, true)) {
            fun ZeroIdleHost.seed() { repeat(20) { thread("t$it") }; thread("busy") { put("status", "running") } }
            val before = host { seed() }
            before.answer()
            val file = java.io.File.createTempFile("shell", ".json").apply { deleteOnExit() }
            val store = HotShellDiskSnapshotStore(fileProvider = { file })
            store.saveFromWorkspaceSync(before.computer.client.workspace.value)
            before.disconnect()

            val disk = ArrayDeque<Runnable>()
            val slowDisk = object : CoroutineDispatcher() {
                override fun dispatch(context: kotlin.coroutines.CoroutineContext, block: Runnable) { disk += block }
            }
            val host = host { seed() }
            host.isSilent = true
            val coordinator = HotShellColdStartCoordinator(store, saveDebounceMs = 50L)
            coordinator.preloadAsync(backgroundScope, slowDisk)
            val app = shown(host, coordinator.hotShellWorkspace)
            coordinator.attachLiveClient(host.computer.client, backgroundScope, UnconfinedTestDispatcher(testScheduler)) { app.workspace }
            host.answer()
            assertEquals("only what is active has come", setOf("busy"), app.workspace.value.threads.map { it.title }.toSet())
            if (isInBackground) coordinator.flushPendingToDiskAsync() else advanceTimeBy(5_000)
            assertEquals("background=$isInBackground", 21, store.loadSync()!!.cards.size)
            while (disk.isNotEmpty()) disk.removeFirst().run()
            advanceTimeBy(5_000)
            assertEquals(all(20) + "busy", app.workspace.value.threads.map { it.title }.toSet())
            assertEquals(21, store.loadSync()!!.cards.size)
            host.disconnect()
        }
    }

    /** What the shared core's own store shows at a start, before a computer has answered. It holds only a part, and rows a reset can clear. */
    private fun ZeroIdleHost.paintFromCore(count: Int) {
        repeat(count) {
            computer.bridge.shellCards += si.goat.mobile.core.ffi.NativeShellCardRecord(ENV, "t$it", "t$it", "", "", "idle", owned = true, unreadCount = 0, sortTsMs = 1_000L + it)
        }
        runtime.paintHotShellFromCache()
    }

    @Test
    fun rowsOfTheCoreStoreDoNotTakeThePlaceOfTheSavedList() = runTest(UnconfinedTestDispatcher()) {
        for (isOffline in listOf(false, true)) {
            fun ZeroIdleHost.seed() { repeat(30) { thread("t$it") }; thread("busy") { put("status", "running") } }
            val before = host { seed() }
            before.answer()
            val saved = MutableStateFlow<WorkspaceSnapshot?>(before.computer.client.workspace.value)
            before.disconnect()
            val host = host { seed() }
            host.isSilent = true
            val app = shown(host, saved)
            if (isOffline) host.disconnect()
            val states = watch(app)
            host.paintFromCore(10)
            assertEquals("offline=$isOffline", 31, app.workspace.value.threads.size)
            if (isOffline) host.reconnect()
            host.answer()
            assertEquals("offline=$isOffline, only the active thread has come", 31, app.workspace.value.threads.size)
            host.disconnect()
            assertEquals("offline=$isOffline, and the connection is lost", 31, app.workspace.value.threads.size)
            assertTrue("offline=$isOffline $states", states.all { it == 31 })
        }
    }

    private fun TestScope.watch(app: HotShellOverlayGoatCoreClient) = ArrayList<Int>().also { sizes ->
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { app.workspace.collect { sizes += it.threads.size } }
    }

    /** The computer it is linked to answers first, and names the machine only later, with a reset. */
    @Test
    fun savedThreadsOfALinkedMachineStayUntilItJoins() = runTest(UnconfinedTestDispatcher()) {
        fun ZeroIdleHost.seed() { thread("here"); repeat(5) { thread("t$it", node = MACMINI) } }
        val before = host { seed() }
        before.answer()
        val saved = MutableStateFlow<WorkspaceSnapshot?>(before.computer.client.workspace.value)
        before.disconnect()
        val host = host { seed() }
        val late = host.cards.remove(MACMINI)!!
        val app = shown(host, saved)
        val sizes = watch(app)
        host.answer()
        advanceTimeBy(10_000)
        assertEquals("the machine has not joined", 6, app.workspace.value.threads.size)
        late.remove("t4")
        host.cards[MACMINI] = late
        host.computer.holdFrames()
        host.startOver(MACMINI)
        assertEquals(all(4) + "here", app.workspace.value.threads.map { it.title }.toSet())
        assertTrue("$sizes", sizes.all { it >= 5 })
    }

    /** Two paired computers, one of them switched off. The other one answers for itself only. */
    @Test
    fun savedThreadsOfAComputerThatIsAwayStayWhenAnotherOneAnswers() = runTest(UnconfinedTestDispatcher()) {
        for (sendsWholeList in listOf(true, false)) {
            fun ZeroIdleHost.seed() { thread("here"); thread("deleted") }
            val before = ZeroIdleHost(this, isMacminiPaired = true, sendsWholeList).apply { seed(); thread("away", node = MACMINI); thread("linked", node = "third") }
            before.answer()
            val whole = before.computer.client.workspace.value
            assertEquals(setOf("here", "deleted", "away", "linked"), whole.threads.map { it.title }.toSet())
            before.disconnect()
            val host = ZeroIdleHost(this, isMacminiPaired = true, sendsWholeList).apply { seed(); cards.getValue(null) -= "deleted"; cards -= MACMINI }
            val app = shown(host, MutableStateFlow<WorkspaceSnapshot?>(whole))
            host.answer()
            advanceTimeBy(10_000)
            assertEquals("whole=$sendsWholeList", setOf("here", "away", "linked"), app.workspace.value.threads.map { it.title }.toSet())
            host.disconnect()
            assertEquals("whole=$sendsWholeList, offline", setOf("here", "away", "linked"), app.workspace.value.threads.map { it.title }.toSet())
        }
    }

    private fun ZeroIdleHost.namesThird() = computer.emit(
        org.json.JSONObject().put("type", "fleet_summary").put(
            "machines", org.json.JSONArray().put(org.json.JSONObject().put("nodeId", "third").put("name", "third").put("state", "online").put("path", "relay")),
        ),
    )

    /** The saved list knows the linked machines. A new connection names only the paired computer at first. */
    @Test
    fun savedThreadsOfALinkedMachineStayWhileTheFleetIsNotKnown() = runTest(UnconfinedTestDispatcher()) {
        for (sendsWholeList in listOf(true, false)) {
            fun ZeroIdleHost.seed() { thread("here"); repeat(5) { thread("t$it", node = "third") } }
            val before = ZeroIdleHost(this, sendsWholeList = sendsWholeList).apply { seed(); answer(); namesThird() }
            val saved = before.computer.client.workspace.value
            assertTrue(saved.hosts.any { it.id == "third" })
            before.disconnect()
            val host = ZeroIdleHost(this, sendsWholeList = sendsWholeList).apply { seed() }
            val app = shown(host, MutableStateFlow<WorkspaceSnapshot?>(saved))
            val sizes = watch(app)
            assertEquals("whole=$sendsWholeList, connected", 6, app.workspace.value.threads.size)
            host.answer()
            host.namesThird()
            advanceTimeBy(10_000)
            assertEquals("whole=$sendsWholeList $sizes", List(sizes.size) { 6 }, sizes)
        }
    }

    /** The connection holds, but the list does not come. */
    @Test
    fun savedThreadsStayWhenAComputerDoesNotAnswerInTime() = runTest(UnconfinedTestDispatcher()) {
        for (sendsWholeList in listOf(true, false)) {
            fun ZeroIdleHost.seed() { repeat(6) { thread("t$it") } }
            val before = ZeroIdleHost(this, sendsWholeList = sendsWholeList).apply { seed(); answer() }
            val saved = before.computer.client.workspace.value
            before.disconnect()
            val host = ZeroIdleHost(this, sendsWholeList = sendsWholeList, isNew = true).apply { seed(); cards.getValue(null) -= "t0" }
            val app = shown(host, MutableStateFlow<WorkspaceSnapshot?>(saved))
            advanceTimeBy(90_000)
            assertEquals("whole=$sendsWholeList", 6, app.workspace.value.threads.size)
            host.answer()
            advanceTimeBy(10_000)
            assertEquals("whole=$sendsWholeList, it answered at last", 5, app.workspace.value.threads.size)
        }
    }

    /** One paired computer is off. The other one speaks for the machine it is linked to, also when that has no thread any more. */
    @Test
    fun theLastThreadOfALinkedMachineLeavesWhileAnotherComputerIsAway() = runTest(UnconfinedTestDispatcher()) {
        for (sendsWholeList in listOf(true, false)) {
            fun host() = ZeroIdleHost(this, isMacminiPaired = true, sendsWholeList).apply { thread("here"); cards["third"] = LinkedHashMap() }
            val before = host().apply { thread("last", node = "third"); answer(); namesThird() }
            val saved = before.computer.client.workspace.value
            assertEquals(setOf("here", "last"), saved.threads.map { it.title }.toSet())
            before.disconnect()
            val host = host()
            val app = shown(host, MutableStateFlow<WorkspaceSnapshot?>(saved))
            host.namesThird()
            host.answer()
            advanceTimeBy(10_000)
            assertEquals("whole=$sendsWholeList", setOf("here"), app.workspace.value.threads.map { it.title }.toSet())
        }
    }

    /** The saved list can come from the disk after a computer it still names was unpaired. */
    @Test
    fun aComputerThatWasUnpairedBeforeTheSavedListWasReadTakesItsThreadsAlong() {
        fun computer(id: String) = si.goat.mobile.core.auth.HostConnectionSummary(id, id, si.goat.mobile.core.auth.ConnectionRouteKind.PEN_RELAY, "", isActive = false, isOnline = true)
        fun thread(machine: String) = si.goat.mobile.core.models.ThreadSummary(
            id = "$machine::t", title = machine, projectName = "", environmentName = "", updatedRelativeLabel = "", environmentId = machine,
        )
        val both = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("a", "a", "Pen"), activeEnvironmentName = "a", accountInitial = "J", needsYouCount = 0, bots = emptyList(),
            threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(), hosts = listOf(computer("a"), computer("b")), awaitsThreads = true,
            hostAnswers = mapOf("a" to false, "b" to false),
        )
        val handover = si.goat.mobile.core.persistence.SavedThreadsHandover()
        val none = si.goat.mobile.features.threads.list.MainListFill()
        handover.merge(both, null, none)
        val one = both.copy(hosts = listOf(computer("a")), hostAnswers = mapOf("a" to false))
        assertEquals(listOf("a"), handover.merge(one, both.copy(threads = listOf(thread("a"), thread("b"))), none).threads.map { it.title })
    }

    /** The app goes to the background after the saved list was read and before it is on the screen. */
    @Test
    fun theSavedListIsWholeInTheMomentItWasRead() = runTest(UnconfinedTestDispatcher()) {
        class Waiting : CoroutineDispatcher() {
            val steps = ArrayDeque<Runnable>()
            override fun dispatch(context: kotlin.coroutines.CoroutineContext, block: Runnable) { steps += block }
            fun run() { while (steps.isNotEmpty()) steps.removeFirst().run() }
        }
        fun ZeroIdleHost.seed() { repeat(20) { thread("t$it") }; thread("busy") { put("status", "running") } }
        val before = host { seed() }
        before.answer()
        val file = java.io.File.createTempFile("shell", ".json").apply { deleteOnExit() }
        val store = HotShellDiskSnapshotStore(fileProvider = { file })
        store.saveFromWorkspaceSync(before.computer.client.workspace.value)
        before.disconnect()

        val disk = Waiting()
        val merges = Waiting()
        val host = host { seed() }
        host.isSilent = true
        val coordinator = HotShellColdStartCoordinator(store, saveDebounceMs = 60_000L)
        coordinator.preloadAsync(backgroundScope, disk)
        val app = shown(host, coordinator.hotShellWorkspace, merges)
        coordinator.attachLiveClient(host.computer.client, backgroundScope, UnconfinedTestDispatcher(testScheduler)) { app.workspaceNow() }
        host.answer()
        merges.run()
        assertEquals(setOf("busy"), app.workspace.value.threads.map { it.title }.toSet())
        disk.run()
        coordinator.flushPendingToDiskAsync()
        assertEquals(21, store.loadSync()!!.cards.size)
    }

    @Test
    fun aThreadThatItsOwnComputerRemovedStaysAwayFromThePageOfAnother() = runTest(UnconfinedTestDispatcher()) {
        val host = host(isMacminiPaired = true) { repeat(3) { thread("t$it", node = MACMINI, minute = it) } }
        host.connectMacmini()
        host.beforePage = { host.computer.emit(JSONObject().put("type", "card_removed").put("subId", host.subId(MINI)).put("threadId", "t1").put("cardSeq", 99), MINI) }
        host.answer()
        assertTrue("the page came from the computer it is linked to", host.asked.isNotEmpty())
        assertEquals(setOf("t0", "t2"), host.titles)
    }

    @Test
    fun aSavedThreadThatWasRemovedBeforeItCameLeavesAtOnce() = runTest(UnconfinedTestDispatcher()) {
        val before = host { repeat(3) { thread("t$it") } }
        before.answer()
        val saved = MutableStateFlow<WorkspaceSnapshot?>(before.computer.client.workspace.value)
        before.disconnect()
        val host = host { repeat(3) { thread("t$it") } }
        host.isSilent = true
        val app = shown(host, saved)
        host.answer()
        assertEquals(all(3), app.workspace.value.threads.map { it.title }.toSet())
        host.computer.emit(JSONObject().put("type", "card_removed").put("subId", host.subId()).put("threadId", "t1").put("cardSeq", 99))
        advanceTimeBy(1_000)
        assertEquals(setOf("t0", "t2"), app.workspace.value.threads.map { it.title }.toSet())
    }

    /** The reset comes on another thread after the page was found valid and before its cards are in the list. */
    @Test
    fun aResetThatComesWhileAPageIsAppliedStillClearsIt() = runTest(UnconfinedTestDispatcher()) {
        val host = host { thread("here"); repeat(3) { thread("t$it", node = MACMINI) } }
        host.isSilent = true
        host.answer()
        val page = host.pageFrames().single { it.getJSONObject("projectPage").optString("nodeId") == MACMINI }
        val reset = JSONObject().put("type", "cards_reset").put("subId", host.subId()).put("reason", "thread_missing")
            .put("machine", JSONObject().put("nodeId", MACMINI).put("name", "macmini"))
        var other: Thread? = null
        host.computer.onClock = {
            if (other == null && Thread.currentThread().stackTrace.any { it.methodName == "upsertSerializedCards" }) {
                other = host.computer.emitFromAnotherThread(reset).also { it.join(500) }
            }
        }
        host.computer.emit(JSONObject().put("type", "cards_changed").put("subId", page.getString("subId")).put("cards", JSONArray(host.cards.getValue(MACMINI).values.toList())))
        host.computer.emit(JSONObject().put("type", "card_page").put("subId", page.getString("subId")).put("pages", JSONArray().put(JSONObject().put("before", JSONObject.NULL))))
        checkNotNull(other) { "the page was never applied" }.join(10_000)
        host.computer.onClock = {}
        advanceTimeBy(2_000)
        assertTrue("${host.titles}", host.titles.none { it.startsWith("t") })
    }

    /** Nothing is handled before all frames of a step wait in the queues of the real bridge. */
    @Test
    fun aPageAndItsCardsKeepTheirOrderInTheQueues() = runTest(UnconfinedTestDispatcher()) {
        val host = host { repeat(150) { thread("t$it", minute = it) }; thread("there", node = MACMINI) }
        host.sendsSingleCards = true
        host.computer.holdFrames()
        host.answer()
        assertEquals(all(150) + "there", host.titles)
        assertTrue(host.fill.status.isComplete)
        val states = watch(host)
        host.startOver(null)
        assertEquals(all(150) + "there", host.titles)
        assertTrue("no thread was missing in between", states.all { it.size == 151 })
        assertTrue(host.fill.status.isComplete)
    }

    @Test
    fun theCountsOfAMachineThatStartsOverComeAfterItsReset() = runTest(UnconfinedTestDispatcher()) {
        val host = host { thread("here"); repeat(5) { thread("t$it", node = MACMINI) } }
        host.computer.holdFrames()
        host.answer()
        val states = watch(host)
        host.cards.getValue(MACMINI).remove("t4")
        host.startOver(MACMINI)
        assertTrue("$states", states.all { it.containsAll(all(4) + "here") })
        assertEquals(all(4) + "here", host.titles)
        assertTrue(host.fill.status.isComplete)
    }

    @Test
    fun savedThreadsStayWhereAMachineCouldNotNameItsGroups() {
        fun thread(id: String, machine: String, parent: String? = null) = si.goat.mobile.core.models.ThreadSummary(
            id = "$machine::$id", title = id, projectName = "", environmentName = "", updatedRelativeLabel = "", environmentId = machine, parentThreadId = parent,
        )
        val saved = listOf(thread("a", "whole"), thread("b", "unknown"), thread("c", "top"), thread("d", "top", parent = "gone"))
        val live = si.goat.mobile.core.models.WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("whole", "whole", "Pen"), activeEnvironmentName = "whole", accountInitial = "J", needsYouCount = 0,
            bots = emptyList(), threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(),
        )
        val fill = si.goat.mobile.features.threads.list.MainListFill(
            isActive = true, completeMachineIds = setOf("whole"), topLevelMachineIds = setOf("whole", "top"), unknownMachineIds = setOf("unknown", "top"),
        )
        val handover = si.goat.mobile.core.persistence.SavedThreadsHandover()
        assertEquals(4, handover.merge(live, live.copy(threads = saved), fill).threads.size)
        assertEquals(setOf("whole::a", "top::c"), handover.finished(live, fill))
        handover.finish(handover.finished(live, fill))
        assertEquals(setOf("b", "d"), handover.merge(live, live.copy(threads = saved), fill).threads.map { it.title }.toSet())
    }

    @Test
    fun aThreadDeletedWhileItsPageWasOnTheWayDoesNotComeBack() = runTest(UnconfinedTestDispatcher()) {
        val host = host { repeat(3) { thread("t$it", minute = it) } }
        host.beforePage = { host.computer.emit(JSONObject().put("type", "card_removed").put("subId", host.subId()).put("threadId", "t1").put("cardSeq", 99)) }
        host.answer()
        assertEquals(setOf("t0", "t2"), host.titles)
        host.beforePage = {}
        host.change("t1") { put("title", "t1") }
        assertEquals("one that is sent again is there", all(3), host.titles)
        assertEquals("and a saved copy of it may stay", emptySet<String>(), host.fill.goneThreadIds)
    }

    @Test
    fun aComputerThatStartsOverKeepsItsRowsUntilTheyWereReadAgain() = runTest(UnconfinedTestDispatcher()) {
        for (node in listOf(MACMINI, null)) {
            val host = host { repeat(5) { thread("t$it", node = node) }; if (node != null) thread("here") }
            host.answer()
            val states = watch(host)
            host.cards.getValue(node).remove("t4")
            host.startOver(node)
            assertTrue("node=$node", states.all { it.containsAll(all(4)) })
            assertFalse("t4" in host.titles)
            assertTrue(host.fill.status.isComplete)
            host.disconnect()
        }
    }

    @Test
    fun aMachineThatLeftTakesItsRowsWithIt() = runTest(UnconfinedTestDispatcher()) {
        val host = host { thread("here"); thread("there", node = MACMINI) }
        host.answer()
        host.cards.remove(MACMINI)
        host.computer.emit(
            JSONObject().put("type", "cards_reset").put("subId", host.subId()).put("reason", "thread_missing")
                .put("machine", JSONObject().put("nodeId", MACMINI).put("name", "macmini")),
        )
        advanceTimeBy(2_000)
        assertEquals(setOf("here"), host.titles)
    }

    @Test
    fun aThreadWhoseGroupTheComputerCouldNotNameIsNotTakenAsDeleted() = runTest(UnconfinedTestDispatcher()) {
        fun JSONObject.under(owner: String) = put("launchedBy", JSONObject().put("threadId", owner).put("kind", "launch").put("via", "launch"))
        val host = host {
            thread("lead")
            thread("orphan") { under("gone") }
            thread("child") { under("lead") }
        }
        host.answer()
        host.send(listOf(host.cards.getValue(null).getValue("child")))
        assertEquals(setOf("lead", "orphan", "child"), host.titles)
        host.disconnect()
        host.unnamed[null] = 100
        host.cutOff += "thread:gone"
        host.reconnect()
        host.answer()
        assertEquals("the group of a coordinator that is there is only counted", setOf("lead", "orphan"), host.titles)
        assertFalse(host.fill.status.isComplete)
    }

    @Test
    fun anAnswerFromBeforeAResetChangesNothing() = runTest(UnconfinedTestDispatcher()) {
        val host = host { thread("t0") }
        host.isSilent = true
        host.answer()
        val old = host.pageFrames().last().getString("subId")
        host.startOver(null)
        val ghost = JSONObject(host.cards.getValue(null).getValue("t0").toString()).put("id", "ghost").put("title", "ghost")
        host.computer.emit(JSONObject().put("type", "cards_changed").put("subId", old).put("cards", JSONArray().put(ghost)))
        host.computer.emit(JSONObject().put("type", "card_page").put("subId", old).put("pages", JSONArray().put(JSONObject().put("before", JSONObject.NULL))))
        advanceTimeBy(500)
        assertFalse("ghost" in host.titles)
        assertTrue("the new read still waits", host.fill.status.isLoading)
    }
}
