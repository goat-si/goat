package si.goat.mobile.features.threads.list

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.find.unavailableSearchHosts

/** The search field of the Threads tab: debounce, the message search on the hosts, and what it could not reach. */
internal class ThreadsSearchController(
    private val coreClient: GoatCoreClient,
    private val listClient: ThreadsListClient?,
    private val scope: CoroutineScope,
    private val debounceMs: Long,
    private val chrome: MutableStateFlow<ThreadsChromeState>,
    private val partitionLocal: MutableStateFlow<ThreadsPartitionLocalState>,
    /** The index page to ask for, in the machine and project the list shows. */
    private val pageRequest: (query: String) -> ThreadsIndexPageRequest,
) {
    private var job: Job? = null

    fun open() = chrome.update { it.copy(isSearchOpen = true) }

    /** RN features/workspace/ThreadsTabHeader.tsx:62-66. */
    fun cancel() {
        stop()
        chrome.update { it.copy(isSearchOpen = false, searchQuery = "", isSearchPending = false) }
        partitionLocal.update { it.searching("") }
    }

    /** RN features/workspace/ThreadsTabHeader.tsx:110-113 — clears query while search stays open. */
    fun clearQuery() {
        stop()
        chrome.update { it.copy(searchQuery = "", isSearchPending = false) }
        partitionLocal.update { it.searching("") }
    }

    fun updateQuery(query: String) {
        stop()
        if (query.isBlank()) {
            chrome.update { it.copy(searchQuery = query, isSearchPending = false) }
            partitionLocal.update { it.searching("") }
            return
        }
        chrome.update { it.copy(searchQuery = query, isSearchPending = onlineEnvironmentIds().isNotEmpty()) }
        if (debounceMs <= 0L) {
            search(query)
            return
        }
        job = scope.launch {
            delay(debounceMs)
            if (chrome.value.searchQuery == query) run(query)
        }
    }

    /** Runs the query again at once: Retry and Show more. */
    fun search(query: String) {
        stop()
        if (query.isBlank()) {
            chrome.update { it.copy(isSearchPending = false) }
            return
        }
        partitionLocal.update { it.searching(query) }
        val environmentIds = onlineEnvironmentIds()
        chrome.update { it.copy(isSearchPending = environmentIds.isNotEmpty()) }
        if (environmentIds.isNotEmpty()) job = scope.launch { ask(query, environmentIds) }
    }

    private suspend fun run(query: String) {
        partitionLocal.update { it.searching(query) }
        val environmentIds = onlineEnvironmentIds()
        if (environmentIds.isEmpty()) finish(query) { it } else ask(query, environmentIds)
    }

    private suspend fun ask(query: String, environmentIds: List<String>) {
        val text = query.trim()
        val answer: CoreValueResult<Page> = try {
            if (listClient != null) {
                when (val result = listClient.loadThreadsIndexPage(pageRequest(text))) {
                    is CoreValueResult.Success -> CoreValueResult.Success(
                        Page(result.value.messageMatches, result.value.hasMore, result.value.hiddenCount),
                    )
                    is CoreValueResult.Failure -> result
                }
            } else {
                when (val result = coreClient.searchThreadMessages(environmentIds, text)) {
                    is CoreValueResult.Success -> CoreValueResult.Success(Page(result.value))
                    is CoreValueResult.Failure -> result
                }
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            CoreValueResult.Failure(error.message.orEmpty())
        }
        finish(query) { current ->
            when (answer) {
                is CoreValueResult.Success -> current.searching(query).copy(
                    searchHasMore = answer.value.hasMore,
                    searchHiddenCount = answer.value.hiddenCount,
                    searchMatchesByThreadId = answer.value.matches.associateBy { it.threadId },
                    searchUnavailableHosts = answer.value.matches.unavailableSearchHosts,
                )
                // Machines that could not be reached did not say that nothing matches.
                is CoreValueResult.Failure -> current.searching(query).copy(searchFailed = true)
            }
        }
    }

    private fun finish(query: String, change: (ThreadsPartitionLocalState) -> ThreadsPartitionLocalState) {
        if (chrome.value.searchQuery != query) return
        partitionLocal.update { if (chrome.value.searchQuery == query) change(it) else it }
        chrome.update { if (it.searchQuery == query) it.copy(isSearchPending = false) else it }
    }

    private fun stop() {
        job?.cancel()
        job = null
    }

    private fun onlineEnvironmentIds(): List<String> = coreClient.workspace.value.hosts.filter { it.isOnline }.map { it.id }

    private fun ThreadsPartitionLocalState.searching(query: String) = copy(
        debouncedSearchQuery = query,
        searchFailed = false,
        searchHasMore = false,
        searchHiddenCount = 0,
        searchMatchesByThreadId = emptyMap(),
        searchUnavailableHosts = emptyList(),
    )

    private class Page(val matches: List<ThreadMessageSearchMatch>, val hasMore: Boolean = false, val hiddenCount: Int = 0)
}
