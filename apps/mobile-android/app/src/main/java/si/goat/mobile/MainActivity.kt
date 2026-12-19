package si.goat.mobile

import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetCoordinator
import si.goat.mobile.navigation.GoatShellViewModel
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

    /** Navigation state above activity recreation (rotation, system dark mode); it dies with the process like RN's. */
    private val shell: GoatShellViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)

        val app = application as GoatNativeApplication
        val demoClient = DemoLaunch.clientFor(intent, app.coreClient.penChannel)
        activeCoreClient = demoClient ?: app.coreClient
        val client = activeCoreClient
        setContent {
            val preferences by client.preferences.collectAsStateWithLifecycle()
            val darkTheme = when (preferences.themeMode) {
                AppThemeMode.SYSTEM -> isSystemInDarkTheme()
                AppThemeMode.LIGHT -> false
                AppThemeMode.DARK -> true
            }

            val workspaceContent: @Composable () -> Unit = {
                SubscriptionUsageWidgetCoordinator(
                    coreClient = client,
                    preferences = preferences,
                    darkTheme = darkTheme,
                )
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
}
