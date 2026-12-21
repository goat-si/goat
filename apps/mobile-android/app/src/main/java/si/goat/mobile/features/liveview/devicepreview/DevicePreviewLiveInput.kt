package si.goat.mobile.features.liveview.devicepreview

import android.view.KeyEvent
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectWave19BinaryWsAndPushUniFfi
import si.goat.mobile.core.ffi.RustDeviceStreamBinaryFrame
import si.goat.mobile.core.ffi.RustDeviceStreamButton
import si.goat.mobile.core.ffi.RustDeviceStreamInput
import kotlin.math.hypot
import kotlin.math.roundToInt

/** Injectable zero-reflection hooks delegating to Wave 19-D Rust binary device-stream codecs. */
internal data class DeviceStreamFfiHooks(
    val isRoute: (String) -> Boolean? = DirectWave19BinaryWsAndPushUniFfi::penIsDeviceStreamRoute,
    val isBinaryFrame: (ByteArray) -> Boolean? = DirectWave19BinaryWsAndPushUniFfi::penIsDeviceStreamBinaryFrame,
    val decodeFrame: (ByteArray) -> RustDeviceStreamBinaryFrame? = DirectWave19BinaryWsAndPushUniFfi::penDecodeDeviceStreamFrame,
    val encodeInputJson: (RustDeviceStreamInput) -> String? = DirectWave19BinaryWsAndPushUniFfi::penEncodeDeviceStreamInputJson,
    val normalizeWsPath: (String?, String?, String?) -> String? = DirectWave19BinaryWsAndPushUniFfi::penNormalizeDeviceStreamWsPath,
)

/**
 * Live-input synthesis and R-19D Rust FFI-backed wire codecs for Device Preview simulators and emulators.
 * Delegates canonical JSON input encoding, binary frame decoding (D1/PNG/JPEG/WebP/SEMU), and
 * `/ws/device-stream` path normalization to Rust `pen_transport_ffi` via [DirectWave19BinaryWsAndPushUniFfi].
 */
internal object DevicePreviewLiveInput {
    const val PHONE_RELAY_SCALE: Int = 10_000
    const val SWIPE_THRESHOLD_NORMALIZED: Double = 0.04
    const val MIN_SWIPE_DURATION_MS: Long = 80L
    const val MAX_SWIPE_DURATION_MS: Long = 2_000L
    const val MAX_RELAY_SWIPE_DURATION_MS: Long = 5_000L
    const val MAX_RELAY_KEY_LENGTH: Int = 32
    const val MAX_ANDROID_TEXT_CHARS: Int = 64

    const val IOS_MSG_TOUCH: Int = 0x03
    const val IOS_MSG_BUTTON: Int = 0x04
    const val IOS_MSG_KEY: Int = 0x06
    const val IOS_MSG_ORIENTATION: Int = 0x07

    @Volatile
    internal var ffiHooks: DeviceStreamFfiHooks = DeviceStreamFfiHooks()

    private val ALLOWED_DOM_KEYS = setOf(
        "Escape", "Esc", "Enter", "Backspace", "Tab", "Space", "Spacebar", "Delete",
        "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End", "PageUp", "PageDown",
    )
    private val ANDROID_KEYCODE_TO_DOM = mapOf(
        KeyEvent.KEYCODE_ENTER to "Enter", KeyEvent.KEYCODE_NUMPAD_ENTER to "Enter",
        KeyEvent.KEYCODE_ESCAPE to "Escape", KeyEvent.KEYCODE_DEL to "Backspace",
        KeyEvent.KEYCODE_FORWARD_DEL to "Delete", KeyEvent.KEYCODE_TAB to "Tab",
        KeyEvent.KEYCODE_SPACE to "Space", KeyEvent.KEYCODE_DPAD_UP to "ArrowUp",
        KeyEvent.KEYCODE_DPAD_DOWN to "ArrowDown", KeyEvent.KEYCODE_DPAD_LEFT to "ArrowLeft",
        KeyEvent.KEYCODE_DPAD_RIGHT to "ArrowRight", KeyEvent.KEYCODE_MOVE_HOME to "Home",
        KeyEvent.KEYCODE_MOVE_END to "End", KeyEvent.KEYCODE_PAGE_UP to "PageUp",
        KeyEvent.KEYCODE_PAGE_DOWN to "PageDown",
    )
    private val ANDROID_HUB_KEYCODE = mapOf(
        "ArrowUp" to 19, "ArrowDown" to 20, "ArrowLeft" to 21, "ArrowRight" to 22,
        "Tab" to 61, "Enter" to 66, "Backspace" to 67, "Delete" to 112,
        "Home" to 122, "End" to 123, "PageUp" to 92, "PageDown" to 93,
    )
    private val IOS_NAMED_HID_USAGE = mapOf(
        "Enter" to 0x28, "Escape" to 0x29, "Esc" to 0x29, "Backspace" to 0x2A,
        "Tab" to 0x2B, "Space" to 0x2C, "Spacebar" to 0x2C, " " to 0x2C,
        "Delete" to 0x4C, "ArrowRight" to 0x4F, "ArrowLeft" to 0x50,
        "ArrowDown" to 0x51, "ArrowUp" to 0x52,
    )
    private val UNAVAILABLE_MARKERS = arrayOf(
        "local_ui_only", "local ui only", "not allowed over pen", "not supported",
        "unsupported", "unavailable", "no responder", "not connected", "disconnected", "unknown method",
    )

    fun scaleCoordinate(value: Double): Int =
        if (!value.isFinite()) 0 else (value.coerceIn(0.0, 1.0) * PHONE_RELAY_SCALE).roundToInt().coerceIn(0, PHONE_RELAY_SCALE)

    fun normalizeRelayKey(raw: String): String? = when {
        raw.isEmpty() || raw.length > MAX_RELAY_KEY_LENGTH -> null
        raw == " " -> "Space"
        raw in ALLOWED_DOM_KEYS -> raw
        raw.length == 1 && raw[0].code in 0x20..0x7E -> raw
        else -> null
    }

    fun domKeyFromAndroidKeyEvent(keyCode: Int, unicodeChar: Int): String? =
        ANDROID_KEYCODE_TO_DOM[keyCode]
            ?: if (unicodeChar in 0x20..0x7E) (if (unicodeChar == 0x20) "Space" else unicodeChar.toChar().toString()) else null

    fun toRustDeviceStreamInput(input: DeviceInput, platform: DevicePlatform? = null): RustDeviceStreamInput? = when (input) {
        is DeviceInput.Tap -> RustDeviceStreamInput.Tap(input.x, input.y)
        is DeviceInput.Touch -> if (input.phase == DeviceTouchPhase.END) RustDeviceStreamInput.Tap(input.x, input.y) else null
        is DeviceInput.Swipe -> RustDeviceStreamInput.Swipe(input.x1, input.y1, input.x2, input.y2, input.durationMs.coerceIn(1L, MAX_RELAY_SWIPE_DURATION_MS).toInt())
        is DeviceInput.Button -> when (input.button) {
            DeviceHardwareButton.HOME -> RustDeviceStreamInput.Button(RustDeviceStreamButton.HOME)
            DeviceHardwareButton.APP_SWITCHER -> RustDeviceStreamInput.Button(RustDeviceStreamButton.APP_SWITCHER)
            DeviceHardwareButton.BACK -> if (platform == DevicePlatform.IOS) null else RustDeviceStreamInput.Button(RustDeviceStreamButton.BACK)
            DeviceHardwareButton.ROTATE -> null
        }
    }

    fun normalizeDeviceStreamWsPath(deviceId: String?, hostId: String?, platform: String?): String? =
        ffiHooks.normalizeWsPath(deviceId, hostId, platform)

    fun isDeviceStreamRoute(wsPath: String): Boolean = ffiHooks.isRoute(wsPath) ?: false
    fun isDeviceStreamBinaryFrame(data: ByteArray): Boolean = ffiHooks.isBinaryFrame(data) ?: false
    fun decodeDeviceStreamBinaryFrame(data: ByteArray): RustDeviceStreamBinaryFrame? = ffiHooks.decodeFrame(data)

    fun encodePhoneRelayInput(input: DeviceInput, platform: DevicePlatform? = null): JSONObject? =
        toRustDeviceStreamInput(input, platform)?.let(::encodeRustInputToJson)

    fun encodePhoneRelayKeyInput(domKey: String, isDown: Boolean = true): JSONObject? =
        if (!isDown) null else normalizeRelayKey(domKey)?.let { encodeRustInputToJson(RustDeviceStreamInput.Key(it, down = true)) }

    fun encodePhoneRelayReleaseHid(): JSONObject = encodeRustInputToJson(RustDeviceStreamInput.ReleaseHid)

    private fun encodeRustInputToJson(input: RustDeviceStreamInput): JSONObject {
        ffiHooks.encodeInputJson(input)?.let { return JSONObject(it) }
        return when (input) {
            is RustDeviceStreamInput.Tap -> JSONObject().put("type", "tap").put("x", scaleCoordinate(input.x)).put("y", scaleCoordinate(input.y))
            is RustDeviceStreamInput.Swipe -> JSONObject()
                .put("type", "swipe").put("x1", scaleCoordinate(input.startX)).put("y1", scaleCoordinate(input.startY))
                .put("x2", scaleCoordinate(input.endX)).put("y2", scaleCoordinate(input.endY))
                .put("durationMs", input.durationMs.toLong().coerceIn(1L, MAX_RELAY_SWIPE_DURATION_MS))
            is RustDeviceStreamInput.Key -> JSONObject().put("type", if (input.down) "pressKey" else "keyUp").put("key", input.key)
            is RustDeviceStreamInput.Text -> JSONObject().put("type", "text").put("text", input.text)
            is RustDeviceStreamInput.Button -> JSONObject().put(
                "type", "button",
            ).put(
                "name",
                when (input.button) {
                    RustDeviceStreamButton.HOME -> "home"; RustDeviceStreamButton.BACK -> "back"
                    RustDeviceStreamButton.APP_SWITCHER -> "appSwitcher"; RustDeviceStreamButton.RECENTS -> "recents"
                    RustDeviceStreamButton.POWER -> "power"; RustDeviceStreamButton.ROTATE -> "rotate"
                    RustDeviceStreamButton.VOLUME_UP -> "volumeUp"; RustDeviceStreamButton.VOLUME_DOWN -> "volumeDown"
                },
            )
            is RustDeviceStreamInput.SetOrientation -> JSONObject().put("type", "setOrientation").put("value", input.orientation)
            is RustDeviceStreamInput.Touch -> JSONObject().put("type", "touch").put("phase", input.phase.name.lowercase()).put("x", input.x).put("y", input.y)
            RustDeviceStreamInput.ReleaseHid -> JSONObject().put("type", "releaseHid")
        }
    }

    fun encodePhoneInputRpcParams(key: DevicePreviewKey, relayInput: JSONObject): JSONObject =
        encodePhoneRpcParams("phoneInput", key).apply { getJSONObject("request").put("input", relayInput) }

    fun encodePhoneFrameRpcParams(key: DevicePreviewKey): JSONObject = encodePhoneRpcParams("phoneFrame", key)

    private fun encodePhoneRpcParams(kind: String, key: DevicePreviewKey): JSONObject {
        val req = JSONObject().put("kind", kind).put("deviceId", key.deviceId)
        key.hostId.trim().takeIf { it.isNotEmpty() }?.let { req.put("hostId", it) }
        return JSONObject().put("request", req)
    }

    fun encodeServeEmuKeyMessage(domKey: String): JSONObject? {
        val n = normalizeRelayKey(domKey) ?: return null
        return when {
            n == "Escape" || n == "Esc" -> JSONObject().put("type", "back")
            n == "Space" || n == "Spacebar" -> JSONObject().put("type", "text").put("text", " ")
            n in ANDROID_HUB_KEYCODE -> JSONObject().put("type", "key").put("keycode", ANDROID_HUB_KEYCODE.getValue(n))
            n.length == 1 -> JSONObject().put("type", "text").put("text", n)
            else -> null
        }
    }

    fun iosHidUsageForKey(domKey: String): Int? {
        val n = normalizeRelayKey(domKey) ?: return null
        IOS_NAMED_HID_USAGE[n]?.let { return it }
        if (n.length != 1) return null
        return when (val ch = n[0]) {
            in 'a'..'z' -> 0x04 + (ch.code - 'a'.code)
            in 'A'..'Z' -> 0x04 + (ch.code - 'A'.code)
            in '1'..'9' -> 0x1E + (ch.code - '1'.code)
            '0' -> 0x27
            else -> null
        }
    }

    fun isStreamRelayUnavailableMessage(message: String): Boolean =
        message.lowercase().let { lower -> UNAVAILABLE_MARKERS.any(lower::contains) }

    /** Parses frame dimensions via Rust `pen_decode_device_stream_frame` first, with compact PNG/JPEG stub fallback. */
    fun parsePreviewImageDimensions(bytes: ByteArray): Pair<Int, Int>? {
        ffiHooks.decodeFrame(bytes)?.let { if (it.width > 0 && it.height > 0) return it.width to it.height }
        fun u16(o: Int) = if (o + 1 < bytes.size) ((bytes[o].toInt() and 0xFF) shl 8) or (bytes[o + 1].toInt() and 0xFF) else 0
        fun u32(o: Int) = (u16(o) shl 16) or u16(o + 2)
        if (bytes.size >= 24 && (bytes[0].toInt() and 0xFF) == 0x89 && bytes[1] == 0x50.toByte() &&
            bytes[2] == 0x4E.toByte() && bytes[3] == 0x47.toByte() && bytes[12] == 0x49.toByte() &&
            bytes[13] == 0x48.toByte() && bytes[14] == 0x44.toByte() && bytes[15] == 0x52.toByte()
        ) {
            return u32(16).takeIf { it > 0 }?.let { w -> u32(20).takeIf { it > 0 }?.let { h -> w to h } }
        }
        if (bytes.size < 4 || (bytes[0].toInt() and 0xFF) != 0xFF || (bytes[1].toInt() and 0xFF) != 0xD8) return null
        var i = 2
        while (i + 4 <= bytes.size) {
            if ((bytes[i].toInt() and 0xFF) != 0xFF) { i++; continue }
            val m = bytes[i + 1].toInt() and 0xFF
            if (m == 0xFF) { i++; continue }
            if (m == 0xD9 || m == 0xDA) break
            if (m == 0x00 || m == 0x01 || m in 0xD0..0xD8) { i += 2; continue }
            val len = u16(i + 2)
            if (len < 2 || i + 2 + len > bytes.size) break
            if (m in 0xC0..0xC3 || m in 0xC5..0xC7 || m in 0xC9..0xCB || m in 0xCD..0xCF) {
                if (len < 7 || i + 9 > bytes.size) break
                val h = u16(i + 5); val w = u16(i + 7)
                return if (w > 0 && h > 0) w to h else null
            }
            i += 2 + len
        }
        return null
    }

    sealed interface ParsedPhoneRelayFrame {
        data class Image(val bytes: ByteArray, val mimeType: String) : ParsedPhoneRelayFrame
        data class Unavailable(val reason: String) : ParsedPhoneRelayFrame
    }

    fun parsePhoneRelayFrameResponse(rawJson: String, decodeBase64: (String) -> ByteArray?): ParsedPhoneRelayFrame? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        val payload = root.optJSONObject("deviceSettings") ?: root
        val frame = payload.optJSONObject("frame") ?: return payload.optString("reason", "").trim()
            .takeIf { it.isNotEmpty() }?.let(ParsedPhoneRelayFrame::Unavailable)
        val bytes = decodeBase64(frame.optString("dataBase64", "").trim())?.takeIf { it.isNotEmpty() } ?: return null
        return ParsedPhoneRelayFrame.Image(bytes, frame.optString("mimeType", "image/jpeg").trim().ifEmpty { "image/jpeg" })
    }
}

internal class DeviceTouchGestureSynthesizer {
    private data class ActiveTouch(val startX: Double, val startY: Double, val startTimeMs: Long, var maxDistance: Double = 0.0)
    private val lock = Any()
    private val activeByKey = HashMap<DevicePreviewKey, ActiveTouch>()

    fun ingest(key: DevicePreviewKey, phase: DeviceTouchPhase, x: Double, y: Double, nowMs: Long): DeviceInput? {
        if (!x.isFinite() || !y.isFinite()) return null
        val cx = x.coerceIn(0.0, 1.0); val cy = y.coerceIn(0.0, 1.0)
        synchronized(lock) {
            return when (phase) {
                DeviceTouchPhase.BEGIN -> { activeByKey[key] = ActiveTouch(cx, cy, nowMs); null }
                DeviceTouchPhase.MOVE -> {
                    activeByKey[key]?.let { it.maxDistance = maxOf(it.maxDistance, hypot(cx - it.startX, cy - it.startY)) }
                        ?: run { activeByKey[key] = ActiveTouch(cx, cy, nowMs) }
                    null
                }
                DeviceTouchPhase.END -> {
                    val active = activeByKey.remove(key) ?: return DeviceInput.Tap(cx, cy)
                    val dist = maxOf(active.maxDistance, hypot(cx - active.startX, cy - active.startY))
                    if (dist >= DevicePreviewLiveInput.SWIPE_THRESHOLD_NORMALIZED) {
                        val elapsed = (nowMs - active.startTimeMs).takeIf { it >= 0L } ?: DevicePreviewLiveInput.MIN_SWIPE_DURATION_MS
                        DeviceInput.Swipe(active.startX, active.startY, cx, cy, elapsed.coerceIn(DevicePreviewLiveInput.MIN_SWIPE_DURATION_MS, DevicePreviewLiveInput.MAX_SWIPE_DURATION_MS))
                    } else DeviceInput.Tap(cx, cy)
                }
            }
        }
    }

    fun clear(key: DevicePreviewKey) = synchronized(lock) { activeByKey.remove(key); Unit }
    fun clearAll() = synchronized(lock) { activeByKey.clear() }
}
