package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.features.cloudprojects.addproject.AddProjectRouteKeys
import si.goat.mobile.features.cloudprojects.addproject.newTaskAddProjectRoute

/**
 * N7-505: New task's Add project names the machine the task runs on, ported from RN
 * NewTaskRouteScreen.tsx:313-325 (`sendsSelectedEnvironment`, owner P0 2026-12-07 and #5649).
 */
class Wave12GN7AddProjectMachineTest {
    private fun sent(selected: String?, chosen: Boolean, connected: Set<String>): String? =
        newTaskAddProjectRoute(selected, chosen, connected).params[AddProjectRouteKeys.ENVIRONMENT_ID]

    @Test
    fun chosenMachineIsAlwaysNamedEvenWhenItCannotAnswer() {
        assertEquals("mini", sent("mini", chosen = true, connected = setOf("studio")))
    }

    @Test
    fun fallbackMachineIsNamedWhileItCanAnswer() {
        assertEquals("studio", sent("studio", chosen = false, connected = setOf("studio", "mini")))
    }

    @Test
    fun fallbackMachineThatCannotAnswerIsDroppedWhileAnotherIsConnected() {
        assertNull(sent("mini", chosen = false, connected = setOf("studio")))
    }

    @Test
    fun fallbackMachineIsNamedWhenNothingIsConnected() {
        assertEquals("mini", sent("mini", chosen = false, connected = emptySet()))
    }

    @Test
    fun noSelectedMachineSendsNoParam() {
        assertNull(sent(null, chosen = true, connected = setOf("studio")))
    }
}
