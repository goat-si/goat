package si.goat.mobile.features.goatbotfull

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.settingssuite.findComponentActivity
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Registers RN's GoatBot route (Stack.tsx:815; opened from BotsTabScreen.tsx:495-511 and the bot list):
 * the chat of GOAT, or of a member bot when the route carries its id.
 */
fun GoatDestinationRegistry.registerGoatBot(coreClient: GoatCoreClient) {
    register(GoatRouteName.GoatBot) { route ->
        val bot = route as GoatRoute.GoatBot
        val navigator = LocalGoatNavigator.current
        GoatBotChatScreen(
            viewModel = rememberGoatBotViewModel(coreClient, bot.botId, bot.rosterEnvironmentId),
            onBack = { navigator.goBack() },
            // Artifact rows open RN ArtifactViewer (Stack.tsx:667); they are inert until that screen registers.
            onOpenArtifact = if (navigator.canOpen(GoatRouteName.ArtifactViewer)) {
                { _, _ -> navigator.push(GoatRoute.ArtifactViewer()) }
            } else {
                null
            },
        )
    }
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

