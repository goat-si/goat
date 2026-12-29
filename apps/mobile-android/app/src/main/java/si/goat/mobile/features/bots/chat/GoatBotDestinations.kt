package si.goat.mobile.features.bots.chat

import android.content.Context
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.botApprovalCopy
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.core.storage.AndroidBiometricApprovalAuthorizer
import si.goat.mobile.core.storage.BiometricAuthorizationResult
import si.goat.mobile.core.transport.FleetPreferences
import si.goat.mobile.features.liveview.overlay.wave11fDictationTranscriber
import si.goat.mobile.features.liveview.overlay.wave11fServicesFor
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.genui.card.genUiWorkspaceRelativePathOrNull
import si.goat.mobile.features.richcontent.markdown.fileRoutePathSegments
import si.goat.mobile.features.settings.FailClosedM4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricOutcome
import si.goat.mobile.features.settings.findComponentActivity
import si.goat.mobile.features.threads.detail.CrossThreadBot
import si.goat.mobile.navigation.BotChatTarget
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.proactive.BotBriefingHiddenItems
import si.goat.mobile.features.bots.tab.LocalBotPinSwitch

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
        val appContext = LocalContext.current.applicationContext
        remember(appContext) {
            val preferences = FleetPreferences(appContext.getSharedPreferences("goat2_bot_visits", Context.MODE_PRIVATE))
            GoatBotVisitStore.attachStore(preferences)
            BotBriefingHiddenItems.attachStore(preferences)
            true
        }
        val viewModel = rememberGoatBotViewModel(coreClient, bot.botId, bot.rosterEnvironmentId)
        val snapshot = viewModel.uiState.collectAsStateWithLifecycle().value.snapshot
        GoatBotOpenRequestEffect(navigator, bot, viewModel, snapshot)
        val environmentId = snapshot?.environmentId
        val liveVoiceEntry = rememberGoatBotLiveVoiceEntry(
            coreClient = coreClient,
            environmentId = environmentId,
            threadId = snapshot?.activeThreadId,
            botId = snapshot?.botId,
            title = snapshot?.botName?.takeIf { it.isNotBlank() } ?: "GOAT Bot",
        )
        val canOpenSettingsGoatBot = navigator.canOpen(GoatRouteName.SettingsGoatBot)
        val customizeTarget = GoatBotHomeTargets.customizeTarget(snapshot, canOpenSettingsGoatBot)
        val pairTarget = GoatBotHomeTargets.pairComputerTarget(
            navigator.canOpen(GoatRouteName.SettingsEnvironmentNew),
        )
        val richHost = coreClient as? GoatRichContentHost
        val richScope = remember(richHost, environmentId, snapshot?.activeThreadId, snapshot?.machineName, snapshot?.isOnline, navigator, viewModel) {
            richHost?.let { host -> goatBotRichContentScope(host, snapshot, navigator, viewModel) }
        }
        val openPeerBot = remember(navigator) { botChatOpener(navigator) }
        val activity = LocalContext.current.findComponentActivity()
        val botsTab = remember(activity, coreClient) { activity?.let { ViewModelProvider(it)[WorkspaceTabViewModelsHolder::class.java].botsTab(coreClient) } }
        // Read here, so the switch follows a new roster too.
        (coreClient as? GoatBotRosterClient)?.botRoster?.collectAsStateWithLifecycle()?.value
        // The route names the computer whose list showed the bot. A Hub can answer for it from another one.
        val pinSwitch = botsTab?.pinSwitch(snapshot?.botId, bot.rosterEnvironmentId ?: environmentId)
        CompositionLocalProvider(LocalOpenPeerBot provides openPeerBot, LocalBotPinSwitch provides pinSwitch) {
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
                onCustomize = customizeTarget?.let { target -> { openGoatBotHomeTarget(navigator, target) } },
                onPairComputer = pairTarget?.let { target -> { openGoatBotHomeTarget(navigator, target) } },
                onManageComputers = if (navigator.canOpen(GoatRouteName.SettingsEnvironments)) {
                    {
                        GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironments)?.let { page ->
                            navigator.push(page)
                        }
                    }
                } else null,
                onOpenChannels = if (navigator.canOpen(GoatRouteName.SettingsChannels)) {
                    { GoatRoute.settingsPageRoute(GoatRouteName.SettingsChannels)?.let(navigator::push) }
                } else null,
                canOpenThread = { envId, threadId ->
                    GoatBotHomeTargets.threadRoute(envId, threadId, navigator::canDraw) != null
                },
                onOpenThread = { envId, threadId ->
                    GoatBotHomeTargets.threadRoute(envId, threadId, navigator::canDraw)?.let { route ->
                        openGoatBotHomeTarget(navigator, GoatBotHomeActionTarget.OpenThread(route))
                    }
                },
                useAmbientNavigator = true,
                richContentScope = richScope,
                voiceTranscriber = remember(coreClient) {
                    wave11fDictationTranscriber(coreClient, wave11fServicesFor(coreClient))
                },
                liveVoiceEntry = liveVoiceEntry,
                presenceClient = coreClient as? ClientPresenceClient,
                approvalAuthorizer = rememberGoatBotBiometricAuthorizer(),
            )
        }
    }
}

/** Opens a bot's own chat, or its conversation elsewhere, over the screen that names it, so Back returns there. Null when this app has no bot chat. */
internal fun botChatOpener(navigator: GoatNavigator): ((CrossThreadBot) -> Unit)? =
    if (navigator.canOpen(GoatRouteName.GoatBot)) {
        { bot ->
            val thread = bot.chatThreadId?.takeIf { !bot.opensInBotChat }
            if (thread != null && bot.environmentId != null) {
                navigator.push(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(bot.environmentId, thread))))
            } else {
                navigator.openBotChat(BotChatTarget(bot.botId, bot.environmentId, bot.chatThreadId, bot.entry.isMain))
            }
        }
    } else {
        null
    }

/** Rich content callbacks of one bot chat (RN `GoatBotTimelineRow.tsx:136-161`); null callbacks hide their actions. */
internal fun goatBotRichContentScope(
    host: GoatRichContentHost,
    snapshot: GoatBotFullSnapshot?,
    navigator: GoatNavigator,
    viewModel: GoatBotFullViewModel,
): RichContentScope {
    val env = snapshot?.environmentId.orEmpty()
    val tid = snapshot?.activeThreadId.orEmpty()
    val online = snapshot?.isOnline == true
    val openFile: ((String, Int?) -> Unit)? = if (online && env.isNotBlank() && tid.isNotBlank() && navigator.canOpen(GoatRouteName.ThreadFile)) {
        open@{ path, line ->
            val relative = genUiWorkspaceRelativePathOrNull(path) ?: return@open
            val fileRoute = GoatRoute.ThreadFile(
                scope = GoatFilesScope(environmentId = env, threadId = tid),
                path = fileRoutePathSegments(relative),
                line = line,
            )
            if (navigator.canDraw(fileRoute)) navigator.navigate(fileRoute)
        }
    } else null
    return RichContentScope(
        host = host,
        environmentId = env,
        threadId = tid,
        machineLabel = snapshot?.machineName.orEmpty(),
        canOperateHost = online && env.isNotBlank(),
        onVisualFollowUp = if (online) { prompt, _ ->
            if (si.goat.mobile.features.secrets.ComposerSecretScanner.detect(prompt).isEmpty()) {
                viewModel.sendFollowUp(prompt)
            }
        } else null,
        onGenUiOpenFile = openFile,
        onGenUiFollowUp = if (online) { text ->
            if (si.goat.mobile.features.secrets.ComposerSecretScanner.detect(text).isEmpty()) {
                viewModel.sendFollowUp(text)
            }
        } else null,
        onGenUiComposerPrefill = { draft -> viewModel.tryApplyDraft(draft, showOccupiedAlert = true) },
    )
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
        // Push over the originating Bot Chat so < Back and system Back return to the Bot Chat cleanly.
        if (!navigator.canDraw(target.route)) false else navigator.push(target.route)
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
    val biometricAuthorizer = rememberGoatBotBiometricAuthorizer()
    return remember(holder, coreClient, botId, rosterEnvironmentId, biometricAuthorizer) {
        holder.forBot(coreClient, botId, rosterEnvironmentId, biometricAuthorizer)
    }
}

/** The device's biometric check for approvals, in the phone's language; fails closed when the activity cannot show it. */
@Composable
private fun rememberGoatBotBiometricAuthorizer(): M4CBiometricAuthorizer {
    val activity = LocalContext.current.findComponentActivity()
    val title = stringResource(R.string.l10n_bio_approve_action)
    val copy = botApprovalCopy()
    return remember(activity, title, copy) {
        val fragmentActivity = activity as? FragmentActivity
        if (fragmentActivity != null) {
            val nativeAuth = AndroidBiometricApprovalAuthorizer(fragmentActivity)
            M4CBiometricAuthorizer { reason ->
                when (val outcome = nativeAuth.authorize(title, copy(reason))) {
                    BiometricAuthorizationResult.Authorized -> M4CBiometricOutcome.Authorized
                    is BiometricAuthorizationResult.Cancelled -> M4CBiometricOutcome.Cancelled
                    is BiometricAuthorizationResult.Unavailable -> M4CBiometricOutcome.Unavailable(outcome.reason)
                }
            }
        } else {
            FailClosedM4CBiometricAuthorizer()
        }
    }
}

/**
 * One store per bot of the current core client. A new client clears every bot's model, cancelling its work.
 * Holds a live delegating [M4CBiometricAuthorizer] reference so Activity recreation (rotation / theme switch)
 * always delegates biometric prompts to the currently attached [FragmentActivity].
 */
class GoatBotViewModelHolder : ViewModel() {
    private var client: GoatCoreClient? = null
    private val stores = HashMap<Pair<String?, String?>, ViewModelStore>()
    private val activeAuthorizer = java.util.concurrent.atomic.AtomicReference<M4CBiometricAuthorizer>(
        FailClosedM4CBiometricAuthorizer(),
    )
    private val delegatingAuthorizer = M4CBiometricAuthorizer { reason ->
        activeAuthorizer.get().authorize(reason)
    }

    fun forBot(
        coreClient: GoatCoreClient,
        botId: String?,
        rosterEnvironmentId: String?,
        biometricAuthorizer: M4CBiometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
    ): GoatBotFullViewModel {
        activeAuthorizer.set(biometricAuthorizer)
        if (client !== coreClient) {
            clearAll()
            client = coreClient
        }
        val store = stores.getOrPut(botId to rosterEnvironmentId) { ViewModelStore() }
        val factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST") // This private store holds only GoatBotFullViewModel.
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                GoatBotFullViewModel(
                    service = coreClient.goatBotFull(botId, rosterEnvironmentId),
                    biometricAuthorizer = delegatingAuthorizer,
                    queueCalls = goatBotQueueCalls(coreClient),
                    draftStore = GoatBotDrafts.storeFor(coreClient),
                ) as T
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
        activeAuthorizer.set(FailClosedM4CBiometricAuthorizer())
    }
}

