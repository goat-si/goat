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
            // PreviewGoatCoreClient is allocated lazily ONLY upon explicit user opt-in.
            var usePreviewDemo by remember { mutableStateOf(false) }
            var previewClient by remember { mutableStateOf<PreviewGoatCoreClient?>(null) }
            val activeClient = if (usePreviewDemo) {
                previewClient ?: PreviewGoatCoreClient(penChannel = app.coreClient.penChannel).also {
                    previewClient = it
                }
            } else {
                app.coreClient
            }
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
                    onTogglePreviewDemo = {
                        val next = !usePreviewDemo
                        if (next && previewClient == null) {
                            previewClient = PreviewGoatCoreClient(penChannel = app.coreClient.penChannel)
                        }
                        usePreviewDemo = next
                    },
                )
            }
        }
    }
}
