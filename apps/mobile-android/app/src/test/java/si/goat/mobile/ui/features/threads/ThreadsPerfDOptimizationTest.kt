package si.goat.mobile.ui.features.threads

import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsIndexPageResult
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.list.ScrollDeferredListBuffer
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadListV2RowVariant
import si.goat.mobile.features.threads.list.ThreadListV2ShelfKind
import si.goat.mobile.features.threads.list.ThreadRowActionContext
import si.goat.mobile.features.threads.list.ThreadRowActionResolver
import si.goat.mobile.features.threads.list.ThreadsListItemContentType
import si.goat.mobile.features.threads.list.ThreadsProjectOptionsCache
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.canOpenThreadRowMenu
import si.goat.mobile.features.threads.list.threadListV2ContentType

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ThreadsPerfDOptimizationTest {

    @Test
    fun workspaceThreadUpdatesDoNotTriggerReloadClientSeamsStorm() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val workspaceFlow = MutableStateFlow(base.workspace.value)
        val projectsLoads = AtomicInteger(0)
        val terminalsLoads = AtomicInteger(0)
        val summaryLoads = AtomicInteger(0)

        val client = object :
            GoatCoreClient by base,
            ThreadsListClient by base,
            ThreadsTerminalClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = workspaceFlow

            override suspend fun loadPaletteProjects(): CoreValueResult<List<PaletteProject>> {
                projectsLoads.incrementAndGet()
                return base.loadPaletteProjects()
            }

            override suspend fun loadThreadsTerminals(): CoreValueResult<List<ThreadsTerminalSummary>> {
                terminalsLoads.incrementAndGet()
                return base.loadThreadsTerminals()
            }

            override suspend fun loadShellSummaryCounts(): CoreValueResult<Map<String, ThreadsShellMachineCounts>> {
                summaryLoads.incrementAndGet()
                return base.loadShellSummaryCounts()
            }
        }

        ThreadsViewModel(coreClient = client, scope = backgroundScope)
        assertEquals(1, projectsLoads.get())
        assertEquals(1, terminalsLoads.get())
        assertEquals(1, summaryLoads.get())

        // Simulate 20 live workspace thread updates while connectivity stays identical.
        repeat(20) { tick ->
            val current = workspaceFlow.value
            val updatedThreads = current.threads.mapIndexed { idx, thread ->
                if (idx == 0) thread.copy(updatedEpochMs = thread.updatedEpochMs + tick + 1L) else thread
            }
            workspaceFlow.value = current.copy(threads = updatedThreads)
        }

        assertEquals(
            "Thread updates with unchanged host connectivity must not re-fire loadPaletteProjects()",
            1,
            projectsLoads.get(),
        )
        assertEquals(
            "Thread updates with unchanged host connectivity must not re-fire loadThreadsTerminals()",
            1,
            terminalsLoads.get(),
        )
        assertEquals(
            "Thread updates with unchanged host connectivity must not re-fire loadShellSummaryCounts()",
            1,
            summaryLoads.get(),
        )

        // Connectivity transition (host goes offline) DOES legitimately reload seams once.
        workspaceFlow.value = workspaceFlow.value.copy(
            hosts = workspaceFlow.value.hosts.mapIndexed { idx, host ->
                if (idx == 0) host.copy(isOnline = false) else host
            },
        )
        assertEquals(2, projectsLoads.get())
    }

    @Test
    fun priorityChangeDoesNotSelfMutateLocalFlowForDuplicateProjection() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val workspaceFlow = MutableStateFlow(base.workspace.value)
        val projectionCount = AtomicInteger(0)
        val client = object : GoatCoreClient by base, ThreadsListClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = workspaceFlow
        }

        val vm = ThreadsViewModel(
            coreClient = client,
            scope = backgroundScope,
            clockEpochMs = {
                projectionCount.incrementAndGet()
                1_700_001_000_000L
            },
        )
        assertTrue(vm.uiState.value.listItems.isNotEmpty())
        projectionCount.set(0)

        // Add a brand-new unread priority thread -> priorityRootKeys changes!
        // Without local self-mutation inside combine, this must run EXACTLY 1 projection pass.
        val added = ThreadSummary(
            id = "thread-perf-d-priority",
            title = "New urgent priority thread",
            projectName = "goat",
            environmentName = "Mac Studio (Office)",
            updatedRelativeLabel = "now",
            unreadCount = 1,
            environmentId = "host-mac-lan",
            updatedEpochMs = 1_700_000_999_000L,
        )
        workspaceFlow.value = workspaceFlow.value.copy(threads = listOf(added) + workspaceFlow.value.threads)

        assertEquals(
            "Changing priorityRootKeys must not self-mutate local flow and trigger a duplicate projection",
            1,
            projectionCount.get(),
        )
        assertTrue(vm.uiState.value.flatThreads.any { it.id == "thread-perf-d-priority" })

        // Chrome/row-action state changes (swipe reveal, menu open, feedback) must run 0 projections.
        projectionCount.set(0)
        vm.setRevealedSwipeRow("v2-thread:host-mac-lan:thread-perf-d-priority")
        vm.setOpenMenuRow("v2-thread:host-mac-lan:thread-perf-d-priority")
        vm.setOpenMenuRow(null)
        vm.setRevealedSwipeRow(null)
        vm.dismissFeedback()
        assertEquals(
            "Swipe/menu/chrome updates must not re-run heavy thread partitioning",
            0,
            projectionCount.get(),
        )
    }

    @Test
    fun priorityHoldTrackerPreservesHoldReleaseReEntryAndRollback() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val workspaceFlow = MutableStateFlow(base.workspace.value)
        val metaFlow = MutableStateFlow(base.threadsListMetadata.value)
        var failMarkRead = false
        val client = object : GoatCoreClient by base, ThreadsListClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = workspaceFlow
            override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = metaFlow
            override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long): CoreActionResult {
                if (failMarkRead) return CoreActionResult.Rejected("offline")
                val updated = metaFlow.value.toMutableMap()
                for (id in threadIds) {
                    val cur = updated[id] ?: ThreadListItemMetadata(id, "host-mac-lan")
                    updated[id] = cur.copy(hasUnseenCompletion = false)
                }
                metaFlow.value = updated
                workspaceFlow.value = workspaceFlow.value.copy(
                    threads = workspaceFlow.value.threads.map {
                        if (it.id in threadIds) it.copy(unreadCount = 0) else it
                    },
                )
                return CoreActionResult.Accepted
            }
        }

        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope)
        // thread-fleet-sync starts unread in Priority.
        assertTrue(
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().single().rowThreadIds,
        )

        // Reading thread-fleet-sync on the server keeps it held in Priority until Clear Read.
        metaFlow.value = metaFlow.value + (
            "thread-fleet-sync" to (metaFlow.value["thread-fleet-sync"] ?: ThreadListItemMetadata("thread-fleet-sync", "host-cloud-pen"))
                .copy(hasUnseenCompletion = false)
        )
        workspaceFlow.value = workspaceFlow.value.copy(
            threads = workspaceFlow.value.threads.map {
                if (it.id == "thread-fleet-sync") it.copy(unreadCount = 0) else it
            },
        )
        assertTrue(
            "Read thread must remain held in Priority until explicitly cleared",
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().single().rowThreadIds,
        )

        // Clear read releases the held thread out of Priority.
        vm.clearReadPriority()
        assertFalse(
            "Clear read must release held thread out of Priority",
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().single().rowThreadIds,
        )

        // Re-entry: thread becomes unread again, then read -> must be held AGAIN (old release consumed).
        workspaceFlow.value = workspaceFlow.value.copy(
            threads = workspaceFlow.value.threads.map {
                if (it.id == "thread-fleet-sync") it.copy(unreadCount = 1) else it
            },
        )
        metaFlow.value = metaFlow.value + (
            "thread-fleet-sync" to metaFlow.value["thread-fleet-sync"]!!.copy(hasUnseenCompletion = true)
        )
        assertTrue(
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().single().rowThreadIds,
        )
        metaFlow.value = metaFlow.value + (
            "thread-fleet-sync" to metaFlow.value["thread-fleet-sync"]!!.copy(hasUnseenCompletion = false)
        )
        workspaceFlow.value = workspaceFlow.value.copy(
            threads = workspaceFlow.value.threads.map {
                if (it.id == "thread-fleet-sync") it.copy(unreadCount = 0) else it
            },
        )
        assertTrue(
            "Re-entered thread must be held again after earlier release was consumed",
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().single().rowThreadIds,
        )

        // Failed markAllPriorityRead rolls back release and surfaces feedback message.
        metaFlow.value = metaFlow.value + (
            "thread-fleet-sync" to metaFlow.value["thread-fleet-sync"]!!.copy(hasUnseenCompletion = true)
        )
        failMarkRead = true
        vm.markAllPriorityRead()
        assertEquals("offline", vm.uiState.value.feedbackMessage)
        assertTrue(
            "Failed markThreadsRead must keep thread in Priority",
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().single().rowThreadIds,
        )
    }

    @Test
    fun searchDebouncesRapidKeystrokesBy250MsBeforePartitionAndRpc() = runTest(StandardTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val searchQueries = CopyOnWriteArrayList<String>()
        val partitionRuns = AtomicInteger(0)
        val client = object : GoatCoreClient by base, ThreadsListClient by base {
            override suspend fun loadThreadsIndexPage(
                request: ThreadsIndexPageRequest,
            ): CoreValueResult<ThreadsIndexPageResult> {
                request.searchQuery?.let(searchQueries::add)
                return base.loadThreadsIndexPage(request)
            }

            override suspend fun searchThreadMessages(
                environmentIds: List<String>,
                query: String,
            ): CoreValueResult<List<ThreadMessageSearchMatch>> {
                searchQueries.add(query)
                return base.searchThreadMessages(environmentIds, query)
            }
        }

        val vm = ThreadsViewModel(
            coreClient = client,
            scope = backgroundScope,
            clockEpochMs = {
                partitionRuns.incrementAndGet()
                1_700_001_000_000L
            },
        )
        runCurrent()
        searchQueries.clear()
        partitionRuns.set(0)

        vm.openSearch()
        val keystrokes = listOf("b", "ba", "bac", "back", "backo", "backof", "backoff")
        for (partial in keystrokes) {
            vm.updateSearchQuery(partial)
            advanceTimeBy(30L)
            runCurrent()
        }

        // Input field reflects latest query immediately while debounced search & partition have NOT fired yet.
        assertEquals("backoff", vm.uiState.value.searchQuery)
        assertEquals("Rapid typing within 250ms must not fire search RPCs", emptyList<String>(), searchQueries.toList())
        assertEquals("Rapid typing within 250ms must not trigger heavy re-partition", 0, partitionRuns.get())

        // Advance past the 250ms debounce window (30ms already elapsed after final keystroke).
        advanceTimeBy(220L)
        runCurrent()

        assertEquals(listOf("backoff"), searchQueries.toList())
        assertEquals(1, vm.uiState.value.flatThreads.size)
        assertEquals("thread-pen-relay", vm.uiState.value.flatThreads.single().id)
        assertTrue("Expected at least one debounced search projection", partitionRuns.get() in 1..2)
    }

    @Test
    fun thousandThreadPartitionAndProjectOptionsExecuteOffCallerMainThread() = runBlocking {
        val fakeMainExecutor = Executors.newSingleThreadExecutor { runnable ->
            Thread(runnable, "fake-main-perf-d")
        }
        val fakeMainDispatcher = fakeMainExecutor.asCoroutineDispatcher()
        val vmScope = CoroutineScope(SupervisorJob() + fakeMainDispatcher)
        try {
            val base = PreviewGoatCoreClient()
            val thousandThreads = buildThousandThreadsFixture()
            val workspaceFlow = MutableStateFlow(base.workspace.value.copy(threads = thousandThreads))
            val client = object : GoatCoreClient by base {
                override val workspace: StateFlow<WorkspaceSnapshot> = workspaceFlow
            }
            val projectionThreadNames = CopyOnWriteArrayList<String>()

            val vm = ThreadsViewModel(
                coreClient = client,
                scope = vmScope,
                clockEpochMs = {
                    projectionThreadNames.add(Thread.currentThread().name)
                    1_700_001_000_000L
                },
            )

            withTimeout(5_000L) {
                vm.uiState.first { it.listItems.isNotEmpty() }
            }
            vm.selectMachine("host-mac-lan")
            withTimeout(5_000L) {
                vm.uiState.first { it.selectedMachineId == "host-mac-lan" && it.listItems.isNotEmpty() }
            }

            assertTrue("Expected at least one projection run", projectionThreadNames.isNotEmpty())
            assertTrue(
                "1,000-thread projection must not run on fake-main thread, saw: $projectionThreadNames",
                projectionThreadNames.none { it == "fake-main-perf-d" },
            )
            assertTrue(
                "1,000-thread projection must run on Dispatchers.Default, saw: $projectionThreadNames",
                projectionThreadNames.any { it.contains("DefaultDispatcher") },
            )
        } finally {
            vmScope.cancel()
            fakeMainDispatcher.close()
            fakeMainExecutor.shutdownNow()
        }
    }

    @Test
    fun thousandThreadPartitionPreservesLinearChildFoldAndCycleSafety() {
        val threads = buildThousandThreadsFixture()
        val meta = buildMap<String, ThreadListItemMetadata> {
            // Attach 100 parents x 4 children = 400 folded children, plus a 200-deep chain with back-edge cycle.
            for (p in 0 until 100) {
                val parentId = "t-parent-$p"
                put(parentId, ThreadListItemMetadata(parentId, "host-mac-lan"))
                for (c in 0 until 4) {
                    val childId = "t-child-$p-$c"
                    put(
                        childId,
                        ThreadListItemMetadata(
                            threadId = childId,
                            environmentId = "host-mac-lan",
                            launchedByThreadId = parentId,
                            status = if (p == 0 && c == 0) ThreadListStatus.APPROVAL else ThreadListStatus.READY,
                        ),
                    )
                }
            }
            // 200-deep chain with cycle back-edge chain-0 -> chain-199
            put(
                "t-chain-0",
                ThreadListItemMetadata("t-chain-0", "host-mac-lan", launchedByThreadId = "t-chain-199"),
            )
            for (k in 1 until 200) {
                put(
                    "t-chain-$k",
                    ThreadListItemMetadata("t-chain-$k", "host-mac-lan", launchedByThreadId = "t-chain-${k - 1}"),
                )
            }
        }

        val result = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = threads,
                metadataByThreadId = meta,
                nowEpochMs = 1_700_001_000_000L,
            ),
        )

        // Parent 0 must lift child 0's APPROVAL status into Priority!
        val priorityHeader = result.entries.filterIsInstance<ThreadListV2Entry.PriorityHeader>().single()
        assertTrue("t-parent-0" in priorityHeader.rowThreadIds)
        // Folded children are hidden until launch group expands; launch groups exist for all 100 parents.
        val launchGroups = result.entries.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>()
        assertTrue(launchGroups.size >= 100)
        assertFalse(result.visibleThreads.any { it.id.startsWith("t-child-") })
        // Cycle back-edge on chain must NOT hide the chain root!
        assertTrue(
            "Cyclic launch chain must keep a visible root",
            result.visibleThreads.any { it.id.startsWith("t-chain-") },
        )
    }

    @Test
    fun contentTypeEnumSplitsCardAndSlimAndCoversAllEntries() {
        val sampleThread = buildThousandThreadsFixture().first()
        val cardRow = ThreadListV2Entry.ThreadRow(
            thread = sampleThread,
            variant = ThreadListV2RowVariant.CARD,
            status = ThreadListStatus.READY,
            statusWord = null,
            workingDurationLabel = null,
            isUnread = false,
            isWoke = false,
            isPinned = false,
            isSnoozed = false,
            snoozeWakeLabel = null,
            timeLabel = "1m",
            depth = 0,
            providerId = "codex",
            providerHistory = emptyList(),
            folderAndOriginLabel = "goat",
            hasProject = true,
            lastError = null,
            searchExcerpt = null,
            showWorktreeGlyph = false,
            prControl = null,
            machineLabel = null,
            hasQueuedMessages = false,
            showTrailingDivider = true,
        )
        val slimRow = cardRow.copy(variant = ThreadListV2RowVariant.SLIM)

        assertEquals(ThreadsListItemContentType.THREAD_ROW_CARD, threadListV2ContentType(cardRow))
        assertEquals(ThreadsListItemContentType.THREAD_ROW_SLIM, threadListV2ContentType(slimRow))
        assertNotEquals(threadListV2ContentType(cardRow), threadListV2ContentType(slimRow))
        assertEquals(
            ThreadsListItemContentType.PRIORITY_HEADER,
            threadListV2ContentType(ThreadListV2Entry.PriorityHeader(1, listOf("t1"), false, false, true)),
        )
        assertEquals(
            ThreadsListItemContentType.THREADS_DIVIDER,
            threadListV2ContentType(ThreadListV2Entry.ThreadsDivider()),
        )
        assertEquals(
            ThreadsListItemContentType.PENDING_ROW,
            threadListV2ContentType(
                ThreadListV2Entry.PendingRow(
                    PendingThreadDraft("d1", "Draft", "host-1", "goat"),
                    showPendingDivider = true,
                    showTrailingDivider = false,
                ),
            ),
        )
        assertEquals(
            ThreadsListItemContentType.LAUNCH_GROUP_ROW,
            threadListV2ContentType(ThreadListV2Entry.LaunchGroupRow("k", 0, "2 launched", emptyList(), false, false)),
        )
        assertEquals(
            ThreadsListItemContentType.LAUNCH_MORE_ROW,
            threadListV2ContentType(ThreadListV2Entry.LaunchMoreRow("k", 0, 3)),
        )
        assertEquals(
            ThreadsListItemContentType.SHELF_HEADER,
            threadListV2ContentType(ThreadListV2Entry.ShelfHeader(ThreadListV2ShelfKind.SETTLED, 5, false, false)),
        )
    }

    @Test
    fun scrollDeferredListBufferDefersCoalescesAndFlushesOnScrollEnd() {
        val initial = listOf("a", "b")
        val midScroll1 = listOf("a", "b", "c")
        val midScroll2 = listOf("a", "b", "c", "d")
        val filterResult = listOf("only-filtered")

        val buffer = ScrollDeferredListBuffer(initial)

        // While scrolling, incoming background updates are deferred and coalesced to latest.
        assertSame(initial, buffer.resolve(midScroll1, isScrollInProgress = true))
        assertTrue(buffer.hasPendingUpdate)
        assertSame(initial, buffer.resolve(midScroll2, isScrollInProgress = true))
        assertTrue(buffer.hasPendingUpdate)

        // Once scroll settles, latest coalesced list flushes immediately.
        assertSame(midScroll2, buffer.resolve(midScroll2, isScrollInProgress = false))
        assertFalse(buffer.hasPendingUpdate)

        // Explicit filter/scope changes bypass scroll deferral immediately.
        assertSame(filterResult, buffer.resolve(filterResult, isScrollInProgress = true, forceImmediate = true))
        assertFalse(buffer.hasPendingUpdate)
    }

    @Test
    fun canOpenThreadRowMenuMatchesResolveMenuWithoutEagerAllocation() {
        val sampleThread = buildThousandThreadsFixture().first()
        val row = ThreadListV2Entry.ThreadRow(
            thread = sampleThread,
            variant = ThreadListV2RowVariant.CARD,
            status = ThreadListStatus.READY,
            statusWord = null,
            workingDurationLabel = null,
            isUnread = false,
            isWoke = false,
            isPinned = false,
            isSnoozed = false,
            snoozeWakeLabel = null,
            timeLabel = "1m",
            depth = 0,
            providerId = "codex",
            providerHistory = emptyList(),
            folderAndOriginLabel = "goat",
            hasProject = true,
            lastError = null,
            searchExcerpt = null,
            showWorktreeGlyph = false,
            prControl = null,
            machineLabel = null,
            hasQueuedMessages = false,
            showTrailingDivider = true,
        )
        val cases = listOf(
            ThreadRowActionContext(row, null, setOf(ThreadListActionCall.SETTLE)),
            ThreadRowActionContext(
                row,
                ThreadListItemMetadata(sampleThread.id, sampleThread.environmentId, canOperate = false, operateScopePending = false),
                setOf(ThreadListActionCall.SETTLE),
            ),
            ThreadRowActionContext(
                row,
                ThreadListItemMetadata(sampleThread.id, sampleThread.environmentId, canOperate = false, operateScopePending = true),
                setOf(ThreadListActionCall.SETTLE),
            ),
            ThreadRowActionContext(
                row,
                ThreadListItemMetadata(sampleThread.id, sampleThread.environmentId, canOperate = false, operateScopePending = true),
                emptySet(),
            ),
            ThreadRowActionContext(
                row,
                ThreadListItemMetadata(sampleThread.id, sampleThread.environmentId, isRemoteMachine = true, canOperate = false),
                emptySet(),
            ),
        )
        for (ctx in cases) {
            val swipe = ThreadRowActionResolver.resolveSwipe(ctx)
            assertEquals(
                "canOpenThreadRowMenu must match resolveMenu().isNotEmpty() for $ctx",
                ThreadRowActionResolver.resolveMenu(ctx).isNotEmpty(),
                canOpenThreadRowMenu(ctx, swipe),
            )
        }
    }

    @Test
    fun projectOptionsCacheReusesResultAcrossUnchangedInputs() {
        val base = PreviewGoatCoreClient()
        val projects = listOf(PaletteProject("host-mac-lan", "p1", "goat", "~/Developer/goat"))
        val threads = base.workspace.value.threads
        val hosts = base.workspace.value.hosts
        val cache = ThreadsProjectOptionsCache()

        val first = cache.getOrCompute(projects, threads, hosts, null)
        val second = cache.getOrCompute(projects, threads, hosts, null)
        assertSame("Identical inputs must return cached projectOptions instance", first, second)

        val scoped = cache.getOrCompute(projects, threads, hosts, "host-cc03-ts")
        assertNotEquals(first, scoped)
    }

    @Test
    fun swipeRowAndThreadsScreenAvoidIntrinsicEffectsReflectionAndEagerMenu() {
        val swipeSrc = source("designsystem/components/GoatRowInteractionComponents.kt")
        val screenSrc = source("features/threads/list/ThreadsScreen.kt")
        val componentsSrc = source("features/threads/list/ThreadsComponents.kt")

        assertFalse("GoatSwipeActionRow must not use IntrinsicSize.Min", swipeSrc.contains("IntrinsicSize.Min"))
        assertFalse("GoatSwipeActionRow must not use per-row LaunchedEffect", swipeSrc.contains("LaunchedEffect"))
        assertFalse("GoatSwipeActionRow must not use onSizeChanged", swipeSrc.contains("onSizeChanged"))
        assertTrue("GoatSwipeActionRow must keep closed-tray composition guard", swipeSrc.contains("if (offsetPx < -1f || revealed)"))

        assertFalse(
            "ThreadsScreen must not use reflection for LazyColumn contentType",
            screenSrc.contains("entry::class.simpleName"),
        )
        assertTrue(
            "ThreadsScreen must split CARD and SLIM content types",
            screenSrc.contains("THREAD_ROW_CARD") && screenSrc.contains("THREAD_ROW_SLIM"),
        )
        assertTrue(
            "ThreadsScreen must defer list updates during isScrollInProgress",
            screenSrc.contains("isScrollInProgress"),
        )
        assertFalse(
            "ThreadListV2Row must not eagerly mount ThreadRowContextMenu when menuExpanded is false",
            componentsSrc.contains("if (menuEntries.isNotEmpty()) {\n                ThreadRowContextMenu("),
        )
    }

    private fun buildThousandThreadsFixture(): List<ThreadSummary> = buildList(1_000) {
        for (p in 0 until 100) {
            add(
                ThreadSummary(
                    id = "t-parent-$p",
                    title = "Parent thread $p",
                    projectName = "goat",
                    environmentName = "Mac Studio (Office)",
                    updatedRelativeLabel = "${p + 1}m",
                    environmentId = "host-mac-lan",
                    updatedEpochMs = 1_700_000_900_000L - p * 1_000L,
                ),
            )
            for (c in 0 until 4) {
                add(
                    ThreadSummary(
                        id = "t-child-$p-$c",
                        title = "Child thread $p-$c",
                        projectName = "goat",
                        environmentName = "Mac Studio (Office)",
                        updatedRelativeLabel = "${p + 1}m",
                        environmentId = "host-mac-lan",
                        updatedEpochMs = 1_700_000_800_000L - (p * 4 + c) * 1_000L,
                    ),
                )
            }
        }
        for (k in 0 until 200) {
            add(
                ThreadSummary(
                    id = "t-chain-$k",
                    title = "Chain thread $k",
                    projectName = "goat",
                    environmentName = "Mac Studio (Office)",
                    updatedRelativeLabel = "1h",
                    environmentId = "host-mac-lan",
                    updatedEpochMs = 1_700_000_500_000L - k * 1_000L,
                ),
            )
        }
        for (r in 0 until 300) {
            add(
                ThreadSummary(
                    id = "t-rest-$r",
                    title = "Active thread $r",
                    projectName = if (r % 2 == 0) "goat" else "goat-docs",
                    environmentName = if (r % 3 == 0) "cc-03 (Linux Builder)" else "Mac Studio (Office)",
                    updatedRelativeLabel = "${r + 1}m",
                    environmentId = if (r % 3 == 0) "host-cc03-ts" else "host-mac-lan",
                    updatedEpochMs = 1_700_000_200_000L - r * 1_000L,
                ),
            )
        }
    }

    private fun source(relativeUnderMobile: String): String {
        val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
        val file = listOf(File(relative), File("app/$relative"), File("apps/mobile-android/app/$relative"))
            .firstOrNull { it.isFile } ?: error("missing $relative")
        return file.readText()
    }
}
