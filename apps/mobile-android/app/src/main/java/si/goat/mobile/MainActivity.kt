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
import si.goat.mobile.features.usage.widget.attachSubscriptionUsageWidgetCoordinator
import si.goat.mobile.navigation.GoatShellViewModel
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.theme.GoatPaletteTheme
import si.goat.mobile.ui.theme.GoatThemePaletteId
import si.goat.mobile.ui.theme.GoatThemePalettes
import si.goat.mobile.ui.workspace.GoatWorkspaceApp
import si.goat.mobile.ui.workspace.phoneOrientation

class MainActivity : ComponentActivity() {
    /**
     * The core client this activity renders. Always the application's real client, except in
     * debug builds launched with the demo extra (see DemoLaunch in src/debug and src/release).
     */
    internal lateinit var activeCoreClient: GoatCoreClient
        private set

    /** Navigation state above activity recreation (rotation, system dark mode); it dies with the process like RN's. */
    private val shell: GoatShellViewModel by viewModels()

    /** Holds the debug demo client above activity recreation; always empty in release (no demo launch). */
    private val demoClients: DemoClientHolder by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        applyOrientation()

        val app = application as GoatNativeApplication
        // The demo client outlives activity recreation (rotation, dark mode) like the application's real client,
        // so screens keep their state and talk to the same data afterwards.
        val demoClient = demoClients.client ?: DemoLaunch.clientFor(intent, app.coreClient.penChannel)
            ?.also { demoClients.client = it }
        activeCoreClient = demoClient ?: app.coreClient
        val client = activeCoreClient
        attachSubscriptionUsageWidgetCoordinator(activity = this, coreClient = client)
        // RN opens the launch link once per process (App.tsx:231-257, getInitialURL), not again on recreation.
        if (!shell.launchLinkTaken) {
            shell.launchLinkTaken = true
            intent?.dataString?.let(shell.navigation::deliverLink)
        }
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

    /** A link delivered to the running app (launchMode singleTask). */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        intent.dataString?.let(shell.navigation::deliverLink)
    }

    override fun onMultiWindowModeChanged(isInMultiWindowMode: Boolean, newConfig: android.content.res.Configuration) {
        super.onMultiWindowModeChanged(isInMultiWindowMode, newConfig)
        applyOrientation()
    }

    /** RN's Android rule (withAndroidTabletOrientation.cjs:13-20): phones portrait, tablets and multi-window free. */
    private fun applyOrientation() {
        requestedOrientation = phoneOrientation(resources.configuration.smallestScreenWidthDp, isInMultiWindowMode)
    }
}

/** The debug demo client of one activity task, kept across configuration changes. */
class DemoClientHolder : ViewModel() {
    var client: GoatCoreClient? = null
}
