package ai.trygoat.bridge.rpc

import ai.trygoat.bridge.access.Bounds
import ai.trygoat.bridge.access.ScreenRead
import ai.trygoat.bridge.access.TouchPath
import ai.trygoat.bridge.access.UiNode

enum class DeviceKey(val wire: String) {
    BACK("back"),
    HOME("home"),
    RECENTS("recents"),
    NOTIFICATIONS("notifications"),
    ENTER("enter"),
}

class TextResult(val method: String, val submitted: Boolean)

interface CapturedImage {
    val width: Int
    val height: Int

    /** Every sampled pixel is pure black, which is how Android shows protected windows. */
    fun isBlank(): Boolean

    /** Null when the picture cannot be made small enough. */
    fun toJpeg(hiddenAreas: List<Bounds>, maxBytes: Int): ByteArray?
    fun close()
}

/** What the accessibility service can do. Policy lives in [BridgeRpcDispatcher]. */
interface DevicePort {
    fun isLocked(): Boolean

    /** [checkSecure] also asks Android whether each window may be captured, which takes longer. */
    suspend fun readScreen(checkSecure: Boolean): ScreenRead

    suspend fun capture(): CapturedImage
    suspend fun tap(x: Int, y: Int): Boolean
    suspend fun swipe(x1: Int, y1: Int, x2: Int, y2: Int, durationMs: Int): Boolean
    fun focusedInput(): UiNode?

    /**
     * Types into [node]. [allowPassword] is false unless the text came from the vault. [beforeCommit] runs directly before the
     * text is handed over and throws to stop it.
     */
    suspend fun enterText(
        node: UiNode,
        text: String,
        submit: Boolean,
        allowPassword: Boolean,
        beforeCommit: () -> Unit,
    ): TextResult

    fun press(key: DeviceKey): Boolean

    /** False when the app is not installed or cannot open [url]. */
    fun open(packageName: String, url: String?): Boolean
}

/** The visible sign that a host is at work. */
interface PresencePort {
    suspend fun glideTo(x: Int, y: Int)
    suspend fun showTouch(x: Int, y: Int)

    /** Moves the control pill out of the way of [path], or throws when there is no free place for it. */
    suspend fun keepClear(path: TouchPath)
    suspend fun suppressForScreenshot(suppressed: Boolean)
}

class HealthInfo(
    val deviceId: String,
    val model: String,
    val osVersion: String,
    val sdkInt: Int,
    val appVersion: String,
    val accessibilityEnabled: Boolean,
    val notificationAccessEnabled: Boolean,
    val batteryExempt: Boolean,
    val locked: Boolean,
    val penConnected: Boolean,
)

