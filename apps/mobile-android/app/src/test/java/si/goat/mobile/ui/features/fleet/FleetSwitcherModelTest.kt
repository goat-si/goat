package si.goat.mobile.ui.features.fleet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.features.pairing.fleet.FleetMachineStatus
import si.goat.mobile.features.pairing.fleet.FleetMachineSummary
import si.goat.mobile.features.pairing.fleet.FleetSwitcherModel

class FleetSwitcherModelTest {
    @Test
    fun offlineHubStandbyPrefersAlwaysOnDesktopOverLaptop() {
        val laptop = FleetMachineSummary("env-mbp", "MacBook Pro", FleetMachineStatus.ONLINE)
        val desktop = FleetMachineSummary("env-studio", "Mac Studio", FleetMachineStatus.ONLINE)
        val hub = FleetMachineSummary("env-hub", "Old Hub", FleetMachineStatus.OFFLINE)

        val pair = FleetSwitcherModel.resolveOfflineHubStandby(listOf(hub, laptop, desktop), "env-hub")
        assertNotNull(pair)
        assertEquals("env-hub", pair!!.first.environmentId)
        assertEquals("env-studio", pair.second.environmentId)

        // When hub is online, no standby banner is needed.
        assertNull(FleetSwitcherModel.resolveOfflineHubStandby(listOf(desktop, laptop), "env-studio"))
    }
}
