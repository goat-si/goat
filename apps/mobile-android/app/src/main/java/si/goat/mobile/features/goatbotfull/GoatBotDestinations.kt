package si.goat.mobile.features.goatbotfull

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.BotSummary
import si.goat.mobile.core.HostScopedThreadId
import si.goat.mobile.features.settingssuite.findComponentActivity
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.LocalGoatNavigator

// A client without full bot RPCs still exposes the bot's real conversation via BotProfile.sessionThreadId.
internal val BotSummary.scopedSessionId: String?
    get() {
        val host = rosterEnvironmentId?.takeIf { it.isNotBlank() } ?: return null
        val raw = sessionThreadId?.takeIf { it.isNotBlank() } ?: return null
        return HostScopedThreadId.parse(raw, host).takeIf { it.environmentId == host }?.compositeId
    }

internal fun BotSummary.chatAvailable(client: GoatCoreClient): Boolean =
    client.goatBotFull(id, rosterEnvironmentId) !is UnconfiguredGoatBotFullService

internal fun BotSummary.chatRoute() = GoatRoute.GoatBot(id, rosterEnvironmentId)

/**
 * Registers RN's GoatBot route (Stack.tsx:815; opened from BotsTabScreen.tsx:495-511 and the bot list):
 * the chat of GOAT, or of a member bot when the route carries its id.
 */
fun GoatDestinationRegistry.registerGoatBot(coreClient: GoatCoreClient) {
    register(GoatRouteName.GoatBot) { route ->
        val bot = route as GoatRoute.GoatBot
        val navigator = LocalGoatNavigator.current
        val viewModel = rememberGoatBotViewModel(coreClient, bot.botId, bot.rosterEnvironmentId)
        val snapshot = viewModel.uiState.collectAsStateWithLifecycle().value.snapshot
        val environmentId = snapshot?.environmentId
        val canOpenSettingsGoatBot = navigator.canOpen(GoatRouteName.SettingsGoatBot)
        val editTarget = GoatBotHomeTargets.editBotRoute(snapshot, canOpenSettingsGoatBot)
            ?.let { GoatBotHomeActionTarget.OpenSettingsGoatBot(it) }
        val customizeTarget = GoatBotHomeTargets.customizeTarget(snapshot, canOpenSettingsGoatBot)
        val pairTarget = GoatBotHomeTargets.pairComputerTarget(
            navigator.canOpen(GoatRouteName.SettingsEnvironmentNew),
        )
        GoatBotChatScreen(
            viewModel = viewModel,
            onBack = { navigator.goBack() },
            onRoutineEdit = if (navigator.canOpen(GoatRouteName.SettingsScheduledTasks)) {
                {
                    GoatRoute.settingsPageRoute(GoatRouteName.SettingsScheduledTasks)?.let { page ->
                        viewModel.closeHomeSheet()
                        navigator.push(page)
                    }
                }
            } else null,
            // Artifact rows open RN ArtifactViewer (Stack.tsx:667) on the bot's machine; they stay inert until that
            // screen registers or while the machine is unknown (RN returns early, GoatBotNativeFeed.tsx:690-691).
            onOpenArtifact = if (navigator.canOpen(GoatRouteName.ArtifactViewer) && environmentId != null) {
                { artifactId, version ->
                    goatBotArtifactRoute(environmentId, snapshot.machineName, artifactId, version)?.let(navigator::push)
                }
            } else {
                null
            },
            onEditBot = editTarget?.let { target -> { openGoatBotHomeTarget(navigator, target) } },
            onCustomize = customizeTarget?.let { target -> { openGoatBotHomeTarget(navigator, target) } },
            onPairComputer = pairTarget?.let { target -> { openGoatBotHomeTarget(navigator, target) } },
            canOpenThread = { envId, threadId ->
                GoatBotHomeTargets.threadRoute(envId, threadId, navigator::canDraw) != null
            },
            onOpenThread = { envId, threadId ->
                GoatBotHomeTargets.threadRoute(envId, threadId, navigator::canDraw)?.let { route ->
                    openGoatBotHomeTarget(navigator, GoatBotHomeActionTarget.OpenThread(route))
                }
            },
            useAmbientNavigator = true,
        )
    }
}

/**
 * Dispatches a resolved Home target through [navigator] only when its destination is registered.
 * Matches RN `MobileBotWork.tsx:528-548,660,887` & `GoatBotScreen.tsx:244-253,714-716`.
 */
fun openGoatBotHomeTarget(navigator: GoatNavigator, target: GoatBotHomeActionTarget): Boolean = when (target) {
    is GoatBotHomeActionTarget.OpenSettingsGoatBot -> {
        // RN pushes the page over the bot chat so Back returns to it (GoatBotScreen.tsx:702).
        if (!navigator.canOpen(GoatRouteName.SettingsGoatBot)) false else navigator.push(target.route)
    }
    is GoatBotHomeActionTarget.PairComputer -> {
        // RN pushes the pairing route over the bot chat, so Back returns to the chat (GoatBotScreen.tsx:704-716,
        // MobileBotWork.tsx:529); openAddEnvironment would open the Settings list under it.
        if (!navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)) false else navigator.push(target.route)
    }
    is GoatBotHomeActionTarget.OpenThread -> {
        if (!navigator.canDraw(target.route)) false else navigator.selectDetail(target.route)
    }
    GoatBotHomeActionTarget.DraftNewRoutine -> false
}

/**
 * The same params as lane A12's artifactViewerRoute (features/artifacts/ArtifactViewerRoute.kt on #6585), so its
 * parseArtifactViewerRoute reads them whichever lands first.
 * RN `navigate("ArtifactViewer", { environmentId, machineLabel, artifactId, version? })` (GoatBotNativeFeed.tsx:690-698);
 * null without the bot's machine, where RN does nothing.
 */
fun goatBotArtifactRoute(environmentId: String?, machineLabel: String, artifactId: String, version: Int?): GoatRoute? {
    if (environmentId == null) return null
    val values = buildMap {
        put("environmentId", environmentId)
        put("machineLabel", machineLabel)
        put("artifactId", artifactId)
        version?.let { put("version", it.toString()) }
        put("showActions", "false")
    }
    return GoatRoute.ArtifactViewer(GoatRouteParams(values))
}

/** The chat view model of one bot of the running core client, kept while the activity lives. */
@Composable
fun rememberGoatBotViewModel(coreClient: GoatCoreClient, botId: String?, rosterEnvironmentId: String?): GoatBotFullViewModel {
    val activity = LocalContext.current.findComponentActivity()
    val holder: GoatBotViewModelHolder = viewModel(viewModelStoreOwner = activity, key = "goat-bot-chats")
    return remember(holder, coreClient, botId, rosterEnvironmentId) { holder.forBot(coreClient, botId, rosterEnvironmentId) }
}

/**
 * One store per bot of the current core client. A new client clears every bot's model, cancelling its work.
 */
class GoatBotViewModelHolder : ViewModel() {
    private var client: GoatCoreClient? = null
    private val stores = HashMap<Pair<String?, String?>, ViewModelStore>()

    fun forBot(coreClient: GoatCoreClient, botId: String?, rosterEnvironmentId: String?): GoatBotFullViewModel {
        if (client !== coreClient) {
            clearAll()
            client = coreClient
        }
        val store = stores.getOrPut(botId to rosterEnvironmentId) { ViewModelStore() }
        val factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST") // This private store holds only GoatBotFullViewModel.
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                GoatBotFullViewModel(service = coreClient.goatBotFull(botId, rosterEnvironmentId)) as T
        }
        return ViewModelProvider(store, factory)[GoatBotFullViewModel::class.java]
    }

    private fun clearAll() {
        stores.values.forEach(ViewModelStore::clear)
        stores.clear()
    }

    override fun onCleared() {
        clearAll()
        client = null
    }
}

