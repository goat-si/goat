package si.goat.mobile.features.liveview

import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.util.Locale

/** Maximum viewport or frame dimension accepted (`16384`, matching `goat2-contracts::preview_frames`). */
const val MAX_LIVE_VIEW_DIMENSION: Int = 16_384
/** Maximum text input length in Unicode scalar values. */
const val MAX_LIVE_VIEW_TEXT_CHARS: Int = 10_000
/** Maximum absolute scroll delta clamped per wheel/scroll event. */
const val MAX_LIVE_VIEW_SCROLL_DELTA: Double = 4_096.0
/** Minimum allowed touch swipe duration in milliseconds. */
const val MIN_LIVE_VIEW_SWIPE_DURATION_MS: Int = 10
/** Maximum allowed touch swipe duration in milliseconds. */
const val MAX_LIVE_VIEW_SWIPE_DURATION_MS: Int = 5_000

/** Target surface rendered by a live preview stream. */
enum class LiveViewTargetKind(val rawValue: String, val label: String) {
    BROWSER_TAB("browserTab", "Browser Tab"),
    DESKTOP_APP("desktopApp", "Desktop App"),
    PHONE_DEVICE("phoneDevice", "Phone Device"),
}

/** Remote live access ceiling enforced by the host (`OFF < VIEW_ONLY < CONTROL`). */
enum class LiveViewAccessMode(val rawValue: String, val label: String) {
    OFF("off", "Off"),
    VIEW_ONLY("viewOnly", "View Only"),
    CONTROL("control", "Control"),
}

/** Lifecycle phase of a live preview stream session. */
enum class LiveViewSessionStatus(val rawValue: String, val label: String) {
    CONNECTING("connecting", "Connecting"),
    STREAMING("streaming", "Streaming"),
    PAUSED("paused", "Paused"),
    STOPPED("stopped", "Stopped"),
    ERROR("error", "Error"),
}

/** Reason a live view privacy curtain is engaged (fail-closed; all 8 Rust/iOS variants). */
enum class PrivacyCurtainReason(val rawValue: String, val title: String, val guidance: String) {
    AWAITING_VERIFICATION(
        "awaitingVerification",
        "Awaiting Privacy Verification",
        "Stream stays hidden until the host delivers a verified clear frame.",
    ),
    SECURE_FIELD(
        "secureField",
        "Secure Field Protected",
        "A password or sensitive field is focused. Input and frames are paused until focus leaves.",
    ),
    SCREEN_LOCKED(
        "screenLocked",
        "Host Screen Locked",
        "Unlock the remote host to resume live preview frames.",
    ),
    PRIVATE_WINDOW(
        "privateWindow",
        "Private Window Redacted",
        "Private or incognito browser windows are never streamed.",
    ),
    APP_NOT_APPROVED(
        "appNotApproved",
        "App Not Approved",
        "Approve this application in GOAT host settings to allow viewing.",
    ),
    PERMISSION_MISSING(
        "permissionMissing",
        "Screen Permission Missing",
        "Grant Screen Recording and Accessibility permissions on the host machine.",
    ),
    ACCESS_OFF(
        "accessOff",
        "Live Access Off",
        "Emergency Stop or host policy disabled live access. Re-enable access on the host.",
    ),
    UNKNOWN(
        "unknown",
        "Privacy Curtain Active",
        "Preview stays hidden fail-closed until the host verifies a clear state.",
    ),
}

/** Fail-closed privacy curtain state for a live view session. */
sealed class PrivacyCurtainState {
    data object Clear : PrivacyCurtainState()
    data class Engaged(val reason: PrivacyCurtainReason) : PrivacyCurtainState()

    val isClear: Boolean get() = this is Clear
    val engagedReason: PrivacyCurtainReason? get() = (this as? Engaged)?.reason
}

/** Current holder of interactive control over a live view target. */
enum class ControlLeaseHolder(val rawValue: String, val displayLabel: String) {
    NONE("none", "None"),
    AGENT("agent", "Agent"),
    LOCAL_OPERATOR("localOperator", "You"),
    REMOTE_VIEWER("remoteViewer", "Remote Viewer"),
}

/** Operator control lease metadata with explicit expiry timestamp. */
data class ControlLease(
    val holder: ControlLeaseHolder,
    val leaseId: String?,
    val grantedAtMs: Long,
    val expiresAtMs: Long,
) {
    fun isActive(nowMs: Long): Boolean =
        holder != ControlLeaseHolder.NONE && nowMs >= grantedAtMs && nowMs < expiresAtMs

    fun remainingSeconds(nowMs: Long): Int =
        if (isActive(nowMs)) ((expiresAtMs - nowMs) / 1_000L).toInt() else 0

    companion object {
        val NONE = ControlLease(ControlLeaseHolder.NONE, null, 0L, 0L)
    }
}

/** Frame-rate and resolution telemetry for a live stream session. */
data class LiveViewTelemetry(
    val frameWidth: Int = 0,
    val frameHeight: Int = 0,
    val viewportWidth: Int = 0,
    val viewportHeight: Int = 0,
    val lastFrameSeq: Long = 0L,
    val framesReceived: Long = 0L,
    val framesDropped: Long = 0L,
    val estimatedFpsX10: Int = 0,
    val lastFrameAgeMs: Long = 0L,
    val lastFrameAtMs: Long = 0L,
    val frameRedacted: Boolean = true,
) {
    val formattedFps: String
        get() = String.format(Locale.US, "%.1f", estimatedFpsX10 / 10.0)
    val formattedViewport: String
        get() = if (viewportWidth <= 0 || viewportHeight <= 0) "—" else "${viewportWidth}×${viewportHeight}"
}

/** Telemetry metadata accompanying an incoming live preview frame. */
data class LiveViewFrameTelemetryInput(
    val seq: Long,
    val frameWidth: Int,
    val frameHeight: Int,
    val viewportWidth: Int,
    val viewportHeight: Int,
    val capturedAtMs: Long,
    val ageMs: Long,
    val curtainEngaged: Boolean?,
    val curtainReason: PrivacyCurtainReason? = null,
)

/** Pointer button identifier for live-view input events. */
enum class LiveViewPointerButton(val rawValue: String) {
    NONE("none"),
    LEFT("left"),
    MIDDLE("middle"),
    RIGHT("right"),
}

/**
 * Interactive input action targeting a live-view surface.
 * Strictly redacts [TextInput] and [KeyPress] in [toString] — NEVER uses default `data class`
 * string generation on sensitive input payloads.
 */
sealed class LiveViewInputAction {
    data class Tap(val x: Double, val y: Double) : LiveViewInputAction() {
        override fun toString(): String = "Tap { x: $x, y: $y }"
    }

    data class PointerMove(val x: Double, val y: Double) : LiveViewInputAction() {
        override fun toString(): String = "PointerMove { x: $x, y: $y }"
    }

    data class PointerDown(val x: Double, val y: Double, val button: LiveViewPointerButton) : LiveViewInputAction() {
        override fun toString(): String = "PointerDown { x: $x, y: $y, button: ${button.rawValue} }"
    }

    data class PointerUp(val x: Double, val y: Double, val button: LiveViewPointerButton) : LiveViewInputAction() {
        override fun toString(): String = "PointerUp { x: $x, y: $y, button: ${button.rawValue} }"
    }

    data class Scroll(val x: Double, val y: Double, val deltaX: Double, val deltaY: Double) : LiveViewInputAction() {
        override fun toString(): String = "Scroll { x: $x, y: $y, deltaX: $deltaX, deltaY: $deltaY }"
    }

    data class Swipe(
        val startX: Double,
        val startY: Double,
        val endX: Double,
        val endY: Double,
        val durationMs: Int,
    ) : LiveViewInputAction() {
        override fun toString(): String =
            "Swipe { startX: $startX, startY: $startY, endX: $endX, endY: $endY, durationMs: $durationMs }"
    }

    class TextInput(val text: String) : LiveViewInputAction() {
        override fun equals(other: Any?): Boolean =
            this === other || (other is TextInput && text == other.text)
        override fun hashCode(): Int = text.hashCode()
        override fun toString(): String = "TextInput { text: <${text.toByteArray(Charsets.UTF_8).size} bytes> }"
    }

    class KeyPress(val key: String, val down: Boolean) : LiveViewInputAction() {
        override fun equals(other: Any?): Boolean =
            this === other || (other is KeyPress && key == other.key && down == other.down)
        override fun hashCode(): Int = 31 * key.hashCode() + down.hashCode()
        override fun toString(): String = "KeyPress { key: <redacted>, down: $down }"
    }

    data class HistoryNavigate(val back: Boolean) : LiveViewInputAction() {
        override fun toString(): String = "HistoryNavigate { back: $back }"
    }
}

/** Validated, coordinate-clamped live-view input with strictly redacted [toString] output. */
class ValidatedLiveViewInput(
    val sessionId: String,
    val clampedAction: LiveViewInputAction,
    val wasClamped: Boolean,
    val rpcMethod: String = "live_view.input",
    val payloadByteCount: Int,
) {
    override fun equals(other: Any?): Boolean = this === other || (
        other is ValidatedLiveViewInput &&
            sessionId == other.sessionId &&
            clampedAction == other.clampedAction &&
            wasClamped == other.wasClamped &&
            rpcMethod == other.rpcMethod &&
            payloadByteCount == other.payloadByteCount
        )

    override fun hashCode(): Int {
        var result = sessionId.hashCode()
        result = 31 * result + clampedAction.hashCode()
        result = 31 * result + wasClamped.hashCode()
        result = 31 * result + rpcMethod.hashCode()
        result = 31 * result + payloadByteCount
        return result
    }

    override fun toString(): String =
        "ValidatedLiveViewInput(sessionId: $sessionId, clampedAction: $clampedAction, " +
            "wasClamped: $wasClamped, rpcMethod: $rpcMethod, payload: <$payloadByteCount bytes>)"
}

/** Full deterministic state of one live stream session (fail-closed by default). */
data class LiveViewSession(
    val sessionId: String,
    val environmentId: String = "env-mac-studio",
    val targetKind: LiveViewTargetKind,
    val targetId: String,
    val accessMode: LiveViewAccessMode = LiveViewAccessMode.CONTROL,
    val status: LiveViewSessionStatus = LiveViewSessionStatus.CONNECTING,
    val privacyCurtain: PrivacyCurtainState =
        if (accessMode == LiveViewAccessMode.OFF) {
            PrivacyCurtainState.Engaged(PrivacyCurtainReason.ACCESS_OFF)
        } else {
            PrivacyCurtainState.Engaged(PrivacyCurtainReason.AWAITING_VERIFICATION)
        },
    val controlLease: ControlLease = ControlLease.NONE,
    val telemetry: LiveViewTelemetry = LiveViewTelemetry(frameRedacted = true),
) {
    val id: String get() = sessionId

    companion object {
        val previewSessions: List<LiveViewSession> get() = DEFAULT_PREVIEW_LIVE_SESSIONS
    }
}

/** Typed error surface matching Rust `LiveViewDomainError` and iOS `LiveViewDomainError`. */
sealed class LiveViewDomainError(override val message: String) : Exception(message) {
    data class SessionInactive(val sessionId: String) :
        LiveViewDomainError("Live view session '$sessionId' is not actively streaming.")
    data class SessionNotFound(val sessionId: String) :
        LiveViewDomainError("Live view session '$sessionId' was not found.")
    data class PrivacyCurtainActive(val sessionId: String, val reason: PrivacyCurtainReason) :
        LiveViewDomainError("Live view session '$sessionId' is blocked by privacy curtain (${reason.title}).")
    data class ControlLeaseRequired(val sessionId: String, val holder: ControlLeaseHolder) :
        LiveViewDomainError("Live view session '$sessionId' requires your control lease (held by ${holder.displayLabel}).")
    data class LeaseExpired(val sessionId: String) :
        LiveViewDomainError("Control lease for '$sessionId' expired. Acquire control again.")
    data class AccessModeDenied(val sessionId: String, val mode: LiveViewAccessMode) :
        LiveViewDomainError("Access mode '${mode.label}' denies control on session '$sessionId'.")
    data class InvalidInputAction(val reason: String) :
        LiveViewDomainError("Invalid live view input: $reason")
    data class InvalidFrameMetadata(val reason: String) :
        LiveViewDomainError("Invalid frame metadata: $reason")
    data class Offline(val reason: String) : LiveViewDomainError(reason)
}

/** Async client contract for the Live View domain (implemented by UniFFI bridge or Preview client). */
interface LiveViewClient {
    suspend fun listSessions(): List<LiveViewSession>
    suspend fun openSession(
        sessionId: String,
        targetKind: LiveViewTargetKind,
        targetId: String,
        accessMode: LiveViewAccessMode,
    ): LiveViewSession
    suspend fun setSessionStatus(sessionId: String, status: LiveViewSessionStatus): LiveViewSession
    suspend fun setAccessMode(sessionId: String, mode: LiveViewAccessMode): LiveViewSession
    suspend fun setPrivacyCurtain(sessionId: String, state: PrivacyCurtainState): LiveViewSession
    suspend fun ingestFrameTelemetry(sessionId: String, frame: LiveViewFrameTelemetryInput): LiveViewSession
    suspend fun acquireControl(sessionId: String, nowMs: Long, ttlMs: Long): LiveViewSession
    suspend fun releaseControl(sessionId: String): LiveViewSession
    suspend fun dispatchInput(sessionId: String, action: LiveViewInputAction, nowMs: Long): ValidatedLiveViewInput

    /**
     * Lease-bound input dispatch: verifies that the host's active local control lease still
     * matches [expectedLeaseId] (when non-null) before applying [action].
     */
    suspend fun dispatchInput(
        sessionId: String,
        action: LiveViewInputAction,
        nowMs: Long,
        expectedLeaseId: String?,
    ): ValidatedLiveViewInput {
        if (expectedLeaseId != null) {
            throw LiveViewDomainError.ControlLeaseRequired(sessionId, ControlLeaseHolder.NONE)
        }
        return dispatchInput(sessionId, action, nowMs)
    }
    suspend fun emergencyStop(sessionId: String): LiveViewSession
}

/** Deterministic Mutex-safe in-memory client mirroring `LiveViewStore` fail-closed invariants. */
class PreviewLiveViewClient(
    sessions: List<LiveViewSession> = LiveViewSession.previewSessions,
    isOffline: Boolean = false,
) : LiveViewClient {
    private data class SessionRecord(
        var session: LiveViewSession,
        val frameTimestampsMs: ArrayDeque<Long> = ArrayDeque(),
        var hasPrivacyWatermark: Boolean = false,
        var privacyWatermarkSeq: Long = 0L,
    )

    private val mutex = Mutex()
    private val environmentId: String = sessions.firstOrNull()?.environmentId ?: "env-mac-studio"
    private val recordsById: MutableMap<String, SessionRecord> =
        sessions.associate { it.sessionId to SessionRecord(session = it) }.toMutableMap()
    private val sessionOrder: MutableList<String> = sessions.map { it.sessionId }.toMutableList()
    private var nextLeaseSeq: Long = 0L
    private var isOffline: Boolean = isOffline

    suspend fun setOffline(offline: Boolean) = mutex.withLock { isOffline = offline }

    override suspend fun listSessions(): List<LiveViewSession> = mutex.withLock {
        requireOnline()
        sessionOrder.mapNotNull { recordsById[it]?.session }
    }

    override suspend fun openSession(
        sessionId: String,
        targetKind: LiveViewTargetKind,
        targetId: String,
        accessMode: LiveViewAccessMode,
    ): LiveViewSession = mutex.withLock {
        requireOnline()
        if (sessionId.trim().isEmpty() || sessionId.toByteArray(Charsets.UTF_8).size > 1_024 || targetId.trim().isEmpty()) {
            throw LiveViewDomainError.InvalidFrameMetadata("session_id (1...1024 bytes) and target_id must be non-empty")
        }
        val session = LiveViewSession(
            sessionId = sessionId,
            environmentId = environmentId,
            targetKind = targetKind,
            targetId = targetId,
            accessMode = accessMode,
            status = LiveViewSessionStatus.CONNECTING,
            privacyCurtain = if (accessMode == LiveViewAccessMode.OFF) {
                PrivacyCurtainState.Engaged(PrivacyCurtainReason.ACCESS_OFF)
            } else {
                PrivacyCurtainState.Engaged(PrivacyCurtainReason.AWAITING_VERIFICATION)
            },
            controlLease = ControlLease.NONE,
            telemetry = LiveViewTelemetry(frameRedacted = true),
        )
        recordsById[sessionId] = SessionRecord(session = session)
        if (!sessionOrder.contains(sessionId)) sessionOrder.add(sessionId)
        session
    }

    override suspend fun setSessionStatus(sessionId: String, status: LiveViewSessionStatus): LiveViewSession =
        mutex.withLock {
            requireOnline()
            val record = recordsById[sessionId] ?: throw LiveViewDomainError.SessionNotFound(sessionId)
            var next = record.session.copy(status = status)
            if (status != LiveViewSessionStatus.STREAMING) next = next.copy(controlLease = ControlLease.NONE)
            if (status == LiveViewSessionStatus.STOPPED || status == LiveViewSessionStatus.ERROR) {
                next = next.copy(telemetry = next.telemetry.copy(frameRedacted = true))
                record.frameTimestampsMs.clear()
            }
            record.session = next
            next
        }

    override suspend fun setAccessMode(sessionId: String, mode: LiveViewAccessMode): LiveViewSession =
        mutex.withLock {
            requireOnline()
            val record = recordsById[sessionId] ?: throw LiveViewDomainError.SessionNotFound(sessionId)
            var next = record.session.copy(accessMode = mode)
            if (mode != LiveViewAccessMode.CONTROL && next.controlLease.holder == ControlLeaseHolder.LOCAL_OPERATOR) {
                next = next.copy(controlLease = ControlLease.NONE)
            }
            if (mode == LiveViewAccessMode.OFF) {
                next = next.copy(
                    privacyCurtain = PrivacyCurtainState.Engaged(PrivacyCurtainReason.ACCESS_OFF),
                    telemetry = next.telemetry.copy(frameRedacted = true),
                )
            }
            record.session = next
            next
        }

    override suspend fun setPrivacyCurtain(sessionId: String, state: PrivacyCurtainState): LiveViewSession =
        mutex.withLock {
            requireOnline()
            val record = recordsById[sessionId] ?: throw LiveViewDomainError.SessionNotFound(sessionId)
            val effective = if (record.session.accessMode == LiveViewAccessMode.OFF) {
                PrivacyCurtainState.Engaged(PrivacyCurtainReason.ACCESS_OFF)
            } else {
                state
            }
            val frameRedacted = if (effective.isClear) {
                // Fail-closed parity with Rust LiveViewStore: clearing the curtain keeps frameRedacted=true
                // until a subsequent verified clear frame arrives via ingestFrameTelemetry(curtainEngaged=false).
                record.session.telemetry.frameRedacted
            } else {
                if (record.session.telemetry.framesReceived > 0L) {
                    record.hasPrivacyWatermark = true
                    record.privacyWatermarkSeq = maxOf(record.privacyWatermarkSeq, record.session.telemetry.lastFrameSeq)
                }
                true
            }
            record.session = record.session.copy(
                privacyCurtain = effective,
                telemetry = record.session.telemetry.copy(frameRedacted = frameRedacted),
            )
            record.session
        }

    override suspend fun ingestFrameTelemetry(
        sessionId: String,
        frame: LiveViewFrameTelemetryInput,
    ): LiveViewSession = mutex.withLock {
        requireOnline()
        val record = recordsById[sessionId] ?: throw LiveViewDomainError.SessionNotFound(sessionId)
        if (record.session.status == LiveViewSessionStatus.STOPPED || record.session.status == LiveViewSessionStatus.ERROR) {
            throw LiveViewDomainError.SessionInactive(sessionId)
        }
        val prevWatermark = if (record.hasPrivacyWatermark) record.privacyWatermarkSeq else null
        val incomingCurtain = effectiveCurtain(record.session.accessMode, frame)
        if (!incomingCurtain.isClear) {
            record.hasPrivacyWatermark = true
            record.privacyWatermarkSeq = maxOf(record.privacyWatermarkSeq, frame.seq)
            record.session = record.session.copy(
                privacyCurtain = incomingCurtain,
                telemetry = record.session.telemetry.copy(frameRedacted = true),
            )
        }
        LiveViewValidation.validateFrameDimensions(frame)

        val seqStale = (record.session.telemetry.framesReceived > 0L && frame.seq <= record.session.telemetry.lastFrameSeq) ||
            (prevWatermark != null && frame.seq <= prevWatermark)
        if (seqStale) {
            record.session = record.session.copy(
                telemetry = record.session.telemetry.copy(framesDropped = record.session.telemetry.framesDropped + 1L),
            )
        } else {
            record.hasPrivacyWatermark = true
            record.privacyWatermarkSeq = maxOf(record.privacyWatermarkSeq, frame.seq)
            val nextStatus = if (record.session.status == LiveViewSessionStatus.CONNECTING) {
                LiveViewSessionStatus.STREAMING
            } else {
                record.session.status
            }
            if (record.frameTimestampsMs.size >= 30) record.frameTimestampsMs.removeFirst()
            record.frameTimestampsMs.addLast(frame.capturedAtMs)
            record.session = record.session.copy(
                status = nextStatus,
                privacyCurtain = incomingCurtain,
                telemetry = record.session.telemetry.copy(
                    frameWidth = frame.frameWidth,
                    frameHeight = frame.frameHeight,
                    viewportWidth = frame.viewportWidth,
                    viewportHeight = frame.viewportHeight,
                    lastFrameSeq = frame.seq,
                    framesReceived = record.session.telemetry.framesReceived + 1L,
                    lastFrameAgeMs = frame.ageMs,
                    lastFrameAtMs = frame.capturedAtMs,
                    estimatedFpsX10 = LiveViewValidation.computeFpsX10(record.frameTimestampsMs.toList()),
                    frameRedacted = !incomingCurtain.isClear,
                ),
            )
        }
        record.session
    }

    override suspend fun acquireControl(sessionId: String, nowMs: Long, ttlMs: Long): LiveViewSession =
        mutex.withLock {
            requireOnline()
            val session = requireStreamingControlClear(sessionId)
            val record = recordsById[session.sessionId] ?: throw LiveViewDomainError.SessionNotFound(sessionId)
            nextLeaseSeq += 1L
            record.session = record.session.copy(
                controlLease = ControlLease(
                    holder = ControlLeaseHolder.LOCAL_OPERATOR,
                    leaseId = String.format(Locale.US, "lease_%06d", nextLeaseSeq),
                    grantedAtMs = nowMs,
                    expiresAtMs = nowMs + maxOf(1_000L, ttlMs),
                ),
            )
            record.session
        }

    override suspend fun releaseControl(sessionId: String): LiveViewSession = mutex.withLock {
        requireOnline()
        val record = recordsById[sessionId] ?: throw LiveViewDomainError.SessionNotFound(sessionId)
        record.session = record.session.copy(controlLease = ControlLease.NONE)
        record.session
    }

    override suspend fun dispatchInput(
        sessionId: String,
        action: LiveViewInputAction,
        nowMs: Long,
    ): ValidatedLiveViewInput = dispatchInput(
        sessionId = sessionId,
        action = action,
        nowMs = nowMs,
        expectedLeaseId = null,
    )

    override suspend fun dispatchInput(
        sessionId: String,
        action: LiveViewInputAction,
        nowMs: Long,
        expectedLeaseId: String?,
    ): ValidatedLiveViewInput = mutex.withLock {
        requireOnline()
        val session = requireStreamingControlClear(sessionId)
        if (session.controlLease.holder != ControlLeaseHolder.LOCAL_OPERATOR) {
            throw LiveViewDomainError.ControlLeaseRequired(sessionId, session.controlLease.holder)
        }
        val rawLeaseId = session.controlLease.leaseId
        if (rawLeaseId == null || rawLeaseId.trim().isEmpty()) {
            throw LiveViewDomainError.ControlLeaseRequired(sessionId, ControlLeaseHolder.NONE)
        }
        if (expectedLeaseId != null && rawLeaseId != expectedLeaseId) {
            throw LiveViewDomainError.ControlLeaseRequired(sessionId, session.controlLease.holder)
        }
        if (nowMs < session.controlLease.grantedAtMs || nowMs >= session.controlLease.expiresAtMs) {
            recordsById[sessionId]?.let { it.session = it.session.copy(controlLease = ControlLease.NONE) }
            throw LiveViewDomainError.LeaseExpired(sessionId)
        }
        val (clampedAction, wasClamped) = LiveViewValidation.validateAndClampAction(
            targetKind = session.targetKind,
            viewportWidth = session.telemetry.viewportWidth,
            viewportHeight = session.telemetry.viewportHeight,
            action = action,
        )
        ValidatedLiveViewInput(
            sessionId = sessionId,
            clampedAction = clampedAction,
            wasClamped = wasClamped,
            rpcMethod = "live_view.input",
            payloadByteCount = LiveViewValidation.payloadByteCount(clampedAction),
        )
    }

    override suspend fun emergencyStop(sessionId: String): LiveViewSession = mutex.withLock {
        val record = recordsById[sessionId] ?: throw LiveViewDomainError.SessionNotFound(sessionId)
        record.session = record.session.copy(
            controlLease = ControlLease.NONE,
            accessMode = LiveViewAccessMode.OFF,
            privacyCurtain = PrivacyCurtainState.Engaged(PrivacyCurtainReason.ACCESS_OFF),
            telemetry = record.session.telemetry.copy(frameRedacted = true),
        )
        record.session
    }

    private fun requireOnline() {
        if (isOffline) {
            throw LiveViewDomainError.Offline("Host is offline. Live View stays fail-closed until reconnected.")
        }
    }

    private fun requireStreamingControlClear(sessionId: String): LiveViewSession {
        val record = recordsById[sessionId] ?: throw LiveViewDomainError.SessionNotFound(sessionId)
        val session = record.session
        if (session.status != LiveViewSessionStatus.STREAMING) throw LiveViewDomainError.SessionInactive(sessionId)
        if (session.accessMode != LiveViewAccessMode.CONTROL) {
            throw LiveViewDomainError.AccessModeDenied(sessionId, session.accessMode)
        }
        session.privacyCurtain.engagedReason?.let { throw LiveViewDomainError.PrivacyCurtainActive(sessionId, it) }
        return session
    }

    private fun effectiveCurtain(accessMode: LiveViewAccessMode, frame: LiveViewFrameTelemetryInput): PrivacyCurtainState =
        when {
            accessMode == LiveViewAccessMode.OFF -> PrivacyCurtainState.Engaged(PrivacyCurtainReason.ACCESS_OFF)
            frame.curtainEngaged == false -> PrivacyCurtainState.Clear
            else -> PrivacyCurtainState.Engaged(frame.curtainReason ?: PrivacyCurtainReason.UNKNOWN)
        }
}
