package si.goat.mobile.app

import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import si.goat.mobile.designsystem.components.ScrollCaptureComposeView
import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle
import android.view.Choreographer
import android.view.View
import android.view.ViewGroup
import java.util.Locale
import androidx.activity.addCallback
import androidx.activity.compose.setContent as setActivityContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import androidx.core.view.ViewCompat
import androidx.core.view.doOnAttach
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.auth.MobileOAuthContract
import si.goat.mobile.core.push.NotificationBadgeSynchronizer
import si.goat.mobile.core.auth.OAuthCallbackClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.storage.AndroidBiometricApprovalAuthorizer
import si.goat.mobile.core.storage.BiometricAuthorizationResult
import si.goat.mobile.core.i18n.AndroidSettingsAppLocaleStore
import si.goat.mobile.designsystem.components.GuardedClipboard
import si.goat.mobile.designsystem.theme.applySystemBarAppearance
import si.goat.mobile.features.notes.NotesOutboxWorkerEffect
import si.goat.mobile.features.settings.appearance.AgentThemeReviewHost
import si.goat.mobile.features.settings.bot.ConnectorOAuthReturns
import si.goat.mobile.features.settings.notifications.PreviewNoticeHost
import si.goat.mobile.features.settings.pages.ComputerThemedApp
import si.goat.mobile.features.usage.widget.attachAgentActivityWidgetCoordinator
import si.goat.mobile.features.usage.widget.attachSubscriptionUsageWidgetCoordinator
import si.goat.mobile.features.voice.VoiceAudioPermissionHost
import si.goat.mobile.features.voice.VoicePermission
import si.goat.mobile.features.voice.live.LiveVoiceCallHost
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatShellViewModel
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.asksUnsavedForm
import si.goat.mobile.navigation.open
import si.goat.mobile.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.features.inbox.InboxBiometricOutcome
import si.goat.mobile.features.threads.detail.ShareIntentIntake
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder
import si.goat.mobile.designsystem.components.GoatHapticEngine
import si.goat.mobile.designsystem.components.LocalGoatHaptics
import si.goat.mobile.designsystem.components.ProvideGoatHaptics
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatPaletteTheme
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.navigation.GoatWorkspaceApp
import si.goat.mobile.navigation.phoneOrientation
import si.goat.mobile.BuildConfig
import si.goat.mobile.DemoLaunch
import si.goat.mobile.features.demo.DemoModeHost
import si.goat.mobile.features.demo.DemoModeSession
import si.goat.mobile.R

class MainActivity : FragmentActivity() {
    /**
     * The core client this activity renders. Always the application's real client, except in
     * debug builds launched with the demo extra (see DemoLaunch in src/debug and src/release).
     */
    internal lateinit var activeCoreClient: GoatCoreClient
        private set

    internal var activeRootHapticEngine: GoatHapticEngine? = null
        private set

    private val workspace: WorkspaceTabViewModelsHolder by viewModels()
    private lateinit var navigator: GoatNavigator

    /** Navigation state above activity recreation (rotation, system dark mode); it dies with the process like RN's. */
    private val shell: GoatShellViewModel by viewModels()
    internal val navigationState get() = shell.navigation

    /** Holds the debug demo client above activity recreation; always empty in release (no demo launch). */
    private val demoClients: DemoClientHolder by viewModels()

    /** The sample world for someone without a computer. It is in memory only and never touches [activeCoreClient]. */
    internal val demoMode: DemoModeSession by viewModels()

    private var legacyLocalePrefs: SharedPreferences? = null
    private val legacyLocaleListener = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
        if (key == AndroidSettingsAppLocaleStore.KEY_LOCALE && Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            recreate()
        }
    }

    private val voicePermissionLock = Any()
    private var pendingVoicePermission: CompletableDeferred<Boolean>? = null
    private var voicePermissionHostHandle: AutoCloseable? = null

    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(wrapLegacyLocaleContext(newBase, Build.VERSION.SDK_INT))
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        installSplashScreen()
        super.onCreate(savedInstanceState)
        si.goat.mobile.features.secrets.SecretIntakeHosts.attach()
        VoiceAudioPermissionHost.setApplicationContext(applicationContext)
        voicePermissionHostHandle = VoiceAudioPermissionHost.registerActivityRequester {
            requestRecordAudioPermission()
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            legacyLocalePrefs = applicationContext
                .getSharedPreferences(AndroidSettingsAppLocaleStore.PREFS_NAME, Context.MODE_PRIVATE)
                .also { it.registerOnSharedPreferenceChangeListener(legacyLocaleListener) }
        }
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
        val biometricAuthorizer = createInboxBiometricAuthorizer(
            AndroidBiometricApprovalAuthorizer(this),
            title = { getString(R.string.l10n_bio_approve_request) },
            fallbackSubtitle = { getString(R.string.l10n_bio_approve_request_subtitle) },
        )
        navigator = workspace.navigator(shell.navigation, client, demoClient != null)
        // RN opens the launch link once per process (App.tsx:231-257, getInitialURL), not again on recreation.
        if (!shell.launchLinkTaken) {
            shell.launchLinkTaken = true
            val restored = savedInstanceState != null
            if (!isRepeatedShare(intent, restored = restored)) {
                deliverLink(intent, skipOAuthCallback = isRepeatedOAuthCallback(intent, restored = restored))
            }
        }
        setContent {
            if (demoClient == null) si.goat.mobile.core.push.RequestPairedPhonePermission(client)
            NotesOutboxWorkerEffect(client)
            val preferences by client.preferences.collectAsStateWithLifecycle()
            val darkTheme = when (preferences.themeMode) {
                AppThemeMode.SYSTEM -> isSystemInDarkTheme()
                AppThemeMode.LIGHT -> false
                AppThemeMode.DARK -> true
            }
            SideEffect { applySystemBarAppearance(darkTheme) }

            val workspaceContent: @Composable () -> Unit = {
                DemoModeHost(demoMode) { ComputerThemedApp(client, preferences, darkTheme) {
                    Box(Modifier.clearFocusOnOutsideTouch()) {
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
                        Column(Modifier.align(Alignment.TopCenter)) {
                            if (demoClient == null) PreviewNoticeHost(client, app.preferencesStore)
                            // Asks about a look an agent just applied, on whatever screen is open.
                            AgentThemeReviewHost(client)
                        }
                        // One live call for the whole app, above the navigation host, so leaving a thread keeps it.
                        LiveVoiceCallHost(onOpenThread = ::openThreadFromCall)
                    }
                } }
            }
            val resolvedPaletteId = GoatThemePalettes.resolve(preferences.activeThemeId(darkTheme)).id
            ProvideGoatHaptics { GuardedClipboard {
                val haptics = LocalGoatHaptics.current
                SideEffect { activeRootHapticEngine = haptics }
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
            } }
        }
        // The cold orientation change can dispatch the first insets before Compose attaches.
        // Request the actual window geometry after content installation on every creation.
        val contentView = findViewById<View>(android.R.id.content)
        contentView.doOnAttach {
            ViewCompat.requestApplyInsets(it)
        }
        // Defer home-screen widget coordinator attachments off Frame 0 so setContent paints first.
        scheduleAfterFirstFrame(contentView) {
            if (!isDestroyed && !isFinishing) {
                attachSubscriptionUsageWidgetCoordinator(activity = this, coreClient = client)
                attachAgentActivityWidgetCoordinator(activity = this, coreClient = client)
            }
        }
        // Keep Android notification badge count synchronized off the main thread while started (PAR-14).
        lifecycleScope.launch {
            lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
                client.workspace
                    .map { it.needsYouCount }
                    .distinctUntilChanged()
                    .collect { count ->
                        withContext(Dispatchers.IO) {
                            NotificationBadgeSynchronizer.sync(applicationContext, count)
                        }
                    }
            }
        }
    }

    internal fun setContent(content: @Composable () -> Unit) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return setActivityContent(content = content)
        // Match ComponentActivity.setContent: replacing the root view loses keyboard focus.
        val root = findViewById<ViewGroup>(android.R.id.content).getChildAt(0)
        if (root is ScrollCaptureComposeView) root.content = content
        else setContentView(ScrollCaptureComposeView(this, content))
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

    private suspend fun requestRecordAudioPermission(): VoicePermission {
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            return VoicePermission(granted = true, canAskAgain = true)
        }
        var shouldLaunch = false
        val deferred = synchronized(voicePermissionLock) {
            pendingVoicePermission ?: CompletableDeferred<Boolean>().also { created ->
                pendingVoicePermission = created
                shouldLaunch = true
            }
        }
        if (shouldLaunch && !isFinishing && !isDestroyed) {
            withContext(Dispatchers.Main.immediate) {
                runCatching {
                    ActivityCompat.requestPermissions(
                        this@MainActivity,
                        arrayOf(Manifest.permission.RECORD_AUDIO),
                        REQUEST_CODE_RECORD_AUDIO,
                    )
                }.onFailure {
                    synchronized(voicePermissionLock) {
                        if (pendingVoicePermission === deferred) pendingVoicePermission = null
                    }
                    deferred.complete(false)
                }
            }
        }
        val granted = runCatching { deferred.await() }.getOrDefault(false)
        val canAskAgain = granted || ActivityCompat.shouldShowRequestPermissionRationale(this, Manifest.permission.RECORD_AUDIO)
        return VoicePermission(granted = granted, canAskAgain = canAskAgain)
    }

    @Deprecated("Overrides FragmentActivity permission callback for RECORD_AUDIO voice dictation.")
    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == REQUEST_CODE_RECORD_AUDIO) {
            val granted = grantResults.isNotEmpty() && grantResults[0] == PackageManager.PERMISSION_GRANTED
            val pending = synchronized(voicePermissionLock) {
                val p = pendingVoicePermission
                pendingVoicePermission = null
                p
            }
            pending?.complete(granted)
        }
    }

    override fun onDestroy() {
        voicePermissionHostHandle?.close()
        voicePermissionHostHandle = null
        synchronized(voicePermissionLock) {
            pendingVoicePermission?.complete(false)
            pendingVoicePermission = null
        }
        legacyLocalePrefs?.unregisterOnSharedPreferenceChangeListener(legacyLocaleListener)
        legacyLocalePrefs = null
        super.onDestroy()
    }

    /** A link delivered to the running app (launchMode singleTop, multi-window safe). */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        // A link or a share is about the real app. Only opening the app again keeps the demo.
        if (intent.action != Intent.ACTION_MAIN || intent.data != null || intent.extras != null) demoMode.exit()
        deliverLink(intent, skipOAuthCallback = isRepeatedOAuthCallback(intent, restored = false))
    }

    private fun deliverLink(intent: Intent?, skipOAuthCallback: Boolean = false) {
        if (intent == null) return
        val action = intent.action
        if (action == Intent.ACTION_SEND || action == Intent.ACTION_SEND_MULTIPLE) {
            val activeThreadRef = ((shell.navigation.stack.lastOrNull()?.route as? GoatRoute.Thread)
                ?.target as? GoatThreadTarget.Existing)
                ?.ref
            val client = activeCoreClient
            val draftStore = workspace.draftStore(client)
            lifecycleScope.launch {
                ShareIntentIntake.routeShareIntentAsync(
                    context = this@MainActivity,
                    intent = intent,
                    activeThreadRef = activeThreadRef,
                    threadKeyResolver = { envId, tid -> client.threadKey(envId, tid) },
                    draftStore = draftStore,
                )
            }
            return
        }
        // Any app can start this activity, also with extras of a class this app does not have. Those cannot be read at all.
        val extras = intent.extras?.takeIf { runCatching { it.keySet() }.isSuccess }
        if (extras != null && extras.getString("kind").equals("dismiss", ignoreCase = true)) {
            val map = buildMap {
                for (key in extras.keySet()) {
                    val v = extras.getString(key) ?: runCatching { extras.get(key)?.toString() }.getOrNull() ?: continue
                    put(key, v)
                }
            }
            PhoneAlertPoster.dismissFromPushData(this, map)
            return
        }
        val rawUrl = intent.dataString?.trim()
            ?: GoatPushMessageHandler.extractDeepLinkFromPushExtras(extras)
            ?: return
        if (action != Intent.ACTION_VIEW && action != Intent.ACTION_MAIN && action != null) return
        val normalized = resolveIncomingDeepLinkUrl(rawUrl) ?: return
        if (ConnectorOAuthReturns.offer(normalized)) return
        if (MobileOAuthContract.isOAuthCallbackUrl(normalized)) {
            if (skipOAuthCallback) return
            val oauthClient = activeCoreClient as? OAuthCallbackClient ?: return
            launchOAuthCallback(oauthClient, normalized)
            return
        }
        shell.navigation.deliverLink(normalized)
    }

    internal fun launchOAuthCallback(oauthClient: OAuthCallbackClient, callbackUrl: String): Job {
        val scope = (application as? GoatNativeApplication)?.appScope ?: PROCESS_OAUTH_SCOPE
        return scope.launch { oauthClient.handleOAuthCallback(callbackUrl) }
    }

    /** A live call's own computer names the thread, whichever machine the lists show. */
    private fun openThreadFromCall(environmentId: String, threadId: String): Boolean =
        navigator.asksUnsavedForm { openThreadFromCall(environmentId, threadId) } || navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(environmentId, threadId))))

    internal fun applyDeepLinkToShell(link: GoatDeepLink): Boolean = navigator.open(link)

    override fun onMultiWindowModeChanged(isInMultiWindowMode: Boolean, newConfig: Configuration) {
        super.onMultiWindowModeChanged(isInMultiWindowMode, newConfig)
        applyOrientation()
    }

    /**
     * The manifest keeps this activity through rotation, folding, resizing, dark mode and text size, as RN does, so typed
     * text stays. Compose reads the new configuration itself. Only a new smallest width can change the orientation rule.
     */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        applyLegacyLocaleDefault(this)
        applyOrientation()
    }

    /** RN's Android rule (withAndroidTabletOrientation.cjs:13-20): phones portrait, tablets and multi-window free. */
    private fun applyOrientation() {
        requestedOrientation = phoneOrientation(resources.configuration.smallestScreenWidthDp, isInMultiWindowMode)
    }

    companion object {
        private const val REQUEST_CODE_RECORD_AUDIO: Int = 0x60A7
        private val PROCESS_OAUTH_SCOPE = CoroutineScope(SupervisorJob() + Dispatchers.IO)

        /** Recents relaunches and activity recreations must never replay a stale OAuth callback intent. */
        internal fun isRepeatedOAuthCallback(intent: Intent?, restored: Boolean): Boolean {
            if (intent == null) return false
            if (!restored && (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) == 0) return false
            val extras = intent.extras?.takeIf { runCatching { it.keySet() }.isSuccess }
            val rawUrl = intent.dataString?.trim()
                ?: GoatPushMessageHandler.extractDeepLinkFromPushExtras(extras)
                ?: return false
            val normalized = resolveIncomingDeepLinkUrl(rawUrl) ?: return false
            return MobileOAuthContract.isOAuthCallbackUrl(normalized)
        }

        /** An activity Android restores, or opens from Recents, still has the share it was started with. That share is on disk. */
        internal fun isRepeatedShare(intent: Intent?, restored: Boolean): Boolean {
            if (intent?.action != Intent.ACTION_SEND && intent?.action != Intent.ACTION_SEND_MULTIPLE) return false
            return restored || intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
        }

        /**
         * Applies the stored per-app locale below Android 13 (`S10-07`). On API 33+,
         * `LocaleManager` handles per-app locales at the OS level and [base] is returned unchanged.
         */
        internal fun wrapLegacyLocaleContext(
            base: Context,
            sdkInt: Int = Build.VERSION.SDK_INT,
        ): Context {
            val locale = applyLegacyLocaleDefault(base, sdkInt) ?: return base
            // Only the language: a copy of the whole configuration would keep the size, dark mode and text size of now.
            val config = Configuration()
            config.fontScale = 0f // Unset. The default is 1, which would override the person's text size.
            config.setLocale(locale)
            return base.createConfigurationContext(config)
        }

        /**
         * Makes the stored language the default of dates and numbers below Android 13, and returns it. Android puts the
         * phone's language back with every configuration change, so the app and the activity both call this again then.
         */
        internal fun applyLegacyLocaleDefault(base: Context, sdkInt: Int = Build.VERSION.SDK_INT): Locale? {
            if (sdkInt >= Build.VERSION_CODES.TIRAMISU) return null
            val storedCode = runCatching {
                base.getSharedPreferences(AndroidSettingsAppLocaleStore.PREFS_NAME, Context.MODE_PRIVATE)
                    .getString(AndroidSettingsAppLocaleStore.KEY_LOCALE, null)
                    ?.trim()
                    ?.takeIf { it.isNotEmpty() && !it.equals("system", ignoreCase = true) }
            }.getOrNull() ?: return null
            return Locale.forLanguageTag(storedCode).also(Locale::setDefault)
        }

        /** [title] and [fallbackSubtitle] are read at each prompt, so the system dialog speaks the app's current language. */
        internal fun createInboxBiometricAuthorizer(
            delegate: si.goat.mobile.core.storage.BiometricApprovalAuthorizer,
            title: () -> String,
            fallbackSubtitle: () -> String,
        ): InboxBiometricAuthorizer = InboxBiometricAuthorizer { reason ->
            when (
                val outcome = delegate.authorize(
                    title = title(),
                    subtitle = reason.ifBlank { fallbackSubtitle() },
                )
            ) {
                BiometricAuthorizationResult.Authorized -> InboxBiometricOutcome.Authorized
                is BiometricAuthorizationResult.Cancelled -> InboxBiometricOutcome.Cancelled
                is BiometricAuthorizationResult.Unavailable -> InboxBiometricOutcome.Unavailable(outcome.reason)
            }
        }

        /**
         * Resolves either an allowlisted custom GOAT scheme URL or an allowlisted `https://` App
         * Link (`U-P0-11`) into a canonical deep-link URL safe for [GoatNavigationState.deliverLink].
         */
        internal fun resolveIncomingDeepLinkUrl(rawUri: String): String? {
            if (rawUri.any(Char::isISOControl)) return null
            val trimmed = rawUri.trim()
            if (trimmed.isEmpty()) return null
            val scheme = trimmed.substringBefore(':', "").lowercase()
            return when {
                scheme in GoatDeepLink.schemes -> normalizeNativeDeepLinkUrl(trimmed)
                scheme == "https" -> GoatDeepLink.normalizeHttpsAppLink(trimmed)
                else -> null
            }
        }

        /** Normalizes native build schemes (`goat2-native-dev://`, `goat2-native-preview://`, `goat2-native://`) to RN schemes for [GoatDeepLink.parse]. */
        internal fun normalizeNativeDeepLinkUrl(
            rawUri: String,
            rnAppScheme: String = BuildConfig.RN_APP_SCHEME,
        ): String = when {
            rawUri.startsWith("goat2-native-dev://", ignoreCase = true) ->
                "goat2-dev://" + rawUri.substring("goat2-native-dev://".length)
            rawUri.startsWith("goat2-native-preview://", ignoreCase = true) ->
                "goat2-preview://" + rawUri.substring("goat2-native-preview://".length)
            rawUri.startsWith("goat2-native://", ignoreCase = true) -> {
                val targetScheme = rnAppScheme.trim().lowercase()
                    .takeIf { it in MobileOAuthContract.ALLOWED_OAUTH_SCHEMES } ?: "goat2"
                "$targetScheme://" + rawUri.substring("goat2-native://".length)
            }
            else -> rawUri
        }
    }
}

/** The debug demo client of one activity task, kept across configuration changes. */
class DemoClientHolder : ViewModel() {
    var client: GoatCoreClient? = null
}
