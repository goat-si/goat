package si.goat.mobile.features.pullrequests.list

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.prs.data.PullRequestChecksFilter
import si.goat.mobile.features.prs.data.PullRequestDraftFilter
import si.goat.mobile.features.prs.data.PullRequestInvolvement
import si.goat.mobile.features.prs.data.PullRequestListFilters
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.data.PullRequestReviewFilter
import si.goat.mobile.features.prs.list.DEFAULT_PR_LIST_CONTROLS
import si.goat.mobile.features.prs.list.InMemoryPullRequestListPreferencesStore
import si.goat.mobile.features.prs.list.PULL_REQUEST_SAVED_VIEWS_MAX_COUNT
import si.goat.mobile.features.prs.list.PULL_REQUEST_VIEW_NAME_MAX_LENGTH
import si.goat.mobile.features.prs.list.PullRequestListControls
import si.goat.mobile.features.prs.list.PullRequestListPreferences
import si.goat.mobile.features.prs.list.PullRequestListPreferencesCodec
import si.goat.mobile.features.prs.list.PullRequestListSort
import si.goat.mobile.features.prs.list.PullRequestSavedView
import si.goat.mobile.features.prs.list.PullRequestSavedViewScope
import si.goat.mobile.features.prs.list.SavedViewsStatus
import si.goat.mobile.features.prs.list.pullRequestViewMatches
import si.goat.mobile.features.prs.list.pullRequestViewNameError

/**
 * Red-first unit tests for saved views naming/matching, versioned preference serialization,
 * overflow/unreadable recovery, and in-memory persistence.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestListPreferencesTest {

    @Test
    fun validatesSavedViewNamesExactlyLikeRn() {
        val existing = listOf(
            PullRequestSavedView(
                id = "v1",
                name = "My Reviews",
                environmentId = null,
                controls = DEFAULT_PR_LIST_CONTROLS,
                query = "",
            ),
        )
        assertEquals("Enter a name for this view.", pullRequestViewNameError("   ", existing))
        assertEquals(
            "Use 80 characters or fewer.",
            pullRequestViewNameError("a".repeat(PULL_REQUEST_VIEW_NAME_MAX_LENGTH + 1), existing),
        )
        assertEquals(
            "A view with this name already exists.",
            pullRequestViewNameError("my reviews", existing),
        )
        assertNull(pullRequestViewNameError("my reviews", existing, editingId = "v1"))
        assertNull(pullRequestViewNameError("a".repeat(PULL_REQUEST_VIEW_NAME_MAX_LENGTH), existing))
    }

    @Test
    fun matchesSavedViewsIgnoringQueryWhitespaceAndLabelOrder() {
        val controlsA = PullRequestListControls(
            state = PullRequestListState.OPEN,
            involvement = PullRequestInvolvement.REVIEWING,
            filters = PullRequestListFilters(
                draft = PullRequestDraftFilter.HIDE,
                review = PullRequestReviewFilter.REVIEW_REQUIRED,
                checks = PullRequestChecksFilter.PASSING,
                labels = listOf(listOf("b", "a"), listOf("c")),
                excludedLabels = listOf("wip", "hold"),
                author = "mina",
            ),
            projectId = "proj-goat",
            projectEnvironmentId = "host-mac-lan",
            includeUpstream = true,
            sort = PullRequestListSort.CREATED,
        )
        val controlsB = controlsA.copy(
            filters = controlsA.filters.copy(
                labels = listOf(listOf("c"), listOf("a", "b")),
                excludedLabels = listOf("hold", "wip"),
            ),
        )
        val view = PullRequestSavedView(
            id = "v1",
            name = "Needs me",
            environmentId = "host-mac-lan",
            controls = controlsA,
            query = "  android  ",
        )
        assertTrue(pullRequestViewMatches(view, PullRequestSavedViewScope("host-mac-lan", controlsB, "android")))
        assertFalse(pullRequestViewMatches(view, PullRequestSavedViewScope(null, controlsB, "android")))
        assertFalse(pullRequestViewMatches(view, PullRequestSavedViewScope("host-mac-lan", controlsB, "pen")))
    }

    @Test
    fun roundTripsVersionedCodecAndReportsOverflowAndUnreadableStates() {
        val prefs = PullRequestListPreferences(
            environmentId = "host-mac-lan",
            controls = mapOf(
                "" to DEFAULT_PR_LIST_CONTROLS,
                "host-mac-lan" to PullRequestListControls(
                    state = PullRequestListState.MERGED,
                    involvement = PullRequestInvolvement.AUTHORED,
                    filters = PullRequestListFilters(
                        draft = PullRequestDraftFilter.ONLY,
                        review = PullRequestReviewFilter.APPROVED,
                        checks = PullRequestChecksFilter.FAILING,
                        labels = listOf(listOf("needs review", "android")),
                        excludedLabels = listOf("wip"),
                        author = "jun",
                    ),
                    projectId = "proj-goat",
                    projectEnvironmentId = "host-mac-lan",
                    includeUpstream = true,
                    sort = PullRequestListSort.OLDEST,
                ),
            ),
        )
        val views = listOf(
            PullRequestSavedView(
                id = "v1",
                name = "Line\nBreak\t\"Quote\" \\ Slash",
                environmentId = "host-mac-lan",
                controls = prefs.controls.getValue("host-mac-lan"),
                query = "label:\"needs review\" fix",
            ),
        )

        val encoded = PullRequestListPreferencesCodec.encode(prefs, views)
        val decoded = PullRequestListPreferencesCodec.decode(encoded)
        assertNull(decoded.savedViewsStatus)
        assertEquals(prefs, decoded.preferences)
        assertEquals(views, decoded.savedViews)

        val tooMany = (1..52).map { index ->
            PullRequestSavedView(
                id = "id-$index",
                name = "View $index",
                environmentId = null,
                controls = DEFAULT_PR_LIST_CONTROLS,
                query = "",
            )
        }
        val overflowDecoded = PullRequestListPreferencesCodec.decode(
            PullRequestListPreferencesCodec.encode(prefs, tooMany),
        )
        assertEquals(SavedViewsStatus.OVERFLOW, overflowDecoded.savedViewsStatus)
        assertEquals(PULL_REQUEST_SAVED_VIEWS_MAX_COUNT, overflowDecoded.savedViews.size)
        assertEquals(2, overflowDecoded.overflowTail.size)

        val unreadable = PullRequestListPreferencesCodec.decode("corrupted-not-v1")
        assertEquals(SavedViewsStatus.UNREADABLE, unreadable.savedViewsStatus)
        assertTrue(unreadable.savedViews.isEmpty())
    }

    @Test
    fun applySavedViewRetainsOtherEnvironmentsControlsAndClearsUnreadableOnReset() = runTest {
        val store = InMemoryPullRequestListPreferencesStore(
            initialPreferences = PullRequestListPreferences(
                environmentId = "env-a",
                controls = mapOf(
                    "env-a" to DEFAULT_PR_LIST_CONTROLS.copy(state = PullRequestListState.CLOSED),
                ),
            ),
        )
        val view = PullRequestSavedView(
            id = "v1",
            name = "Office open",
            environmentId = "host-mac-lan",
            controls = DEFAULT_PR_LIST_CONTROLS.copy(involvement = PullRequestInvolvement.REVIEWING),
            query = "android",
        )
        assertTrue(store.applySavedView(view).isSuccess)
        val updated = store.state.value.preferences
        assertEquals("host-mac-lan", updated.environmentId)
        assertEquals(PullRequestListState.CLOSED, updated.controls["env-a"]?.state)
        assertEquals(PullRequestInvolvement.REVIEWING, updated.controls["host-mac-lan"]?.involvement)

        val unreadableStore = InMemoryPullRequestListPreferencesStore(
            initialStatus = SavedViewsStatus.UNREADABLE,
        )
        assertEquals(SavedViewsStatus.UNREADABLE, unreadableStore.state.value.savedViewsStatus)
        assertTrue(unreadableStore.updateSavedViews { emptyList() }.isSuccess)
        assertNull(unreadableStore.state.value.savedViewsStatus)
    }
}
