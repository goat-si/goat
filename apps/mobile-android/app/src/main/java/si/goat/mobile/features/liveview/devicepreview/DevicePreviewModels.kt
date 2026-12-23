package si.goat.mobile.features.liveview.devicepreview

import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.liveview.remotebrowser.containFit
import si.goat.mobile.features.liveview.overlay.Wave11FText

enum class DevicePreviewKind {
    IOS_PHYSICAL,
    IOS_SIMULATOR,
    ANDROID_PHYSICAL,
    ANDROID_EMULATOR,
}

enum class DevicePlatform {
    IOS,
    ANDROID,
}

fun devicePreviewKind(platform: DevicePlatform, physical: Boolean): DevicePreviewKind = when (platform) {
    DevicePlatform.IOS -> if (physical) DevicePreviewKind.IOS_PHYSICAL else DevicePreviewKind.IOS_SIMULATOR
    DevicePlatform.ANDROID -> if (physical) DevicePreviewKind.ANDROID_PHYSICAL else DevicePreviewKind.ANDROID_EMULATOR
}

data class DevicePreviewCapabilities(
    val canRotate: Boolean,
    val canShutdown: Boolean,
    val canBack: Boolean,
    val usesHubStream: Boolean,
    val isPhysicalIos: Boolean,
)

/** iOS simulator rotates and shuts down. Android kinds can go back. A missing device record cannot shut down. */
fun devicePreviewCapabilities(kind: DevicePreviewKind, hasDeviceRecord: Boolean): DevicePreviewCapabilities {
    val base = when (kind) {
        DevicePreviewKind.IOS_SIMULATOR -> DevicePreviewCapabilities(
            canRotate = true,
            canShutdown = true,
            canBack = false,
            usesHubStream = true,
            isPhysicalIos = false,
        )
        DevicePreviewKind.IOS_PHYSICAL -> DevicePreviewCapabilities(
            canRotate = false,
            canShutdown = false,
            canBack = false,
            usesHubStream = false,
            isPhysicalIos = true,
        )
        DevicePreviewKind.ANDROID_EMULATOR -> DevicePreviewCapabilities(
            canRotate = false,
            canShutdown = true,
            canBack = true,
            usesHubStream = true,
            isPhysicalIos = false,
        )
        DevicePreviewKind.ANDROID_PHYSICAL -> DevicePreviewCapabilities(
            canRotate = false,
            canShutdown = false,
            canBack = true,
            usesHubStream = true,
            isPhysicalIos = false,
        )
    }
    return if (hasDeviceRecord) base else base.copy(canShutdown = false)
}

data class DevicePreviewKey(val hostId: String, val deviceId: String) {
    /** RN `threadDevicePreviews.ts:93`: `JSON.stringify([session.hostId, session.deviceId])`. */
    fun toRouteKey(): String = "[${encodeJsonString(hostId)},${encodeJsonString(deviceId)}]"

    companion object {
        /** Parses RN `deviceKey` (`JSON.stringify([hostId, deviceId])`), or null when absent or malformed. */
        fun parse(raw: String?): DevicePreviewKey? {
            if (raw.isNullOrBlank()) return null
            return parseRouteKeyJson(raw)
        }
    }
}

private fun encodeJsonString(value: String): String = buildString(value.length + 2) {
    append('"')
    for (ch in value) {
        when (ch) {
            '"' -> append("\\\"")
            '\\' -> append("\\\\")
            '\b' -> append("\\b")
            '\u000C' -> append("\\f")
            '\n' -> append("\\n")
            '\r' -> append("\\r")
            '\t' -> append("\\t")
            else -> if (ch.code < 0x20) {
                append(String.format(Locale.US, "\\u%04x", ch.code))
            } else {
                append(ch)
            }
        }
    }
    append('"')
}

private fun parseRouteKeyJson(raw: String): DevicePreviewKey? {
    var i = skipJsonWhitespace(raw, 0)
    if (i >= raw.length || raw[i] != '[') return null
    i = skipJsonWhitespace(raw, i + 1)
    val first = readJsonString(raw, i) ?: return null
    i = skipJsonWhitespace(raw, first.second)
    if (i >= raw.length || raw[i] != ',') return null
    i = skipJsonWhitespace(raw, i + 1)
    val second = readJsonString(raw, i) ?: return null
    i = skipJsonWhitespace(raw, second.second)
    if (i >= raw.length || raw[i] != ']') return null
    i = skipJsonWhitespace(raw, i + 1)
    if (i != raw.length) return null
    return DevicePreviewKey(hostId = first.first, deviceId = second.first)
}

private fun skipJsonWhitespace(raw: String, start: Int): Int {
    var i = start
    while (i < raw.length && (raw[i] == ' ' || raw[i] == '\t' || raw[i] == '\n' || raw[i] == '\r')) i++
    return i
}

private fun readJsonString(raw: String, start: Int): Pair<String, Int>? {
    if (start >= raw.length || raw[start] != '"') return null
    val out = StringBuilder()
    var i = start + 1
    while (i < raw.length) {
        val ch = raw[i]
        when {
            ch == '"' -> return out.toString() to (i + 1)
            ch == '\\' -> {
                i++
                if (i >= raw.length) return null
                when (val esc = raw[i]) {
                    '"', '\\', '/' -> out.append(esc)
                    'b' -> out.append('\b')
                    'f' -> out.append('\u000C')
                    'n' -> out.append('\n')
                    'r' -> out.append('\r')
                    't' -> out.append('\t')
                    'u' -> {
                        if (i + 4 >= raw.length) return null
                        val code = raw.substring(i + 1, i + 5).toIntOrNull(16) ?: return null
                        out.append(code.toChar())
                        i += 4
                    }
                    else -> return null
                }
            }
            ch.code < 0x20 -> return null
            else -> out.append(ch)
        }
        i++
    }
    return null
}

data class DevicePreview(
    val hostId: String,
    val deviceId: String,
    val threadId: String,
    val platform: DevicePlatform,
    val physical: Boolean,
    val name: String? = null,
    val version: String? = null,
    val hostLabel: String? = null,
    val hasDeviceRecord: Boolean = true,
) {
    val key: DevicePreviewKey
        get() = DevicePreviewKey(hostId, deviceId)

    val kind: DevicePreviewKind
        get() = devicePreviewKind(platform, physical)

    val capabilities: DevicePreviewCapabilities
        get() = devicePreviewCapabilities(kind, hasDeviceRecord)

    val displayName: Wave11FText
        get() {
            val trimmed = name?.trim().orEmpty()
            if (trimmed.isNotEmpty()) return Wave11FText.Raw(trimmed)
            return Wave11FText.Res(
                when (kind) {
                    DevicePreviewKind.IOS_PHYSICAL -> R.string.w11f_device_default_iphone
                    DevicePreviewKind.IOS_SIMULATOR -> R.string.w11f_device_default_ios_simulator
                    DevicePreviewKind.ANDROID_PHYSICAL -> R.string.w11f_device_default_android_physical
                    DevicePreviewKind.ANDROID_EMULATOR -> R.string.w11f_device_default_android_emulator
                },
            )
        }

    val description: String
        get() = listOfNotNull(
            version?.trim()?.ifBlank { null },
            hostLabel?.trim()?.ifBlank { null },
        ).joinToString(" · ")

    val screenLabel: Wave11FText
        get() = Wave11FText.Res(
            when (kind) {
                DevicePreviewKind.IOS_PHYSICAL -> R.string.w11f_device_screen_iphone
                DevicePreviewKind.IOS_SIMULATOR -> R.string.w11f_device_screen_ios_simulator
                DevicePreviewKind.ANDROID_PHYSICAL -> R.string.w11f_device_screen_android_physical
                DevicePreviewKind.ANDROID_EMULATOR -> R.string.w11f_device_screen_android_emulator
            },
        )
}

/** The devices of [threadId]. Either side may name its machine; two named machines must be the same one. */
fun threadDevicePreviews(all: List<DevicePreview>, threadId: String): List<DevicePreview> {
    val wanted = HostScopedThreadId.parse(threadId)
    return all.filter { device ->
        val own = HostScopedThreadId.parse(device.threadId)
        own.threadId == wanted.threadId &&
            (own.environmentId.isEmpty() || wanted.environmentId.isEmpty() || own.environmentId == wanted.environmentId)
    }
}

fun selectDevicePreview(previews: List<DevicePreview>, selected: DevicePreviewKey?): DevicePreview? {
    if (previews.isEmpty()) return null
    if (selected != null) {
        previews.firstOrNull { it.key == selected }?.let { return it }
    }
    return previews.first()
}

data class NormalizedDevicePoint(val x: Double, val y: Double)

/** Frame-box fraction, clamped to 0..1. Non-positive or non-finite size returns null. */
fun normalizeDeviceFramePoint(
    originX: Double,
    originY: Double,
    frameWidth: Double,
    frameHeight: Double,
    clientX: Double,
    clientY: Double,
): NormalizedDevicePoint? {
    if (!originX.isFinite() || !originY.isFinite() ||
        !frameWidth.isFinite() || !frameHeight.isFinite() ||
        frameWidth <= 0.0 || frameHeight <= 0.0 ||
        !clientX.isFinite() || !clientY.isFinite()
    ) {
        return null
    }
    val x = ((clientX - originX) / frameWidth).coerceIn(0.0, 1.0)
    val y = ((clientY - originY) / frameHeight).coerceIn(0.0, 1.0)
    return NormalizedDevicePoint(x, y)
}

enum class DeviceOrientation {
    PORTRAIT,
    PORTRAIT_UPSIDE_DOWN,
    LANDSCAPE_LEFT,
    LANDSCAPE_RIGHT,
}

/** Portrait framebuffer remap from packages/client-runtime/src/device/stream.ts rawPoint. */
fun remapIosTouch(
    point: NormalizedDevicePoint,
    orientation: DeviceOrientation,
    portraitFramebuffer: Boolean,
): NormalizedDevicePoint {
    if (!portraitFramebuffer) return point
    return when (orientation) {
        DeviceOrientation.LANDSCAPE_LEFT -> NormalizedDevicePoint(point.y, 1.0 - point.x)
        DeviceOrientation.LANDSCAPE_RIGHT -> NormalizedDevicePoint(1.0 - point.y, point.x)
        DeviceOrientation.PORTRAIT_UPSIDE_DOWN -> NormalizedDevicePoint(1.0 - point.x, 1.0 - point.y)
        DeviceOrientation.PORTRAIT -> point
    }
}

/** Inverse of [remapIosTouch]: restores canonical picture-space coordinates for Rust `PhoneRelayInput`. */
fun unmapIosTouch(
    point: NormalizedDevicePoint,
    orientation: DeviceOrientation,
    portraitFramebuffer: Boolean,
): NormalizedDevicePoint {
    if (!portraitFramebuffer) return point
    return when (orientation) {
        DeviceOrientation.LANDSCAPE_LEFT -> NormalizedDevicePoint(1.0 - point.y, point.x)
        DeviceOrientation.LANDSCAPE_RIGHT -> NormalizedDevicePoint(point.y, 1.0 - point.x)
        DeviceOrientation.PORTRAIT_UPSIDE_DOWN -> NormalizedDevicePoint(1.0 - point.x, 1.0 - point.y)
        DeviceOrientation.PORTRAIT -> point
    }
}

enum class DeviceTouchPhase {
    BEGIN,
    MOVE,
    END,
}

/**
 * Physical iPhone tap. Letterboxed with remotebrowser containFit, clamped, then rounded to 4 decimals
 * the way PhysicalIosDevicePreview.tsx mapPhysicalIosTap uses Number(value.toFixed(4)).
 */
fun mapPhysicalIosTap(
    layoutWidth: Double,
    layoutHeight: Double,
    imageWidth: Double?,
    imageHeight: Double?,
    x: Double,
    y: Double,
): NormalizedDevicePoint? {
    if (!x.isFinite() || !y.isFinite()) return null
    val fitted = containFit(layoutWidth, layoutHeight, imageWidth, imageHeight) ?: return null
    if (!fitted.width.isFinite() || !fitted.height.isFinite() || fitted.width <= 0.0 || fitted.height <= 0.0) {
        return null
    }
    val fx = roundDeviceUnit((x - fitted.left) / fitted.width)
    val fy = roundDeviceUnit((y - fitted.top) / fitted.height)
    if (!fx.isFinite() || !fy.isFinite()) return null
    return NormalizedDevicePoint(fx, fy)
}

private fun roundDeviceUnit(value: Double): Double {
    if (!value.isFinite()) return value
    val clamped = value.coerceIn(0.0, 1.0)
    return String.format(Locale.US, "%.4f", clamped).toDouble()
}

enum class DeviceHardwareButton {
    HOME,
    BACK,
    APP_SWITCHER,
    ROTATE,
}

sealed interface DeviceInput {
    data class Touch(val phase: DeviceTouchPhase, val x: Double, val y: Double) : DeviceInput
    data class Tap(val x: Double, val y: Double) : DeviceInput
    data class Swipe(
        val x1: Double,
        val y1: Double,
        val x2: Double,
        val y2: Double,
        val durationMs: Long,
    ) : DeviceInput {
        constructor(
            x1: Double,
            y1: Double,
            x2: Double,
            y2: Double,
            durationMs: Int,
        ) : this(x1, y1, x2, y2, durationMs.toLong())
    }
    data class Button(val button: DeviceHardwareButton) : DeviceInput
}

val PHYSICAL_IOS_APP_SWITCHER_SWIPE: DeviceInput.Swipe =
    DeviceInput.Swipe(x1 = 0.5, y1 = 0.98, x2 = 0.5, y2 = 0.55, durationMs = 450)

/**
 * Home is a button on every kind. Hub app switcher is a button. Physical iOS app switcher is the
 * bottom-edge swipe. Back and rotate are sent only when that kind's capabilities allow them.
 */
fun deviceHardwareInput(kind: DevicePreviewKind, button: DeviceHardwareButton): DeviceInput? {
    if (kind == DevicePreviewKind.IOS_PHYSICAL) {
        return when (button) {
            DeviceHardwareButton.HOME -> DeviceInput.Button(DeviceHardwareButton.HOME)
            DeviceHardwareButton.APP_SWITCHER -> PHYSICAL_IOS_APP_SWITCHER_SWIPE
            DeviceHardwareButton.BACK, DeviceHardwareButton.ROTATE -> null
        }
    }
    val capabilities = devicePreviewCapabilities(kind, hasDeviceRecord = true)
    return when (button) {
        DeviceHardwareButton.HOME -> DeviceInput.Button(DeviceHardwareButton.HOME)
        DeviceHardwareButton.APP_SWITCHER -> DeviceInput.Button(DeviceHardwareButton.APP_SWITCHER)
        DeviceHardwareButton.BACK ->
            if (capabilities.canBack) DeviceInput.Button(DeviceHardwareButton.BACK) else null
        DeviceHardwareButton.ROTATE ->
            if (capabilities.canRotate) DeviceInput.Button(DeviceHardwareButton.ROTATE) else null
    }
}

const val PHYSICAL_IOS_POLL_INTERVAL_MS = 600L
const val PHYSICAL_IOS_POLL_TIMEOUT_MS = 10_000L
/** Interactive simulator/emulator frame cadence (faster than physical iOS polling while active). */
const val HUB_STREAM_POLL_INTERVAL_MS = 200L

/** min(10000, 1000 * 2^max(0, errors-1)), matching nextPhysicalIosRetryDelayMs. */
fun physicalIosRetryDelayMs(consecutiveErrors: Int): Long {
    val step = (consecutiveErrors - 1).coerceAtLeast(0)
    if (step >= 4) return PHYSICAL_IOS_POLL_TIMEOUT_MS
    return minOf(PHYSICAL_IOS_POLL_TIMEOUT_MS, 1_000L shl step)
}

enum class DeviceLiveAccess {
    OFF,
    VIEW,
    CONTROL,
}

fun deviceLiveAccessMessage(access: DeviceLiveAccess): Wave11FText? = when (access) {
    DeviceLiveAccess.OFF -> Wave11FText.Res(R.string.w11f_device_live_access_off)
    DeviceLiveAccess.VIEW -> Wave11FText.Res(R.string.w11f_device_live_access_view_only)
    DeviceLiveAccess.CONTROL -> null
}

interface DevicePreviewClient {
    suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput)
    suspend fun shutdown(key: DevicePreviewKey)
    /** Takes the device out of [threadId] and leaves it running. False when this computer has no way to do that. */
    suspend fun removeFromThread(key: DevicePreviewKey, threadId: String): Boolean = false
    /** Retries a failed device host (RN `deviceEnvironment.list` with `{ retryHostId }`). */
    suspend fun retryHost(hostId: String)
    /** Inspects host device tool versions without installing/starting (RN `deviceEnvironment.list` with `{ inspectOnly: true }`). */
    suspend fun inspectDeviceTools()
    /** Sends a normalized DOM key event (RN `stream.ts:sendKey` / Rust `PhoneRelayInput::PressKey`). */
    suspend fun sendKey(key: DevicePreviewKey, domKey: String, isDown: Boolean = true) {}
    /** Sends printable text to an Android emulator/device (RN `stream.ts:sendText`). */
    suspend fun sendText(key: DevicePreviewKey, text: String) {}
    /** Releases any held touch/HID input on gesture cancel or disconnect (`PhoneRelayInput::ReleaseHid`). */
    suspend fun releaseHid(key: DevicePreviewKey) {}
}
