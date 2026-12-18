package si.goat.mobile

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.workspace.GoatWorkspaceApp

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)

        val app = application as GoatNativeApplication
        setContent {
            // Default launch remains honest UnboundGoatCoreClient until M3-INT links live UniFFI.
            // PreviewGoatCoreClient is strictly opt-in via explicit Preview/Demo mode toggle.
            var usePreviewDemo by remember { mutableStateOf(false) }
            val previewClient = remember(app.coreClient.penChannel) {
                PreviewGoatCoreClient(penChannel = app.coreClient.penChannel)
            }
            val activeClient = if (usePreviewDemo) previewClient else app.coreClient
            val preferences by activeClient.preferences.collectAsStateWithLifecycle()
            val darkTheme = when (preferences.themeMode) {
                AppThemeMode.SYSTEM -> isSystemInDarkTheme()
                AppThemeMode.LIGHT -> false
                AppThemeMode.DARK -> true
            }

            GoatNativeTheme(
                darkTheme = darkTheme,
                dynamicColor = preferences.dynamicColorEnabled,
            ) {
                GoatWorkspaceApp(
                    coreClient = activeClient,
                    cutoverStateFlow = app.cutoverMigrationState,
                    onRetryCutover = { app.retryLegacySecureStoreMigration() },
                    isPreviewDemoActive = usePreviewDemo,
                    onTogglePreviewDemo = { usePreviewDemo = !usePreviewDemo },
                )
            }
        }
    }
}
