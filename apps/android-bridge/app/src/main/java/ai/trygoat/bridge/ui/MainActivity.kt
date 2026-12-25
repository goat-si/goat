package ai.trygoat.bridge.ui

import android.Manifest
import android.annotation.SuppressLint
import android.app.AppOpsManager
import android.content.ComponentName
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Process
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import ai.trygoat.bridge.BridgeApplication
import ai.trygoat.bridge.BridgeRuntime
import ai.trygoat.bridge.BuildConfig
import ai.trygoat.bridge.R
import ai.trygoat.bridge.access.AgentPresenceOverlay
import ai.trygoat.bridge.access.DeviceControlAccessibilityService
import ai.trygoat.bridge.access.SensitivePackageGuard
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.diag.ExitCause
import ai.trygoat.bridge.diag.ExitDiagnosis
import ai.trygoat.bridge.notify.NotificationBridgeService
import ai.trygoat.bridge.pairing.PairingLink
import ai.trygoat.bridge.security.SensitiveClipboard
import ai.trygoat.bridge.security.WindowHardening
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Keeps a code while the screen turns. It lives in memory only, because a saved state would be written outside the app. */
class PairingCodes : ViewModel() {
    var pending: PairingLink? = null
    var confirmed: PairingLink? = null
}

class MainActivity : ComponentActivity(), BridgeActions {
    private val runtime: BridgeRuntime get() = (application as BridgeApplication).runtime
    private val preferences by lazy { getSharedPreferences("setup", MODE_PRIVATE) }
    private val askForNotifications = registerForActivityResult(ActivityResultContracts.RequestPermission()) { finishPairing() }
    private val codes: PairingCodes by viewModels()
    private var pending: PairingLink?
        get() = codes.pending
        set(value) {
            codes.pending = value
        }
    private var codeError = false
    private var exit: Pair<ExitCause, Long>? = null
    private var apps: List<ProtectedApp> = emptyList()
    private var shown by mutableStateOf<BridgeUiState?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        WindowHardening.apply(this)
        if (savedInstanceState == null) readLink(intent)
        exit = ExitDiagnosis.latest(this, preferences.getLong("exitSeenUntil", 0), System.currentTimeMillis())
        refresh()
        setContent { BridgeTheme { shown?.let { BridgeScreen(it, this) } } }
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.RESUMED) {
                apps = findApps()
                // Android sends no event for most of these settings, so the checklist looks again every second.
                while (true) {
                    refresh()
                    delay(REFRESH_MS)
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        runtime.isScreenVisible = true
    }

    override fun onPause() {
        runtime.isScreenVisible = false
        super.onPause()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        readLink(intent)
        refresh()
    }

    private fun readLink(intent: Intent) {
        if (intent.action != Intent.ACTION_VIEW) return
        val text = intent.dataString ?: return
        // The code must not stay in the task or come back after a rotation.
        setIntent(Intent(this, javaClass))
        enterCode(text)
    }

    private fun refresh() {
        val control = runtime.control.snapshot()
        val pairing = runtime.pairing
        shown = BridgeUiState(
            setup = SetupState(
                restrictionCleared = isRestrictionCleared(),
                screenControl = runtime.isScreenControlOn,
                notifications = runtime.isNotificationAccessOn,
                batteryExempt = runtime.isBatteryExempt,
                paired = runtime.isReadyToConnect,
            ),
            link = runtime.link.state.value,
            pausedBy = control.pausedBy,
            needsPairing = control.revoked || pairing.isRefused,
            pendingAddress = pending?.displayAddress,
            replacesPairing = runtime.isReadyToConnect,
            codeError = codeError,
            exitCause = exit?.first,
            apps = apps,
            screenCovered = runtime.isScreenCovered.takeIf { AgentPresenceOverlay.COVER_SUPPORTED && runtime.isScreenControlOn },
            volumePause = runtime.pausesWithVolumeKey,
        )
    }

    /** True when Android does not hold this install back, or the person said it is done. */
    private fun isRestrictionCleared(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || preferences.getBoolean("appInfoDone", false)) return true
        val ops = getSystemService(AppOpsManager::class.java)
        // Not every Android version lets an app ask. Then the person confirms the step.
        return runCatching { ops.unsafeCheckOpNoThrow(RESTRICTED_SETTINGS_OP, Process.myUid(), packageName) }
            .getOrNull() == AppOpsManager.MODE_ALLOWED
    }

    private fun findApps(): List<ProtectedApp> {
        val launcher = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val names = packageManager.queryIntentActivities(launcher, 0).map { it.activityInfo.packageName }
        return (names + SensitivePackageGuard.WITHOUT_LAUNCHER).distinct()
            .filterNot(runtime.guard::isAlwaysBlocked)
            .mapNotNull { name ->
                val info = runCatching { packageManager.getApplicationInfo(name, 0) }.getOrNull() ?: return@mapNotNull null
                val label = packageManager.getApplicationLabel(info).toString()
                ProtectedApp(name, label, !runtime.guard.isBlocked(name), runtime.guard.isSensitive(name))
            }
            .sortedBy { it.label.lowercase() }
    }

    override fun openAppInfo() = open(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))

    override fun confirmAppInfo() {
        preferences.edit().putBoolean("appInfoDone", true).apply()
        refresh()
    }

    override fun openScreenControl() {
        val component = ComponentName(this, DeviceControlAccessibilityService::class.java).flattenToString()
        val highlight = Bundle().apply { putString(FRAGMENT_ARGUMENT, component) }
        open(
            Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
                .putExtra(FRAGMENT_ARGUMENT, component)
                .putExtra(":settings:show_fragment_args", highlight),
        )
    }

    override fun openNotificationAccess() {
        val component = ComponentName(this, NotificationBridgeService::class.java).flattenToString()
        val list = Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS).putExtra(FRAGMENT_ARGUMENT, component)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val detail = Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS)
                .putExtra(Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME, component)
            if (runCatching { startActivity(detail) }.isSuccess) return
        }
        open(list)
    }

    @SuppressLint("BatteryLife") // The link has to survive Doze. This is the purpose of the app and the person decides.
    override fun openBatteryExemption() {
        val ask = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.fromParts("package", packageName, null))
        if (runCatching { startActivity(ask) }.isFailure) open(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
    }

    /** Some phones lack one of the settings screens. The general one always exists. */
    private fun open(intent: Intent) {
        if (runCatching { startActivity(intent) }.isFailure) startActivity(Intent(Settings.ACTION_SETTINGS))
    }

    private fun parse(text: String): PairingLink? = PairingLink.parse(text, BuildConfig.ALLOW_LOOPBACK_WS)

    override fun pasteCode() {
        val text = SensitiveClipboard.take(this) { parse(it) != null }
        if (text == null) {
            codeError = true
            refresh()
        } else {
            enterCode(text)
        }
    }

    override fun enterCode(text: String): Boolean {
        val link = parse(text)
        pending = link
        codeError = link == null
        refresh()
        return link != null
    }

    override fun confirmPairing() {
        // Another link can arrive while Android asks about notifications. Only the address the person saw counts.
        codes.confirmed = pending ?: return
        pending = null
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            // The notification with Pause and Revoke all needs this. Pairing goes on either way.
            askForNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            finishPairing()
        }
    }

    private fun finishPairing() {
        val link = codes.confirmed ?: return
        codes.confirmed = null
        codeError = !runtime.pair(link)
        refresh()
    }

    override fun cancelPairing() {
        pending = null
        refresh()
    }

    override fun pause() {
        runtime.control.pause(Origin.PERSON)
        refresh()
    }

    override fun resume() {
        runtime.control.resume(Origin.PERSON)
        refresh()
    }

    override fun revokeAll() {
        runtime.control.revoke(Origin.PERSON)
        refresh()
    }

    override fun setAppAllowed(packageName: String, allowed: Boolean) {
        runtime.setAppAllowed(packageName, allowed)
        apps = apps.map { if (it.packageName == packageName) it.copy(allowed = allowed) else it }
        refresh()
    }

    override fun dismissExitCause() {
        exit?.let { preferences.edit().putLong("exitSeenUntil", it.second).apply() }
        exit = null
        refresh()
    }

    override fun setScreenCovered(covered: Boolean) {
        runtime.coverScreen(covered)
        refresh()
    }

    override fun setVolumePause(on: Boolean) {
        runtime.pausesWithVolumeKey = on
        refresh()
    }

    override fun copyPhoneId() = SensitiveClipboard.copy(this, getString(R.string.phone_id), runtime.pairing.deviceId)

    private companion object {
        const val REFRESH_MS = 1000L
        const val FRAGMENT_ARGUMENT = ":settings:fragment_args_key"
        const val RESTRICTED_SETTINGS_OP = "android:access_restricted_settings"
    }
}

