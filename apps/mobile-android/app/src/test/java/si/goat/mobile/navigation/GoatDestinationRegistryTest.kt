package si.goat.mobile.navigation

import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * One screen per RN route (pass-4 N5-304): the 12F and 12G heads both registered SettingsDecisionInbox and
 * SettingsProjectOverview, and the second silently replaced the first, so merge order chose the screen.
 */
class GoatDestinationRegistryTest {
    @Test
    fun aSecondRegistrationOfTheSameRouteFailsLoudlyInDebugAndTests() {
        val registry = GoatDestinationRegistry()
        registry.register(GoatRouteName.SettingsDecisionInbox) { }
        val error = assertThrows(IllegalStateException::class.java) {
            registry.register(GoatRouteName.SettingsDecisionInbox) { }
        }
        assertTrue(error.message!!.contains("SettingsDecisionInbox"))
        assertThrows(IllegalStateException::class.java) {
            registry.registerPartial(GoatRouteName.SettingsDecisionInbox, canDraw = { true }) { }
        }
    }

    @Test
    fun aRouteRegistersAgainOnlyAfterItIsUnregistered() {
        val registry = GoatDestinationRegistry()
        registry.register(GoatRouteName.PullRequests) { }
        registry.unregister(GoatRouteName.PullRequests)
        assertFalse(registry.isRegistered(GoatRouteName.PullRequests))
        registry.register(GoatRouteName.PullRequests) { }
        assertTrue(registry.isRegistered(GoatRouteName.PullRequests))
    }
}
