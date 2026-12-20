package si.goat.mobile

import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.Choreographer
import android.view.View
import androidx.activity.addCallback
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import androidx.core.view.ViewCompat
import androidx.core.view.doOnAttach
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.launch
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.GoatCoreLog
import si.goat.mobile.core.MobileOAuthContract
import si.goat.mobile.core.OAuthCallbackClient
import si.goat.mobile.core.PenChannel
import si.goat.mobile.cutover.AndroidBiometricApprovalAuthorizer
import si.goat.mobile.cutover.BiometricAuthorizationResult
import si.goat.mobile.features.usage.widget.attachSubscriptionUsageWidgetCoordinator
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatShellViewModel
import si.goat.mobile.navigation.open
import si.goat.mobile.ui.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxBiometricOutcome
import si.goat.mobile.ui.workspace.WorkspaceTabViewModelsHolder
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.theme.GoatPaletteTheme
import si.goat.mobile.ui.theme.GoatThemePaletteId
import si.goat.mobile.ui.theme.GoatThemePalettes
import si.goat.mobile.ui.workspace.GoatWorkspaceApp
import si.goat.mobile.ui.workspace.phoneOrientation

class MainActivity : FragmentActivity() {
    /**
     * The core client this activity renders. Always the application's real client, except in
     * debug builds launched with the demo extra (see DemoLaunch in src/debug and src/release).
     */
    internal lateinit var activeCoreClient: GoatCoreClient
        private set

    private val workspace: WorkspaceTabViewModelsHolder by viewModels()
    private lateinit var navigator: GoatNavigator

    /** Navigation state above activity recreation (rotation, system dark mode); it dies with the process like RN's. */
    private val shell: GoatShellViewModel by viewModels()
    internal val navigationState get() = shell.navigation

    /** Holds the debug demo client above activity recreation; always empty in release (no demo launch). */
    private val demoClients: DemoClientHolder by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        installSplashScreen()
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        applyOrientation()
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            // Register first so nested handlers and the workspace tab fallback take priority.
            onBackPressedDispatcher.addCallback(this) {
                if (!moveTaskToBack(true)) {
                    isEnabled = false
                    try {
                        onBackPressedDispatcher.onBackPressed()
                    } finally {
                        isEnabled = true
                    }
                }
            }
        }

        val app = application as GoatNativeApplication
        // The demo client outlives activity recreation (rotation, dark mode) like the application's real client,
        // so screens keep their state and talk to the same data afterwards.
        val demoClient = demoClients.client ?: DemoLaunch.clientFor(intent, PenChannel.fromBuildConfig())
            ?.also { demoClients.client = it }
        activeCoreClient = demoClient ?: app.coreClient
        if (demoClient != null) {
            GoatCoreLog.i("Active core client: PreviewGoatCoreClient (penChannel=${demoClient.penChannel.wireName}, reason=demo_intent_extra)")
        }
        val client = activeCoreClient
        val biometricAuthorizer = createInboxBiometricAuthorizer(AndroidBiometricApprovalAuthorizer(this))
        navigator = workspace.navigator(shell.navigation, client, demoClient != null)
        // RN opens the launch link once per process (App.tsx:231-257, getInitialURL), not again on recreation.
        if (!shell.launchLinkTaken) {
            shell.launchLinkTaken = true
            deliverLink(intent)
        }
        setContent {
            if (demoClient == null) si.goat.mobile.core.RequestPairedPhonePermission(client)
            val clientPreferences by client.preferences.collectAsStateWithLifecycle()
            val preloadedPreferences by app.preferencesStore.preferencesFlow.collectAsStateWithLifecycle()
            val preferences = if (demoClient == null && preloadedPreferences != null) {
                preloadedPreferences!!
            } else {
                clientPreferences
            }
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
                    biometricAuthorizer = biometricAuthorizer,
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
        // The cold orientation change can dispatch the first insets before Compose attaches.
        // Request the actual window geometry after content installation on every creation.
        val contentView = findViewById<View>(android.R.id.content)
        contentView.doOnAttach {
            ViewCompat.requestApplyInsets(it)
        }
        // Defer home-screen widget coordinator attachment off Frame 0 so setContent paints first.
        scheduleAfterFirstFrame(contentView) {
            if (!isDestroyed && !isFinishing) {
                attachSubscriptionUsageWidgetCoordinator(activity = this, coreClient = client)
            }
        }
    }

    private fun scheduleAfterFirstFrame(contentView: View, action: () -> Unit) {
        if (Build.FINGERPRINT.equals("robolectric", ignoreCase = true)) {
            contentView.post(action)
        } else {
            Choreographer.getInstance().postFrameCallback {
                contentView.post(action)
            }
        }
    }

    /** A link delivered to the running app (launchMode singleTask). */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        deliverLink(intent)
    }

    private fun deliverLink(intent: Intent?) {
        if (intent == null || (intent.action != Intent.ACTION_VIEW && intent.action != null)) return
        val url = intent.dataString?.trim() ?: return
        if (url.substringBefore(':').lowercase() !in GoatDeepLink.schemes) return
        val normalized = normalizeNativeDeepLinkUrl(url)
        if (MobileOAuthContract.isOAuthCallbackUrl(normalized)) {
            val oauthClient = activeCoreClient as? OAuthCallbackClient ?: return
            lifecycleScope.launch { oauthClient.handleOAuthCallback(normalized) }
            return
        }
        shell.navigation.deliverLink(normalized)
    }

    internal fun applyDeepLinkToShell(link: GoatDeepLink): Boolean = navigator.open(link)

    override fun onMultiWindowModeChanged(isInMultiWindowMode: Boolean, newConfig: android.content.res.Configuration) {
        super.onMultiWindowModeChanged(isInMultiWindowMode, newConfig)
        applyOrientation()
    }

    /** RN's Android rule (withAndroidTabletOrientation.cjs:13-20): phones portrait, tablets and multi-window free. */
    private fun applyOrientation() {
        requestedOrientation = phoneOrientation(resources.configuration.smallestScreenWidthDp, isInMultiWindowMode)
    }

    companion object {
        internal fun createInboxBiometricAuthorizer(
            delegate: si.goat.mobile.cutover.BiometricApprovalAuthorizer,
        ): InboxBiometricAuthorizer = InboxBiometricAuthorizer { reason ->
            when (
                val outcome = delegate.authorize(
                    title = "Approve request",
                    subtitle = reason.ifBlank { "Authenticate to approve this host request." },
                )
            ) {
                BiometricAuthorizationResult.Authorized -> InboxBiometricOutcome.Authorized
                is BiometricAuthorizationResult.Cancelled -> InboxBiometricOutcome.Cancelled
                is BiometricAuthorizationResult.Unavailable -> InboxBiometricOutcome.Unavailable(outcome.reason)
            }
        }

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
