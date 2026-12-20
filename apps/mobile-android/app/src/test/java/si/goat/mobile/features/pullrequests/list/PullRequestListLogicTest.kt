package si.goat.mobile.features.pullrequests.list

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestChecksState
import si.goat.mobile.features.prs.data.PullRequestDraftFilter
import si.goat.mobile.features.prs.data.PullRequestInvolvement
import si.goat.mobile.features.prs.data.PullRequestLabel
import si.goat.mobile.features.prs.data.PullRequestListEntry
import si.goat.mobile.features.prs.data.PullRequestListFilters
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.data.PullRequestMergeability
import si.goat.mobile.features.prs.data.PullRequestReviewDecision
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.list.DEFAULT_PR_LIST_CONTROLS
import si.goat.mobile.features.prs.list.EnvironmentPullRequestListEntry
import si.goat.mobile.features.prs.list.EnvironmentPullRequestListError
import si.goat.mobile.features.prs.list.PullRequestEnvironmentTarget
import si.goat.mobile.features.prs.list.PullRequestFallbackEnvironmentInfo
import si.goat.mobile.features.prs.list.PullRequestFallbackMatch
import si.goat.mobile.features.prs.list.PullRequestListLogic
import si.goat.mobile.features.prs.list.PullRequestListSort
import si.goat.mobile.features.prs.list.PullRequestProjectOption
import si.goat.mobile.features.prs.list.pullRequestFallbackEnvironment

/**
 * Red-first unit tests for list filtering, sorting, deduplication, pagination, stats cache,
 * error grouping, and environment fallback.
 */
class PullRequestListLogicTest {

    private fun sampleEntry(
        envId: String = "host-mac-lan",
        projectId: String = "proj-goat",
        number: Int = 6537,
        title: String = "Android inline review",
        state: PullRequestState = PullRequestState.OPEN,
        isDraft: Boolean = false,
        author: String = "mina",
        updatedAt: String = "2026-12-19T00:40:00Z",
        createdAt: String = "2026-12-18T00:00:00Z",
        reviewRequested: Boolean = false,
        labels: List<PullRequestLabel> = emptyList(),
        reviewDecision: PullRequestReviewDecision? = null,
        checksState: PullRequestChecksState? = null,
    ) = EnvironmentPullRequestListEntry(
        environmentId = envId,
        entry = PullRequestListEntry(
            provider = "github",
            host = "github.com",
            projectId = projectId,
            projectTitle = if (projectId == "proj-goat") "goat" else "pen",
            repository = if (projectId == "proj-goat") "goat-si/goat" else "goat-si/pen",
            number = number,
            title = title,
            url = "https://github.com/goat-si/goat/pull/$number",
            author = PullRequestActor(author),
            headBranch = "feat/$number",
            baseBranch = "main",
            state = state,
            isDraft = isDraft,
            mergeability = PullRequestMergeability.MERGEABLE,
            additions = 10,
            deletions = 2,
            createdAt = createdAt,
            updatedAt = updatedAt,
            viewerReviewRequested = reviewRequested,
            labels = labels,
            reviewDecision = reviewDecision,
            checksState = checksState,
        ),
    )

    @Test
    fun filtersDeduplicatesPreferringReachableEnvironmentAndSorts() {
        val offlineDup = sampleEntry(envId = "env-offline", number = 1, updatedAt = "2026-12-19T01:00:00Z")
        val onlineDup = sampleEntry(envId = "env-online", number = 1, updatedAt = "2026-12-19T01:00:00Z")
        val older = sampleEntry(envId = "env-online", number = 2, updatedAt = "2026-12-18T01:00:00Z", createdAt = "2026-12-19T02:00:00Z")
        val draft = sampleEntry(envId = "env-online", number = 3, isDraft = true, updatedAt = "2026-12-19T02:00:00Z")

        val updatedOrder = PullRequestListLogic.filterPullRequestList(
            entries = listOf(offlineDup, onlineDup, older, draft),
            controls = DEFAULT_PR_LIST_CONTROLS.copy(
                filters = PullRequestListFilters(draft = PullRequestDraftFilter.HIDE),
                sort = PullRequestListSort.UPDATED,
            ),
            viewers = mapOf("env-online github.com" to "jun"),
            query = "",
            localSearchHosts = emptySet(),
            connectedEnvironmentIds = setOf("env-online"),
        )
        assertEquals(listOf(1, 2), updatedOrder.map { it.entry.number })
        assertEquals("env-online", updatedOrder.first().environmentId)

        val createdOrder = PullRequestListLogic.filterPullRequestList(
            entries = listOf(onlineDup, older),
            controls = DEFAULT_PR_LIST_CONTROLS.copy(sort = PullRequestListSort.CREATED),
            viewers = emptyMap(),
            query = "",
            localSearchHosts = emptySet(),
        )
        assertEquals(listOf(2, 1), createdOrder.map { it.entry.number })

        val oldestOrder = PullRequestListLogic.filterPullRequestList(
            entries = listOf(onlineDup, older),
            controls = DEFAULT_PR_LIST_CONTROLS.copy(sort = PullRequestListSort.OLDEST),
            viewers = emptyMap(),
            query = "",
            localSearchHosts = emptySet(),
        )
        assertEquals(listOf(2, 1), oldestOrder.map { it.entry.number })
    }

    @Test
    fun formatsUnreachableAndProjectErrorsAndComputesPaginationNextInput() {
        val messages = PullRequestListLogic.pullRequestListErrorMessages(
            errors = listOf(
                EnvironmentPullRequestListError("env-1", "", "offline", unreachable = true),
                EnvironmentPullRequestListError("env-2", "", "offline", unreachable = true),
                EnvironmentPullRequestListError("env-3", "goat", "rate limited", unreachable = false),
            ),
            environmentLabels = mapOf("env-1" to "Mac", "env-2" to "Mac", "env-3" to "Linux"),
        )
        assertEquals(
            listOf(
                "Couldn't reach environments: Mac (env-1), Mac (env-2)",
                "goat: rate limited",
            ),
            messages,
        )

        val head = PullRequestListResult(
            viewers = emptyMap(),
            providers = emptyList(),
            entries = emptyList(),
            errors = emptyList(),
            truncated = true,
            nextCursors = mapOf("proj-goat" to "cur-2"),
        )
        val pages = PullRequestListLogic.pullRequestListHead(null, head)
        val baseInput = PullRequestListLogic.pullRequestListInput(DEFAULT_PR_LIST_CONTROLS, "")
        val next = PullRequestListLogic.nextPullRequestListInput(pages, baseInput)
        assertEquals(mapOf("proj-goat" to "cur-2"), next?.cursors)
    }

    @Test
    fun fallsBackToAnotherConnectedEnvironmentWithMatchingRepository() {
        val target = PullRequestEnvironmentTarget(
            environmentId = "env-offline",
            projectId = "proj-1",
            repository = "goat-si/goat",
            host = "github.com",
        )
        val projects = listOf(
            PullRequestProjectOption("proj-1", "goat", "env-offline", canonicalRepoKey = "github.com/goat-si/goat"),
            PullRequestProjectOption("proj-2", "goat", "env-online", canonicalRepoKey = "github.com/goat-si/goat"),
        )
        val environments = listOf(
            PullRequestFallbackEnvironmentInfo("env-offline", isEnabled = true, isAvailableOrConnected = false, isConnected = false),
            PullRequestFallbackEnvironmentInfo("env-online", isEnabled = true, isAvailableOrConnected = true, isConnected = true),
        )
        assertEquals(
            PullRequestFallbackMatch("env-online", "proj-2"),
            PullRequestListLogic.pullRequestFallbackEnvironment(target, projects, environments),
        )

        val alreadyConnected = listOf(
            PullRequestFallbackEnvironmentInfo("env-offline", isEnabled = true, isAvailableOrConnected = true, isConnected = true),
            PullRequestFallbackEnvironmentInfo("env-online", isEnabled = true, isAvailableOrConnected = true, isConnected = true),
        )
        assertNull(PullRequestListLogic.pullRequestFallbackEnvironment(target, projects, alreadyConnected))
    }

    @Test
    fun buildsFilterChoicesKeepingSelectedAndLimitingLoadedBeforeHosted() {
        val choices = PullRequestListLogic.pullRequestFilterChoices(
            selected = listOf("Android"),
            suggestions = listOf("android", "pen", "docs"),
            hosted = listOf("Docs", "infra"),
            query = "",
        )
        assertEquals(listOf("Android", "pen", "docs", "infra"), choices)
    }
}
