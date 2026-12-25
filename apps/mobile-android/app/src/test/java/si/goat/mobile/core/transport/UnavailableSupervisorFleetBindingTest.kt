package si.goat.mobile.core.transport

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class UnavailableSupervisorFleetBindingTest {
    @Test
    fun neverDialsOrSchedulesWork() {
        val binding = UnavailableSupervisorFleetBinding
        val host = SupervisorHostSpec("host", "Host", true, true, false)
        assertTrue(binding.syncCatalog(listOf(host), "host").isEmpty())
        assertTrue(binding.requestConnect("host", 0).isEmpty())
        assertTrue(binding.onSocketConnected("host", 1).isEmpty())
        assertTrue(binding.tick(Long.MAX_VALUE).isEmpty())
        assertEquals(SupervisorHostState.Disconnected, binding.hostState("host"))
        assertEquals(0, binding.activeSocketCount())
        assertFalse(binding.isNativeRust)
    }
}
