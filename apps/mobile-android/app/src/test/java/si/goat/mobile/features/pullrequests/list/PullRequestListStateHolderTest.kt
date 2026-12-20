package si.goat.mobile.features.pullrequests.list

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestChecksFilter
import si.goat.mobile.features.prs.data.PullRequestDiffStat
import si.goat.mobile.features.prs.data.PullRequestDraftFilter
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestFilterOptionKind
import si.goat.mobile.features.prs.data.PullRequestInvolvement
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListProjectError
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.data.PullRequestProviderSummary
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewFilter
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.features.prs.list.DEFAULT_PR_LIST_CONTROLS
import si.goat.mobile.features.prs.list.InMemoryPullRequestListPreferencesStore
import si.goat.mobile.features.prs.list.PullRequestFilterSearchStateHolder
import si.goat.mobile.features.prs.list.PullRequestListPreferences
import si.goat.mobile.features.prs.list.PullRequestListSort
import si.goat.mobile.features.prs.list.PullRequestListStateHolder
import si.goat.mobile.features.prs.list.PullRequestProjectOption
import si.goat.mobile.features.prs.list.buildPullRequestHeaderFilterMenu
import si.goat.mobile.features.prs.list.registerPullRequestListDestinations

/**
 * Coroutine unit tests for [PullRequestListStateHolder], [PullRequestFilterSearchStateHolder],
 * filter menu wiring, and route registration covering U5-17, U5-18, and U5-21.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestListStateHolderTest {

    @Test
    fun loadsPreviewPullRequestsAppliesFiltersAndRestoresSavedViews() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = previewClientWithOfflineMachine()
        val store = InMemoryPullRequestListPreferencesStore()
        val holder = PullRequestListStateHolder(
            coreClient = client,
            preferencesStore = store,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        holder.start()
        runCurrent()

        val initial = holder.uiState.value
        assertFalse(initial.isPending)
        assertNull(initial.emptyState)
        assertEquals(listOf(6537, 6423, 6550, 6541, 812), initial.entries.map { it.entry.number })

        // U5-18: row quick actions never expose a watch toggle.
        val rowActions = holder.quickActionsFor(initial.entries.first(), canOpenDetail = true, canOpenReviewers = true)
        assertTrue(rowActions.none { it.id.contains("watch", ignoreCase = true) || it.title.contains("watch", ignoreCase = true) })

        // U5-17: filter by involvement = reviewing and save a view.
        holder.updateControls(initial.controls.copy(involvement = PullRequestInvolvement.REVIEWING))
        runCurrent()
        assertEquals(listOf(6537), holder.uiState.value.entries.map { it.entry.number })

        val saveError = holder.saveCurrentView("Needs my review")
        assertNull(saveError)
        runCurrent()
        val savedView = holder.uiState.value.savedViews.single()
        assertEquals("Needs my review", savedView.name)

        // Reset filters -> back to all 5 open PRs.
        holder.resetFilters(includeEnvironment = true)
        runCurrent()
        assertEquals(5, holder.uiState.value.entries.size)

        // Restore saved view -> back to involvement = reviewing (#6537).
        assertTrue(holder.applySavedView(savedView))
        runCurrent()
        assertEquals(PullRequestInvolvement.REVIEWING, holder.uiState.value.controls.involvement)
        assertEquals(listOf(6537), holder.uiState.value.entries.map { it.entry.number })
    }

    @Test
    fun distinguishesEveryRnEmptyOfflineAndErrorState() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val base = previewClientWithOfflineMachine()

        // 1. Offline selected environment -> "Environment offline" (U5-21)
        run {
            val store = InMemoryPullRequestListPreferencesStore(
                initialPreferences = PullRequestListPreferences(environmentId = "host-cc03-ts"),
            )
            val holder = PullRequestListStateHolder(base, store, backgroundScope, dispatcher)
            holder.start()
            runCurrent()
            assertEquals("Environment offline", holder.uiState.value.emptyState?.title)
            assertEquals(
                "Reconnect to load pull requests that aren't saved on this device.",
                holder.uiState.value.emptyState?.detail,
            )
        }

        // 2. No environments -> "Connect an environment"
        run {
            val noEnvClient = object : GoatCoreClient by base {
                override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
                    CoreValueResult.Success(emptyList())
            }
            val holder = PullRequestListStateHolder(noEnvClient, InMemoryPullRequestListPreferencesStore(), backgroundScope, dispatcher)
            holder.start()
            runCurrent()
            assertEquals("Connect an environment", holder.uiState.value.emptyState?.title)
        }

        // 3. No repositories found (connected, providers = empty)
        run {
            val noRepoClient = object : GoatCoreClient by base {
                override suspend fun listPullRequests(
                    environmentId: String,
                    input: PullRequestListInput,
                ): CoreValueResult<PullRequestListResult> = CoreValueResult.Success(
                    PullRequestListResult(emptyMap(), emptyList(), emptyList(), emptyList(), false, emptyMap()),
                )
            }
            val holder = PullRequestListStateHolder(noRepoClient, InMemoryPullRequestListPreferencesStore(), backgroundScope, dispatcher)
            holder.start()
            runCurrent()
            assertEquals("No repositories found", holder.uiState.value.emptyState?.title)

            // Scoped to a project with no repository -> "Pull requests are unavailable for this project."
            holder.updateControls(DEFAULT_PR_LIST_CONTROLS.copy(projectId = "proj-notes", projectEnvironmentId = "host-mac-lan"))
            runCurrent()
            assertEquals("Pull requests are unavailable for this project.", holder.uiState.value.emptyState?.title)
        }

        // 4. Error loading -> "Couldn't load pull requests"
        run {
            val errorClient = object : GoatCoreClient by base {
                override suspend fun listPullRequests(
                    environmentId: String,
                    input: PullRequestListInput,
                ): CoreValueResult<PullRequestListResult> = CoreValueResult.Success(
                    PullRequestListResult(
                        viewers = emptyMap(),
                        providers = emptyList(),
                        entries = emptyList(),
                        errors = listOf(PullRequestListProjectError("proj-goat", "goat", "Forge rate limit reached")),
                        truncated = false,
                        nextCursors = emptyMap(),
                    ),
                )
            }
            val holder = PullRequestListStateHolder(errorClient, InMemoryPullRequestListPreferencesStore(), backgroundScope, dispatcher)
            holder.start()
            runCurrent()
            assertEquals("Couldn't load pull requests", holder.uiState.value.emptyState?.title)
            assertTrue(holder.uiState.value.emptyState?.detail.orEmpty().contains("Forge rate limit reached"))
        }

        // 5. Valid repo with 0 matching PRs -> "No matching pull requests" or "No results" when searching
        run {
            val emptyRepoClient = object : GoatCoreClient by base {
                override suspend fun listPullRequests(
                    environmentId: String,
                    input: PullRequestListInput,
                ): CoreValueResult<PullRequestListResult> = CoreValueResult.Success(
                    PullRequestListResult(
                        viewers = mapOf("github.com" to "jun"),
                        providers = listOf(PullRequestProviderSummary("github.com", "github", true, 1, true, null)),
                        entries = emptyList(),
                        errors = emptyList(),
                        truncated = false,
                        nextCursors = emptyMap(),
                    ),
                )
            }
            val holder = PullRequestListStateHolder(emptyRepoClient, InMemoryPullRequestListPreferencesStore(), backgroundScope, dispatcher)
            holder.start()
            runCurrent()
            assertEquals("No matching pull requests", holder.uiState.value.emptyState?.title)

            holder.openSearch()
            holder.updateQuery("nonexistent")
            advanceTimeBy(200)
            runCurrent()
            assertEquals("No results", holder.uiState.value.emptyState?.title)
        }
    }

    @Test
    fun pullToRefreshCallsInvalidateThenReloadsAndQuickActionUpdatesEntry() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val base = previewClientWithOfflineMachine()
        val invalidatedEnvs = mutableListOf<String>()
        val spyClient = object : GoatCoreClient by base {
            override suspend fun invalidatePullRequests(
                environmentId: String,
                ref: PullRequestRef?,
            ): CoreValueResult<Unit> {
                invalidatedEnvs.add(environmentId)
                return base.invalidatePullRequests(environmentId, ref)
            }
        }
        val holder = PullRequestListStateHolder(spyClient, InMemoryPullRequestListPreferencesStore(), backgroundScope, dispatcher)
        holder.start()
        runCurrent()

        holder.refresh()
        runCurrent()
        assertEquals(listOf("host-mac-lan"), invalidatedEnvs)
        assertFalse(holder.uiState.value.refreshing)

        val target = holder.uiState.value.entries.first { it.entry.number == 6550 }
        holder.performStateAction(target, PullRequestAction.CLOSE)
        runCurrent()
        assertNull(holder.uiState.value.actionError)
        // Closed PR is filtered out of Open list immediately after patch + reload.
        assertTrue(holder.uiState.value.entries.none { it.entry.number == 6550 })
    }

    @Test
    fun paginatesWithCursorsDetectsStuckCursorAndHydratesZeroDiffStats() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val base = previewClientWithOfflineMachine()
        val page1 = (base.listPullRequests("host-mac-lan", PullRequestListInput(PullRequestListState.OPEN)) as CoreValueResult.Success).value
        val zeroStatEntry = page1.entries.first().copy(additions = 0, deletions = 0)
        var stuckCursor = true
        val pagedClient = object : GoatCoreClient by base {
            override suspend fun listPullRequests(
                environmentId: String,
                input: PullRequestListInput,
            ): CoreValueResult<PullRequestListResult> {
                return if (input.cursors.isNullOrEmpty()) {
                    CoreValueResult.Success(
                        page1.copy(
                            entries = listOf(zeroStatEntry),
                            truncated = true,
                            nextCursors = mapOf("proj-goat" to "cursor-1"),
                        ),
                    )
                } else {
                    CoreValueResult.Success(
                        page1.copy(
                            entries = page1.entries.drop(1),
                            truncated = stuckCursor,
                            nextCursors = if (stuckCursor) mapOf("proj-goat" to "cursor-1") else emptyMap(),
                        ),
                    )
                }
            }

            override suspend fun loadPullRequestListStats(
                environmentId: String,
                refs: List<PullRequestRef>,
            ): CoreValueResult<List<PullRequestDiffStat>> = CoreValueResult.Success(
                refs.map { PullRequestDiffStat(it.projectId, it.repository, it.number, 99, 12, it.host) },
            )
        }
        val holder = PullRequestListStateHolder(pagedClient, InMemoryPullRequestListPreferencesStore(), backgroundScope, dispatcher)
        holder.start()
        runCurrent()

        // Diff stats hydrated automatically for visible entry with 0 additions + 0 deletions.
        val hydrated = holder.uiState.value.entries.single().entry
        assertEquals(99, hydrated.additions)
        assertEquals(12, hydrated.deletions)
        assertTrue(holder.uiState.value.hasMore)

        // Stuck cursor surfaces retryable error.
        holder.loadMore()
        runCurrent()
        assertEquals("Couldn't advance the list. Try again.", holder.uiState.value.loadMoreError)

        // Retry with advancing cursor clears error and appends remaining entries.
        stuckCursor = false
        holder.loadMore(retry = true)
        runCurrent()
        assertNull(holder.uiState.value.loadMoreError)
        assertFalse(holder.uiState.value.hasMore)
        assertEquals(5, holder.uiState.value.entries.size)
    }

    @Test
    fun filterSearchDebouncesHostQueriesAndUpdatesSharedPreferencesStore() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = previewClientWithOfflineMachine()
        val store = InMemoryPullRequestListPreferencesStore()
        val searchHolder = PullRequestFilterSearchStateHolder(
            kind = PullRequestFilterOptionKind.LABELS,
            environmentId = null,
            environmentIds = listOf("host-mac-lan"),
            suggestions = listOf("android"),
            initialLabelColors = mapOf("android" to "#3DDC84"),
            coreClient = client,
            preferencesStore = store,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        searchHolder.start()
        runCurrent()

        assertTrue(searchHolder.uiState.value.rows.contains("android"))
        assertTrue(searchHolder.uiState.value.rows.contains("needs review"))

        searchHolder.toggleChoice("needs review")
        runCurrent()
        assertEquals(
            listOf(listOf("needs review")),
            store.state.value.preferences.controlsFor(null).filters.labels,
        )

        searchHolder.updateQuery("pen")
        advanceTimeBy(300)
        runCurrent()
        assertTrue(searchHolder.uiState.value.rows.contains("needs review")) // selected stays in view
        assertTrue(searchHolder.uiState.value.rows.contains("pen"))
        assertNotNull(searchHolder.uiState.value.labelColors["pen"])
    }

    @Test
    fun headerFilterMenuAppliesEveryFilterAndDestinationsRegisterRoutes() {
        var currentControls = DEFAULT_PR_LIST_CONTROLS
        var currentEnv: String? = null
        var searchedKind: PullRequestFilterOptionKind? = null
        var resetWithEnv: Boolean? = null

        val envs = listOf(
            PullRequestEnvironment("host-mac-lan", "Mac Studio (Office)", true, true, true, true, true, true),
        )
        val projects = listOf(PullRequestProjectOption("proj-goat", "goat", "host-mac-lan"))

        fun buildMenu() = buildPullRequestHeaderFilterMenu(
            environments = envs,
            environmentId = currentEnv,
            value = currentControls,
            authors = listOf("mina"),
            labels = listOf("android"),
            labelColors = mapOf("android" to "#3DDC84"),
            projects = projects,
            canOpenFilterSearch = true,
            onEnvironmentChange = { currentEnv = it },
            onChange = { currentControls = it },
            onReset = { resetWithEnv = it },
            onSearch = { searchedKind = it },
        )

        val menu = buildMenu()
        assertFalse(menu.customized)
        menu.onSelect("draft\u001Eonly")
        assertEquals(PullRequestDraftFilter.ONLY, currentControls.filters.draft)
        buildMenu().onSelect("review\u001Eapproved")
        assertEquals(PullRequestReviewFilter.APPROVED, currentControls.filters.review)
        buildMenu().onSelect("checks\u001Epassing")
        assertEquals(PullRequestChecksFilter.PASSING, currentControls.filters.checks)
        buildMenu().onSelect("upstream\u001Einclude")
        assertTrue(currentControls.includeUpstream)
        buildMenu().onSelect("sort\u001Eoldest")
        assertEquals(PullRequestListSort.OLDEST, currentControls.sort)
        buildMenu().onSelect("project\u001Ehost-mac-lan\u001Fproj-goat")
        assertEquals("proj-goat", currentControls.projectId)
        buildMenu().onSelect("search\u001Elabels")
        assertEquals(PullRequestFilterOptionKind.LABELS, searchedKind)

        val customizedMenu = buildMenu()
        assertTrue(customizedMenu.customized)
        customizedMenu.onSelect("reset\u001Eenvironment")
        assertEquals(true, resetWithEnv)

        val registry = GoatDestinationRegistry()
        registry.registerPullRequestListDestinations(previewClientWithOfflineMachine())
        assertTrue(registry.isRegistered(GoatRouteName.PullRequests))
        assertTrue(registry.isRegistered(GoatRouteName.PullRequestFilterSearch))
    }
}
