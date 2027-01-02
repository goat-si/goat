package ai.trygoat.bridge.rpc

import ai.trygoat.bridge.access.BoundedPass
import ai.trygoat.bridge.access.PassDeadline
import ai.trygoat.bridge.access.PasswordFields
import ai.trygoat.bridge.access.ScreenPolicy
import ai.trygoat.bridge.access.ScreenRead
import ai.trygoat.bridge.access.ScreenTree
import ai.trygoat.bridge.access.ScreenTreeExtractor
import ai.trygoat.bridge.access.SensitivePackageGuard
import ai.trygoat.bridge.access.TouchPath
import ai.trygoat.bridge.access.UiNode
import ai.trygoat.bridge.access.WindowKind
import ai.trygoat.bridge.control.BridgeControlState
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.control.TouchFence
import ai.trygoat.bridge.diag.NotificationDisconnect
import ai.trygoat.bridge.notify.ActionKeys
import ai.trygoat.bridge.notify.ActionResult
import ai.trygoat.bridge.notify.ActionTarget
import ai.trygoat.bridge.notify.KeyedHash
import ai.trygoat.bridge.notify.NotificationItem
import ai.trygoat.bridge.notify.NotificationPort
import ai.trygoat.bridge.notify.OperationIdempotencyStore
import ai.trygoat.bridge.notify.ProtectedTextMatcher
import ai.trygoat.bridge.notify.ReplyAck
import ai.trygoat.bridge.notify.ReplyResult
import ai.trygoat.bridge.notify.SpentActions
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.util.Base64
import java.util.UUID
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sin

/**
 * Runs the operations of goat2-android-bridge/v1. Each one checks that control is allowed when it starts, directly before it
 * touches another app, and before it returns anything it read. Callers run operations one at a time, except the ones in
 * [IMMEDIATE_OPS].
 */
class BridgeRpcDispatcher(
    private val control: BridgeControlState,
    private val guard: SensitivePackageGuard,
    private val matcher: ProtectedTextMatcher,
    private val hashes: KeyedHash,
    private val idempotency: OperationIdempotencyStore,
    private val spent: SpentActions,
    private val device: () -> DevicePort?,
    private val presence: () -> PresencePort?,
    private val notifications: () -> NotificationPort?,
    private val health: () -> HealthInfo,
    private val files: FileOperations,
    private val passes: BoundedPass = BoundedPass(),
    private val onActivity: () -> Unit = {},
) {
    private class Snapshot(val id: String, val packageName: String, val nodes: Map<String, UiNode>)

    /** What one bounded look at the screen found. [tree] is empty when the host may not see the screen. */
    private class Look(val read: ScreenRead, val locked: Boolean, val hidden: Boolean, val tree: ScreenTree)

    private val policy = ScreenPolicy(guard)
    private val extractor = ScreenTreeExtractor(policy, matcher)
    private val actionKeys = ActionKeys()

    @Volatile
    private var latest: Snapshot? = null

    init {
        control.addListener { _, _, _ ->
            latest = null
            actionKeys.clear()
        }
    }

    /** [session] names the connection the request came over. It never comes from the host. */
    suspend fun dispatch(request: BridgeRequest, session: String): String = try {
        BridgeWire.success(request.id, run(request, session))
    } catch (error: CancellationException) {
        throw error
    } catch (error: BridgeException) {
        BridgeWire.failure(request.id, error)
    } catch (error: Exception) {
        // The class name is enough to find the cause. Messages of other apps or of Android can hold screen text.
        val kind = error.javaClass.simpleName
        BridgeWire.failure(request.id, BridgeException(ErrorCode.INTERNAL, "The phone could not finish this ($kind)."))
    }

    /** Holds a request that names no pause epoch to the one it arrived in. Called before it waits for its turn. */
    fun onArrival(request: BridgeRequest): BridgeRequest = request.heldTo(control.snapshot().pauseEpoch)

    fun endSession(session: String) = actionKeys.endSession(session)

    private suspend fun run(request: BridgeRequest, session: String): JSONObject {
        when (request.op) {
            "health" -> return health()
            "control_state" -> return controlState(request.params)
        }
        val operation: suspend (BridgeRequest, Long) -> JSONObject = when (request.op) {
            "observe" -> { _, generation -> observe(generation) }
            "screenshot" -> { _, generation -> screenshot(generation) }
            "tap" -> { it, generation -> tap(it.params, generation) }
            "swipe" -> { it, generation -> swipe(it.params, generation) }
            "pinch" -> { it, generation -> pinch(it.params, generation) }
            "rotate" -> { it, generation -> rotate(it.params, generation) }
            "type" -> { it, generation -> type(it.params, generation) }
            "press" -> { it, generation -> press(it.params, generation) }
            "open_app" -> { it, generation -> openApp(it.params, generation) }
            "resolve_url" -> { it, generation -> resolveUrl(it.params, generation) }
            "notifications_list" -> { _, generation -> notificationsList(generation, session) }
            "notification_reply" -> { it, generation -> notificationReply(it, generation) }
            "notification_action" -> { it, generation -> notificationAction(it.params, generation, session) }
            "file_list" -> { _, generation -> withFiles(generation) { files.list() } }
            "file_read" -> { it, generation -> withFiles(generation) { _ -> files.read(it.params) } }
            "file_remove" -> { it, generation -> withFiles(generation) { _ -> files.remove(it.params) } }
            "file_put" -> { it, generation -> withFiles(generation) { allowed -> files.put(it.params, allowed) } }
            else -> throw BridgeException(ErrorCode.UNKNOWN_OP, "This phone does not know the operation.")
        }
        val generation = control.requireActive()
        // Read after the generation: a pause from here on is noticed by that one.
        if (request.op in ACTING_OPS && request.pauseEpoch != null && request.pauseEpoch != control.snapshot().pauseEpoch) {
            throw BridgeException(ErrorCode.STALE_SNAPSHOT, "The phone was paused after this was asked for. Observe again.")
        }
        onActivity()
        return control.use.work { operation(request, generation) }
    }

    private suspend fun health(): JSONObject {
        val info = health.invoke()
        val before = control.snapshot()
        var screenError: String? = null
        val read = if (before.paused || before.revoked) {
            null
        } else {
            try {
                readForHealth()
            } catch (error: CancellationException) {
                throw error
            } catch (error: BridgeException) {
                // Said and not thrown: the phone is there, and a host ends the connection when health fails.
                screenError = error.code.wire
                null
            } catch (_: Exception) {
                null
            }
        }
        val state = control.snapshot()
        val active = if (state.generation == before.generation) read?.active else null
        // The name of a protected app is private too.
        val hidden = active == null || read == null || policy.isProtected(active, read.size)
        return JSONObject()
            .put("protocol", BridgeProtocol.VERSION)
            .put("deviceId", info.deviceId)
            .put("model", info.model)
            .put("osVersion", info.osVersion)
            .put("sdkInt", info.sdkInt)
            .put("appVersion", info.appVersion)
            .put("paused", state.paused)
            .put("revoked", state.revoked)
            .put("pauseEpoch", state.pauseEpoch)
            .putOpt("screenError", screenError)
            .put("locked", info.locked)
            .put("accessibilityEnabled", info.accessibilityEnabled)
            .put("notificationAccessEnabled", info.notificationAccessEnabled)
            .putOpt("accessibilityDisconnectReason", info.accessibilityDisconnect?.wire)
            .putOpt("notificationDisconnectReason", info.notificationDisconnect?.wire)
            .put("batteryExempt", info.batteryExempt)
            .putOpt("activePackage", if (hidden) null else active?.packageName)
            .put("secureWindow", active != null && hidden)
            .put("penConnected", info.penConnected)
            .put("screenshotSupported", info.screenshotSupported)
            .put("screenCovered", info.screenCovered)
    }

    private fun controlState(params: JSONObject): JSONObject {
        when (params.requiredString("action", 32)) {
            "pause" -> control.pause(Origin.HOST)
            "resume" -> {
                if (control.snapshot().revoked) throw BridgeException(ErrorCode.REVOKED, "Access to this phone was revoked.")
                if (!control.resume(Origin.HOST)) {
                    throw BridgeException(ErrorCode.PAUSED, "Paused on the phone. Only the person can resume.")
                }
            }
            "revoke_all" -> control.revoke(Origin.HOST)
            else -> throw BridgeException(ErrorCode.INVALID_PARAMS, "action is not known.")
        }
        val state = control.snapshot()
        return JSONObject().put("paused", state.paused).put("revoked", state.revoked).put("pauseEpoch", state.pauseEpoch)
    }

    private suspend fun observe(generation: Long): JSONObject {
        val port = requireDevice()
        val look = look(port, passes.deadline(LOOK_PASS_MS), policy::hidesObserve)
        val (read, hidden, tree) = Triple(look.read, look.hidden, look.tree)
        val active = policy.requireActive(read)
        val snapshot = Snapshot(UUID.randomUUID().toString(), active.packageName.orEmpty(), tree.elements.associate { it.ref to it.node })
        val result = JSONObject()
            .put("snapshotId", snapshot.id)
            .put("packageName", if (hidden) "" else snapshot.packageName)
            .put("width", read.size.width)
            .put("height", read.size.height)
            .put("orientation", if (read.size.width > read.size.height) "landscape" else "portrait")
            .put("locked", look.locked)
            .put("secureScreen", hidden)
            .putOpt("activityName", if (hidden) null else read.activityName)
            .put("nodes", nodesJson(tree))
        if (tree.protectedTextHashes.isNotEmpty()) result.put("protectedTextHashes", JSONArray(tree.protectedTextHashes))
        control.requireActive(generation)
        latest = snapshot
        return result
    }

    private fun nodesJson(tree: ScreenTree): JSONArray = JSONArray().apply {
        for (element in tree.elements) {
            val bounds = JSONObject()
                .put("x", element.bounds.left)
                .put("y", element.bounds.top)
                .put("width", element.bounds.width)
                .put("height", element.bounds.height)
            put(
                JSONObject()
                    .put("ref", element.ref)
                    .put("role", element.role)
                    .putOpt("text", element.text)
                    .putOpt("contentDesc", element.contentDescription)
                    .put("bounds", bounds)
                    .put("enabled", element.node.isEnabled)
                    .put("clickable", element.node.isClickable)
                    .put("editable", element.node.isEditable)
                    .put("scrollable", element.node.isScrollable)
                    .put("focused", element.node.isFocused)
                    .put("passwordField", element.isPasswordField)
                    .put("iconOnly", element.isIconOnly),
            )
        }
    }

    private suspend fun screenshot(generation: Long): JSONObject {
        val port = requireDevice()
        // Asked before anything on the display changes for the picture.
        if (!port.canCapture) throw BridgeException(ErrorCode.SCREENSHOT_UNSUPPORTED, "Screenshots need Android 11 or later.")
        val limit = passes.deadline(PICTURE_LIMIT_MS)
        val before = look(port, limit, policy::hidesScreenshot)
        if (before.hidden) return secureScreen(before.read)
        val covered = presence()?.isScreenCovered == true
        val image = if (covered) captureBelowCover(port, before.read, generation) else captureWithoutOverlay(port, generation)
        try {
            // Another app can come to the front while the picture is taken, so the screen is judged again afterwards.
            val after = look(port, limit, policy::hidesScreenshot)
            if (after.hidden) return secureScreen(after.read)
            if (image.isBlank() && after.tree.elements.isNotEmpty()) return secureScreen(after.read)
            val jpeg = image.toJpeg(before.tree.hiddenAreas + after.tree.hiddenAreas, BridgeProtocol.MAX_SCREENSHOT_BYTES)
                ?: throw BridgeException(ErrorCode.SCREENSHOT_FAILED, "The picture is too large.", retryable = false)
            control.requireActive(generation)
            return JSONObject()
                .put("secureScreen", false)
                .put("mimeType", "image/jpeg")
                .put("width", image.width)
                .put("height", image.height)
                .put("dataBase64", Base64.getEncoder().encodeToString(jpeg))
        } finally {
            image.close()
        }
    }

    private suspend fun captureWithoutOverlay(port: DevicePort, generation: Long): CapturedImage {
        val overlay = presence()
        try {
            overlay?.suppressForScreenshot(true)
            delay(OVERLAY_SETTLE_MS)
            control.requireActive(generation)
            return port.capture()
        } finally {
            withContext(NonCancellable) { overlay?.suppressForScreenshot(false) }
        }
    }

    private suspend fun captureBelowCover(port: DevicePort, read: ScreenRead, generation: Long): CapturedImage {
        if (!port.canCaptureWindows) {
            throw BridgeException(ErrorCode.SCREEN_COVERED, "The person turned the display black. Pictures then need Android 14.")
        }
        control.requireActive(generation)
        return port.captureWindows(read)
    }

    private fun secureScreen(read: ScreenRead): JSONObject = JSONObject()
        .put("secureScreen", true)
        .put("mimeType", "image/jpeg")
        .put("width", read.size.width)
        .put("height", read.size.height)

    private suspend fun tap(params: JSONObject, generation: Long): JSONObject {
        val port = requireDevice()
        val limit = passes.deadline(TOUCH_LIMIT_MS)
        val start = startControl(port, limit)
        val ref = params.optionalString("ref", 32)
        val node = resolve(params, ref, limit)
        val x = node?.bounds?.centerX ?: params.requiredInt("x")
        val y = node?.bounds?.centerY ?: params.requiredInt("y")
        requireOnScreen(start, x, y)
        presence()?.keepClear(TouchPath(x, y, x, y))
        presence()?.glideTo(x, y)
        recheckAfterGlide(port, generation, start, listOf(x to y), limit)
        if (node != null && refreshed(node, limit)?.bounds?.contains(x, y) != true) {
            throw BridgeException(ErrorCode.STALE_SNAPSHOT, "The element moved. Observe again.")
        }
        presence()?.showTouch(x, y)
        val fence = control.touchFence(generation)
        if (!control.use.gesture(fence) { port.tap(x, y, fence) }) throw unfinished(fence, "tap")
        return JSONObject().put("pausedCheckPassed", true)
    }

    private suspend fun swipe(params: JSONObject, generation: Long): JSONObject {
        val port = requireDevice()
        val limit = passes.deadline(TOUCH_LIMIT_MS)
        val start = startControl(port, limit)
        val x1 = params.requiredInt("x1")
        val y1 = params.requiredInt("y1")
        val x2 = params.requiredInt("x2")
        val y2 = params.requiredInt("y2")
        val duration = params.requiredInt("durationMs")
        if (duration !in 1..MAX_SWIPE_MS) throw BridgeException(ErrorCode.INVALID_PARAMS, "durationMs is out of range.")
        val hold = params.optionalInt("holdMs") ?: 0
        if (hold !in 0..MAX_HOLD_MS) throw BridgeException(ErrorCode.INVALID_PARAMS, "holdMs is out of range.")
        requireOnScreen(start, x1, y1)
        requireOnScreen(start, x2, y2)
        presence()?.keepClear(TouchPath(x1, y1, x2, y2))
        presence()?.glideTo(x1, y1)
        recheckAfterGlide(port, generation, start, listOf(x1 to y1, x2 to y2), limit)
        val fence = control.touchFence(generation)
        if (!control.use.gesture(fence) { port.swipe(x1, y1, x2, y2, duration, hold, fence) }) throw unfinished(fence, "swipe")
        return JSONObject()
    }

    private suspend fun pinch(params: JSONObject, generation: Long): JSONObject {
        val port = requireDevice()
        val limit = passes.deadline(TOUCH_LIMIT_MS)
        val start = startControl(port, limit)
        val cx = params.requiredDouble("centerX")
        val cy = params.requiredDouble("centerY")
        val scale = params.requiredDouble("scale")
        if (scale <= 0.0) throw BridgeException(ErrorCode.INVALID_PARAMS, "scale must be positive.")
        val spanPt = params.optionalDouble("spanPt") ?: params.optionalDouble("spanPx")
        if (spanPt != null && spanPt <= 0.0) throw BridgeException(ErrorCode.INVALID_PARAMS, "spanPt must be positive.")
        val duration = params.optionalInt("durationMs") ?: DEFAULT_GESTURE_MS
        if (duration !in 1..MAX_SWIPE_MS) throw BridgeException(ErrorCode.INVALID_PARAMS, "durationMs is out of range.")

        val defaultSpan = (min(start.size.width, start.size.height) * 0.25).coerceIn(40.0, 240.0)
        val r0 = (spanPt ?: defaultSpan) * 0.5
        val r1 = r0 * scale
        if (!r0.isFinite() || !r1.isFinite() || !(cx - r1).isFinite() || !(cx + r1).isFinite()) {
            throw BridgeException(ErrorCode.INVALID_PARAMS, "pinch geometry overflows finite coordinates.")
        }
        val first = sampleSegment(cx - r0, cy, cx - r1, cy, PINCH_SAMPLES)
        val second = sampleSegment(cx + r0, cy, cx + r1, cy, PINCH_SAMPLES)
        return runMultiTouch(port, generation, start, finiteCoord(cx), finiteCoord(cy), first, second, duration, "pinch", limit)
    }

    private suspend fun rotate(params: JSONObject, generation: Long): JSONObject {
        val port = requireDevice()
        val limit = passes.deadline(TOUCH_LIMIT_MS)
        val start = startControl(port, limit)
        val cx = params.requiredDouble("centerX")
        val cy = params.requiredDouble("centerY")
        val angleRadians = params.requiredDouble("angleRadians")
        val radiusPt = params.optionalDouble("radiusPt") ?: params.optionalDouble("radiusPx")
        if (radiusPt != null && radiusPt <= 0.0) throw BridgeException(ErrorCode.INVALID_PARAMS, "radiusPt must be positive.")
        val duration = params.optionalInt("durationMs") ?: DEFAULT_GESTURE_MS
        if (duration !in 1..MAX_SWIPE_MS) throw BridgeException(ErrorCode.INVALID_PARAMS, "durationMs is out of range.")

        val defaultRadius = (min(start.size.width, start.size.height) * 0.15).coerceIn(24.0, 140.0)
        val radius = radiusPt ?: defaultRadius
        if (!radius.isFinite() || !(cx - radius).isFinite() || !(cx + radius).isFinite() || !(cy - radius).isFinite() || !(cy + radius).isFinite()) {
            throw BridgeException(ErrorCode.INVALID_PARAMS, "rotate geometry overflows finite coordinates.")
        }
        val steps = ceil(abs(angleRadians) / (PI / 16.0)).toInt().coerceIn(8, 64)
        val first = sampleArc(cx, cy, radius, 0.0, angleRadians, steps)
        val second = sampleArc(cx, cy, radius, PI, angleRadians, steps)
        return runMultiTouch(port, generation, start, finiteCoord(cx), finiteCoord(cy), first, second, duration, "rotate", limit)
    }

    private suspend fun runMultiTouch(
        port: DevicePort,
        generation: Long,
        start: ScreenRead,
        centerX: Int,
        centerY: Int,
        first: List<Pair<Int, Int>>,
        second: List<Pair<Int, Int>>,
        duration: Int,
        name: String,
        limit: PassDeadline,
    ): JSONObject {
        val allPoints = buildList(first.size + second.size + 1) {
            add(centerX to centerY)
            addAll(first)
            addAll(second)
        }
        for ((x, y) in allPoints) requireOnScreen(start, x, y)
        val segments = touchSegments(first) + touchSegments(second)
        presence()?.keepClear(segments)
        presence()?.glideTo(centerX, centerY)
        recheckAfterGlide(port, generation, start, allPoints, limit)
        val fence = control.touchFence(generation)
        if (!control.use.gesture(fence) { port.multiStroke(first, second, duration, fence) }) throw unfinished(fence, name)
        return JSONObject()
    }

    private fun finiteCoord(value: Double): Int {
        if (!value.isFinite() || value < Int.MIN_VALUE.toDouble() || value > Int.MAX_VALUE.toDouble()) {
            throw BridgeException(ErrorCode.INVALID_PARAMS, "Gesture coordinate is out of range.")
        }
        return value.roundToInt()
    }

    private fun sampleSegment(x1: Double, y1: Double, x2: Double, y2: Double, steps: Int): List<Pair<Int, Int>> =
        (0..steps).map { i ->
            val t = i.toDouble() / steps.toDouble()
            finiteCoord(x1 + (x2 - x1) * t) to finiteCoord(y1 + (y2 - y1) * t)
        }

    private fun sampleArc(
        cx: Double,
        cy: Double,
        radius: Double,
        startAngle: Double,
        sweepRadians: Double,
        steps: Int,
    ): List<Pair<Int, Int>> = (0..steps).map { i ->
        val theta = startAngle + sweepRadians * (i.toDouble() / steps.toDouble())
        finiteCoord(cx + radius * cos(theta)) to finiteCoord(cy + radius * sin(theta))
    }

    private fun touchSegments(points: List<Pair<Int, Int>>): List<TouchPath> =
        points.zipWithNext { a, b -> TouchPath(a.first, a.second, b.first, b.second) }

    /** A touch that a pause took back may have landed in part, so it is not reported as a pause that came before it. */
    private fun unfinished(fence: TouchFence, name: String) = if (fence.isLost) {
        BridgeException(ErrorCode.GESTURE_FAILED, "A pause ended the $name. Observe again after resuming.", retryable = false)
    } else {
        BridgeException(ErrorCode.GESTURE_FAILED, "Android did not finish the $name.")
    }

    private suspend fun type(params: JSONObject, generation: Long): JSONObject {
        val port = requireDevice()
        val limit = passes.deadline(TOUCH_LIMIT_MS)
        val start = startControl(port, limit)
        val text = params.requiredString("text", MAX_TYPED)
        val submit = params.flag("submit")
        val fromVault = params.flag("vaultSecret")
        val node = resolve(params, params.optionalString("ref", 32), limit) ?: focusedInput(port, limit)
            ?: throw BridgeException(ErrorCode.ELEMENT_NOT_FOUND, "No text field has the focus.")
        if (!node.isEditable) throw BridgeException(ErrorCode.INVALID_PARAMS, "The element is not a text field.")
        requireTypingAllowed(node, fromVault)
        val x = node.bounds.centerX
        val y = node.bounds.centerY
        presence()?.glideTo(x, y)
        recheckAfterGlide(port, generation, start, emptyList(), limit)
        val now = refreshed(node, limit) ?: throw BridgeException(ErrorCode.STALE_SNAPSHOT, "The text field is gone. Observe again.")
        requireTypingAllowed(now, fromVault)
        // Remembered before it is typed, so no later answer can show it.
        if (fromVault) matcher.rememberSecret(text)
        val entry = AtomicReference(Entry.WAITING)
        val result = try {
            passes.run(TYPE_PASS_MS, limit) { deadline ->
                port.enterText(now, text, submit, allowPassword = fromVault, deadline) {
                    val handovers = control.use.handovers
                    // Asking for the lock can take a moment. What a pause or the deadline can end is checked after it.
                    requireUnlocked(port)
                    deadline.check()
                    control.requireActive(generation)
                    if (entry.compareAndSet(Entry.WAITING, Entry.BEGUN)) {
                        // Once for the whole entry. A person who acts between its steps keeps the screen.
                        control.use.touches(handovers)
                    } else if (entry.get() != Entry.BEGUN) {
                        throw PassDeadline.exceeded()
                    }
                }
            }
        } catch (error: BridgeException) {
            // Only an entry that never began can be tried again. The other one may have left its text.
            if (error.code != ErrorCode.DEADLINE_EXCEEDED || entry.getAndSet(Entry.GIVEN_UP) == Entry.WAITING) throw error
            throw BridgeException(ErrorCode.INPUT_FAILED, "The app took too long, so the text may be there. Observe again.")
        } finally {
            // Also when the connection ended. An app that answers after that finds nobody who still wants the text.
            entry.set(Entry.GIVEN_UP)
        }
        return JSONObject().put("submitted", result.submitted).put("method", result.method)
    }

    /** Who comes first: the app that takes the text, or the deadline. */
    private enum class Entry { WAITING, BEGUN, GIVEN_UP }

    private fun requireTypingAllowed(node: UiNode, fromVault: Boolean) {
        val owner = node.packageName ?: throw BridgeException(ErrorCode.STALE_SNAPSHOT, "The text field is gone. Observe again.")
        if (guard.isBlocked(owner)) {
            throw BridgeException(ErrorCode.SENSITIVE_APP_BLOCKED, "This app or screen is protected on the phone.")
        }
        if (!fromVault && (PasswordFields.isPassword(node) || node.isDataSensitive)) {
            throw BridgeException(ErrorCode.PASSWORD_FIELD_PROTECTED, "This field only takes a secret from the vault.")
        }
    }

    private suspend fun press(params: JSONObject, generation: Long): JSONObject {
        val port = requireDevice()
        val name = params.requiredString("key", 32)
        val key = DeviceKey.entries.firstOrNull { it.wire == name }
            ?: throw BridgeException(ErrorCode.INVALID_PARAMS, "key is not known.")
        val limit = passes.deadline(TOUCH_LIMIT_MS)
        requireUnlocked(port)
        // Leaving a protected app or closing the shade is always fine. Going back acts inside the app.
        if (key != DeviceKey.HOME) {
            readGuarded(port, limit) { read ->
                val active = policy.requireActive(read)
                val closesShade = key == DeviceKey.BACK && policy.isNotificationSurface(active, read.size)
                if (!closesShade) policy.requireControl(active, read.size)
            }
        }
        val field = if (key == DeviceKey.ENTER) focusedInput(port, limit) else null
        val handovers = control.use.handovers
        control.requireActive(generation)
        control.use.touches(handovers)
        if (!port.press(key, field)) throw BridgeException(ErrorCode.INPUT_FAILED, "The phone did not take the key.")
        return JSONObject()
    }

    private suspend fun openApp(params: JSONObject, generation: Long): JSONObject {
        val port = requireDevice()
        val target = params.requiredString("packageName", 255)
        if (!PACKAGE_NAME.matches(target)) throw BridgeException(ErrorCode.INVALID_PARAMS, "packageName is not valid.")
        val url = params.optionalString("url", MAX_URL)
        val goatApps = url?.let(::requireLink)
        if (guard.isBlocked(target)) {
            throw BridgeException(ErrorCode.SENSITIVE_APP_BLOCKED, "This app or screen is protected on the phone.")
        }
        requireUnlocked(port)
        // Another app can have been installed since the host asked who takes the link.
        if (goatApps != null && target !in goatAppsFor(port, url, goatApps)) throw noGoatApp()
        val handovers = control.use.handovers
        control.requireActive(generation)
        control.use.touches(handovers)
        if (!port.open(target, url)) throw BridgeException(ErrorCode.APP_NOT_FOUND, "The app is not installed or cannot open this.")
        var shown: String? = null
        for (attempt in 0 until OPEN_CHECKS) {
            delay(OPEN_CHECK_MS)
            shown = try {
                readGuarded(port, null) { it.active?.packageName }.second
            } catch (error: BridgeException) {
                // The app is open already, so a screen that cannot be read is no reason to say that nothing happened.
                if (error.code != ErrorCode.DEADLINE_EXCEEDED) throw error
                break
            }
            if (shown == target) break
        }
        control.requireActive(generation)
        return JSONObject().putOpt("activePackage", shown?.takeUnless(guard::isBlocked))
    }

    /** The apps a GOAT link may open in, or null for a web address. Nothing else passes, and no message repeats the address. */
    private fun requireLink(url: String): List<String>? = GoatLinks.packagesFor(url) ?: if (WEB_URL.matches(url)) {
        null
    } else {
        throw BridgeException(ErrorCode.INVALID_PARAMS, "url must be a web address or a link of a GOAT app.")
    }

    /** Any app can register the scheme of another. So the link goes nowhere when one app that takes it is not from GOAT. */
    private fun goatAppsFor(port: DevicePort, url: String, allowed: List<String>): List<String> {
        val found = port.appsFor(url)
        if (found.isEmpty() || !allowed.containsAll(found)) throw noGoatApp()
        if (found.any(guard::isBlocked)) {
            throw BridgeException(ErrorCode.SENSITIVE_APP_BLOCKED, "This app or screen is protected on the phone.")
        }
        return found
    }

    private fun noGoatApp() = BridgeException(ErrorCode.APP_NOT_FOUND, "Not only GOAT apps, or no app, would open this link.")

    /** Names the app that opens an address, so the host can judge it before anything opens. A protected app is not named. */
    private fun resolveUrl(params: JSONObject, generation: Long): JSONObject {
        val port = requireDevice()
        val url = params.requiredString("url", MAX_URL)
        val goatApps = requireLink(url)
        val found = goatApps?.let { goatAppsFor(port, url, it) }
        val usual = port.handlerOf(url)
        // open_app names its app, so with several GOAT builds nobody is asked.
        val handler = if (found == null) usual else usual?.takeIf { it in found } ?: goatApps.first { it in found }
        handler
            ?: throw BridgeException(ErrorCode.APP_NOT_FOUND, "No single app opens this address.")
        if (guard.isBlocked(handler)) {
            throw BridgeException(ErrorCode.SENSITIVE_APP_BLOCKED, "This app or screen is protected on the phone.")
        }
        control.requireActive(generation)
        return JSONObject().put("packageName", handler).putOpt("packageNames", found?.let(::JSONArray))
    }

    private fun notificationsList(generation: Long, session: String): JSONObject {
        val items = requireNotifications().items().filterNot { guard.isBlocked(it.packageName) }
        val listed = JSONArray(items.map { it.toJson().putOpt("actions", actionsJson(it, session)) })
        control.requireActive(generation)
        return JSONObject().put("notifications", listed)
    }

    /** A button that was pressed once for this content is left out: after a lost answer nobody knows whether the app got it. */
    private fun actionsJson(item: NotificationItem, session: String): JSONArray? = item.actions
        .map { it to ActionTarget(session, item.key, item.packageName, it.index, item.contentHash) }
        .filterNot { (_, target) -> spent.isSpent(target) }
        .map { (action, target) ->
            JSONObject().put("index", action.index).put("title", action.title).put("actionKey", actionKeys.issue(target))
        }
        .takeIf { it.isNotEmpty() }
        ?.let(::JSONArray)

    private suspend fun notificationAction(params: JSONObject, generation: Long, session: String): JSONObject {
        // The key is gone from here on, whatever happens next.
        val target = actionKeys.take(params.requiredString("actionKey", 64), session) ?: throw usedUp()
        val port = requireNotifications()
        if (guard.isBlocked(target.packageName)) throw protectedApp()
        var reserved = false
        val reserve = {
            control.requireActive(generation)
            when (spent.reserve(target, port.liveKeys())) {
                SpentActions.Reserved.YES -> reserved = true
                SpentActions.Reserved.SPENT -> throw usedUp()
                SpentActions.Reserved.NOT_SAVED ->
                    throw BridgeException(ErrorCode.INPUT_FAILED, "The phone could not record the action, so it was not sent.")
            }
        }
        try {
            return when (val result = port.act(target, reserve) { control.requireActive(generation) }) {
                is ActionResult.Sent -> {
                    val status = if (result.ack == ReplyAck.NONE) "ambiguous" else "sent"
                    JSONObject().put("status", status).put("ack", result.ack.wire)
                }
                ActionResult.Unknown -> JSONObject().put("status", "ambiguous").put("ack", ReplyAck.NONE.wire)
                ActionResult.Changed ->
                    throw BridgeException(ErrorCode.CONVERSATION_CHANGED, "The notification changed or is gone. List again.")
                ActionResult.Blocked -> throw protectedApp()
                ActionResult.NeedsUnlock ->
                    throw BridgeException(ErrorCode.DEVICE_LOCKED, "The app wants the phone unlocked before it takes this.")
                ActionResult.Failed -> throw BridgeException(ErrorCode.INPUT_FAILED, "The app did not take the action.")
            }
        } catch (error: BridgeException) {
            // These answers all mean that nothing went out. A cancelled call keeps its mark, because it may have been sent.
            if (reserved) spent.release(target)
            throw error
        }
    }

    private fun usedUp() = BridgeException(
        ErrorCode.STALE_SNAPSHOT,
        "This action key was used or is not valid here. The action may have run already. List again.",
        retryable = false,
    )

    private fun protectedApp() = BridgeException(ErrorCode.SENSITIVE_APP_BLOCKED, "This app or screen is protected on the phone.")

    private suspend fun notificationReply(request: BridgeRequest, generation: Long): JSONObject {
        val params = request.params
        val inner = params.optionalString("operationId", 200)
        val operationId = (inner ?: request.operationId)?.takeIf { it.isNotEmpty() && it.length <= 200 }
            ?: throw BridgeException(ErrorCode.INVALID_PARAMS, "operationId is missing.")
        if (request.operationId != null && request.operationId != operationId) {
            throw BridgeException(ErrorCode.INVALID_PARAMS, "The two operationId values differ.")
        }
        val key = params.requiredString("key", 1000)
        val identityHash = params.requiredString("identityHash", 64)
        val text = params.requiredString("text", MAX_TYPED)
        val port = requireNotifications()
        val fingerprint = hashes.full(key, identityHash, text)
        // Looked up first: after a sent reply the notification is often gone.
        val earlier = idempotency.find(operationId, fingerprint)
        when (earlier.status) {
            OperationIdempotencyStore.Status.DUPLICATE ->
                return JSONObject().put("status", "duplicate_suppressed").put("ack", earlier.ack)
            OperationIdempotencyStore.Status.CONFLICT ->
                throw BridgeException(ErrorCode.INVALID_PARAMS, "operationId was used for another reply.")
            OperationIdempotencyStore.Status.NEW -> Unit
        }
        val item = port.find(key) ?: throw notFound()
        if (guard.isBlocked(item.packageName)) {
            throw BridgeException(ErrorCode.SENSITIVE_APP_BLOCKED, "This app or screen is protected on the phone.")
        }
        var reserved = false
        var sent = false
        try {
            val reserve = {
                control.requireActive(generation)
                if (!idempotency.reserve(operationId, fingerprint)) {
                    throw BridgeException(ErrorCode.REPLY_FAILED, "The phone could not record the reply, so it was not sent.")
                }
                reserved = true
            }
            val result = port.reply(key, identityHash, text, reserve) { control.requireActive(generation) }
            when (result) {
                is ReplyResult.Sent -> {
                    sent = true
                    idempotency.recordAck(operationId, result.ack.wire)
                    return JSONObject().put("status", "sent").put("ack", result.ack.wire)
                }
                ReplyResult.NotFound -> throw notFound()
                ReplyResult.ConversationChanged ->
                    throw BridgeException(ErrorCode.CONVERSATION_CHANGED, "The notification now belongs to another conversation.")
                ReplyResult.Unavailable ->
                    throw BridgeException(ErrorCode.REPLY_UNAVAILABLE, "This notification takes no reply.")
                ReplyResult.NeedsUnlock ->
                    throw BridgeException(ErrorCode.DEVICE_LOCKED, "The app wants the phone unlocked before it takes a reply.")
                ReplyResult.Failed -> throw BridgeException(ErrorCode.REPLY_FAILED, "The app did not take the reply.")
            }
        } catch (error: BridgeException) {
            // These answers all mean that nothing went out. A cancelled call keeps its entry, because it may have been sent.
            if (reserved && !sent) idempotency.release(operationId)
            throw error
        }
    }

    private fun notFound() = BridgeException(ErrorCode.NOTIFICATION_NOT_FOUND, "The notification is gone.")

    private fun requireDevice(): DevicePort = device() ?: throw BridgeException(
        ErrorCode.ACCESSIBILITY_UNAVAILABLE,
        "Screen control is off on the phone.",
        retryable = false,
        disconnectReason = health.invoke().accessibilityDisconnect?.wire,
    )

    private fun requireNotifications(): NotificationPort = notifications() ?: throw notificationsAway(health.invoke().notificationDisconnect)

    private fun notificationsAway(why: NotificationDisconnect?) = if (why == NotificationDisconnect.LISTENER_UNBOUND) {
        val message = "Android has not connected the notification listener."
        BridgeException(ErrorCode.NOTIFICATION_LISTENER_UNBOUND, message, disconnectReason = why.wire)
    } else {
        val message = "Notification access is off on the phone."
        BridgeException(ErrorCode.NOTIFICATION_ACCESS_UNAVAILABLE, message, retryable = false, disconnectReason = why?.wire)
    }

    /** Reads the windows and judges them in one bounded pass. [limit] is the end of the whole operation. */
    private suspend fun <T> readGuarded(port: DevicePort, limit: PassDeadline?, judge: (ScreenRead) -> T): Pair<ScreenRead, T> =
        passes.run(READ_PASS_MS, limit) { deadline ->
            val read = port.readScreen(checkSecure = false, deadline)
            deadline.check()
            read to judge(read)
        }

    /** Reads the windows, judges them and lists their elements in one bounded pass. */
    private suspend fun look(port: DevicePort, limit: PassDeadline, hides: (ScreenRead) -> Boolean): Look =
        passes.run(LOOK_PASS_MS, limit) { deadline ->
            val lockedBefore = port.isLocked()
            val read = port.readScreen(checkSecure = true, deadline)
            deadline.check()
            val locked = lockedBefore || port.isLocked()
            val hidden = hides(read) || locked
            Look(read, locked, hidden, if (hidden) ScreenTree(emptyList(), emptyList(), emptyList()) else extractor.extract(read, deadline))
        }

    /** Health has to answer also when the app in front does not, or the host takes the phone for gone. */
    private suspend fun readForHealth(): ScreenRead? =
        device()?.let { port -> passes.run(HEALTH_PASS_MS) { port.readScreen(checkSecure = false, it) } }

    private suspend fun refreshed(node: UiNode, limit: PassDeadline): UiNode? = passes.run(NODE_PASS_MS, limit) { node.refreshed(it) }

    private suspend fun focusedInput(port: DevicePort, limit: PassDeadline): UiNode? = passes.run(NODE_PASS_MS, limit) { port.focusedInput(it) }

    private fun requireUnlocked(port: DevicePort) {
        if (port.isLocked()) throw BridgeException(ErrorCode.DEVICE_LOCKED, "The phone is locked.")
    }

    /** Files need no screen control, so the lock is asked from the phone itself. What was read is not handed out after a pause. */
    private suspend fun withFiles(generation: Long, work: (() -> Unit) -> JSONObject): JSONObject = withContext(Dispatchers.IO) {
        val allowed: () -> Unit = {
            if (health.invoke().locked) throw BridgeException(ErrorCode.DEVICE_LOCKED, "The phone is locked.")
            // Last, because asking for the lock can take a moment in which the person pauses.
            control.requireActive(generation)
        }
        allowed()
        work(allowed).also { control.requireActive(generation) }
    }

    private suspend fun startControl(port: DevicePort, limit: PassDeadline): ScreenRead {
        requireUnlocked(port)
        return readGuarded(port, limit) { policy.requireControl(policy.requireActive(it), it.size) }.first
    }

    /**
     * The glide takes a moment, and in that time the person can pause, lock the phone or switch apps. So everything that allowed
     * the action is checked again right before the gesture goes out.
     */
    private suspend fun recheckAfterGlide(
        port: DevicePort,
        generation: Long,
        start: ScreenRead,
        points: List<Pair<Int, Int>>,
        limit: PassDeadline,
    ) {
        val now = startControl(port, limit)
        if (now.active?.packageName != start.active?.packageName) {
            throw BridgeException(ErrorCode.STALE_SNAPSHOT, "Another app came to the front. Observe again.")
        }
        var imeFieldChecked = false
        for ((x, y) in points) {
            val window = now.windowAt(x, y)
                ?: throw BridgeException(ErrorCode.ACCESSIBILITY_UNAVAILABLE, "The screen is changing. Try again.")
            if (window.kind == WindowKind.INPUT_METHOD) {
                if (!imeFieldChecked) {
                    // Keys of the on-screen keyboard must not be a way around the rule for password fields.
                    val field = focusedInput(port, limit)
                        ?: throw BridgeException(ErrorCode.ACCESSIBILITY_UNAVAILABLE, "The field for this keyboard is not known yet. Try again.")
                    if (PasswordFields.isPassword(field) || field.isDataSensitive) {
                        throw BridgeException(ErrorCode.PASSWORD_FIELD_PROTECTED, "This field only takes a secret from the vault.")
                    }
                    imeFieldChecked = true
                }
            } else {
                policy.requireControl(window, now.size)
            }
        }
        control.requireActive(generation)
    }

    private suspend fun resolve(params: JSONObject, ref: String?, limit: PassDeadline): UiNode? {
        val snapshot = latest
        val wanted = params.optionalString("snapshotId", 64)
        if (wanted != null && wanted != snapshot?.id) {
            throw BridgeException(ErrorCode.STALE_SNAPSHOT, "The screen was observed again since. Use the newest snapshot.")
        }
        if (ref == null) return null
        if (snapshot == null) throw BridgeException(ErrorCode.STALE_SNAPSHOT, "Observe the screen first.")
        val node = snapshot.nodes[ref] ?: throw BridgeException(ErrorCode.ELEMENT_NOT_FOUND, "ref is not in the snapshot.")
        return refreshed(node, limit)?.takeIf { it.isVisible }
            ?: throw BridgeException(ErrorCode.STALE_SNAPSHOT, "The element is gone. Observe again.")
    }

    private fun requireOnScreen(read: ScreenRead, x: Int, y: Int) {
        if (!read.size.bounds.contains(x, y)) throw BridgeException(ErrorCode.INVALID_PARAMS, "The point is outside the screen.")
    }

    companion object {
        /** Answered at once, also while another operation runs. A pause has to get through. */
        val IMMEDIATE_OPS = setOf("health", "control_state")

        /** The operations that change something on the phone. */
        val ACTING_OPS = setOf(
            "tap", "swipe", "pinch", "rotate", "type", "press", "open_app",
            "notification_reply", "notification_action", "file_remove", "file_put",
        )
        const val OVERLAY_SETTLE_MS = 40L
        const val DEFAULT_GESTURE_MS = 250
        const val PINCH_SAMPLES = 4
        const val MAX_SWIPE_MS = 3000
        const val MAX_HOLD_MS = 3000

        /** Every operation is made of a few passes. */
        const val READ_PASS_MS = 4000L
        const val LOOK_PASS_MS = 5000L
        const val NODE_PASS_MS = 1500L
        const val TYPE_PASS_MS = 5000L

        /** All passes of one operation end here. Its host waits 10 seconds for a look and 15 for a picture or a touch. */
        const val PICTURE_LIMIT_MS = 10_000L
        const val TOUCH_LIMIT_MS = 10_000L

        /** A host waits 5 seconds for health. */
        const val HEALTH_PASS_MS = 1500L
        private const val MAX_TYPED = 10_000
        private const val MAX_URL = 4096
        private const val OPEN_CHECKS = 10
        private const val OPEN_CHECK_MS = 200L
        private val PACKAGE_NAME = Regex("[A-Za-z][A-Za-z0-9_]*(\\.[A-Za-z][A-Za-z0-9_]*)+")
        private val WEB_URL = Regex("https?://[^\\s]+", RegexOption.IGNORE_CASE)
    }
}

