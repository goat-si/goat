package si.goat.mobile.features.pullrequests.list

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.prs.data.PullRequestInvolvement
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.list.DEFAULT_PR_LIST_CONTROLS
import si.goat.mobile.features.prs.list.PullRequestListPreferences
import si.goat.mobile.features.prs.list.PullRequestSavedView
import si.goat.mobile.features.prs.list.SavedViewsStatus
import si.goat.mobile.features.prs.list.SharedPreferencesPullRequestListPreferencesStore

/**
 * Robolectric persistence tests verifying [SharedPreferencesPullRequestListPreferencesStore]
 * survives process restarts, preserves overflow views, and recovers from unreadable payloads.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PullRequestListSharedPreferencesTest {

    @Test
    fun persistsControlsAndSavedViewsAcrossStoreInstances() = runTest {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefsName = "test_pr_list_prefs_roundtrip"
        context.getSharedPreferences(prefsName, Context.MODE_PRIVATE).edit().clear().commit()

        val first = SharedPreferencesPullRequestListPreferencesStore(context, prefsName)
        assertTrue(
            first.updateListFilters {
                PullRequestListPreferences(
                    environmentId = "host-mac-lan",
                    controls = mapOf(
                        "host-mac-lan" to DEFAULT_PR_LIST_CONTROLS.copy(
                            state = PullRequestListState.MERGED,
                            involvement = PullRequestInvolvement.AUTHORED,
                        ),
                    ),
                )
            }.isSuccess,
        )
        val view = PullRequestSavedView(
            id = "v-saved",
            name = "My merged PRs",
            environmentId = "host-mac-lan",
            controls = DEFAULT_PR_LIST_CONTROLS.copy(
                state = PullRequestListState.MERGED,
                involvement = PullRequestInvolvement.AUTHORED,
            ),
            query = "android",
        )
        assertTrue(first.updateSavedViews { listOf(view) }.isSuccess)

        // Fresh instance reads back exact controls and saved views from SharedPreferences.
        val reopened = SharedPreferencesPullRequestListPreferencesStore(context, prefsName)
        assertEquals("host-mac-lan", reopened.state.value.preferences.environmentId)
        assertEquals(
            PullRequestListState.MERGED,
            reopened.state.value.preferences.controlsFor("host-mac-lan").state,
        )
        assertEquals(listOf(view), reopened.state.value.savedViews)
        assertNull(reopened.state.value.savedViewsStatus)
    }

    @Test
    fun flagsUnreadablePayloadAndRecoversOnClear() = runTest {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefsName = "test_pr_list_prefs_unreadable"
        context.getSharedPreferences(prefsName, Context.MODE_PRIVATE)
            .edit()
            .putString(SharedPreferencesPullRequestListPreferencesStore.KEY_PAYLOAD, "not-a-valid-v1-blob")
            .commit()

        val store = SharedPreferencesPullRequestListPreferencesStore(context, prefsName)
        assertEquals(SavedViewsStatus.UNREADABLE, store.state.value.savedViewsStatus)
        assertTrue(store.state.value.savedViews.isEmpty())

        assertTrue(store.updateSavedViews { emptyList() }.isSuccess)
        assertNull(store.state.value.savedViewsStatus)

        val reopened = SharedPreferencesPullRequestListPreferencesStore(context, prefsName)
        assertNull(reopened.state.value.savedViewsStatus)
    }
}
