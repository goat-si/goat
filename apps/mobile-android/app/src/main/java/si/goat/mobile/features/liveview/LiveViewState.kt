package si.goat.mobile.features.liveview

import kotlin.math.abs

/** High-level load state for the Live View screen. */
sealed class LiveViewLoadState {
    data object Idle : LiveViewLoadState()
    data object Loading : LiveViewLoadState()
    data object Loaded : LiveViewLoadState()
    data class Offline(val reason: String) : LiveViewLoadState()
    data class Failed(val message: String) : LiveViewLoadState()
}

/**
 * Strictly redacted keystroke dispatch metadata.
 *
 * Stores ONLY counts, payload byte length, and timestamps — NEVER retains plaintext input history.
 */
data class RedactedKeystrokeState(
    val dispatchedCount: Int = 0,
    val lastPayloadByteCount: Int = 0,
    val lastDispatchedAtMs: Long? = null,
    val isMasked: Boolean = true,
) {
    val confirmationLabel: String?
        get() = if (dispatchedCount > 0) "Sent $lastPayloadByteCount bytes redacted" else null

    override fun toString(): String =
        "RedactedKeystrokeState(dispatchedCount: $dispatchedCount, " +
            "lastPayloadByteCount: $lastPayloadByteCount, isMasked: $isMasked)"
}

/**
 * Sanitized feedback banner displayed above or below the Live View viewport.
 * Never carries raw keystroke or secret content.
 */
data class LiveViewActionFeedback(
    val message: String,
    val tone: Tone,
) {
    enum class Tone { NEUTRAL, SUCCESS, WARNING, DANGER }
}

/** Visual reticle indicator showing the last clamped viewport coordinate dispatched (never carries text). */
data class LiveViewTouchIndicator(
    val normalizedX: Float,
    val normalizedY: Float,
    val label: String,
)

/** Immutable UI state snapshot published by [LiveViewViewModel]. */
data class LiveViewUiState(
    val loadState: LiveViewLoadState = LiveViewLoadState.Idle,
    val sessions: List<LiveViewSession> = emptyList(),
    val selectedSessionId: String? = null,
    /** Ephemeral secure input buffer. Wiped immediately on send, emergency stop, or curtain engage. */
    val pendingSecureText: String = "",
    val keystrokeState: RedactedKeystrokeState = RedactedKeystrokeState(),
    val lastValidatedInput: ValidatedLiveViewInput? = null,
    val lastTouchIndicator: LiveViewTouchIndicator? = null,
    val feedback: LiveViewActionFeedback? = null,
    val lastError: LiveViewDomainError? = null,
) {
    val selectedSession: LiveViewSession?
        get() = selectedSessionId?.let { id -> sessions.firstOrNull { it.sessionId == id } }
            ?: sessions.firstOrNull()

    /**
     * Fail-closed overlay visibility: true whenever session is missing, access is OFF, curtain is
     * not [PrivacyCurtainState.Clear], frame is redacted, viewport/frames are unverified, or
     * session is not actively [LiveViewSessionStatus.STREAMING].
     */
    val isCurtainOverlayVisible: Boolean
        get() {
            val session = selectedSession ?: return true
            return session.accessMode == LiveViewAccessMode.OFF ||
                !session.privacyCurtain.isClear ||
                session.telemetry.frameRedacted ||
                session.telemetry.framesReceived <= 0L ||
                session.telemetry.viewportWidth <= 0 ||
                session.telemetry.viewportHeight <= 0 ||
                session.status != LiveViewSessionStatus.STREAMING
        }

    val activeCurtainReason: PrivacyCurtainReason
        get() {
            val session = selectedSession ?: return PrivacyCurtainReason.AWAITING_VERIFICATION
            if (session.accessMode == LiveViewAccessMode.OFF) {
                return PrivacyCurtainReason.ACCESS_OFF
            }
            session.privacyCurtain.engagedReason?.let { return it }
            return PrivacyCurtainReason.AWAITING_VERIFICATION
        }

    fun hasActiveLocalControlLease(nowMs: Long): Boolean {
        val session = selectedSession ?: return false
        if (isCurtainOverlayVisible) return false
        return session.accessMode == LiveViewAccessMode.CONTROL &&
            session.controlLease.holder == ControlLeaseHolder.LOCAL_OPERATOR &&
            !session.controlLease.leaseId.isNullOrBlank() &&
            session.controlLease.isActive(nowMs)
    }

    fun leaseRemainingSeconds(nowMs: Long): Int =
        selectedSession?.controlLease?.remainingSeconds(nowMs) ?: 0

    override fun toString(): String =
        "LiveViewUiState(loadState=$loadState, sessions=${sessions.size}, " +
            "selectedSessionId=$selectedSessionId, " +
            "pendingSecureText=<${pendingSecureText.toByteArray(Charsets.UTF_8).size} bytes>, " +
            "keystrokeState=$keystrokeState, lastValidatedInput=$lastValidatedInput, " +
            "feedback=$feedback, lastError=$lastError)"
}

/** Validation, FPS estimation, and viewport coordinate clamping mirroring `live_view/validation.rs` & iOS. */
object LiveViewValidation {
    fun validateFrameDimensions(frame: LiveViewFrameTelemetryInput) {
        if (frame.frameWidth <= 0 || frame.frameHeight <= 0 ||
            frame.viewportWidth <= 0 || frame.viewportHeight <= 0
        ) {
            throw LiveViewDomainError.InvalidFrameMetadata(
                "frame and viewport dimensions must be non-zero",
            )
        }
        if (frame.frameWidth > MAX_LIVE_VIEW_DIMENSION ||
            frame.frameHeight > MAX_LIVE_VIEW_DIMENSION ||
            frame.viewportWidth > MAX_LIVE_VIEW_DIMENSION ||
            frame.viewportHeight > MAX_LIVE_VIEW_DIMENSION
        ) {
            throw LiveViewDomainError.InvalidFrameMetadata(
                "dimensions exceed $MAX_LIVE_VIEW_DIMENSION",
            )
        }
    }

    fun computeFpsX10(timestamps: List<Long>): Int {
        if (timestamps.size < 2) return 0
        val first = timestamps.first()
        val last = timestamps.last()
        val elapsed = if (last >= first) last - first else 0L
        if (elapsed <= 0L) return 0
        val count = (timestamps.size - 1).toLong()
        val numerator = if (count > Long.MAX_VALUE / 10_000L) Long.MAX_VALUE else count * 10_000L
        return minOf(numerator / elapsed, Int.MAX_VALUE.toLong()).toInt()
    }

    fun payloadByteCount(action: LiveViewInputAction): Int = when (action) {
        is LiveViewInputAction.TextInput -> action.text.toByteArray(Charsets.UTF_8).size
        is LiveViewInputAction.KeyPress -> action.key.toByteArray(Charsets.UTF_8).size
        else -> action.toString().toByteArray(Charsets.UTF_8).size
    }

    private fun clampPoint(
        x: Double,
        y: Double,
        viewportWidth: Int,
        viewportHeight: Int,
    ): Triple<Double, Double, Boolean> {
        if (viewportWidth <= 0 || viewportHeight <= 0) {
            throw LiveViewDomainError.InvalidInputAction("viewport dimensions are not yet known")
        }
        if (!x.isFinite() || !y.isFinite()) {
            throw LiveViewDomainError.InvalidInputAction("coordinates must be finite numbers")
        }
        val cx = x.coerceIn(0.0, viewportWidth.toDouble())
        val cy = y.coerceIn(0.0, viewportHeight.toDouble())
        val ulp = Math.ulp(1.0)
        val clamped = abs(cx - x) > ulp || abs(cy - y) > ulp
        return Triple(cx, cy, clamped)
    }

    fun validateAndClampAction(
        targetKind: LiveViewTargetKind,
        viewportWidth: Int,
        viewportHeight: Int,
        action: LiveViewInputAction,
    ): Pair<LiveViewInputAction, Boolean> = when (action) {
        is LiveViewInputAction.Tap -> {
            val (cx, cy, clamped) = clampPoint(action.x, action.y, viewportWidth, viewportHeight)
            LiveViewInputAction.Tap(cx, cy) to clamped
        }

        is LiveViewInputAction.PointerMove -> {
            val (cx, cy, clamped) = clampPoint(action.x, action.y, viewportWidth, viewportHeight)
            LiveViewInputAction.PointerMove(cx, cy) to clamped
        }

        is LiveViewInputAction.PointerDown -> {
            val (cx, cy, clamped) = clampPoint(action.x, action.y, viewportWidth, viewportHeight)
            LiveViewInputAction.PointerDown(cx, cy, action.button) to clamped
        }

        is LiveViewInputAction.PointerUp -> {
            val (cx, cy, clamped) = clampPoint(action.x, action.y, viewportWidth, viewportHeight)
            LiveViewInputAction.PointerUp(cx, cy, action.button) to clamped
        }

        is LiveViewInputAction.Scroll -> {
            if (!action.deltaX.isFinite() || !action.deltaY.isFinite()) {
                throw LiveViewDomainError.InvalidInputAction("scroll deltas must be finite numbers")
            }
            val (cx, cy, pointClamped) = clampPoint(action.x, action.y, viewportWidth, viewportHeight)
            val cdx = action.deltaX.coerceIn(-MAX_LIVE_VIEW_SCROLL_DELTA, MAX_LIVE_VIEW_SCROLL_DELTA)
            val cdy = action.deltaY.coerceIn(-MAX_LIVE_VIEW_SCROLL_DELTA, MAX_LIVE_VIEW_SCROLL_DELTA)
            val ulp = Math.ulp(1.0)
            val deltaClamped = abs(cdx - action.deltaX) > ulp || abs(cdy - action.deltaY) > ulp
            LiveViewInputAction.Scroll(cx, cy, cdx, cdy) to (pointClamped || deltaClamped)
        }

        is LiveViewInputAction.Swipe -> {
            val (sx, sy, startClamped) = clampPoint(action.startX, action.startY, viewportWidth, viewportHeight)
            val (ex, ey, endClamped) = clampPoint(action.endX, action.endY, viewportWidth, viewportHeight)
            val clampedDur = action.durationMs.coerceIn(
                MIN_LIVE_VIEW_SWIPE_DURATION_MS,
                MAX_LIVE_VIEW_SWIPE_DURATION_MS,
            )
            LiveViewInputAction.Swipe(sx, sy, ex, ey, clampedDur) to
                (startClamped || endClamped || clampedDur != action.durationMs)
        }

        is LiveViewInputAction.TextInput -> {
            val text = action.text
            val scalarCount = text.codePointCount(0, text.length)
            if (scalarCount == 0 || scalarCount > MAX_LIVE_VIEW_TEXT_CHARS) {
                throw LiveViewDomainError.InvalidInputAction(
                    "text input must be 1...$MAX_LIVE_VIEW_TEXT_CHARS chars",
                )
            }
            var idx = 0
            while (idx < text.length) {
                val cp = text.codePointAt(idx)
                val allowedWhitespace = cp == '\n'.code || cp == '\r'.code || cp == '\t'.code
                if (Character.isISOControl(cp) && !allowedWhitespace) {
                    throw LiveViewDomainError.InvalidInputAction(
                        "text input contains forbidden control characters",
                    )
                }
                idx += Character.charCount(cp)
            }
            LiveViewInputAction.TextInput(text) to false
        }

        is LiveViewInputAction.KeyPress -> {
            val trimmed = action.key.trim()
            val scalarCount = trimmed.codePointCount(0, trimmed.length)
            if (trimmed.isEmpty() || scalarCount > 64 || containsIsoControl(trimmed)) {
                throw LiveViewDomainError.InvalidInputAction(
                    "key name must be 1...64 printable characters",
                )
            }
            LiveViewInputAction.KeyPress(trimmed, action.down) to false
        }

        is LiveViewInputAction.HistoryNavigate -> {
            if (targetKind != LiveViewTargetKind.BROWSER_TAB) {
                throw LiveViewDomainError.InvalidInputAction(
                    "history navigation is only valid on browser tabs",
                )
            }
            LiveViewInputAction.HistoryNavigate(action.back) to false
        }
    }

    private fun containsIsoControl(value: String): Boolean {
        var idx = 0
        while (idx < value.length) {
            val cp = value.codePointAt(idx)
            if (Character.isISOControl(cp)) return true
            idx += Character.charCount(cp)
        }
        return false
    }
}

internal val DEFAULT_PREVIEW_LIVE_SESSIONS: List<LiveViewSession> = listOf(
    LiveViewSession(
        sessionId = "lv-browser-01",
        environmentId = "env-mac-studio",
        targetKind = LiveViewTargetKind.BROWSER_TAB,
        targetId = "tab:github-pr-6441",
        accessMode = LiveViewAccessMode.CONTROL,
        status = LiveViewSessionStatus.STREAMING,
        privacyCurtain = PrivacyCurtainState.Engaged(PrivacyCurtainReason.AWAITING_VERIFICATION),
        controlLease = ControlLease.NONE,
        telemetry = LiveViewTelemetry(
            frameWidth = 1440,
            frameHeight = 900,
            viewportWidth = 1440,
            viewportHeight = 900,
            lastFrameSeq = 1L,
            framesReceived = 1L,
            framesDropped = 0L,
            estimatedFpsX10 = 300,
            lastFrameAgeMs = 18L,
            lastFrameAtMs = 1_765_000_500_000L,
            frameRedacted = true,
        ),
    ),
    LiveViewSession(
        sessionId = "lv-desktop-01",
        environmentId = "env-mac-studio",
        targetKind = LiveViewTargetKind.DESKTOP_APP,
        targetId = "app:Xcode",
        accessMode = LiveViewAccessMode.VIEW_ONLY,
        status = LiveViewSessionStatus.STREAMING,
        privacyCurtain = PrivacyCurtainState.Engaged(PrivacyCurtainReason.SECURE_FIELD),
        controlLease = ControlLease.NONE,
        telemetry = LiveViewTelemetry(
            frameWidth = 1512,
            frameHeight = 982,
            viewportWidth = 1512,
            viewportHeight = 982,
            lastFrameSeq = 12L,
            framesReceived = 12L,
            framesDropped = 1L,
            estimatedFpsX10 = 245,
            lastFrameAgeMs = 24L,
            lastFrameAtMs = 1_765_000_500_200L,
            frameRedacted = true,
        ),
    ),
    LiveViewSession(
        sessionId = "lv-phone-01",
        environmentId = "env-mac-studio",
        targetKind = LiveViewTargetKind.PHONE_DEVICE,
        targetId = "sim:GOAT-Dev-iPhone",
        accessMode = LiveViewAccessMode.CONTROL,
        status = LiveViewSessionStatus.STREAMING,
        privacyCurtain = PrivacyCurtainState.Engaged(PrivacyCurtainReason.SCREEN_LOCKED),
        controlLease = ControlLease.NONE,
        telemetry = LiveViewTelemetry(
            frameWidth = 393,
            frameHeight = 852,
            viewportWidth = 393,
            viewportHeight = 852,
            lastFrameSeq = 4L,
            framesReceived = 4L,
            framesDropped = 0L,
            estimatedFpsX10 = 600,
            lastFrameAgeMs = 12L,
            lastFrameAtMs = 1_765_000_500_400L,
            frameRedacted = true,
        ),
    ),
)
