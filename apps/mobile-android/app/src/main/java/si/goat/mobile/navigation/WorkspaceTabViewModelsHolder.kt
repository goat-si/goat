package si.goat.mobile.navigation

import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.liveview.overlay.wave11fServicesFor
import androidx.lifecycle.ViewModel
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.features.bots.tab.BotsTabState
import si.goat.mobile.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.features.inbox.InboxViewModel
import si.goat.mobile.features.library.memory.LibraryViewModel
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.list.ThreadsTabFilterState
import si.goat.mobile.features.threads.list.ThreadsViewModel

/**
 * The four tab view models, held at shell scope so tab switches and overlays never reset them.
 * Non-default tabs (`threads`, `inbox`, `library`) are constructed lazily on first access so
 * cold start on Bots never instantiates or subscribes unvisited tab ViewModels.
 */
internal class WorkspaceTabViewModels(
    val bots: BotsTabState,
    threadsFactory: () -> ThreadsViewModel,
    inboxFactory: () -> InboxViewModel,
    libraryFactory: (Boolean) -> LibraryViewModel,
    initialPreviewDemoActive: Boolean,
) {
    @Volatile
    private var previewDemoActive: Boolean = initialPreviewDemoActive
    private val threadsLazy = lazy(LazyThreadSafetyMode.SYNCHRONIZED) { threadsFactory() }
    private val inboxLazy = lazy(LazyThreadSafetyMode.SYNCHRONIZED) { inboxFactory() }
    private val libraryLazy = lazy(LazyThreadSafetyMode.SYNCHRONIZED) { libraryFactory(previewDemoActive) }

    val threads: ThreadsViewModel get() = threadsLazy.value
    val inbox: InboxViewModel get() = inboxLazy.value
    val library: LibraryViewModel get() = libraryLazy.value

    internal val isThreadsInitialized: Boolean get() = threadsLazy.isInitialized()
    internal val isInboxInitialized: Boolean get() = inboxLazy.isInitialized()
    internal val isLibraryInitialized: Boolean get() = libraryLazy.isInitialized()

    fun updatePreviewDemoActive(active: Boolean) {
        previewDemoActive = active
        if (libraryLazy.isInitialized()) {
            libraryLazy.value.setPreviewDemoActive(active)
        }
    }
}

/**
 * Keeps the tab view models above activity recreation, so the Threads filter and search survive rotation and a
 * system dark-mode switch (pass-2 U1-37); they die with the process, as RN's tab state does (U1-38). The models
 * run on this holder's scopes, cancelled in [onCleared]. Callbacks into the composition go through fields the
 * shell rebinds on every composition, so a recreated activity never receives calls meant for the old one.
 */
internal class WorkspaceTabViewModelsHolder : ViewModel() {
    private var rootJob: Job? = null
    private var uiScope: CoroutineScope? = null
    private var computeScope: CoroutineScope? = null
    private var client: GoatCoreClient? = null
    private var cutoverFlow: StateFlow<CutoverMigrationState>? = null
    private var models: WorkspaceTabViewModels? = null

    /** The Bots tab's list and pins, so the switch on a bot's own page changes the same pins. */
    fun botsTab(coreClient: GoatCoreClient): BotsTabState? = models?.bots?.takeIf { client === coreClient }

    private var draftClient: GoatCoreClient? = null
    private var drafts: ThreadDraftStore? = null

    /**
     * Unsent thread drafts of this core client, kept above activity recreation (rotation, a theme change) like RN's
     * draft store, which lives for the app session (App.tsx:323; pass-13 N14-308). The real client's drafts are also saved
     * for the next start; the demo client's are not.
     */
    fun draftStore(coreClient: GoatCoreClient): ThreadDraftStore {
        drafts?.takeIf { draftClient === coreClient }?.let { return it }
        draftClient = coreClient
        val store = if (coreClient is PreviewGoatCoreClient) ThreadDraftStore(persistence = null) else ThreadDraftStore.forProcess()
        return store.also { drafts = it }
    }

    private var activeNavigator: GoatNavigator? = null
    private var navigationClient: GoatCoreClient? = null
    private var streamsWindow: AutoCloseable? = null
    private var previewDemo = false

    /** Shared Threads tab filter state so dock FAB reacts to Terminals filter without forcing eager VM init (`S1-02`). */
    val threadsTabFilterState: ThreadsTabFilterState = ThreadsTabFilterState()

    /** Tracks the last opened existing thread ID across the session (`S1-04`). */
    @Volatile
    var lastOpenedThreadId: String? = null

    /** The activity and both layout modes use exactly the same registry and route guards. */
    fun navigator(state: GoatNavigationState, client: GoatCoreClient, demo: Boolean): GoatNavigator {
        activeNavigator?.takeIf { it.state === state && navigationClient === client && previewDemo == demo }?.let { return it }
        val streams = wave11fServicesFor(client)
        if (navigationClient !== client) {
            val before = streamsWindow
            streamsWindow = streams.openWindow()
            before?.close()
        }
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(client, draftStore(client), demo, streams.remoteBrowserSource, streams.devicePreviewSource) {
                lastOpenedThreadId
            }
        }
        navigationClient = client
        previewDemo = demo
        val metadata = (client as? ThreadsListClient)?.threadsListMetadata
        state.botChatOf = { ref -> botChatOf(ref, client.workspace.value, metadata?.value.orEmpty()) }
        return GoatNavigator(state, registry).also {
            it.machineOf = client::pairedMachineId
            activeNavigator = it
        }
    }

    var appIsActive: () -> Boolean = { false }
    var retryCutover: () -> Unit = {}
    var biometricAuthorizer: InboxBiometricAuthorizer? = null

    private var boundFleet: FleetSelectionStore? = null
    private var boundNavigator: GoatNavigator? = null

    fun models(
        coreClient: GoatCoreClient,
        cutoverStateFlow: StateFlow<CutoverMigrationState>,
        isPreviewDemoActive: Boolean,
        navigator: GoatNavigator,
        storage: FleetKeyValueStore,
        fleet: FleetSelectionStore,
    ): WorkspaceTabViewModels {
        models?.takeIf {
            client === coreClient && cutoverFlow === cutoverStateFlow &&
                boundNavigator === navigator && boundFleet?.stateFlow === fleet.stateFlow
        }?.let { return it }
        boundNavigator = navigator
        boundFleet = fleet
        rootJob?.cancel()
        val supervisor = SupervisorJob()
        val mainScope = CoroutineScope(SupervisorJob(supervisor) + Dispatchers.Main.immediate)
        val backgroundScope = CoroutineScope(SupervisorJob(supervisor) + Dispatchers.Default)
        rootJob = supervisor
        uiScope = mainScope
        computeScope = backgroundScope
        client = coreClient
        cutoverFlow = cutoverStateFlow
        return WorkspaceTabViewModels(
            bots = BotsTabState(
                client = coreClient,
                storage = storage,
                scope = mainScope,
                fleet = fleet,
                appIsActive = { appIsActive() },
                canPair = { pairingEntry(navigator) != null },
                onOpenPairing = { pairingEntry(navigator)?.invoke() },
                canOpenBot = { navigator.canOpen(GoatRouteName.GoatBot) },
                onOpenBot = { id, environment -> navigator.selectDetail(GoatRoute.GoatBot(id, environment)) },
                canOpenThread = { navigator.canOpen(GoatRouteName.Thread) },
                onOpenThread = { machine, id ->
                    navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(machine, id))))
                },
            ),
            threadsFactory = {
                ThreadsViewModel(
                    coreClient = coreClient,
                    scope = mainScope,
                    fleetSelectionStore = fleet,
                    filterStore = ThreadsFilterStore(storage),
                    tabFilterState = threadsTabFilterState,
                )
            },
            inboxFactory = {
                InboxViewModel(
                    coreClient = coreClient,
                    scope = mainScope,
                    biometricAuthorizer = { reason ->
                        checkNotNull(biometricAuthorizer) { "No biometric authorizer bound" }.authorizeApproval(reason)
                    },
                    computeDispatcher = Dispatchers.Default,
                )
            },
            libraryFactory = { previewActive ->
                LibraryViewModel(
                    coreClient = coreClient,
                    cutoverStateFlow = cutoverStateFlow,
                    onRetryCutover = { retryCutover() },
                    isPreviewDemoActive = previewActive,
                    scope = backgroundScope,
                    computeDispatcher = Dispatchers.Default,
                )
            },
            initialPreviewDemoActive = isPreviewDemoActive,
        ).also { models = it }
    }

    internal val currentModels: WorkspaceTabViewModels get() = checkNotNull(models)

    override fun onCleared() {
        streamsWindow?.close()
        rootJob?.cancel()
        uiScope?.cancel()
        computeScope?.cancel()
    }
}
