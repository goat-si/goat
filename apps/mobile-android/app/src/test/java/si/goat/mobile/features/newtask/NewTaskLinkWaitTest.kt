package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.features.threads.newtask.promptLinkWaitsForMachines

/** Review finding 5: a cold prompt link waits for the machines that may hold its repository (usePromptLinkResolver.ts:71-79). */
class NewTaskLinkWaitTest {
    private val ready = NewTaskCatalog(
        attached = true,
        hasConnections = true,
        hasLoadedProjects = true,
        environments = listOf(NewTaskEnvironment("mac", "Mac", NewTaskConnectionPhase.CONNECTED)),
    )

    @Test
    fun aLinkWaitsWhileConnectionsLoadOrAConnectedMachinesProjectsArePending() {
        assertEquals(false, promptLinkWaitsForMachines(ready))
        assertEquals(true, promptLinkWaitsForMachines(ready.copy(isLoadingConnections = true)))
        assertEquals(true, promptLinkWaitsForMachines(ready.copy(pendingProjectEnvironmentIds = setOf("mac"))))
    }

    @Test
    fun aConnectingMachineHoldsTheLinkButAFailingOneDoesNot() {
        val connecting = NewTaskEnvironment("linux", "Linux", NewTaskConnectionPhase.CONNECTING)
        assertEquals(true, promptLinkWaitsForMachines(ready.copy(environments = ready.environments + connecting)))
        val retrying = connecting.copy(phase = NewTaskConnectionPhase.RECONNECTING)
        assertEquals(true, promptLinkWaitsForMachines(ready.copy(environments = ready.environments + retrying)))
        val failing = retrying.copy(connectionError = "Host unreachable")
        assertEquals(false, promptLinkWaitsForMachines(ready.copy(environments = ready.environments + failing)))
        val offline = connecting.copy(phase = NewTaskConnectionPhase.OFFLINE)
        assertEquals(false, promptLinkWaitsForMachines(ready.copy(environments = ready.environments + offline)))
    }
}
