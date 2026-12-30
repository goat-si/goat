package si.goat.mobile.features.settings

import android.content.Context
import android.content.ContextWrapper
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.openWebPage
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.features.settings.diagnostics.CompositeSettingsCrashLogSource
import si.goat.mobile.core.i18n.AndroidSettingsAppLocaleStore
import si.goat.mobile.features.settings.about.AssetLicenseManifestSource
import si.goat.mobile.features.settings.memory.InMemoryUndoNoticeStore
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRoutes
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsScreen
import si.goat.mobile.features.settings.machines.SettingsEnvironmentDetailScreen
import si.goat.mobile.features.settings.machines.SettingsHubScreen
import si.goat.mobile.features.settings.about.SettingsLegalScreen
import si.goat.mobile.features.settings.about.SettingsLicenseScreen
import si.goat.mobile.features.settings.about.SettingsOpenSourceLicensesScreen
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskBranchScreen
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskEditScreen
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskModelScreen
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskNewScreen
import si.goat.mobile.features.settings.diagnostics.ObservableSettingsStreamDiagnosticsSource
import si.goat.mobile.features.settings.pages.SettingsSubScreen
import si.goat.mobile.features.settings.diagnostics.SettingsThreadStreamDiagnosticsRegistry
import si.goat.mobile.features.settings.memory.SharedPreferencesMemoryUndoNoticeStore
import si.goat.mobile.features.settings.pages.page
import si.goat.mobile.features.settings.pages.settingsAppThemeStore
import si.goat.mobile.features.settings.notifications.settingsLockScreenStore
import si.goat.mobile.features.settings.pages.threads
import si.goat.mobile.features.settings.secretproviders.SecretProvidersScreen

/**
 * Registers the Settings list and its pages (RN Stack.tsx:288-516). The account menu and the rail open them
 * (lane A1); a page whose screen is not built yet stays unregistered, so nothing links to it.
 */
fun GoatDestinationRegistry.registerSettingsSuite(coreClient: GoatCoreClient) {
    register(GoatRouteName.Settings) {
        val actions = rememberSettingsActions()
        SettingsHubScreen(viewModel = rememberSettingsSuiteViewModel(coreClient), actions = actions)
    }
    SettingsRoute.entries.filter { it in REGISTERED_PAGES }.forEach { page ->
        register(SettingsSuiteRoutes.nameOf(page)) { goatRoute ->
            val workspace by coreClient.workspace.collectAsStateWithLifecycle()
            SettingsSubScreen(
                viewModel = rememberSettingsSuiteViewModel(coreClient),
                route = page,
                actions = rememberSettingsActions(),
                environmentId = SettingsSuiteRoutes.environmentIdOf(goatRoute),
                waitingCount = workspace.needsYouCount,
            )
        }
    }
    register(GoatRouteName.SettingsProjectGrouping) {
        SettingsSubScreen(
            viewModel = rememberSettingsSuiteViewModel(coreClient),
            route = SettingsRoute.PROJECT_GROUPING,
            actions = rememberSettingsActions(),
        )
    }
    register(GoatRouteName.SettingsDiagnostics) {
        val context = LocalContext.current
        val liveStreams = remember(coreClient) {
            object : ObservableSettingsStreamDiagnosticsSource {
                override val linesFlow = SettingsThreadStreamDiagnosticsRegistry.linesFlow
                override fun lines(): List<String> {
                    SettingsThreadStreamDiagnosticsRegistry.recordWorkspaceThreads(coreClient.workspace.value.threads)
                    return SettingsThreadStreamDiagnosticsRegistry.lines()
                }
            }
        }
        SettingsDiagnosticsScreen(
            crashes = remember(context) { CompositeSettingsCrashLogSource.forContext(context.applicationContext) },
            streams = liveStreams,
            version = BuildConfig.VERSION_NAME,
            build = BuildConfig.VERSION_CODE.toString(),
            actions = rememberSettingsActions(),
        )
    }
    register(GoatRouteName.SettingsLegal) {
        SettingsLegalScreen(actions = rememberSettingsActions())
    }
    register(GoatRouteName.SettingsOpenSourceLicenses) {
        val context = LocalContext.current
        SettingsOpenSourceLicensesScreen(
            manifestSource = remember(context) { AssetLicenseManifestSource(context.applicationContext) },
            actions = rememberSettingsActions(),
        )
    }
    register(GoatRouteName.SettingsOpenSourceLicense) { route ->
        val context = LocalContext.current
        val entryKey = (route as GoatRoute.SettingsOpenSourceLicense).entryKey
        SettingsLicenseScreen(
            entryKey = entryKey,
            manifestSource = remember(context) { AssetLicenseManifestSource(context.applicationContext) },
            actions = rememberSettingsActions(),
        )
    }
    register(GoatRouteName.SettingsEnvironmentDetail) { route ->
        val detailRoute = route as GoatRoute.SettingsEnvironmentDetail
        SettingsEnvironmentDetailScreen(
            environmentId = detailRoute.environmentId,
            coreClient = coreClient,
            actions = rememberSettingsActions(),
        )
    }
    register(GoatRouteName.SettingsSecretProviders) { route ->
        SecretProvidersScreen(SettingsSuiteRoutes.environmentIdOf(route).orEmpty(), coreClient, rememberSettingsActions())
    }
    register(GoatRouteName.SettingsScheduledTaskNew) { route ->
        SettingsScheduledTaskNewScreen(
            environmentId = SettingsSuiteRoutes.environmentIdOf(route),
            coreClient = coreClient,
            actions = rememberSettingsActions(),
        )
    }
    register(GoatRouteName.SettingsScheduledTaskEdit) { route ->
        SettingsScheduledTaskEditScreen(
            taskId = ScheduledTaskRoutes.taskIdOf(route),
            environmentId = SettingsSuiteRoutes.environmentIdOf(route),
            coreClient = coreClient,
            actions = rememberSettingsActions(),
        )
    }
    register(GoatRouteName.SettingsScheduledTaskBranch) {
        SettingsScheduledTaskBranchScreen(
            coreClient = coreClient,
            actions = rememberSettingsActions(),
        )
    }
    register(GoatRouteName.SettingsScheduledTaskModel) {
        SettingsScheduledTaskModelScreen(
            coreClient = coreClient,
            actions = rememberSettingsActions(),
        )
    }
}

/**
 * Pages drawn by the generic page screen. Legal (full-screen modal) and Open source licenses (own screen)
 * register separately above. Lane 12G owns SettingsDecisionInbox and SettingsProjectOverview (coordinator
 * ruling N5-304): their hub rows appear when 12G registers them, through navigator.canOpen.
 */
internal val REGISTERED_PAGES: Set<SettingsRoute> = SettingsRoute.entries.toSet() - setOf(
    SettingsRoute.LEGAL,
    SettingsRoute.OPEN_SOURCE_LICENSES,
    SettingsRoute.DECISION_INBOX,
    SettingsRoute.PROJECT_OVERVIEW,
)

/** Settings actions backed by the running navigator and the system URL handler. */
@Composable
fun rememberSettingsActions(): SettingsActions {
    val navigator = LocalGoatNavigator.current
    val uriHandler = LocalUriHandler.current
    val context = LocalContext.current
    return remember(navigator, uriHandler, context) { settingsActions(navigator) { openWebPage(context, uriHandler, it) } }
}

/** [SettingsActions] for a navigator: a target opens only when the navigator can draw its route. */
fun settingsActions(navigator: GoatNavigator, openUrl: (String) -> Unit): SettingsActions = SettingsActions(
    canOpen = { target ->
        if (target is SettingsTarget.Url || target is SettingsTarget.Inbox) true
        else SettingsSuiteRoutes.goatRoute(target)?.let(navigator::canDraw) == true
    },
    open = { target ->
        when (target) {
            is SettingsTarget.Url -> openUrl(target.url)
            SettingsTarget.Inbox -> navigator.selectTab(WorkspaceTab.INBOX)
            else -> SettingsSuiteRoutes.goatRoute(target)?.let(navigator::navigate)
        }
    },
    back = { navigator.goBack() },
    machineRemoved = navigator::leaveRemovedMachine,
)

/** The one Settings view model of the running core client, shared by the list and every page. */
@Composable
fun rememberSettingsSuiteViewModel(coreClient: GoatCoreClient): SettingsSuiteViewModel {
    val activity = LocalContext.current.findComponentActivity()
    val appContext = activity.applicationContext
    // The navigation host gives each stack entry its own store; the shared model lives in the activity's.
    val holder: SettingsSuiteViewModelHolder = viewModel(viewModelStoreOwner = activity, key = HOLDER_KEY)
    val vm = remember(holder, coreClient) { holder.forClient(coreClient, appContext) }
    DisposableEffect(holder, activity) {
        val weakActivity = java.lang.ref.WeakReference(activity)
        holder.setLegacyLocaleChangedListener { weakActivity.get()?.recreate() }
        onDispose { holder.setLegacyLocaleChangedListener(null) }
    }
    return vm
}

private const val HOLDER_KEY = "goat-settings-suite"

/**
 * Keeps the [SettingsSuiteViewModel] of one core client in a private store. A new client (demo on or off,
 * another host binding) clears the old model, cancelling its work, and builds a new one.
 */
class SettingsSuiteViewModelHolder : ViewModel() {
    private var client: GoatCoreClient? = null
    private var store = ViewModelStore()
    private var current: SettingsSuiteViewModel? = null
    private var localeStore: AndroidSettingsAppLocaleStore? = null

    fun setLegacyLocaleChangedListener(listener: ((SettingsLocale) -> Unit)?) {
        localeStore?.setLegacyLocaleChangedListener(listener)
    }

    fun forClient(
        coreClient: GoatCoreClient,
        appContext: Context? = null,
    ): SettingsSuiteViewModel {
        LiveSettingsSuiteRuntimeBindings.attach(appContext, coreClient)
        current?.takeIf { client === coreClient }?.let { return it }
        store.clear()
        store = ViewModelStore()
        client = coreClient
        val undoStore = appContext?.let(::SharedPreferencesMemoryUndoNoticeStore) ?: InMemoryUndoNoticeStore()
        val createdLocaleStore = appContext?.let(::AndroidSettingsAppLocaleStore)
        localeStore = createdLocaleStore
        val factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST") // The factory builds only SettingsSuiteViewModel for this private store.
            override fun <T : ViewModel> create(modelClass: Class<T>): T = SettingsSuiteViewModel(
                service = coreClient.settingsSuite,
                memoryUndoStore = undoStore,
                appThemeStore = coreClient.settingsAppThemeStore(),
                appLocaleStore = createdLocaleStore,
                lockScreenStore = coreClient.settingsLockScreenStore(),
                workspaceFlow = coreClient.workspace,
            ) as T
        }
        return ViewModelProvider(store, factory)[SettingsSuiteViewModel::class.java].also { current = it }
    }

    override fun onCleared() {
        localeStore?.setLegacyLocaleChangedListener(null)
        localeStore = null
        store.clear()
        current = null
        client = null
    }
}

/** The activity hosting a composition (Compose contexts may be wrapped). */
fun Context.findComponentActivity(): ComponentActivity {
    var context: Context = this
    while (context is ContextWrapper) {
        if (context is ComponentActivity) return context
        context = context.baseContext
    }
    error("Settings screens need a ComponentActivity")
}

/** Typed route of a target, exposed for tests. */
internal fun routeFor(target: SettingsTarget): GoatRoute? = SettingsSuiteRoutes.goatRoute(target)

