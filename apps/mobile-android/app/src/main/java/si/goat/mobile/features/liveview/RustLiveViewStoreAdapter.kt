package si.goat.mobile.features.liveview

import si.goat.mobile.core.ffi.Wave2DirectDevToolsAndLiveViewUniFfi

enum class RustLiveViewTargetKind { BROWSER_TAB, DESKTOP_APP, PHONE_DEVICE }
enum class RustLiveViewAccessMode { OFF, VIEW_ONLY, CONTROL }
enum class RustLiveViewSessionStatus { CONNECTING, STREAMING, PAUSED, STOPPED, ERROR }
enum class RustPrivacyCurtainReason {
    AWAITING_VERIFICATION, SECURE_FIELD, SCREEN_LOCKED, PRIVATE_WINDOW,
    APP_NOT_APPROVED, PERMISSION_MISSING, ACCESS_OFF, AUTH_WALL, CAPTCHA, UNKNOWN,
}

sealed interface RustPrivacyCurtainState {
    data object Clear : RustPrivacyCurtainState
    data class Engaged(val reason: RustPrivacyCurtainReason) : RustPrivacyCurtainState
}

enum class RustControlLeaseHolder { NONE, AGENT, LOCAL_OPERATOR, REMOTE_VIEWER }
data class RustControlLease(val holder: RustControlLeaseHolder, val leaseId: String? = null, val grantedAtMs: Long = 0L, val expiresAtMs: Long = 0L)

data class RustLiveViewFrameTelemetryInput(
    val frameWidth: Int, val frameHeight: Int, val viewportWidth: Int, val viewportHeight: Int,
    val frameSeq: Long, val receivedAtMs: Long, val frameRedacted: Boolean,
)

data class RustLiveViewTelemetry(
    val frameWidth: Int = 0, val frameHeight: Int = 0, val viewportWidth: Int = 0, val viewportHeight: Int = 0,
    val lastFrameSeq: Long = 0L, val framesReceived: Long = 0L, val framesDropped: Long = 0L,
    val lastFrameAtMs: Long = 0L, val frameRedacted: Boolean = false,
)

data class RustLiveViewSession(
    val sessionId: String, val environmentId: String, val targetKind: RustLiveViewTargetKind, val targetId: String,
    val status: RustLiveViewSessionStatus, val accessMode: RustLiveViewAccessMode,
    val privacyCurtain: RustPrivacyCurtainState, val controlLease: RustControlLease, val telemetry: RustLiveViewTelemetry,
)

enum class RustLiveViewPointerButton { NONE, LEFT, MIDDLE, RIGHT }

sealed interface RustLiveViewInputAction {
    data class Tap(val x: Double, val y: Double) : RustLiveViewInputAction
    data class PointerMove(val x: Double, val y: Double) : RustLiveViewInputAction
    data class PointerDown(val x: Double, val y: Double, val button: RustLiveViewPointerButton) : RustLiveViewInputAction
    data class PointerUp(val x: Double, val y: Double, val button: RustLiveViewPointerButton) : RustLiveViewInputAction
    data class Scroll(val x: Double, val y: Double, val deltaX: Double, val deltaY: Double) : RustLiveViewInputAction
    data class Swipe(val startX: Double, val startY: Double, val endX: Double, val endY: Double, val durationMs: Int) : RustLiveViewInputAction
    data class TextInput(val text: String) : RustLiveViewInputAction { override fun toString() = "TextInput(<${text.length} chars>)" }
    data class KeyPress(val key: String, val down: Boolean) : RustLiveViewInputAction { override fun toString() = "KeyPress(<redacted>, down=$down)" }
    data class HistoryNavigate(val back: Boolean) : RustLiveViewInputAction
}

data class RustValidatedLiveViewInput(val sessionId: String, val clampedAction: RustLiveViewInputAction, val wasClamped: Boolean)

/**
 * Zero-reflection, R8-safe adapter mirroring Rust UniFFI `LiveViewStoreHandle`
 * (`crates/goat2-client-ffi/src/domains_parity_ffi/live_view.rs`).
 */
interface RustLiveViewStoreAdapter {
    fun openSession(sessionId: String, targetKind: RustLiveViewTargetKind, targetId: String, accessMode: RustLiveViewAccessMode): RustLiveViewSession
    fun session(sessionId: String): RustLiveViewSession?
    fun sessions(): List<RustLiveViewSession>
    fun setSessionStatus(sessionId: String, status: RustLiveViewSessionStatus)
    fun setAccessMode(sessionId: String, mode: RustLiveViewAccessMode)
    fun setPrivacyCurtain(sessionId: String, state: RustPrivacyCurtainState)
    fun ingestFrameTelemetry(sessionId: String, frame: RustLiveViewFrameTelemetryInput): RustLiveViewTelemetry
    fun applyControlLease(sessionId: String, lease: RustControlLease)
    fun prepareInputAction(sessionId: String, action: RustLiveViewInputAction, nowMs: Long): RustValidatedLiveViewInput
    fun closeSession(sessionId: String): Boolean

    companion object {
        @Volatile
        var factory: (String) -> RustLiveViewStoreAdapter = { envId ->
            Wave2DirectDevToolsAndLiveViewUniFfi.createLiveViewStore(envId)
                ?: LocalLiveViewStoreAdapter(envId)
        }
        fun create(environmentId: String = "default"): RustLiveViewStoreAdapter = factory(environmentId)
    }
}

private class LocalLiveViewStoreAdapter(private val environmentId: String) : RustLiveViewStoreAdapter {
    private val lock = Any()
    private val sessions = LinkedHashMap<String, RustLiveViewSession>()
    private fun req(id: String) = sessions[id] ?: error("Unknown live view session: $id")

    override fun openSession(sessionId: String, targetKind: RustLiveViewTargetKind, targetId: String, accessMode: RustLiveViewAccessMode): RustLiveViewSession =
        synchronized(lock) {
            val id = sessionId.trim().also { require(it.isNotEmpty()) { "sessionId must not be empty" } }
            val curtain = if (accessMode == RustLiveViewAccessMode.OFF) {
                RustPrivacyCurtainState.Engaged(RustPrivacyCurtainReason.ACCESS_OFF)
            } else {
                RustPrivacyCurtainState.Engaged(RustPrivacyCurtainReason.AWAITING_VERIFICATION)
            }
            RustLiveViewSession(
                id, environmentId, targetKind, targetId, RustLiveViewSessionStatus.CONNECTING,
                accessMode, curtain, RustControlLease(RustControlLeaseHolder.NONE),
                RustLiveViewTelemetry(frameRedacted = true),
            ).also { sessions[id] = it }
        }

    override fun session(sessionId: String): RustLiveViewSession? = synchronized(lock) { sessions[sessionId] }
    override fun sessions(): List<RustLiveViewSession> = synchronized(lock) { sessions.values.toList() }
    override fun setSessionStatus(sessionId: String, status: RustLiveViewSessionStatus) = synchronized(lock) { sessions[sessionId] = req(sessionId).copy(status = status) }
    override fun setPrivacyCurtain(sessionId: String, state: RustPrivacyCurtainState) = synchronized(lock) { sessions[sessionId] = req(sessionId).copy(privacyCurtain = state) }
    override fun applyControlLease(sessionId: String, lease: RustControlLease) = synchronized(lock) { sessions[sessionId] = req(sessionId).copy(controlLease = lease) }
    override fun closeSession(sessionId: String): Boolean = synchronized(lock) { sessions.remove(sessionId) != null }

    override fun setAccessMode(sessionId: String, mode: RustLiveViewAccessMode) = synchronized(lock) {
        val cur = req(sessionId)
        val curtain = if (mode == RustLiveViewAccessMode.OFF) RustPrivacyCurtainState.Engaged(RustPrivacyCurtainReason.ACCESS_OFF) else cur.privacyCurtain
        val lease = if (mode != RustLiveViewAccessMode.CONTROL && cur.controlLease.holder == RustControlLeaseHolder.LOCAL_OPERATOR) {
            RustControlLease(RustControlLeaseHolder.NONE)
        } else {
            cur.controlLease
        }
        sessions[sessionId] = cur.copy(accessMode = mode, privacyCurtain = curtain, controlLease = lease)
    }

    override fun ingestFrameTelemetry(sessionId: String, frame: RustLiveViewFrameTelemetryInput): RustLiveViewTelemetry = synchronized(lock) {
        val cur = req(sessionId)
        val prev = cur.telemetry
        val dropped = if (prev.lastFrameSeq > 0L && frame.frameSeq > prev.lastFrameSeq + 1L) prev.framesDropped + (frame.frameSeq - prev.lastFrameSeq - 1L) else prev.framesDropped
        val nextCurtain = when {
            cur.accessMode == RustLiveViewAccessMode.OFF -> RustPrivacyCurtainState.Engaged(RustPrivacyCurtainReason.ACCESS_OFF)
            frame.frameRedacted -> RustPrivacyCurtainState.Engaged(RustPrivacyCurtainReason.UNKNOWN)
            else -> RustPrivacyCurtainState.Clear
        }
        val redacted = nextCurtain != RustPrivacyCurtainState.Clear
        prev.copy(
            frameWidth = frame.frameWidth.coerceAtLeast(0), frameHeight = frame.frameHeight.coerceAtLeast(0),
            viewportWidth = frame.viewportWidth.coerceAtLeast(0), viewportHeight = frame.viewportHeight.coerceAtLeast(0),
            lastFrameSeq = maxOf(prev.lastFrameSeq, frame.frameSeq), framesReceived = prev.framesReceived + 1L,
            framesDropped = dropped, lastFrameAtMs = frame.receivedAtMs, frameRedacted = redacted,
        ).also { sessions[sessionId] = cur.copy(privacyCurtain = nextCurtain, telemetry = it) }
    }

    override fun prepareInputAction(sessionId: String, action: RustLiveViewInputAction, nowMs: Long): RustValidatedLiveViewInput = synchronized(lock) {
        val cur = req(sessionId)
        check(cur.status == RustLiveViewSessionStatus.STREAMING) { "Input denied: session status is ${cur.status}" }
        check(cur.accessMode == RustLiveViewAccessMode.CONTROL) { "Input denied: access mode is ${cur.accessMode}" }
        check(cur.privacyCurtain == RustPrivacyCurtainState.Clear) { "Input denied: privacy curtain engaged" }
        val lease = cur.controlLease
        check(lease.holder == RustControlLeaseHolder.LOCAL_OPERATOR) { "Input denied: control lease held by ${lease.holder}" }
        check(!lease.leaseId.isNullOrBlank()) { "Input denied: missing control leaseId" }
        check(lease.expiresAtMs > lease.grantedAtMs) { "Input denied: invalid control lease window" }
        if (nowMs >= lease.expiresAtMs) {
            sessions[sessionId] = cur.copy(controlLease = RustControlLease(RustControlLeaseHolder.NONE))
            error("Input denied: control lease expired")
        }
        check(nowMs >= lease.grantedAtMs) { "Input denied: clock before control lease grant" }
        val unit = { v: Double -> if (v.isFinite()) v.coerceIn(0.0, 1.0) else 0.0 }
        val (clamped, changed) = when (action) {
            is RustLiveViewInputAction.Tap -> unit(action.x).let { nx -> unit(action.y).let { ny -> RustLiveViewInputAction.Tap(nx, ny) to (nx != action.x || ny != action.y) } }
            is RustLiveViewInputAction.PointerMove -> unit(action.x).let { nx -> unit(action.y).let { ny -> RustLiveViewInputAction.PointerMove(nx, ny) to (nx != action.x || ny != action.y) } }
            is RustLiveViewInputAction.PointerDown -> unit(action.x).let { nx -> unit(action.y).let { ny -> RustLiveViewInputAction.PointerDown(nx, ny, action.button) to (nx != action.x || ny != action.y) } }
            is RustLiveViewInputAction.PointerUp -> unit(action.x).let { nx -> unit(action.y).let { ny -> RustLiveViewInputAction.PointerUp(nx, ny, action.button) to (nx != action.x || ny != action.y) } }
            is RustLiveViewInputAction.Scroll -> {
                val nx = unit(action.x); val ny = unit(action.y)
                val dx = if (action.deltaX.isFinite()) action.deltaX.coerceIn(-4096.0, 4096.0) else 0.0
                val dy = if (action.deltaY.isFinite()) action.deltaY.coerceIn(-4096.0, 4096.0) else 0.0
                RustLiveViewInputAction.Scroll(nx, ny, dx, dy) to (nx != action.x || ny != action.y || dx != action.deltaX || dy != action.deltaY)
            }
            is RustLiveViewInputAction.Swipe -> {
                val sx = unit(action.startX); val sy = unit(action.startY); val ex = unit(action.endX); val ey = unit(action.endY)
                val dur = action.durationMs.coerceIn(16, 5_000)
                RustLiveViewInputAction.Swipe(sx, sy, ex, ey, dur) to (sx != action.startX || sy != action.startY || ex != action.endX || ey != action.endY || dur != action.durationMs)
            }
            is RustLiveViewInputAction.TextInput, is RustLiveViewInputAction.KeyPress, is RustLiveViewInputAction.HistoryNavigate -> action to false
        }
        RustValidatedLiveViewInput(sessionId, clamped, changed)
    }
}
