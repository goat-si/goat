package si.goat.mobile.ui.features.pairing

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.features.pairing.flow.PairingRouteParams
import si.goat.mobile.features.pairing.flow.openAddEnvironment
import si.goat.mobile.features.pairing.flow.pairingScreenCopy
import si.goat.mobile.features.pairing.flow.resolveConnectHubIntent

/** RN `navigation.navigate("SettingsEnvironmentNew", { intent: "add-server" })` (SettingsEnvironmentsRouteScreen.tsx:271). */
class PairingDestinationsTest {
    private fun navigator(): GoatNavigator {
        val registry = GoatDestinationRegistry()
        registry.register(GoatRouteName.SettingsEnvironmentNew) { }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = { })
    }

    @Test
    fun pairAnotherMachineOpensAddEnvironmentWithTheAddServerIntent() {
        val nav = navigator()
        assertTrue(nav.openAddEnvironment(ConnectHubIntent.ADD_SERVER))
        val top = nav.stack.last().route as GoatRoute.SettingsPage
        assertEquals(GoatRouteName.SettingsEnvironmentNew, top.page)
        assertEquals("add-server", top.params["intent"])
        val params = PairingRouteParams.from(top.params)
        assertEquals(ConnectHubIntent.ADD_SERVER, resolveConnectHubIntent(params.intent, params.routeFor, savedEnvironmentCount = 1))
        assertEquals("Pair another machine", pairingScreenCopy(ConnectHubIntent.ADD_SERVER).title)
    }

    @Test
    fun withoutAnIntentThePageChoosesFromTheSavedMachines() {
        val nav = navigator()
        assertTrue(nav.openAddEnvironment())
        val top = nav.stack.last().route as GoatRoute.SettingsPage
        assertEquals(null, top.params["intent"])
    }
}
