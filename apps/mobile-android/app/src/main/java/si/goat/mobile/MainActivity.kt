package si.goat.mobile

import android.content.Intent
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.GoatCoreLog
import si.goat.mobile.features.usage.widget.attachSubscriptionUsageWidgetCoordinator
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatShellViewModel
import si.goat.mobile.navigation.pairingParams
import si.goat.mobile.navigation.withPairingParams
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.theme.GoatPaletteTheme
import si.goat.mobile.ui.theme.GoatThemePaletteId
import si.goat.mobile.ui.theme.GoatThemePalettes
import si.goat.mobile.ui.workspace.GoatWorkspaceApp

class MainActivity : ComponentActivity() {
    /**
     * The core client this activity renders. Always the application's real client, except in
     * debug builds launched with the demo extra (see DemoLaunch in src/debug and src/release).
     */
    internal lateinit var activeCoreClient: GoatCoreClient
        private set

    private var isDemoSession: Boolean = false
    private var lastHandledDeepLinkUri: String? = null
    private var linkDeliveryCounter: Int = 0

    /** Navigation state above activity recreation (rotation, system dark mode); it dies with the process like RN's. */
    private val shell: GoatShellViewModel by viewModels()

    /** Holds the debug demo client above activity recreation; always empty in release (no demo launch). */
    private val demoClients: DemoClientHolder by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        lastHandledDeepLinkUri = savedInstanceState?.getString(STATE_LAST_HANDLED_PAIRING_URI)

        val app = application as GoatNativeApplication
        // The demo client outlives activity recreation (rotation, dark mode) like the application's real client,
        // so screens keep their state and talk to the same data afterwards.
        val demoClient = demoClients.client ?: DemoLaunch.clientFor(intent, app.coreClient.penChannel)
            ?.also { demoClients.client = it }
        isDemoSession = demoClient != null
        activeCoreClient = demoClient ?: app.coreClient
        if (demoClient != null) {
            GoatCoreLog.i("Active core client: PreviewGoatCoreClient (penChannel=${demoClient.penChannel.wireName}, reason=demo_intent_extra)")
        }
        val client = activeCoreClient
        handleIncomingDeepLinkIntent(intent)
        attachSubscriptionUsageWidgetCoordinator(activity = this, coreClient = client)
        setContent {
            val preferences by client.preferences.collectAsStateWithLifecycle()
            val darkTheme = when (preferences.themeMode) {
                AppThemeMode.SYSTEM -> isSystemInDarkTheme()
                AppThemeMode.LIGHT -> false
                AppThemeMode.DARK -> true
            }

            val workspaceContent: @Composable () -> Unit = {
                GoatWorkspaceApp(
                    coreClient = client,
                    cutoverStateFlow = app.cutoverMigrationState,
                    onRetryCutover = { app.retryLegacySecureStoreMigration() },
                    isPreviewDemoActive = demoClient != null,
                    // RN has no in-app demo switch, so the Library and Pairing toggle stays hidden.
                    onTogglePreviewDemo = null,
                    navigation = shell.navigation,
                )
            }
            val resolvedPaletteId = GoatThemePalettes.resolve(preferences.activeThemeId(darkTheme)).id
            when {
                preferences.isMaterialYouActive(darkTheme, Build.VERSION.SDK_INT) -> {
                    GoatNativeTheme(
                        darkTheme = darkTheme,
                        dynamicColor = true,
                        content = workspaceContent,
                    )
                }
                resolvedPaletteId == GoatThemePaletteId.STOCK -> {
                    GoatNativeTheme(
                        darkTheme = darkTheme,
                        dynamicColor = false,
                        content = workspaceContent,
                    )
                }
                else -> {
                    GoatPaletteTheme(
                        paletteId = resolvedPaletteId,
                        darkTheme = darkTheme,
                        content = workspaceContent,
                    )
                }
            }
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        lastHandledDeepLinkUri?.let { outState.putString(STATE_LAST_HANDLED_PAIRING_URI, it) }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingDeepLinkIntent(intent)
    }

    private fun handleIncomingDeepLinkIntent(incoming: Intent?) {
        if (isDemoSession) return
        if (incoming?.action != Intent.ACTION_VIEW) return
        if (incoming.getBooleanExtra(EXTRA_PAIRING_INTENT_CONSUMED, false)) return
        val rawUri = incoming.data?.toString()?.trim().orEmpty()
        if (rawUri.isEmpty() || rawUri == lastHandledDeepLinkUri) return
        val normalized = normalizeNativeDeepLinkUrl(rawUri)
        val parsed = GoatDeepLink.parse(normalized) ?: return

        lastHandledDeepLinkUri = rawUri
        incoming.putExtra(EXTRA_PAIRING_INTENT_CONSUMED, true)
        applyDeepLinkToShell(parsed)
    }

    private fun applyDeepLinkToShell(link: GoatDeepLink) {
        val nav = shell.navigation
        val linkedRoute = when (link) {
            is GoatDeepLink.Route -> link.route
            is GoatDeepLink.SettingsPage -> link.page
            is GoatDeepLink.Detail -> link.route
            is GoatDeepLink.Tab -> {
                nav.setStack(emptyList())
                nav.selectedTab = link.tab
                return
            }
            is GoatDeepLink.Draft, GoatDeepLink.SettingsTab -> return
        }
        val top = nav.stack.lastOrNull()
        if (top != null && top.route.name in GoatDeepLink.PAIRING_ROUTES && linkedRoute.name in GoatDeepLink.PAIRING_ROUTES) {
            linkDeliveryCounter += 1
            val params = GoatRouteParams(linkedRoute.pairingParams().values + ("linkDelivery" to linkDeliveryCounter.toString()))
            nav.setStack(nav.stack.dropLast(1) + top.copy(route = top.route.withPairingParams(params)))
        } else {
            nav.setStack(nav.stack + nav.entry(linkedRoute))
        }
    }

    companion object {
        private const val EXTRA_PAIRING_INTENT_CONSUMED = "si.goat.mobile.PAIRING_INTENT_CONSUMED"
        private const val STATE_LAST_HANDLED_PAIRING_URI = "si.goat.mobile.LAST_HANDLED_PAIRING_URI"

        /** Normalizes native build schemes (`goat2-native-dev://`, `goat2-native-preview://`, `goat2-native://`) to RN schemes for [GoatDeepLink.parse]. */
        internal fun normalizeNativeDeepLinkUrl(rawUri: String): String = when {
            rawUri.startsWith("goat2-native-dev://", ignoreCase = true) ->
                "goat2-dev://" + rawUri.substring("goat2-native-dev://".length)
            rawUri.startsWith("goat2-native-preview://", ignoreCase = true) ->
                "goat2-preview://" + rawUri.substring("goat2-native-preview://".length)
            rawUri.startsWith("goat2-native://", ignoreCase = true) ->
                "goat2://" + rawUri.substring("goat2-native://".length)
            else -> rawUri
        }
    }
}

/** The debug demo client of one activity task, kept across configuration changes. */
class DemoClientHolder : ViewModel() {
    var client: GoatCoreClient? = null
}
