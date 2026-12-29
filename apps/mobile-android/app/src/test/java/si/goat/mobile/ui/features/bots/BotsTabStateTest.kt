package si.goat.mobile.ui.features.bots

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.bots.BotCreationResult
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.chat.registerGoatBot
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.features.bots.tab.BotPinOffer
import si.goat.mobile.features.bots.tab.BotsAlert
import si.goat.mobile.features.bots.tab.BotsTabState
import si.goat.mobile.features.bots.tab.botPinOffer

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class BotsTabStateTest {
    @Test fun rosterTapOpensRegisteredGoatBotDestination() = runTest {
        val client = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply { registerGoatBot(client) }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {},
            { id, environment -> navigator.selectDetail(GoatRoute.GoatBot(id, environment)) }, { true },
            canOpenBot = { navigator.canOpen(GoatRouteName.GoatBot) })
        val roster = client.botRoster.value
        state.openBot(BotRosterEntry("member", "Helper", hasSession = false), roster)
        assertEquals(GoatRoute.GoatBot("member", roster.environmentId), navigator.topRoute)
        state.openBot(BotRosterEntry("main", "GOAT", isMain = true), roster)
        // The tap names the roster it was made on, so the bot opens on that computer.
        assertEquals(GoatRoute.GoatBot("main", roster.environmentId), navigator.topRoute)
    }

    @Test fun selectedProfileReachesCreationAndRoster() = runTest {
        val client = PreviewGoatCoreClient()
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { _, _ -> }, { true })
        val environment = client.botRoster.value.environmentId!!
        val image = client.generateBotAvatar(environment, "A helper")
        val model = client.botCreationModels(environment).first()
        state.updateVisibility(true)
        state.openNewBot(client.workspace.value, client.botRoster.value)
        state.createProfile(BotCreationProfile("Styled helper", "Help", "bean", "#B4644A", image, model.id, "rounded"))
        runCurrent()
        val bot = client.botRoster.value.entries.single { it.name == "Styled helper" }
        assertEquals("#B4644A", bot.avatarColor)
        assertEquals(image, bot.avatarImageUrl)
        assertEquals("rounded", bot.avatarCrop)
        assertEquals(model.label, client.observeThread("preview-session-${bot.id}").value?.modelLabel)
        assertNull(state.sheetError)
        assertNull(state.newBotOn)
    }

    @Test fun aSearchOffersThePinEveryBotReallyHas() = runTest {
        val client = PreviewGoatCoreClient()
        val entries = (0..4).map { BotRosterEntry("b$it", "Bot $it", isMain = it == 0) }
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), this, {}, { _, _ -> }, { true })
        state.query = "bot"
        val shown = state.sections("mac", entries).unpinned
        val offers = shown.associate { it.id to botPinOffer(it, state.places("mac", entries)) }
        assertEquals("GOAT, two pinned by default, two not", mapOf(
            "b0" to null, "b1" to BotPinOffer(pins = false), "b2" to BotPinOffer(pins = false), "b3" to BotPinOffer(pins = true), "b4" to BotPinOffer(pins = true),
        ), offers)
    }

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
        assertEquals(listOf("main" to roster.environmentId), opened.toList())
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

    @Test fun allMachinesSelectedByAnotherConsumerRestoresDefaultRoster() = runTest {
        val client = DeferredClient()
        val storage = InMemoryFleetKeyValueStore()
        val defaultMachine = client.workspace.value.hosts.first().id
        val otherMachine = client.workspace.value.hosts[1].id
        val state = BotsTabState(client, storage, this, {}, { _, _ -> }, { true })
        val observer = backgroundScope.launch { state.observeFleet() }
        val otherTab = FleetSelectionStore(storage)
        runCurrent()
        otherTab.select(otherMachine)
        runCurrent()
        assertEquals(otherMachine, client.botRoster.value.environmentId)
        otherTab.select(null)
        runCurrent()
        assertNull(state.fleetState.selectedMachineId)
        assertEquals(defaultMachine, client.botRoster.value.environmentId)
        observer.cancel()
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
