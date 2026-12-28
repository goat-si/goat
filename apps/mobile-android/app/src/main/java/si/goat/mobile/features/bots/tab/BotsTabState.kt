package si.goat.mobile.features.bots.tab

import si.goat.mobile.core.transport.fleetMachines
import si.goat.mobile.features.settings.bot.connectapps.ConnectAppsController
import si.goat.mobile.features.settings.bot.connectapps.LiveConnectAppsSource
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.collect
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPersistence
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.bots.BotTapAction
import si.goat.mobile.features.bots.chat.GoatBotVisitStore
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.bots.NewBotAction
import si.goat.mobile.features.bots.PoolBotCreationTarget
import si.goat.mobile.features.bots.RosterSections
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.bots.botTapAction
import si.goat.mobile.features.bots.newBotAction
import si.goat.mobile.features.bots.newBotUnavailable

internal sealed interface BotsAlert {
    data class Member(val title: String, val message: String) : BotsAlert
    data class NewBot(val roster: BotRosterSnapshot) : BotsAlert
}

/** RN features/workspace/BotsTabScreen.tsx:495-540, 625-676, 763-778. */
internal class BotsTabState(
    private val client: GoatCoreClient,
    storage: FleetKeyValueStore,
    private val scope: CoroutineScope,
    private val onOpenPairing: () -> Unit,
    private val onOpenBot: (String?, String?) -> Unit,
    private val appIsActive: () -> Boolean,
    val canOpenBot: () -> Boolean = { true },
    val canPair: () -> Boolean = { true },
    val onOpenThread: (String, String) -> Unit = { _, _ -> },
    val canOpenThread: () -> Boolean = { false },
    private val fleet: FleetSelectionStore = FleetSelectionStore(storage),
) {
    private val pins = BotsRosterController(storage)
    private val rosterClient get() = client as? GoatBotRosterClient
    var fleetState by mutableStateOf(fleet.state); private set
    var fleetSheetOpen by mutableStateOf(false)
    var newBotOn by mutableStateOf<String?>(null)
    private var newBotOrigin: String? = null
    var alert by mutableStateOf<BotsAlert?>(null)
    var sheetError by mutableStateOf<String?>(null)
    var creating by mutableStateOf(false)
    var refreshError by mutableStateOf<String?>(null)
    var showAll by mutableStateOf(false)
    var hiddenOpen by mutableStateOf(false)
    var query by mutableStateOf("")
    /** The search row under the header, as on Threads. */
    var searchOpen by mutableStateOf(false); private set
    var connectAppsOpen by mutableStateOf(false)
    /** One for the header's dot and the sheet, so they never disagree. */
    val connectApps by lazy { ConnectAppsController(LiveConnectAppsSource.of(client), scope) }

    /** Follows the computer this tab shows and reads its apps for the dot, at most once in a while. */
    fun syncConnectApps(snapshot: WorkspaceSnapshot) {
        connectApps.machinesChanged(snapshot.fleetMachines(), fleetState.selectedMachineId ?: rosterClient?.botRoster?.value?.environmentId)
        connectApps.refreshIfOld()
    }
    var revision by mutableIntStateOf(0); private set
    private var onBotsTab = false
    private var navigationRevision = 0L
    private var selectionRevision = 0L
    private var synchronizedMachineId: String? = null
    private var sheetRevision = 0L
    private var lastCreate: Pair<List<String?>, String>? = null
    fun updateVisibility(visible: Boolean) {
        if (onBotsTab != visible) { onBotsTab = visible; navigationRevision++ }
    }

    init {
        BotRosterPersistence.shared.attachStore(storage)
        GoatBotVisitStore.attachStore(storage)
        synchronizeSelection(client.workspace.value)
    }
    suspend fun observeFleet() {
        fleet.stateFlow.collect {
            if (it.selectedMachineId != fleetState.selectedMachineId) cancelSearch()
            fleetState = it
            synchronizeSelection(client.workspace.value)
        }
    }
    fun synchronizeSelection(snapshot: WorkspaceSnapshot) {
        if (newBotOn != null && newBotOrigin != rosterClient?.botRoster?.value?.environmentId) {
            newBotOn = null; newBotOrigin = null; sheetRevision++; creating = false; sheetError = null
        }
        val id = fleetState.selectedMachineId
        val shouldSelect = if (id == null) synchronizedMachineId != null
            else snapshot.hosts.any { it.id == id } && rosterClient?.botRoster?.value?.environmentId != id
        if (shouldSelect) {
            when (val result = rosterClient?.selectBotRosterMachine(id)) {
                is CoreActionResult.Rejected -> refreshError = result.message
                is CoreActionResult.Unavailable -> refreshError = result.reason
                is CoreActionResult.QueuedOffline -> refreshError = result.message
                CoreActionResult.Accepted -> synchronizedMachineId = id
                null -> Unit
            }
        } else if (id != null && rosterClient?.botRoster?.value?.environmentId == id) {
            synchronizedMachineId = id
        }
    }
    fun openFleet(snapshot: WorkspaceSnapshot) {
        if (snapshot.hosts.isEmpty()) { if (canPair()) onOpenPairing() } else fleetSheetOpen = true
    }
    fun selectMachine(id: String?) {
        when (val result = rosterClient?.selectBotRosterMachine(id)) {
            is CoreActionResult.Rejected -> { refreshError = result.message; return }
            is CoreActionResult.Unavailable -> { refreshError = result.reason; return }
            is CoreActionResult.QueuedOffline -> { refreshError = result.message; return }
            else -> Unit
        }
        synchronizedMachineId = id
        fleet.select(id); fleetState = fleet.state; showAll = false; hiddenOpen = false; cancelSearch(); selectionRevision++
    }
    fun openSearch() { searchOpen = true }
    fun cancelSearch() { searchOpen = false; query = "" }
    fun toggleMachinePin(id: String) { fleet.togglePin(id); fleetState = fleet.state }
    /** Every bot's place, whatever the search shows. */
    fun places(computer: String, entries: List<BotRosterEntry>): RosterSections = revision.let { pins.sections(computer, entries, showAll || query.isNotBlank()) }
    fun sections(computer: String, entries: List<BotRosterEntry>): RosterSections =
        places(computer, entries).let { if (query.isBlank()) it else botSearchSections(it, query) }
    fun pin(computer: String, entries: List<BotRosterEntry>, id: String) { pins.pin(computer, entries, id); revision++ }
    fun unpin(computer: String, entries: List<BotRosterEntry>, id: String) { pins.unpin(computer, entries, id); revision++ }
    /** The pin of a bot for the switch on its own page. Null when its place cannot change: the main bot, a hidden one, or one this tab does not list. */
    fun pinSwitch(botId: String?, environmentId: String?): BotPinSwitch? {
        val roster = rosterClient?.botRoster?.value ?: return null
        if (botId == null || roster.environmentId != environmentId) return null
        val bot = roster.entries.firstOrNull { it.id == botId && !it.isMain && !it.hidden } ?: return null
        val computer = roster.environmentId ?: fleetState.selectedMachineId.orEmpty()
        val sections = places(computer, roster.entries)
        val pinned = sections.pinned.any { it.id == botId }
        return BotPinSwitch(pinned, if (pinned || sections.canPinMore) null else sections.pinned.size) { pin ->
            if (pin) pin(computer, roster.entries, bot.id) else unpin(computer, roster.entries, bot.id)
        }
    }
    fun openBot(bot: BotRosterEntry, roster: BotRosterSnapshot) {
        val ws = client.workspace.value
        val effectiveEnvId = roster.environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: ws.bots.firstOrNull { it.id == bot.id && !it.rosterEnvironmentId.isNullOrBlank() }?.rosterEnvironmentId
            ?: fleetState.selectedMachineId?.trim()?.takeIf { it.isNotEmpty() }
            ?: ws.hosts.firstOrNull { it.isActive && it.isOnline }?.id
            ?: ws.hosts.firstOrNull { it.isOnline }?.id
        when (val action = botTapAction(bot, roster.error, effectiveEnvId)) {
            is BotTapAction.Alert -> alert = BotsAlert.Member(action.title, action.message)
            is BotTapAction.Open -> if (canOpenBot()) onOpenBot(action.botId, action.rosterEnvironmentId)
        }
    }
    fun openNewBot(snapshot: WorkspaceSnapshot, roster: BotRosterSnapshot) {
        val catalogLoading = snapshot.hosts.isEmpty() && (snapshot.isLoading || roster.catalogLoading)
        val availability = roster.environmentId?.let { rosterClient?.botCreationAvailability(it) }
        val openHubSheet = !catalogLoading &&
            snapshot.hosts.isNotEmpty() &&
            roster.environmentId != null &&
            roster.phase != BotRosterPhase.PENDING &&
            !roster.displayOnlyRefresh &&
            availability != null &&
            availability.poolTarget !is PoolBotCreationTarget.Standalone
        if (openHubSheet) {
            sheetRevision++; lastCreate = null; creating = false; sheetError = null
            newBotOrigin = roster.environmentId
            newBotOn = availability!!.targetEnvironmentId ?: roster.environmentId
            return
        }
        when (val action = newBotAction(catalogLoading, snapshot.hosts.isNotEmpty(), newBotUnavailable(roster))) {
            NewBotAction.NoOp -> Unit
            NewBotAction.Pair -> if (canPair()) onOpenPairing()
            is NewBotAction.Alert -> alert = BotsAlert.NewBot(roster)
            NewBotAction.OpenSheet -> {
                sheetRevision++; lastCreate = null; creating = false; sheetError = null
                newBotOrigin = roster.environmentId
                newBotOn = availability?.targetEnvironmentId ?: roster.environmentId
            }
        }
    }
    fun retry() { scope.launch {
        try {
            when (val result = rosterClient?.retryBotRoster()) {
                CoreActionResult.Accepted -> refreshError = null
                is CoreActionResult.Rejected -> refreshError = result.message
                is CoreActionResult.Unavailable -> refreshError = result.reason
                is CoreActionResult.QueuedOffline -> refreshError = result.message
                null -> Unit
            }
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (error: Exception) { refreshError = error.message ?: error.toString() }
    } }
    fun create(name: String, purpose: String, avatar: String) = createProfile(BotCreationProfile(name, purpose, avatar))
    fun createProfile(profile: BotCreationProfile) {
        val rawEnvironment = newBotOn ?: return
        val service = rosterClient ?: return
        if (creating) return
        val environment = service.botCreationAvailability(rawEnvironment).targetEnvironmentId ?: rawEnvironment
        creating = true; sheetError = null
        val routeAtTap = navigationRevision
        val selectionAtTap = selectionRevision
        val sheetAtTap = sheetRevision
        val payload = listOf(environment, profile.name, profile.purpose, profile.avatar, profile.color, profile.avatarImageUrl, profile.modelId, profile.avatarCrop)
        val requestId = lastCreate?.takeIf { it.first == payload }?.second ?: java.util.UUID.randomUUID().toString()
        lastCreate = payload to requestId
        scope.launch {
            try {
            val created = if (profile.color == null && profile.avatarImageUrl == null && profile.modelId == null && profile.avatarCrop == null)
                service.createBot(environment, profile.name, profile.purpose, profile.avatar, requestId)
            else service.createBotWithProfile(environment, profile, requestId)
            when (val result = created) {
                is CoreValueResult.Failure -> if (sheetAtTap == sheetRevision) sheetError = result.message
                is CoreValueResult.Success -> if (sheetAtTap == sheetRevision) {
                    newBotOn = null
                    if (onBotsTab && appIsActive() && routeAtTap == navigationRevision && selectionAtTap == selectionRevision &&
                        service.botRoster.value.environmentId == newBotOrigin &&
                        client.workspace.value.hosts.any { it.id == environment && it.isOnline && !it.authExpired }) {
                        if (newBotOrigin == environment) {
                            // S3-06: pass explicit `environment` (never null) so secondary paired computers open the right machine.
                            if (canOpenBot()) onOpenBot(result.value.id, environment)
                        } else if (canOpenThread()) onOpenThread(environment, result.value.sessionThreadId)
                    }
                }
            }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (error: Exception) { if (sheetAtTap == sheetRevision) sheetError = error.message ?: "Couldn't create a bot. Try again." }
            finally { if (sheetAtTap == sheetRevision) creating = false }
        }
    }
}
