package si.goat.mobile.ui.features.bots

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotCreationResult
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.tab.BotsTabState

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class BotsTabStateTest {
    @Test fun theSwitchOnABotsPageChangesThePinsOfTheList() = runTest {
        val client = PreviewGoatCoreClient()
        val storage = InMemoryFleetKeyValueStore()
        val entries = (0..7).map { BotRosterEntry("b$it", "Bot $it", isMain = it == 0, hidden = it == 7) }
        client.setPreviewBotRoster(client.botRoster.value.copy(entries = entries, environmentId = "mac"))
        val state = BotsTabState(client, storage, this, {}, { _, _ -> }, { true })
        fun switch(id: String, environment: String = "mac") = state.pinSwitch(id, environment)
        fun pinned() = state.sections("mac", entries).pinned.map { it.id }

        assertNull("GOAT always stays on top", switch("b0"))
        assertNull("A hidden bot has no place to pin", switch("b7"))
        assertNull("Another computer's bot", switch("b5", "other"))
        assertFalse(switch("b5")!!.isPinned)
        switch("b5")!!.onChange(true)
        assertTrue(switch("b5")!!.isPinned)
        assertTrue("b5" in pinned())
        assertTrue("It is saved", "b5" in BotsTabState(client, storage, this, {}, { _, _ -> }, { true }).sections("mac", entries).pinned.map { it.id })

        listOf("b1", "b2", "b3", "b4").forEach { switch(it)?.takeIf { pin -> !pin.isPinned }?.onChange?.invoke(true) }
        val full = switch("b6")!!
        assertEquals(6, full.fullAt)
        assertFalse(full.canChange)
        full.onChange(true)
        assertFalse("There is no room", "b6" in pinned())
        switch("b5")!!.onChange(false)
        assertFalse("b5" in pinned())
        assertTrue(switch("b6")!!.canChange)
    }

    private class DeferredClient(private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base, GoatBotRosterClient {
        val result = CompletableDeferred<CoreValueResult<BotCreationResult>>()
        override val botRoster: StateFlow<BotRosterSnapshot> = base.botRoster
        fun takeOffline() { base.setPreviewWorkspace(base.workspace.value.copy(hosts = base.workspace.value.hosts.map { it.copy(isOnline = false) })) }
        override fun selectBotRosterMachine(id: String?) = base.selectBotRosterMachine(id)
        override fun botCreationAvailability(id: String) = base.botCreationAvailability(id)
        override suspend fun retryBotRoster() = base.retryBotRoster()
        override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String) = result.await()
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
}
