package si.goat.mobile.ui.features.threads

import si.goat.mobile.core.ffi.RustGroupSummaryPart
import si.goat.mobile.R
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.core.models.PullRequestBadgeState
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.features.threads.ThreadPrLinkKind
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.features.threads.list.PROJECT_THREAD_PAGE_COUNT
import si.goat.mobile.features.threads.list.THREAD_LIST_V2_SETTLED_INITIAL_COUNT
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadListV2RowVariant
import si.goat.mobile.features.threads.list.ThreadStatusTone
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.resolveThreadPrControl
import si.goat.mobile.features.threads.list.resolveThreadStatusWord

class ThreadsListV2PartitionTest {

    private fun thread(
        id: String,
        title: String = "Thread $id",
        project: String = "goat",
        envId: String = "host-1",
        envName: String = "Mac Studio",
        updated: Long = 1_000L,
        unread: Int = 0,
        pinned: Boolean = false,
        archived: Boolean = false,
        needsAttention: Boolean = false,
        running: Boolean = false,
        prState: PullRequestBadgeState? = null,
        prNumber: Int? = null,
    ) = ThreadSummary(
        id = id,
        title = title,
        projectName = project,
        environmentName = envName,
        updatedRelativeLabel = "5m",
        unreadCount = unread,
        needsAttention = needsAttention,
        isRunning = running,
        pullRequestState = prState,
        pullRequestNumber = prNumber,
        environmentId = envId,
        isPinned = pinned,
        isArchived = archived,
        updatedEpochMs = updated,
    )

    @Test
    fun aProjectNamedAsItsFolderIsNamedOnce() {
        fun label(origin: String) = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(thread("t")),
                metadataByThreadId = mapOf("t" to ThreadListItemMetadata("t", "host-1", projectWorkspaceRoot = "/work/goat", originLabel = origin)),
                nowEpochMs = 10_000L,
            ),
        ).entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().single().folderAndOriginLabel
        assertEquals("goat", label("goat"))
        assertEquals("goat · Website", label("Website"))
    }

    @Test
    fun shelfAssignmentAndOrderFollowRnSpecAndDisableWhilePreferencesLoad() {
        val threads = listOf(
            thread("p-approval", updated = 100),
            thread("p-working", updated = 200),
            thread("p-unread", updated = 300),
            thread("pin-1", pinned = true, updated = 400),
            thread("act-1", updated = 500),
            thread("work-shelf-1", updated = 600),
            thread("snooze-1", updated = 700),
            thread("settled-1", updated = 800),
            thread("archived-1", archived = true, updated = 900),
        )
        val meta = mapOf(
            "p-approval" to ThreadListItemMetadata("p-approval", "host-1", status = ThreadListStatus.APPROVAL),
            "p-working" to ThreadListItemMetadata("p-working", "host-1", status = ThreadListStatus.WORKING),
            "p-unread" to ThreadListItemMetadata("p-unread", "host-1", hasUnseenCompletion = true),
            "work-shelf-1" to ThreadListItemMetadata("work-shelf-1", "host-1", isWorkingShelfCandidate = true),
            "snooze-1" to ThreadListItemMetadata(
                "snooze-1",
                "host-1",
                snoozedUntilEpochMs = 20_000L,
                snoozedUntilLabel = "Today 18:00",
            ),
            "settled-1" to ThreadListItemMetadata("settled-1", "host-1", isSettled = true, settledEpochMs = 800L),
        )
        val draft = PendingThreadDraft(key = "draft-1", title = "Draft fix", environmentId = "host-1", projectName = "goat")

        // Preferences loading: all three shelves collapsed (RN default) and disabled.
        val loadingResult = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = threads,
                metadataByThreadId = meta,
                pendingDrafts = listOf(draft),
                nowEpochMs = 10_000L,
                shelfPreferencesLoaded = false,
                workingShelfEnabled = true,
                workingShelfExpanded = false,
                snoozedShelfExpanded = false,
                settledShelfExpanded = false,
                hasPrioritySeam = true,
            ),
        )

        val keys = loadingResult.entries.map { it.key }
        assertEquals(
            listOf(
                "v2-pinned-header",
                "v2-thread:host-1:pin-1",
                "v2-priority-header",
                "v2-thread:host-1:p-approval",
                "v2-thread:host-1:p-working",
                "v2-thread:host-1:p-unread",
                "v2-threads-header",
                "v2-pending:draft-1",
                "v2-thread:host-1:act-1",
                "v2-working-shelf",
                "v2-snoozed-shelf",
                "v2-settled-shelf",
            ),
            keys,
        )
        val shelves = loadingResult.entries.filterIsInstance<ThreadListV2Entry.ShelfHeader>()
        assertEquals(3, shelves.size)
        assertTrue("Shelves must be disabled while preferences load", shelves.all { it.disabled && !it.expanded })

        // Expanded shelves emit Working (card), Snoozed (slim + wake label), Settled (slim).
        val expanded = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = threads,
                metadataByThreadId = meta,
                pendingDrafts = listOf(draft),
                nowEpochMs = 10_000L,
                shelfPreferencesLoaded = true,
                workingShelfEnabled = true,
                workingShelfExpanded = true,
                snoozedShelfExpanded = true,
                settledShelfExpanded = true,
            ),
        )
        val workRow = expanded.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "work-shelf-1" }
        val snoozedRow = expanded.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "snooze-1" }
        val settledRow = expanded.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "settled-1" }
        assertEquals(ThreadListV2RowVariant.CARD, workRow.variant)
        assertEquals(ThreadListV2RowVariant.SLIM, snoozedRow.variant)
        assertEquals("Today 18:00", snoozedRow.snoozeWakeLabel)
        assertEquals(ThreadListV2RowVariant.SLIM, settledRow.variant)
        assertFalse(expanded.visibleThreads.any { it.id == "archived-1" })
    }

    @Test
    fun pageOneAlwaysRetainsNeedsYouAndRunningThreadsWithZeroDisjointLeakage() {
        val threads = listOf(
            thread("idle-newest", updated = 5_000),
            thread("idle-2", updated = 4_000),
            thread("idle-3", updated = 3_000),
            thread("old-needs-you", updated = 100),
            thread("old-running", updated = 50),
        )
        val meta = mapOf(
            "old-needs-you" to ThreadListItemMetadata("old-needs-you", "host-1", status = ThreadListStatus.INPUT),
            "old-running" to ThreadListItemMetadata("old-running", "host-1", status = ThreadListStatus.WORKING),
        )

        // R5-07: Page-1 limit of 2 chronological rows MUST still keep older needs-you and running threads.
        val pageOne = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = threads,
                metadataByThreadId = meta,
                pageOneLimit = 2,
            ),
        )
        val ids = pageOne.visibleThreads.map { it.id }
        assertTrue("Page 1 must retain needs-you thread", "old-needs-you" in ids)
        assertTrue("Page 1 must retain running thread", "old-running" in ids)
        assertTrue("Page 1 keeps newest idle rows", "idle-newest" in ids && "idle-2" in ids)
        assertFalse("Older idle row beyond page-1 cutoff is excluded", "idle-3" in ids)

        // Disjoint machine+project scope MUST return strictly empty (zero leakage).
        val disjoint = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = threads,
                metadataByThreadId = meta,
                pageOneLimit = 2,
                isDisjointScope = true,
            ),
        )
        assertTrue("Disjoint scope must never leak active rows", disjoint.entries.isEmpty())
    }

    @Test
    fun searchPromotesExactTitleMatchAheadOfNewerSubstringAndContentMatches() {
        val threads = listOf(
            thread("sub-newer", title = "Relay reconnect tuning", updated = 9_000),
            thread("exact-older", title = "Relay", updated = 1_000),
            thread("content-only", title = "Unrelated task", updated = 10_000),
        )
        val matches = mapOf(
            "content-only" to ThreadMessageSearchMatch(
                environmentId = "host-1",
                threadId = "content-only",
                messageId = "m-1",
                source = "assistant",
                snippet = "Verified relay handshake backoff.",
            ),
        )

        // R5-06: Exact title match ("Relay") promotes ahead of newer substring ("Relay reconnect tuning").
        val result = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = threads,
                searchQuery = "  relay  ",
                messageMatchesByThreadId = matches,
            ),
        )
        assertEquals(
            listOf("exact-older", "sub-newer", "content-only"),
            result.visibleThreads.map { it.id },
        )
        // Search lists flat without Priority or shelf headers.
        assertTrue(result.entries.all { it is ThreadListV2Entry.ThreadRow })
        val contentRow = result.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().last()
        assertEquals("Verified relay handshake backoff.", contentRow.searchExcerpt)
        val exactRow = result.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().first()
        assertNull("Title-matched rows do not show message excerpt", exactRow.searchExcerpt)
    }

    @Test
    fun pagingStatesProduceExactRnLabelsInBrowseAndSearchScopes() {
        val settledThreads = (1..15).map { idx -> thread("s-$idx", updated = idx.toLong()) }
        val meta = settledThreads.associate {
            it.id to ThreadListItemMetadata(it.id, "host-1", isSettled = true, settledEpochMs = it.updatedEpochMs)
        }

        // Browse scope with expanded Settled shelf: 15 settled, limit 10 -> Show more (5).
        val showMore = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = settledThreads,
                metadataByThreadId = meta,
                settledShelfExpanded = true,
                settledLimit = THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
            ),
        )
        assertEquals("Show more (5)", showMore.paging.primaryLabel)
        assertFalse(showMore.paging.canShowLess)

        // Loading state -> "Loading".
        val loading = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = settledThreads,
                metadataByThreadId = meta,
                settledShelfExpanded = true,
                isLoadingMore = true,
            ),
        )
        assertEquals("Loading", loading.paging.primaryLabel)

        // Failed state -> "Load failed · Retry".
        val failed = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = settledThreads,
                metadataByThreadId = meta,
                settledShelfExpanded = true,
                isLoadMoreFailed = true,
            ),
        )
        assertEquals("Load failed · Retry", failed.paging.primaryLabel)

        // After expanding limit beyond initial count -> Show less becomes available.
        val expandedLimit = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = settledThreads,
                metadataByThreadId = meta,
                settledShelfExpanded = true,
                settledLimit = THREAD_LIST_V2_SETTLED_INITIAL_COUNT + PROJECT_THREAD_PAGE_COUNT,
            ),
        )
        assertTrue(expandedLimit.paging.canShowLess)
        assertNull(expandedLimit.paging.primaryLabel)

        // Search scope failure -> "Load failed · Retry".
        val searchFailed = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = settledThreads,
                searchQuery = "s-",
                isSearchFailed = true,
            ),
        )
        assertEquals("Load failed · Retry", searchFailed.paging.primaryLabel)
        assertTrue(searchFailed.paging.isSearchScope)
    }

    @Test
    fun statusWordMappingMatchesRnExactly() {
        assertEquals(R.string.thread_row_approval, resolveThreadStatusWord(ThreadListStatus.APPROVAL)?.labelRes)
        assertEquals(ThreadStatusTone.WARNING, resolveThreadStatusWord(ThreadListStatus.APPROVAL)?.tone)

        assertEquals(R.string.thread_row_input, resolveThreadStatusWord(ThreadListStatus.INPUT)?.labelRes)
        assertEquals(ThreadStatusTone.FOCUS, resolveThreadStatusWord(ThreadListStatus.INPUT)?.tone)

        assertEquals(R.string.thread_row_request, resolveThreadStatusWord(ThreadListStatus.REQUEST)?.labelRes)
        assertEquals(ThreadStatusTone.FOCUS, resolveThreadStatusWord(ThreadListStatus.REQUEST)?.tone)

        val working = resolveThreadStatusWord(ThreadListStatus.WORKING)!!
        assertEquals(R.string.thread_row_working, working.labelRes)
        assertEquals(ThreadStatusTone.MUTED, working.tone)
        assertTrue(working.showsSpinner)

        assertEquals(R.string.thread_row_waiting, resolveThreadStatusWord(ThreadListStatus.WAITING)?.labelRes)
        assertEquals(ThreadStatusTone.MUTED, resolveThreadStatusWord(ThreadListStatus.WAITING)?.tone)

        assertEquals(R.string.thread_row_failed, resolveThreadStatusWord(ThreadListStatus.FAILED)?.labelRes)
        assertEquals(ThreadStatusTone.DANGER, resolveThreadStatusWord(ThreadListStatus.FAILED)?.tone)

        assertEquals(R.string.thread_row_limited, resolveThreadStatusWord(ThreadListStatus.LIMITED)?.labelRes)
        assertEquals(ThreadStatusTone.WARNING, resolveThreadStatusWord(ThreadListStatus.LIMITED)?.tone)

        assertNull("Ready shows no status word (INV-08)", resolveThreadStatusWord(ThreadListStatus.READY))
    }

    @Test
    fun launchGroupsNestUnderParentLiftUrgencyAndPageChildren() {
        val parent = thread("parent-1", updated = 500)
        val children = (1..27).map { idx -> thread("child-$idx", updated = 400L + idx) }
        val meta = buildMap {
            put("parent-1", ThreadListItemMetadata("parent-1", "host-1"))
            children.forEachIndexed { idx, child ->
                put(
                    child.id,
                    ThreadListItemMetadata(
                        threadId = child.id,
                        environmentId = "host-1",
                        launchedByThreadId = "parent-1",
                        status = if (idx == 0) ThreadListStatus.APPROVAL else ThreadListStatus.READY,
                    ),
                )
            }
        }

        // Collapsed launch group: parent lifts child APPROVAL into Priority; group row shows summary.
        val collapsed = buildThreadListV2Partition(
            ThreadListV2Input(threads = listOf(parent) + children, metadataByThreadId = meta),
        )
        assertEquals(
            listOf("v2-priority-header", "v2-thread:host-1:parent-1", "v2-launch-group:host-1:parent-1"),
            collapsed.entries.map { it.key },
        )
        val group = collapsed.entries.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().single()
        assertEquals(listOf(RustGroupSummaryPart.Threads(27), RustGroupSummaryPart.NeedsYou(1)), group.parts)
        assertEquals(27, collapsed.groups.getValue("parent-1").childIds.size)
    }

    @Test
    fun prControlRoutesAndNavigatorCanOpenGateHideWhenUnregistered() {
        val singleThread = thread("t1", prState = PullRequestBadgeState.OPEN, prNumber = 6423)
        val singleControl = resolveThreadPrControl(
            singleThread,
            ThreadListItemMetadata("t1", "host-1", projectId = "proj-1", prRepository = "goat-si/goat"),
        )!!
        assertEquals("6423", singleControl.label)
        assertTrue(singleControl.route is GoatRoute.PullRequest)
        assertEquals(GoatRouteName.PullRequest, singleControl.route.name)

        val stackThread = thread("t2", prState = PullRequestBadgeState.OPEN, prNumber = 6423)
        val stackControl = resolveThreadPrControl(
            stackThread,
            ThreadListItemMetadata("t2", "host-1", prKind = ThreadPrLinkKind.STACK, prStackLayers = 3),
        )!!
        assertEquals("3", stackControl.label)
        assertTrue(stackControl.route is GoatRoute.ThreadPullRequests)
        assertEquals(GoatRouteName.ThreadPullRequests, stackControl.route.name)

        // Unregistered navigator refuses both routes -> PR button stays hidden (pass-3 N2-08).
        val closedNav = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        assertFalse(closedNav.canOpen(singleControl.route.name))
        assertFalse(closedNav.canOpen(stackControl.route.name))

        // Registered navigator opens them.
        val openRegistry = GoatDestinationRegistry().apply {
            register(GoatRouteName.PullRequest) {}
            register(GoatRouteName.ThreadPullRequests) {}
        }
        val openNav = GoatNavigator(GoatNavigationState(), openRegistry)
        assertTrue(openNav.canOpen(singleControl.route.name))
        assertTrue(openNav.canOpen(stackControl.route.name))

        // A route name can be registered while its particular parameters are still unsupported.
        val partialRegistry = GoatDestinationRegistry().apply {
            registerPartial(GoatRouteName.PullRequest, canDraw = { false }) {}
        }
        val partialNav = GoatNavigator(GoatNavigationState(), partialRegistry)
        assertTrue(partialNav.canOpen(singleControl.route.name))
        assertFalse(partialNav.canDraw(singleControl.route))
    }

    @Test
    fun singlePullRequestRequiresRealProjectAndRepositoryIdentifiers() {
        val item = thread("t1", project = "Display name", prNumber = 42)
        assertNull(resolveThreadPrControl(item, null))
        assertNull(resolveThreadPrControl(item, ThreadListItemMetadata("t1", "host-1", projectId = "project")))
        assertNull(resolveThreadPrControl(item, ThreadListItemMetadata("t1", "host-1", prRepository = "owner/repo")))
    }
}
