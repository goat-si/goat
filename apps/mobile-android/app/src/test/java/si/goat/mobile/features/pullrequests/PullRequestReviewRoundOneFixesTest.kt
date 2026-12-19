package si.goat.mobile.features.pullrequests

import org.junit.After
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.SupervisorJob
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestEditField
import si.goat.mobile.features.pullrequests.data.PullRequestRef
import si.goat.mobile.features.pullrequests.data.PullRequestRefreshSignals
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.data.PullRequestUpdateInput
import si.goat.mobile.features.pullrequests.detail.PullRequestAgentLogic
import si.goat.mobile.features.pullrequests.detail.PullRequestAgentTask
import si.goat.mobile.features.pullrequests.detail.PullRequestDetailViewModel
import si.goat.mobile.features.pullrequests.sheets.PullRequestEditStateHolder
import si.goat.mobile.features.pullrequests.ui.PullRequestRetainedHolders
import si.goat.mobile.ui.features.thread.ThreadDraftStore

/** Regressions for review round 1: stale reads, refresh after writes, new-thread gating and retained holders. */
@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestReviewRoundOneFixesTest {
    // The view model listens for refresh signals for as long as it lives, so tests give it a scope on the test
    // scheduler that is not a child of runTest (runTest would wait for that listener) and cancel it afterwards.
    private val vmScopes = mutableListOf<CoroutineScope>()

    private fun TestScope.vmScope(): CoroutineScope =
        CoroutineScope(SupervisorJob() + StandardTestDispatcher(testScheduler)).also { vmScopes += it }

    @After
    fun cancelViewModelScopes() {
        vmScopes.forEach { it.cancel() }
    }

    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val target6550 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6550)

    /** Holds the first detail read until [release] completes, returning what the host said when it was asked. */
    private class FirstReadHeld(private val inner: PreviewGoatCoreClient) : GoatCoreClient by inner {
        val release = CompletableDeferred<Unit>()
        private var reads = 0

        override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
            reads += 1
            val answer = inner.loadPullRequestDetail(ref)
            if (reads == 1) release.await()
            return answer
        }
    }

    @Test
    fun aSlowOlderDetailReadNeverReplacesANewerOne() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val inner = previewClientWithOfflineMachine()
        val client = FirstReadHeld(inner)
        val vm = PullRequestDetailViewModel(target6537, client, ThreadDraftStore(), vmScope(), dispatcher)
        runCurrent()

        inner.updatePullRequest(PullRequestUpdateInput(target6537.ref, title = "Renamed while loading"))
        vm.refresh()
        advanceUntilIdle()
        assertEquals("Renamed while loading", vm.state.value.detail?.title)

        client.release.complete(Unit)
        advanceUntilIdle()
        assertEquals("Renamed while loading", vm.state.value.detail?.title)
    }

    @Test
    fun aWriteElsewhereRereadsTheDetailAndItsActivityTab() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = previewClientWithOfflineMachine()
        val vm = PullRequestDetailViewModel(target6537, client, ThreadDraftStore(), vmScope(), dispatcher)
        advanceUntilIdle()
        val generation = vm.state.value.refreshGeneration

        client.updatePullRequest(PullRequestUpdateInput(target6537.ref, title = "Edited in the sheet"))
        PullRequestRefreshSignals.changed(target6537)
        advanceUntilIdle()

        assertEquals("Edited in the sheet", vm.state.value.detail?.title)
        assertEquals(generation + 1, vm.state.value.refreshGeneration)
    }

    @Test
    fun savingAnEditTellsTheScreensShowingThatPullRequest() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val signals = mutableListOf<Unit>()
        vmScope().launch { PullRequestRefreshSignals.changes(target6537).collect { signals += it } }
        runCurrent()
        var dismissed = false
        val holder = PullRequestEditStateHolder(
            coreClient = previewClientWithOfflineMachine(),
            target = target6537,
            field = PullRequestEditField.TITLE,
            comment = null,
            scope = vmScope(),
            dispatcher = dispatcher,
            onDismiss = { dismissed = true },
        )
        holder.load()
        advanceUntilIdle()
        holder.updateValue("A clearer title")
        holder.save()
        advanceUntilIdle()

        assertTrue(dismissed)
        assertEquals(1, signals.size)
    }

    @Test
    fun newThreadTasksStayClosedWhileTheDraftRouteCannotDraw() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val vm = PullRequestDetailViewModel(target6550, previewClientWithOfflineMachine(), ThreadDraftStore(), vmScope(), dispatcher)
        advanceUntilIdle()

        assertTrue(vm.state.value.linkedThreads.isEmpty())
        assertFalse(vm.state.value.agentReachable)
        assertNull(vm.runAgentTask(PullRequestAgentTask.EXPLAIN))
        val items = PullRequestAgentLogic.androidThreadMenuItems(
            vm.state.value.linkedThreads,
            PullRequestAgentTask.ASK,
            vm.state.value.canAskInNewThread,
        )
        assertTrue(items.none { it.title == "Start a new thread" })

        vm.setCanStartNewThread(true)
        assertTrue(vm.state.value.agentReachable)
        assertTrue(vm.runAgentTask(PullRequestAgentTask.EXPLAIN) != null)
    }

    @Test
    fun retainedHoldersAreReusedAndStopWithTheirStackEntry() {
        Dispatchers.setMain(StandardTestDispatcher())
        try {
            val store = ViewModelStore()
            val owner = object : ViewModelStoreOwner {
                override val viewModelStore: ViewModelStore = store
            }
            val holders = ViewModelProvider(owner)[PullRequestRetainedHolders::class.java]
            val first = holders.getOrPut<CoroutineScope>("holder:6537") { scope -> scope }
            val again = ViewModelProvider(owner)[PullRequestRetainedHolders::class.java].getOrPut<CoroutineScope>("holder:6537") { scope ->
                error("a recreated screen must reuse the holder, got a new scope $scope")
            }
            assertSame(first, again)
            assertTrue(first.isActive)

            store.clear()
            assertFalse(first.isActive)
        } finally {
            Dispatchers.resetMain()
        }
    }
}
