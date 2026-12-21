package si.goat.mobile.features.liveview.devicepreview

import android.view.KeyEvent
import org.json.JSONObject
import kotlin.math.hypot
import kotlin.math.roundToInt

/**
 * Pure live-input synthesis and canonical wire codecs for Device Preview simulators and emulators
 * (mirrors iOS `DevicePreviewLiveInput.swift`, RN `packages/client-runtime/src/device/stream.ts`,
 * and Rust `crates/goat2-contracts/src/device_settings.rs` `PhoneRelayInput`).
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

    private val ALLOWED_DOM_KEYS: Set<String> = setOf(
        "Escape",
        "Esc",
        "Enter",
        "Backspace",
        "Tab",
        "Space",
        "Spacebar",
        "Delete",
        "ArrowUp",
        "ArrowDown",
        "ArrowLeft",
        "ArrowRight",
        "Home",
        "End",
        "PageUp",
        "PageDown",
    )

    private val ANDROID_KEYCODE_TO_DOM_KEY: Map<Int, String> = mapOf(
        KeyEvent.KEYCODE_ENTER to "Enter",
        KeyEvent.KEYCODE_NUMPAD_ENTER to "Enter",
        KeyEvent.KEYCODE_ESCAPE to "Escape",
        KeyEvent.KEYCODE_DEL to "Backspace",
        KeyEvent.KEYCODE_FORWARD_DEL to "Delete",
        KeyEvent.KEYCODE_TAB to "Tab",
        KeyEvent.KEYCODE_SPACE to "Space",
        KeyEvent.KEYCODE_DPAD_UP to "ArrowUp",
        KeyEvent.KEYCODE_DPAD_DOWN to "ArrowDown",
        KeyEvent.KEYCODE_DPAD_LEFT to "ArrowLeft",
        KeyEvent.KEYCODE_DPAD_RIGHT to "ArrowRight",
        KeyEvent.KEYCODE_MOVE_HOME to "Home",
        KeyEvent.KEYCODE_MOVE_END to "End",
        KeyEvent.KEYCODE_PAGE_UP to "PageUp",
        KeyEvent.KEYCODE_PAGE_DOWN to "PageDown",
    )

    private val ANDROID_HUB_KEYCODE_BY_DOM: Map<String, Int> = mapOf(
        "ArrowUp" to 19,
        "ArrowDown" to 20,
        "ArrowLeft" to 21,
        "ArrowRight" to 22,
        "Tab" to 61,
        "Enter" to 66,
        "Backspace" to 67,
        "Delete" to 112,
        "Home" to 122,
        "End" to 123,
        "PageUp" to 92,
        "PageDown" to 93,
    )

    private val IOS_NAMED_HID_USAGE: Map<String, Int> = mapOf(
        "Enter" to 0x28,
        "Escape" to 0x29,
        "Esc" to 0x29,
        "Backspace" to 0x2A,
        "Tab" to 0x2B,
        "Space" to 0x2C,
        "Spacebar" to 0x2C,
        " " to 0x2C,
        "Delete" to 0x4C,
        "ArrowRight" to 0x4F,
        "ArrowLeft" to 0x50,
        "ArrowDown" to 0x51,
        "ArrowUp" to 0x52,
    )

    /** Scales a normalized 0..1 device coordinate into canonical Rust `PhoneRelayInput` `0..=10000`. */
    fun scaleCoordinate(value: Double): Int {
        if (!value.isFinite()) return 0
        return (value.coerceIn(0.0, 1.0) * PHONE_RELAY_SCALE).roundToInt().coerceIn(0, PHONE_RELAY_SCALE)
    }

    /** Normalizes a DOM key name or single printable ASCII character for Rust `PhoneRelayInput::PressKey`. */
    fun normalizeRelayKey(raw: String): String? {
        if (raw.isEmpty() || raw.length > MAX_RELAY_KEY_LENGTH) return null
        if (raw == " ") return "Space"
        if (raw in ALLOWED_DOM_KEYS) return raw
        if (raw.length == 1) {
            val code = raw[0].code
            if (code in 0x20..0x7E) return raw
        }
        return null
    }

    /** Translates an Android hardware `KeyEvent` into a normalized DOM key for `DevicePreviewViewModel.pressKey`. */
    fun domKeyFromAndroidKeyEvent(keyCode: Int, unicodeChar: Int): String? {
        ANDROID_KEYCODE_TO_DOM_KEY[keyCode]?.let { return it }
        if (unicodeChar in 0x20..0x7E) {
            return if (unicodeChar == 0x20) "Space" else unicodeChar.toChar().toString()
        }
        return null
    }

    /**
     * Encodes a [DeviceInput] into canonical Rust `PhoneRelayInput` JSON
     * (`crates/goat2-contracts/src/device_settings.rs:102-131`).
     */
    fun encodePhoneRelayInput(
        input: DeviceInput,
        platform: DevicePlatform? = null,
    ): JSONObject? = when (input) {
        is DeviceInput.Tap -> JSONObject()
            .put("type", "tap")
            .put("x", scaleCoordinate(input.x))
            .put("y", scaleCoordinate(input.y))
        is DeviceInput.Touch -> when (input.phase) {
            DeviceTouchPhase.END -> JSONObject()
                .put("type", "tap")
                .put("x", scaleCoordinate(input.x))
                .put("y", scaleCoordinate(input.y))
            DeviceTouchPhase.BEGIN, DeviceTouchPhase.MOVE -> null
        }
        is DeviceInput.Swipe -> JSONObject()
            .put("type", "swipe")
            .put("x1", scaleCoordinate(input.x1))
            .put("y1", scaleCoordinate(input.y1))
            .put("x2", scaleCoordinate(input.x2))
            .put("y2", scaleCoordinate(input.y2))
            .put("durationMs", input.durationMs.coerceIn(1L, MAX_RELAY_SWIPE_DURATION_MS))
        is DeviceInput.Button -> when (input.button) {
            DeviceHardwareButton.HOME -> JSONObject()
                .put("type", "button")
                .put("name", "home")
            DeviceHardwareButton.APP_SWITCHER -> JSONObject()
                .put("type", "button")
                .put("name", "appSwitcher")
            DeviceHardwareButton.BACK -> if (platform == DevicePlatform.IOS) {
                null
            } else {
                JSONObject()
                    .put("type", "button")
                    .put("name", "back")
            }
            DeviceHardwareButton.ROTATE -> null
        }
    }

    fun encodePhoneRelayKeyInput(domKey: String, isDown: Boolean = true): JSONObject? {
        if (!isDown) return null
        val normalized = normalizeRelayKey(domKey) ?: return null
        return JSONObject()
            .put("type", "pressKey")
            .put("key", normalized)
    }

    fun encodePhoneRelayReleaseHid(): JSONObject =
        JSONObject().put("type", "releaseHid")

    /**
     * Wraps a `PhoneRelayInput` JSON object into canonical `ClientFrame::DeviceSettings` params
     * (`crates/goat2-contracts/src/device_settings.rs:84-90`).
     */
    fun encodePhoneInputRpcParams(
        key: DevicePreviewKey,
        relayInput: JSONObject,
    ): JSONObject {
        val request = JSONObject()
            .put("kind", "phoneInput")
            .put("deviceId", key.deviceId)
            .put("input", relayInput)
        key.hostId.trim().takeIf { it.isNotEmpty() }?.let { request.put("hostId", it) }
        return JSONObject().put("request", request)
    }

    /**
     * Wraps a `DeviceSettingsRequest::PhoneFrame` request for canonical `device_settings` frame relay
     * (`crates/goat2-contracts/src/device_settings.rs:71-79`).
     */
    fun encodePhoneFrameRpcParams(key: DevicePreviewKey): JSONObject {
        val request = JSONObject()
            .put("kind", "phoneFrame")
            .put("deviceId", key.deviceId)
        key.hostId.trim().takeIf { it.isNotEmpty() }?.let { request.put("hostId", it) }
        return JSONObject().put("request", request)
    }

    /**
     * Encodes RN `packages/client-runtime/src/device/stream.ts` Android `serve-emu` JSON message
     * for a key press (Escape -> `back`, named keys -> `key`, printable char -> `text`).
     */
    fun encodeServeEmuKeyMessage(domKey: String): JSONObject? {
        val normalized = normalizeRelayKey(domKey) ?: return null
        if (normalized == "Escape" || normalized == "Esc") {
            return JSONObject().put("type", "back")
        }
        if (normalized == "Space" || normalized == "Spacebar") {
            return JSONObject().put("type", "text").put("text", " ")
        }
        ANDROID_HUB_KEYCODE_BY_DOM[normalized]?.let { keycode ->
            return JSONObject().put("type", "key").put("keycode", keycode)
        }
        if (normalized.length == 1) {
            return JSONObject().put("type", "text").put("text", normalized)
        }
        return null
    }

    /** Resolves iOS `serve-sim` HID usage for a DOM key or ASCII alphanumeric character. */
    fun iosHidUsageForKey(domKey: String): Int? {
        val normalized = normalizeRelayKey(domKey) ?: return null
        IOS_NAMED_HID_USAGE[normalized]?.let { return it }
        if (normalized.length != 1) return null
        return when (val ch = normalized[0]) {
            in 'a'..'z' -> 0x04 + (ch.code - 'a'.code)
            in 'A'..'Z' -> 0x04 + (ch.code - 'A'.code)
            in '1'..'9' -> 0x1E + (ch.code - '1'.code)
            '0' -> 0x27
            else -> null
        }
    }

    /** True when a `device_settings` RPC error indicates the paired host does not expose phone relay yet. */
    fun isStreamRelayUnavailableMessage(message: String): Boolean {
        val lower = message.lowercase()
        return lower.contains("local_ui_only") ||
            lower.contains("local ui only") ||
            lower.contains("not allowed over pen") ||
            lower.contains("not supported") ||
            lower.contains("unsupported") ||
            lower.contains("unavailable") ||
            lower.contains("no responder") ||
            lower.contains("not connected") ||
            lower.contains("disconnected") ||
            lower.contains("unknown method")
    }

    /** Parses PNG IHDR or JPEG SOF dimensions from raw preview frame bytes. */
    fun parsePreviewImageDimensions(bytes: ByteArray): Pair<Int, Int>? {
        fun u16(offset: Int): Int =
            if (offset + 1 < bytes.size) {
                ((bytes[offset].toInt() and 0xFF) shl 8) or (bytes[offset + 1].toInt() and 0xFF)
            } else {
                0
            }
        fun u32(offset: Int): Int = (u16(offset) shl 16) or u16(offset + 2)

        if (bytes.size >= 24 &&
            (bytes[0].toInt() and 0xFF) == 0x89 &&
            bytes[1].toInt() == 0x50 &&
            bytes[2].toInt() == 0x4E &&
            bytes[3].toInt() == 0x47 &&
            bytes[12].toInt() == 0x49 &&
            bytes[13].toInt() == 0x48 &&
            bytes[14].toInt() == 0x44 &&
            bytes[15].toInt() == 0x52
        ) {
            val w = u32(16)
            val h = u32(20)
            return if (w > 0 && h > 0) w to h else null
        }
        if (bytes.size < 4 || (bytes[0].toInt() and 0xFF) != 0xFF || (bytes[1].toInt() and 0xFF) != 0xD8) return null
        var offset = 2
        while (offset + 4 <= bytes.size) {
            if ((bytes[offset].toInt() and 0xFF) != 0xFF) {
                offset += 1
                continue
            }
            val marker = bytes[offset + 1].toInt() and 0xFF
            if (marker == 0xFF) {
                offset += 1
                continue
            }
            if (marker == 0xD9 || marker == 0xDA) break
            if (marker == 0x00 || marker == 0x01 || marker in 0xD0..0xD8) {
                offset += 2
                continue
            }
            val length = u16(offset + 2)
            if (length < 2 || offset + 2 + length > bytes.size) break
            val isSof = marker in 0xC0..0xC3 || marker in 0xC5..0xC7 || marker in 0xC9..0xCB || marker in 0xCD..0xCF
            if (isSof) {
                if (length < 7 || offset + 9 > bytes.size) break
                val h = u16(offset + 5)
                val w = u16(offset + 7)
                return if (w > 0 && h > 0) w to h else null
            }
            offset += 2 + length
        }
        return null
    }

    /** Result of parsing a canonical `device_settings` `phoneFrame` JSON response. */
    sealed interface ParsedPhoneRelayFrame {
        data class Image(val bytes: ByteArray, val mimeType: String) : ParsedPhoneRelayFrame
        data class Unavailable(val reason: String) : ParsedPhoneRelayFrame
    }

    fun parsePhoneRelayFrameResponse(
        rawJson: String,
        decodeBase64: (String) -> ByteArray?,
    ): ParsedPhoneRelayFrame? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        val payload = root.optJSONObject("deviceSettings") ?: root
        val frameObj = payload.optJSONObject("frame")
        if (frameObj == null) {
            val reason = payload.optString("reason", "").trim()
            return if (reason.isNotEmpty()) ParsedPhoneRelayFrame.Unavailable(reason) else null
        }
        val b64 = frameObj.optString("dataBase64", "").trim()
        val bytes = decodeBase64(b64) ?: return null
        if (bytes.isEmpty()) return null
        val mime = frameObj.optString("mimeType", "image/jpeg").trim().ifEmpty { "image/jpeg" }
        return ParsedPhoneRelayFrame.Image(bytes = bytes, mimeType = mime)
    }
}

/**
 * Synthesizes multi-phase pointer touches (`BEGIN -> MOVE -> END`) into atomic [DeviceInput.Tap]
 * or [DeviceInput.Swipe] gestures so simulator and emulator drags/swipes never get dropped over
 * request-based transports (mirrors iOS `DeviceTouchGestureSynthesizer` in `DevicePreviewLiveInput.swift`).
 */
internal class DeviceTouchGestureSynthesizer {
    private data class ActiveTouch(
        val startX: Double,
        val startY: Double,
        val startTimeMs: Long,
        var lastX: Double,
        var lastY: Double,
        var maxDistance: Double,
    )

    private val lock = Any()
    private val activeByKey = HashMap<DevicePreviewKey, ActiveTouch>()

    fun ingest(
        key: DevicePreviewKey,
        phase: DeviceTouchPhase,
        x: Double,
        y: Double,
        nowMs: Long,
    ): DeviceInput? {
        if (!x.isFinite() || !y.isFinite()) return null
        val cx = x.coerceIn(0.0, 1.0)
        val cy = y.coerceIn(0.0, 1.0)
        synchronized(lock) {
            return when (phase) {
                DeviceTouchPhase.BEGIN -> {
                    activeByKey[key] = ActiveTouch(
                        startX = cx,
                        startY = cy,
                        startTimeMs = nowMs,
                        lastX = cx,
                        lastY = cy,
                        maxDistance = 0.0,
                    )
                    null
                }
                DeviceTouchPhase.MOVE -> {
                    val existing = activeByKey[key]
                    if (existing == null) {
                        activeByKey[key] = ActiveTouch(
                            startX = cx,
                            startY = cy,
                            startTimeMs = nowMs,
                            lastX = cx,
                            lastY = cy,
                            maxDistance = 0.0,
                        )
                    } else {
                        val dist = hypot(cx - existing.startX, cy - existing.startY)
                        existing.lastX = cx
                        existing.lastY = cy
                        if (dist > existing.maxDistance) existing.maxDistance = dist
                    }
                    null
                }
                DeviceTouchPhase.END -> {
                    val active = activeByKey.remove(key) ?: return DeviceInput.Tap(cx, cy)
                    val endDist = hypot(cx - active.startX, cy - active.startY)
                    val totalDist = maxOf(active.maxDistance, endDist)
                    if (totalDist >= DevicePreviewLiveInput.SWIPE_THRESHOLD_NORMALIZED) {
                        val elapsed = if (nowMs >= active.startTimeMs) {
                            nowMs - active.startTimeMs
                        } else {
                            DevicePreviewLiveInput.MIN_SWIPE_DURATION_MS
                        }
                        val durationMs = elapsed.coerceIn(
                            DevicePreviewLiveInput.MIN_SWIPE_DURATION_MS,
                            DevicePreviewLiveInput.MAX_SWIPE_DURATION_MS,
                        )
                        DeviceInput.Swipe(
                            x1 = active.startX,
                            y1 = active.startY,
                            x2 = cx,
                            y2 = cy,
                            durationMs = durationMs,
                        )
                    } else {
                        DeviceInput.Tap(cx, cy)
                    }
                }
            }
        }
    }

    fun clear(key: DevicePreviewKey) {
        synchronized(lock) { activeByKey.remove(key) }
    }

    fun clearAll() {
        synchronized(lock) { activeByKey.clear() }
    }
}
