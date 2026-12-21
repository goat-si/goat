package si.goat.mobile.core.push

import si.goat.mobile.core.ffi.Wave2DirectCorePlatformUniFfi
import si.goat.mobile.navigation.RustWave2WireAndFindAdapter

enum class RustDiagnosticSeverity { DEBUG, INFO, WARN, ERROR }
data class RustDiagnosticEntry(
    val sequence: Long, val timestampMs: Long, val severity: RustDiagnosticSeverity,
    val component: String, val message: String, val fields: Map<String, String>,
)

interface RustDiagnosticsCollector : AutoCloseable {
    fun record(timestampMs: Long, severity: RustDiagnosticSeverity, component: String, message: String, fields: Map<String, String> = emptyMap()): RustDiagnosticEntry
    fun recordStartupMetric(phase: String, elapsedMs: Long, recordedAtMs: Long)
    fun entries(): List<RustDiagnosticEntry>
    fun droppedCount(): Long
    fun exportSupportBundleJson(appVersion: String, platform: String, exportedAtMs: Long): String
    fun clear()
    override fun close() = Unit
}

enum class RustPushPlatform { APNS, FCM }
enum class RustNotificationActionKind { DISPLAY, SUPPRESS_FATIGUE, DISMISS_EXISTING, UPDATE_LIVE_ACTIVITY, IGNORE }
enum class RustNotificationCategory { NEEDS_APPROVAL, BOT_REPLY, TURN_COMPLETED, TURN_FAILED, SYSTEM_ALERT }
enum class RustNotificationSource { LOCAL_SOCKET, REMOTE_PUSH }
enum class RustNotificationPrivacyMode { SAFE_GENERIC, FULL_PREVIEW }

data class RustRegisterPushInput(
    val deviceId: String, val bundleId: String, val platform: RustPushPlatform, val pushToken: String,
    val apsEnvironment: String?, val appVersion: String?, val notificationsEnabled: Boolean, val updatedAtMs: Long,
)
data class RustPushRegistrationRecord(
    val deviceId: String, val bundleId: String, val platform: RustPushPlatform,
    val notificationsEnabled: Boolean, val updatedAtMs: Long, val generation: Long,
)
data class RustPushRegistrationOutcome(val record: RustPushRegistrationRecord, val changed: Boolean)
data class RustIncomingNotification(
    val eventId: String, val source: RustNotificationSource, val category: RustNotificationCategory,
    val environmentId: String?, val threadId: String?, val botId: String?, val requestId: String?,
    val rawTitle: String?, val rawSubtitle: String?, val rawBody: String?, val badgeCount: Int?,
)
data class RustProjectedNotification(
    val eventId: String, val category: RustNotificationCategory, val privacyMode: RustNotificationPrivacyMode,
    val title: String, val subtitle: String?, val body: String, val badgeCount: Int?,
)
data class RustNotificationDecision(val action: RustNotificationActionKind, val projected: RustProjectedNotification?)
data class RustDismissDirective(val eventId: String, val environmentId: String, val threadId: String, val requestId: String?, val sequence: Long, val badgeCount: Int?)
data class RustNotificationTap(val notificationId: String, val category: RustNotificationCategory, val environmentId: String?, val threadId: String?, val botId: String?, val requestId: String?)

sealed interface RustTapRouteOutcome {
    data class Routed(val environmentId: String?, val threadId: String?, val botId: String?) : RustTapRouteOutcome
    data object DeferredCatalogNotReady : RustTapRouteOutcome
    data object Duplicate : RustTapRouteOutcome
}

interface RustNotificationCoordinator : AutoCloseable {
    fun registerPushToken(input: RustRegisterPushInput): RustPushRegistrationOutcome
    fun rotatePushToken(deviceId: String, bundleId: String, newPushToken: String, updatedAtMs: Long): RustPushRegistrationRecord
    fun unregisterPushToken(deviceId: String, bundleId: String): Boolean
    fun evaluateIncoming(incoming: RustIncomingNotification, privacyMode: RustNotificationPrivacyMode, nowMs: Long): RustNotificationDecision
    fun evaluateDismiss(directive: RustDismissDirective): RustNotificationActionKind
    fun routeTapWithCatalog(tap: RustNotificationTap, knownEnvironmentIds: List<String>, catalogReady: Boolean): RustTapRouteOutcome
    fun resetTransientState()
    fun normalizePushPayloadJson(
        platform: RustPushPlatform?,
        payloadJson: String,
    ): si.goat.mobile.core.ffi.RustNormalizedPushNotification? = null
    fun normalizePushPayloadMap(
        platform: RustPushPlatform?,
        entries: Map<String, String>,
    ): si.goat.mobile.core.ffi.RustNormalizedPushNotification? = null
    override fun close() = Unit
}

/**
 * Wires `DiagnosticsCollectorHandle`, `redact_diagnostic_text`, and `NotificationCoordinatorHandle`
 * (`core_platform_ffi/handles.rs`, `notifications_ffi/handle.rs`) via direct compile-time UniFFI
 * bindings (zero reflection, R8-safe) with JVM-only `LinkageError` fallback.
 */
object RustDiagnosticsAndNotificationBridge {
    internal val sharedDiagnostics: RustDiagnosticsCollector by lazy { createDiagnosticsCollector(128) }

    fun redactDiagnosticText(rawText: String): String =
        Wave2DirectCorePlatformUniFfi.redactDiagnosticText(rawText)
            ?: RustWave2WireAndFindAdapter.redactDiagnosticsText(rawText)

    fun createDiagnosticsCollector(maxEntries: Int = 256): RustDiagnosticsCollector {
        val cap = maxEntries.coerceIn(1, 4096)
        return Wave2DirectCorePlatformUniFfi.createDiagnosticsCollector(cap)
            ?: InProcessDiagnosticsCollector(cap)
    }

    fun createNotificationCoordinator(coalesceWindowMs: Long = 5_000L): RustNotificationCoordinator {
        val win = coalesceWindowMs.coerceAtLeast(0L)
        return Wave2DirectCorePlatformUniFfi.createNotificationCoordinator(win)
            ?: InProcessNotificationCoordinator(win)
    }
}

private class InProcessDiagnosticsCollector(private val maxEntries: Int) : RustDiagnosticsCollector {
    private val lock = Any()
    private val ring = ArrayDeque<RustDiagnosticEntry>()
    private var seq = 0L; private var dropped = 0L

    override fun record(timestampMs: Long, severity: RustDiagnosticSeverity, component: String, message: String, fields: Map<String, String>): RustDiagnosticEntry {
        val scrubbed = RustDiagnosticsAndNotificationBridge.redactDiagnosticText(message)
        val cleanFields = fields.mapValues { (k, v) ->
            if (k.contains("token", true) || k.contains("secret", true) || k.contains("key", true)) "[redacted]"
            else RustDiagnosticsAndNotificationBridge.redactDiagnosticText(v)
        }
        return synchronized(lock) {
            if (ring.size >= maxEntries) { ring.removeFirst(); dropped++ }
            RustDiagnosticEntry(++seq, timestampMs, severity, component.trim(), scrubbed, cleanFields).also(ring::addLast)
        }
    }
    override fun recordStartupMetric(phase: String, elapsedMs: Long, recordedAtMs: Long) { record(recordedAtMs, RustDiagnosticSeverity.INFO, "startup", phase, mapOf("elapsedMs" to elapsedMs.toString())) }
    override fun entries() = synchronized(lock) { ring.toList() }
    override fun droppedCount() = synchronized(lock) { dropped }
    override fun exportSupportBundleJson(appVersion: String, platform: String, exportedAtMs: Long) = synchronized(lock) {
        """{"appVersion":"${appVersion.replace("\"", "")}","platform":"${platform.replace("\"", "")}","exportedAtMs":$exportedAtMs,"droppedCount":$dropped,"entryCount":${ring.size}}"""
    }
    override fun clear() = synchronized(lock) { ring.clear(); dropped = 0L }
}

private class InProcessNotificationCoordinator(private val coalesceWindowMs: Long) : RustNotificationCoordinator {
    private val lock = Any()
    private val regs = LinkedHashMap<Pair<String, String>, Pair<String, RustPushRegistrationRecord>>()
    private val seenEvents = LinkedHashSet<String>()
    private val lastThreadMs = HashMap<String, Long>()
    private val lastDismissSeq = HashMap<String, Long>()
    private val seenTaps = LinkedHashSet<String>()

    override fun registerPushToken(input: RustRegisterPushInput) = synchronized(lock) {
        val key = input.deviceId to input.bundleId
        val prev = regs[key]
        val changed = prev == null || prev.first != input.pushToken || prev.second.notificationsEnabled != input.notificationsEnabled
        val rec = RustPushRegistrationRecord(input.deviceId, input.bundleId, input.platform, input.notificationsEnabled, input.updatedAtMs, (prev?.second?.generation ?: 0L) + if (changed) 1L else 0L)
        regs[key] = input.pushToken to rec
        RustPushRegistrationOutcome(rec, changed)
    }
    override fun rotatePushToken(deviceId: String, bundleId: String, newPushToken: String, updatedAtMs: Long) =
        registerPushToken(RustRegisterPushInput(deviceId, bundleId, RustPushPlatform.FCM, newPushToken, null, null, true, updatedAtMs)).record
    override fun unregisterPushToken(deviceId: String, bundleId: String) = synchronized(lock) { regs.remove(deviceId to bundleId) != null }

    override fun evaluateIncoming(incoming: RustIncomingNotification, privacyMode: RustNotificationPrivacyMode, nowMs: Long) = synchronized(lock) {
        if (!seenEvents.add("${incoming.environmentId.orEmpty()}/${incoming.eventId}")) return@synchronized RustNotificationDecision(RustNotificationActionKind.IGNORE, null)
        if (seenEvents.size > 512) seenEvents.remove(seenEvents.first())
        val tk = "${incoming.environmentId.orEmpty()}/${incoming.threadId.orEmpty()}"
        if (incoming.category != RustNotificationCategory.NEEDS_APPROVAL && lastThreadMs[tk]?.let { nowMs - it in 0 until coalesceWindowMs } == true) {
            return@synchronized RustNotificationDecision(RustNotificationActionKind.SUPPRESS_FATIGUE, null)
        }
        lastThreadMs[tk] = nowMs
        val proj = if (privacyMode == RustNotificationPrivacyMode.SAFE_GENERIC) {
            val body = when (incoming.category) {
                RustNotificationCategory.NEEDS_APPROVAL -> "Needs your attention"
                RustNotificationCategory.BOT_REPLY -> "New reply from GOAT Bot"
                RustNotificationCategory.TURN_FAILED -> "A run failed"
                else -> "New activity in GOAT"
            }
            RustProjectedNotification(incoming.eventId, incoming.category, privacyMode, "GOAT", null, body, incoming.badgeCount)
        } else {
            RustProjectedNotification(
                incoming.eventId, incoming.category, privacyMode,
                RustDiagnosticsAndNotificationBridge.redactDiagnosticText(incoming.rawTitle ?: "GOAT"),
                incoming.rawSubtitle?.let(RustDiagnosticsAndNotificationBridge::redactDiagnosticText),
                RustDiagnosticsAndNotificationBridge.redactDiagnosticText(incoming.rawBody.orEmpty()),
                incoming.badgeCount,
            )
        }
        RustNotificationDecision(RustNotificationActionKind.DISPLAY, proj)
    }
    override fun evaluateDismiss(directive: RustDismissDirective) = synchronized(lock) {
        val dedup = "dismiss/${directive.environmentId}/${directive.eventId}"
        if (!seenEvents.add(dedup)) return@synchronized RustNotificationActionKind.IGNORE
        val k = "${directive.environmentId}/${directive.threadId}"
        if (directive.sequence <= (lastDismissSeq[k] ?: 0L)) RustNotificationActionKind.IGNORE
        else { lastDismissSeq[k] = directive.sequence; RustNotificationActionKind.DISMISS_EXISTING }
    }
    override fun routeTapWithCatalog(tap: RustNotificationTap, knownEnvironmentIds: List<String>, catalogReady: Boolean) = synchronized(lock) {
        val env = tap.environmentId?.takeIf { it.isNotBlank() }
        if (!catalogReady && env != null && env !in knownEnvironmentIds) return@synchronized RustTapRouteOutcome.DeferredCatalogNotReady
        if (!seenTaps.add(tap.notificationId)) return@synchronized RustTapRouteOutcome.Duplicate
        val knownEnv = env?.takeIf { it in knownEnvironmentIds }
        if (knownEnv == null) RustTapRouteOutcome.Routed(null, null, null)
        else RustTapRouteOutcome.Routed(knownEnv, tap.threadId, tap.botId)
    }
    override fun resetTransientState() = synchronized(lock) { seenEvents.clear(); lastThreadMs.clear(); lastDismissSeq.clear(); seenTaps.clear() }
}
