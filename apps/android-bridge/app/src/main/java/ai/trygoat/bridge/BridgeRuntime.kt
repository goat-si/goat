package ai.trygoat.bridge

import android.content.Context
import android.net.ConnectivityManager
import android.os.Build
import android.os.PowerManager
import android.os.SystemClock
import androidx.core.app.NotificationManagerCompat
import ai.trygoat.bridge.access.AgentPresenceOverlay
import ai.trygoat.bridge.access.BoundedPass
import ai.trygoat.bridge.access.SensitivePackageGuard
import ai.trygoat.bridge.control.BridgeControlState
import ai.trygoat.bridge.control.ControlSnapshot
import ai.trygoat.bridge.control.IdleHomeReturn
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.control.PausedBy
import ai.trygoat.bridge.control.PreferencesControlStore
import ai.trygoat.bridge.diag.AccessibilityDisconnect
import ai.trygoat.bridge.diag.NotificationDisconnect
import ai.trygoat.bridge.files.IncomingFile
import ai.trygoat.bridge.files.MediaStoreDownloads
import ai.trygoat.bridge.files.ShareInbox
import ai.trygoat.bridge.net.BridgeLinkSupervisor
import ai.trygoat.bridge.net.BridgeTransport
import ai.trygoat.bridge.net.LinkState
import ai.trygoat.bridge.net.PenNetworkMonitor
import ai.trygoat.bridge.net.ReconnectPolicy
import ai.trygoat.bridge.net.WebSocketBridgeTransport
import ai.trygoat.bridge.notify.KeyedHash
import ai.trygoat.bridge.notify.NotificationPort
import ai.trygoat.bridge.notify.NotificationReader
import ai.trygoat.bridge.notify.OperationIdempotencyStore
import ai.trygoat.bridge.notify.ProtectedTextMatcher
import ai.trygoat.bridge.notify.SpentActions
import ai.trygoat.bridge.pairing.KeystoreSecretBox
import ai.trygoat.bridge.pairing.PairingLink
import ai.trygoat.bridge.pairing.PairingStore
import ai.trygoat.bridge.pairing.SecretBox
import ai.trygoat.bridge.rpc.BridgeRpcDispatcher
import ai.trygoat.bridge.rpc.BridgeSession
import ai.trygoat.bridge.rpc.DevicePort
import ai.trygoat.bridge.rpc.FileOperations
import ai.trygoat.bridge.rpc.HealthInfo
import ai.trygoat.bridge.service.DeviceBridgeForegroundService
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.security.SecureRandom
import java.util.Base64

/** Holds the parts of the app together. There is one per process, because Android creates the services on its own. */
class BridgeRuntime(
    private val context: Context,
    box: SecretBox = KeystoreSecretBox(),
    transport: BridgeTransport = WebSocketBridgeTransport(),
    private val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Default),
) {
    private val settings = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
    val control = BridgeControlState(PreferencesControlStore(context.getSharedPreferences("control", Context.MODE_PRIVATE)))
    val pairing = PairingStore(context.getSharedPreferences("pairing", Context.MODE_PRIVATE), box, BuildConfig.ALLOW_LOOPBACK_WS)
    val guard = SensitivePackageGuard(context.packageName, { blockedApps }) { allowedApps }
    private val hashes = KeyedHash(hashKey())
    private val matcher = ProtectedTextMatcher(hashes)
    val notificationReader = NotificationReader(guard, matcher, hashes)

    /** Not in a backup, and not in the cache, which Android may empty while the person waits for the computer. */
    val inbox = ShareInbox(context.noBackupFilesDir.resolve("share-inbox"))
    private val incoming = IncomingFile(
        context.noBackupFilesDir.resolve("incoming"),
        MediaStoreDownloads(context),
        later = { delayMs, work ->
            scope.launch {
                delay(delayMs)
                work()
            }
        },
    )

    @Volatile
    private var device: DevicePort? = null

    @Volatile
    private var deviceLeft: AccessibilityDisconnect? = null

    @Volatile
    private var overlay: AgentPresenceOverlay? = null

    @Volatile
    private var notifications: NotificationPort? = null

    @Volatile
    private var session: BridgeSession? = null

    /** One for all, so that the limit on threads that wait for another app counts for the whole app. */
    private val passes = BoundedPass()
    private val dispatcher: BridgeRpcDispatcher = BridgeRpcDispatcher(
        control = control,
        guard = guard,
        matcher = matcher,
        hashes = hashes,
        idempotency = OperationIdempotencyStore(context.getSharedPreferences("operations", Context.MODE_PRIVATE)),
        spent = SpentActions(context.getSharedPreferences("actions", Context.MODE_PRIVATE), hashes),
        device = { device },
        presence = { overlay },
        notifications = { notifications },
        health = ::health,
        files = FileOperations(inbox, incoming),
        passes = passes,
        onActivity = { scope.launch(Dispatchers.Main) { overlay?.showActivity() } },
    )
    private val monitor = PenNetworkMonitor(context.getSystemService(ConnectivityManager::class.java))
    val link: BridgeLinkSupervisor = BridgeLinkSupervisor(
        scope = scope,
        transport = transport,
        network = monitor.state,
        policy = ReconnectPolicy(SystemClock::elapsedRealtime),
        deviceId = { pairing.deviceId },
        pairing = { if (control.snapshot().revoked || pairing.isRefused) null else pairing.load() },
        openSession = { opened ->
            BridgeSession(scope, opened, dispatcher, System::currentTimeMillis) {
                if (control.snapshot().revoked) finishRevoke()
            }.also { session = it }
        },
        onRefused = { pairing.isRefused = true },
        onStopped = { DeviceBridgeForegroundService.stop(context) },
    )

    init {
        control.addListener(::onControlChanged)
        scope.launch(Dispatchers.Main) { link.state.collect { overlay?.setConnected(it == LinkState.CONNECTED) } }
        scope.launch {
            link.state.collect {
                if (it != LinkState.CONNECTED) {
                    incoming.drop()
                    // Without a connection there is no bar, and without the bar nobody can tell whether the person uses the phone.
                    control.use.forget()
                }
            }
        }
        IdleHomeReturn(control.use, { device }, { overlay }, scope, passes).start()
        scope.launch {
            monitor.state.map { it.isOnline to it.current?.transport }.distinctUntilChanged().drop(1).collect { (online, transport) ->
                emit("network_changed", JSONObject().put("online", online).putOpt("transport", transport))
            }
        }
    }

    /** Apps the person allowed although they count as protected. */
    private var allowedApps: Set<String>
        get() = settings.getStringSet("allowedApps", null).orEmpty()
        set(value) {
            settings.edit().putStringSet("allowedApps", value.toSet()).apply()
        }

    /** Apps the person protects although this app does not know them as sensitive. */
    private var blockedApps: Set<String>
        get() = settings.getStringSet("blockedApps", null).orEmpty()
        set(value) {
            settings.edit().putStringSet("blockedApps", value.toSet()).apply()
        }

    fun setAppAllowed(packageName: String, allowed: Boolean) {
        blockedApps = if (allowed) blockedApps - packageName else blockedApps + packageName
        allowedApps = if (allowed && guard.isSensitive(packageName)) allowedApps + packageName else allowedApps - packageName
    }

    val isScreenControlOn: Boolean get() = device != null

    val isLinked: Boolean get() = link.state.value == LinkState.CONNECTED

    /** The person turned the display black. Kept, so a restart of the service does not show the screen. */
    var isScreenCovered: Boolean
        get() = settings.getBoolean("screenCovered", false)
        set(value) {
            settings.edit().putBoolean("screenCovered", value).commit()
        }

    /** The cover of a return to the home screen that did not end. Kept, so a restart of the service does not lift it. */
    var isCoverHeld: Boolean
        get() = settings.getBoolean("coverHeld", false)
        set(value) {
            settings.edit().putBoolean("coverHeld", value).commit()
        }

    var pausesWithVolumeKey: Boolean
        get() = settings.getBoolean("volumePause", false)
        set(value) {
            settings.edit().putBoolean("volumePause", value).commit()
            device?.listenToVolumeKey(value)
        }

    /** For the switch in this app. Called on the main thread. */
    fun coverScreen(value: Boolean) {
        overlay?.setCovered(value)
    }

    val isNotificationAccessOn: Boolean
        get() = context.packageName in NotificationManagerCompat.getEnabledListenerPackages(context)

    val isBatteryExempt: Boolean
        get() = context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)

    val isReadyToConnect: Boolean get() = pairing.isPaired && !pairing.isRefused && !control.snapshot().revoked

    /** Whether a screen of this app is in front. Set on the main thread. */
    var isScreenVisible = false
        set(value) {
            field = value
            overlay?.setOwnScreenVisible(value)
        }

    /** Called by the foreground service, which keeps the process alive while the link is wanted. */
    fun connect() {
        monitor.start()
        link.start()
    }

    fun disconnect() {
        link.stop()
        monitor.stop()
    }

    /** False when the phone could not store the token safely. Only call this after the person confirmed the address. */
    fun pair(target: PairingLink): Boolean {
        if (runCatching { pairing.save(target) }.isFailure) return false
        // What was shared with the earlier computer is not for this one.
        inbox.wipe()
        incoming.drop()
        control.allowAfterPairing()
        link.stop()
        DeviceBridgeForegroundService.start(context)
        return true
    }

    fun attachDevice(port: DevicePort, presence: AgentPresenceOverlay) {
        device = port
        overlay = presence
        scope.launch(Dispatchers.Main) {
            presence.setOwnScreenVisible(isScreenVisible)
            presence.setConnected(link.state.value == LinkState.CONNECTED)
        }
        emitServiceState()
        DeviceBridgeForegroundService.start(context)
    }

    fun detachDevice(port: DevicePort, reason: AccessibilityDisconnect) {
        if (device !== port) return
        deviceLeft = reason
        device = null
        overlay = null
        control.use.forget()
        emitServiceState()
    }

    fun attachNotifications(port: NotificationPort) {
        notifications = port
        emitServiceState()
        DeviceBridgeForegroundService.start(context)
    }

    fun detachNotifications(port: NotificationPort) {
        if (notifications !== port) return
        notifications = null
        emitServiceState()
    }

    /** For events that carry content of other apps. Nothing leaves the phone while control is paused or revoked. */
    fun emitContent(name: String, payload: JSONObject) {
        val state = control.snapshot()
        if (!state.paused && !state.revoked) emit(name, payload)
    }

    private fun emit(name: String, payload: JSONObject) {
        session?.sendEvent(name, payload)
    }

    private fun emitServiceState() = emit(
        "service_state",
        statePayload(control.snapshot())
            .put("accessibilityEnabled", device != null)
            .put("notificationAccessEnabled", notifications != null)
            .putOpt("accessibilityDisconnectReason", accessibilityDisconnect()?.wire)
            .putOpt("notificationDisconnectReason", notificationDisconnect()?.wire),
    )

    private fun accessibilityDisconnect() =
        AccessibilityDisconnect.of(device != null, AccessibilityDisconnect.isEnabled(context), deviceLeft)

    private fun notificationDisconnect() = NotificationDisconnect.of(notifications != null, isNotificationAccessOn)

    private fun onControlChanged(before: ControlSnapshot, after: ControlSnapshot, origin: Origin) {
        if (after.revoked && !before.revoked) {
            // The token goes first, whatever happens to the connection.
            pairing.wipe()
            inbox.wipe()
            incoming.drop()
            // A host that asked for this still gets its answer. BridgeSession calls finishRevoke afterwards.
            if (origin == Origin.PERSON) finishRevoke()
            return
        }
        if (after.paused && !before.paused) {
            incoming.drop()
            emit("paused", statePayload(after).put("by", if (after.pausedBy == PausedBy.HOST) "host" else "person"))
        } else {
            emitServiceState()
        }
    }

    private fun finishRevoke() {
        emit("revoked", statePayload(control.snapshot()))
        link.stop()
        DeviceBridgeForegroundService.stop(context)
    }

    private fun statePayload(state: ControlSnapshot) = JSONObject()
        .put("paused", state.paused)
        .put("revoked", state.revoked)
        .put("pauseEpoch", state.pauseEpoch)

    private fun health() = HealthInfo(
        deviceId = pairing.deviceId,
        model = Build.MODEL,
        osVersion = Build.VERSION.RELEASE,
        sdkInt = Build.VERSION.SDK_INT,
        appVersion = BuildConfig.VERSION_NAME,
        accessibilityEnabled = device != null,
        notificationAccessEnabled = notifications != null,
        batteryExempt = isBatteryExempt,
        locked = context.getSystemService(android.app.KeyguardManager::class.java).isKeyguardLocked,
        penConnected = link.state.value == LinkState.CONNECTED,
        accessibilityDisconnect = accessibilityDisconnect(),
        notificationDisconnect = notificationDisconnect(),
        screenshotSupported = device?.canCapture ?: (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R),
        screenCovered = overlay?.isScreenCovered == true,
    )

    private fun hashKey(): ByteArray {
        settings.getString("hashKey", null)?.let { return Base64.getDecoder().decode(it) }
        val key = ByteArray(32).also(SecureRandom()::nextBytes)
        settings.edit().putString("hashKey", Base64.getEncoder().encodeToString(key)).commit()
        return key
    }
}

