package si.goat.mobile.features.devicepreview

import java.util.Locale
import si.goat.mobile.features.remotebrowser.containFit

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

data class DevicePreviewKey(val hostId: String, val deviceId: String)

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

    val displayName: String
        get() {
            val trimmed = name?.trim().orEmpty()
            if (trimmed.isNotEmpty()) return trimmed
            return when (kind) {
                DevicePreviewKind.IOS_PHYSICAL -> "iPhone"
                DevicePreviewKind.IOS_SIMULATOR -> "iOS Simulator"
                DevicePreviewKind.ANDROID_PHYSICAL -> "Android Device"
                DevicePreviewKind.ANDROID_EMULATOR -> "Android Emulator"
            }
        }

    val description: String
        get() = listOfNotNull(
            version?.trim()?.ifBlank { null },
            hostLabel?.trim()?.ifBlank { null },
        ).joinToString(" · ")

    val screenLabel: String
        get() = when (kind) {
            DevicePreviewKind.IOS_PHYSICAL -> "iPhone screen"
            DevicePreviewKind.IOS_SIMULATOR -> "iOS Simulator screen"
            DevicePreviewKind.ANDROID_PHYSICAL -> "Android device screen"
            DevicePreviewKind.ANDROID_EMULATOR -> "Android Emulator screen"
        }
}

fun threadDevicePreviews(all: List<DevicePreview>, threadId: String): List<DevicePreview> =
    all.filter { it.threadId == threadId }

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

fun deviceLiveAccessMessage(access: DeviceLiveAccess): String? = when (access) {
    DeviceLiveAccess.OFF -> "This machine does not share its phones and simulators with other devices."
    DeviceLiveAccess.VIEW ->
        "View only. This machine lets other devices watch its phones and simulators but not control them."
    DeviceLiveAccess.CONTROL -> null
}

interface DevicePreviewClient {
    suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput)
    suspend fun shutdown(key: DevicePreviewKey)
}
