package si.goat.mobile.ui.adaptive

import androidx.activity.BackEventCompat
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRoutePresentation
import si.goat.mobile.features.adaptive.SplitBackRouter

/** Pass-4 N5-111: in the split a sheet follows the predictive back gesture, as in the phone shell (GoatBackRouter). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SplitBackRouterTest {
    private fun router(navigator: GoatNavigator): SplitBackRouter {
        val owner = object : LifecycleOwner {
            override val lifecycle = LifecycleRegistry.createUnsafe(this)
        }
        return SplitBackRouter(navigator, owner.lifecycle, { false }, {})
    }

    @Test
    fun aGuardedCardSurvivesBackUntilItsOwnerAllowsRemoval() {
        val registry = GoatDestinationRegistry().apply { register(GoatRouteName.Settings) {} }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.navigate(GoatRoute.Settings)
        val router = router(navigator)
        val key = navigator.stack.single().key
        navigator.beforeRemoveGuards[key] = { true }
        router.handleOnBackPressed()
        assertEquals(key, navigator.stack.single().key)
        navigator.beforeRemoveGuards.remove(key)
        router.handleOnBackPressed()
        assertTrue(navigator.stack.isEmpty())
    }

    @Test
    fun predictiveBackTracksAFormSheetOnTop() {
        val registry = GoatDestinationRegistry().apply { GoatRouteName.entries.forEach { register(it) {} } }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val sheet = GoatRoute.ConnectionsNew()
        assertTrue(sheet.presentation is GoatRoutePresentation.FormSheet)
        navigator.navigate(sheet)
        val router = router(navigator)
        router.handleOnBackStarted(BackEventCompat(0f, 0f, 0f, BackEventCompat.EDGE_LEFT))
        router.handleOnBackProgressed(BackEventCompat(0f, 0f, 0.4f, BackEventCompat.EDGE_LEFT))
        assertEquals(0.4f, router.popProgress, 0f)
        router.handleOnBackPressed()
        assertEquals(1, router.sheetDismissRequests)
        assertEquals(0f, router.popProgress, 0f)
    }
}
