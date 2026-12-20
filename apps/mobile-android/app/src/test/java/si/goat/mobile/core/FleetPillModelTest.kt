package si.goat.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.core.transport.FleetPillDot
import si.goat.mobile.core.transport.FleetPillPresentation
import si.goat.mobile.core.transport.fleetPillPresentation

class FleetPillModelTest {
    @Test fun emptyAndFleetStatesDescribeTheSameStatusTheDotShows() {
        assertEquals(FleetPillPresentation("Pair machine", "Pair machine", FleetPillDot.MUTED, false), fleetPillPresentation(null, 0, 0, 9))
        assertEquals(FleetPillPresentation("All machines · 1/2", "All machines, 1 of 2 online", FleetPillDot.ATTENTION, true), fleetPillPresentation(null, 1, 2, 1))
        assertEquals(FleetPillDot.ONLINE, fleetPillPresentation("Studio", 1, 1, 0).dot)
        assertEquals(FleetPillDot.MUTED, fleetPillPresentation("Studio", 0, 1, 0).dot)
    }
}
