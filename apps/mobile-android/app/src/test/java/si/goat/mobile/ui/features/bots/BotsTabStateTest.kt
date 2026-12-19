package si.goat.mobile.ui.features.bots

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.launch
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import si.goat.mobile.core.*

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35])
class BotsTabStateTest {
    private class DeferredClient(private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base, GoatBotRosterClient {
        val result = CompletableDeferred<CoreValueResult<BotCreationResult>>()
        override val botRoster: StateFlow<BotRosterSnapshot> = base.botRoster
        fun takeOffline() { base.setPreviewWorkspace(base.workspace.value.copy(hosts = base.workspace.value.hosts.map { it.copy(isOnline = false) })) }
        override fun selectBotRosterMachine(id: String?) = base.selectBotRosterMachine(id)
        override fun botCreationAvailability(id: String) = base.botCreationAvailability(id)
        override suspend fun retryBotRoster() = base.retryBotRoster()
        override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String) = result.await()
    }
    @Test fun threadsAndBotsObserveTheSameFleetSelection() = runTest {
        val client = PreviewGoatCoreClient()
        val storage = InMemoryFleetKeyValueStore()
        val fleet = FleetSelectionStore(storage)
        val bots = BotsTabState(client, storage, backgroundScope, {}, { _, _ -> }, { true }, fleet = fleet)
        val threads = si.goat.mobile.ui.features.threads.ThreadsViewModel(client, backgroundScope, fleetSelectionStore = fleet)
        backgroundScope.launch { bots.observeFleet() }
        runCurrent()
        val machine = client.workspace.value.hosts.first().id
        threads.selectMachine(machine)
        runCurrent()
        assertEquals(machine, bots.fleetState.selectedMachineId)
        bots.selectMachine(null)
        runCurrent()
        assertNull(threads.uiState.value.selectedMachineId)
    }

    @Test fun loadingCatalogDoesNotSuppressCreationWhenMachinesAlreadyExist() = runTest {
        val client = DeferredClient()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { _, _ -> }, { true })
        state.openNewBot(client.workspace.value.copy(isLoading = true), client.botRoster.value)
        assertEquals(client.botRoster.value.environmentId, state.newBotOn)
    }

    @Test fun botTapUsesBotDestinationAndMemberErrorsStayInAnAlert() = runTest {
        val client = DeferredClient()
        val opened = mutableListOf<Pair<String?, String?>>()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { id, env -> opened.add(id to env) }, { true })
        val roster = client.botRoster.value
        state.openBot(BotRosterEntry("main", "GOAT", isMain = true), roster)
        state.openBot(BotRosterEntry("member", "Helper"), roster.copy(error = "Unavailable"))
        assertEquals(listOf(null to null), opened)
        assertEquals(BotsAlert.Member("Helper", "Unavailable"), state.alert)
        state.openBot(BotRosterEntry("member", "Helper"), roster.copy(error = null))
        assertEquals("member" to roster.environmentId, opened.last())
    }

    @Test fun unregisteredBotRouteDoesNotNavigateButMemberErrorStillAlerts() = runTest {
        val client = DeferredClient()
        val opened = mutableListOf<Pair<String?, String?>>()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { id, env -> opened.add(id to env) }, { true }, canOpenBot = { false })
        val roster = client.botRoster.value
        state.openBot(BotRosterEntry("main", "GOAT", isMain = true), roster)
        state.openBot(BotRosterEntry("member", "Helper"), roster.copy(error = "Unavailable"))
        assertTrue(opened.isEmpty())
        assertEquals(BotsAlert.Member("Helper", "Unavailable"), state.alert)
    }

    @Test fun emptyFleetPairActionsRespectRouteAvailability() = runTest {
        val client = DeferredClient()
        var available = false
        var paired = 0
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, { paired++ }, { _, _ -> }, { true }, canPair = { available })
        val empty = client.workspace.value.copy(hosts = emptyList(), isLoading = false)
        val roster = client.botRoster.value.copy(catalogLoading = false)
        state.openFleet(empty)
        state.openNewBot(empty, roster)
        assertEquals(0, paired)
        available = true
        state.openFleet(empty)
        state.openNewBot(empty, roster)
        assertEquals(2, paired)
    }

    @Test fun restoredFleetSelectionAlsoSelectsTheRoster() = runTest {
        val client = DeferredClient()
        val storage = InMemoryFleetKeyValueStore()
        val second = client.workspace.value.hosts[1]
        FleetSelectionStore(storage).select(second.id)
        BotsTabState(client, storage, this, {}, { _, _ -> }, { true })
        assertEquals(second.id, client.botRoster.value.environmentId)
    }

    @Test fun createOpensOnlyIfTheScreenAndMachineStayedTheSame() = runTest {
        val client = DeferredClient()
        val opened = mutableListOf<String?>()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { id, _ -> opened.add(id) }, { true })
        state.updateVisibility(true)
        state.openNewBot(client.workspace.value, client.botRoster.value)
        state.create("Helper", "", "bean")
        runCurrent()
        state.updateVisibility(false)
        state.updateVisibility(true)
        client.result.complete(CoreValueResult.Success(BotCreationResult("id", "session")))
        runCurrent()
        assertTrue(opened.isEmpty())
    }
    @Test fun newBotSheetClosesWhenOriginRosterChanges() = runTest {
        val client = DeferredClient()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { _, _ -> }, { true })
        state.openNewBot(client.workspace.value, client.botRoster.value)
        assertNotNull(state.newBotOn)
        client.selectBotRosterMachine(client.workspace.value.hosts[1].id)
        state.synchronizeSelection(client.workspace.value)
        assertNull(state.newBotOn)
    }
    @Test fun lateCreateDoesNotCloseANewerSheet() = runTest {
        val client = DeferredClient()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { _, _ -> }, { true })
        state.updateVisibility(true)
        state.openNewBot(client.workspace.value, client.botRoster.value)
        state.create("Helper", "", "bean")
        runCurrent()
        state.newBotOn = null
        state.openNewBot(client.workspace.value, client.botRoster.value)
        client.result.complete(CoreValueResult.Success(BotCreationResult("id", "session")))
        runCurrent()
        assertNotNull(state.newBotOn)
    }

    @Test fun createDoesNotOpenIfTheMachineIsNoLongerReadable() = runTest {
        val client = DeferredClient()
        val opened = mutableListOf<String?>()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { id, _ -> opened.add(id) }, { true })
        state.updateVisibility(true)
        state.openNewBot(client.workspace.value, client.botRoster.value)
        state.create("Helper", "", "bean")
        runCurrent()
        client.takeOffline()
        client.result.complete(CoreValueResult.Success(BotCreationResult("id", "session")))
        runCurrent()
        assertTrue(opened.isEmpty())
    }

    @Test fun createOnAnotherMachineOpensItsSessionThread() = runTest {
        val client = DeferredClient()
        val opened = mutableListOf<Pair<String, String>>()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { _, _ -> }, { true },
            canOpenBot = { false }, onOpenThread = { machine, thread -> opened.add(machine to thread) }, canOpenThread = { true })
        state.updateVisibility(true)
        state.openNewBot(client.workspace.value, client.botRoster.value)
        val target = client.workspace.value.hosts[1].id
        state.newBotOn = target
        state.create("Helper", "", "bean")
        runCurrent()
        client.result.complete(CoreValueResult.Success(BotCreationResult("id", "session")))
        runCurrent()
        assertEquals(listOf(target to "session"), opened)
    }
    @Test fun previewCrossMachineCreateNavigatesToRegisteredSession() = runTest {
        val preview = PreviewGoatCoreClient()
        var created: BotCreationResult? = null
        val client = object : GoatCoreClient by preview, GoatBotRosterClient by preview {
            override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String): CoreValueResult<BotCreationResult> {
                val result = preview.createBot(environmentId, name, purpose, avatar, requestId)
                if (result is CoreValueResult.Success) created = result.value
                return result
            }
        }
        val routes = mutableListOf<si.goat.mobile.navigation.GoatRoute.Thread>()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { _, _ -> }, { true },
            onOpenThread = { machine, thread -> routes.add(si.goat.mobile.navigation.GoatRoute.Thread(
                si.goat.mobile.navigation.GoatThreadTarget.Existing(si.goat.mobile.navigation.GoatThreadRef(machine, thread)))) },
            canOpenThread = { true })
        state.updateVisibility(true)
        state.openNewBot(client.workspace.value, client.botRoster.value)
        val target = client.workspace.value.hosts[1]
        state.newBotOn = target.id
        state.create("Remote helper", "", "bean")
        runCurrent()
        assertEquals(1, routes.size)
        val ref = (routes.single().target as si.goat.mobile.navigation.GoatThreadTarget.Existing).ref
        assertEquals(target.id, ref.environmentId)
        assertEquals(created!!.sessionThreadId, ref.threadId)
        val session = client.observeThread(ref.threadId).value!!
        assertEquals("Remote helper", session.title)
        assertEquals(target.name, session.environmentName)
    }
    @Test fun crossMachineCreateRespectsThreadRouteAvailability() = runTest {
        val client = DeferredClient()
        val opened = mutableListOf<Pair<String, String>>()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { _, _ -> }, { true },
            onOpenThread = { machine, thread -> opened.add(machine to thread) }, canOpenThread = { false })
        state.updateVisibility(true)
        state.openNewBot(client.workspace.value, client.botRoster.value)
        state.newBotOn = client.workspace.value.hosts[1].id
        state.create("Helper", "", "bean")
        runCurrent()
        client.result.complete(CoreValueResult.Success(BotCreationResult("id", "session")))
        runCurrent()
        assertTrue(opened.isEmpty())
    }
    @Test fun createOnTheSameScreenCallsBotDestination() = runTest {
        val client = DeferredClient()
        val opened = mutableListOf<String?>()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { id, _ -> opened.add(id) }, { true })
        state.updateVisibility(true)
        state.openNewBot(client.workspace.value, client.botRoster.value)
        state.create("Helper", "", "bean")
        runCurrent()
        client.result.complete(CoreValueResult.Success(BotCreationResult("id", "session")))
        runCurrent()
        assertEquals(listOf("id"), opened)
    }
}
