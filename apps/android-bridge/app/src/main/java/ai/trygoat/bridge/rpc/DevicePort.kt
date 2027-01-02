package ai.trygoat.bridge.rpc

import ai.trygoat.bridge.access.BoundedPass
import ai.trygoat.bridge.access.Bounds
import ai.trygoat.bridge.access.PassDeadline
import ai.trygoat.bridge.access.ScreenRead
import ai.trygoat.bridge.access.TouchPath
import ai.trygoat.bridge.access.UiNode
import ai.trygoat.bridge.control.TouchFence
import ai.trygoat.bridge.diag.AccessibilityDisconnect
import ai.trygoat.bridge.diag.NotificationDisconnect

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

    /** Nothing is on the display, so there is nothing to hide and no frame to wait for. */
    fun isDisplayOff(): Boolean

    /** Android 10 has no screenshots for accessibility services. */
    val canCapture: Boolean

    /** Whether a picture can be made without the windows of this app in it (Android 14 and later). */
    val canCaptureWindows: Boolean

    /** [checkSecure] also asks Android whether each window may be captured, which takes longer. Runs in a [BoundedPass]. */
    suspend fun readScreen(checkSecure: Boolean, deadline: PassDeadline): ScreenRead

    suspend fun capture(): CapturedImage

    /** The apps and the keyboard of [read] in one picture, without the cover that lies above them. */
    suspend fun captureWindows(read: ScreenRead): CapturedImage

    /** Whether the volume keys reach this app first. */
    fun listenToVolumeKey(on: Boolean)

    /** False when the touch did not run to its end, for one because [fence] was lost. Then a part of it may have landed. */
    suspend fun tap(x: Int, y: Int, fence: TouchFence): Boolean

    /** See [tap]. The finger stays at the start for [holdMs] first, and then moves for [durationMs]. */
    suspend fun swipe(x1: Int, y1: Int, x2: Int, y2: Int, durationMs: Int, holdMs: Int, fence: TouchFence): Boolean

    /** Two simultaneous finger paths (pinch or rotate) cancelled together if [fence] is lost. */
    suspend fun multiStroke(
        first: List<Pair<Int, Int>>,
        second: List<Pair<Int, Int>>,
        durationMs: Int,
        fence: TouchFence,
    ): Boolean
    fun focusedInput(deadline: PassDeadline): UiNode?

    /**
     * Types into [node]. [allowPassword] is false unless the text came from the vault. [beforeCommit] runs directly before anything
     * that the app notices, the focus as well as the text, and throws to stop it. Runs in a [BoundedPass].
     */
    suspend fun enterText(
        node: UiNode,
        text: String,
        submit: Boolean,
        allowPassword: Boolean,
        deadline: PassDeadline,
        beforeCommit: () -> Unit,
    ): TextResult

    /** Enter goes to [field], the one that has the focus. The other keys need none. */
    fun press(key: DeviceKey, field: UiNode? = null): Boolean

    /** Whether the home screen is in front and nothing but thin bars lies above it. Runs in a [BoundedPass]. */
    suspend fun isHomeInFront(deadline: PassDeadline): Boolean

    /** False when the app is not installed or cannot open [url]. */
    fun open(packageName: String, url: String?): Boolean

    /** The one app Android opens [url] with, or null when there is none or the person would be asked. */
    fun handlerOf(url: String): String?

    /** Every app that could take [url], also without being the default. */
    fun appsFor(url: String): List<String>
}

/** The visible sign that a host is at work. */
interface PresencePort {
    /** The person turned the display black. Nothing may show what is below, not even for a moment. */
    val isScreenCovered: Boolean

    suspend fun glideTo(x: Int, y: Int)
    suspend fun showTouch(x: Int, y: Int)

    /** Moves the control pill out of the way of [path], or throws when there is no free place for it. */
    suspend fun keepClear(path: TouchPath)

    /** Moves the control pill out of the way of every segment in [paths], or throws when no edge is clear. */
    suspend fun keepClear(paths: List<TouchPath>) {
        for (path in paths) keepClear(path)
    }
    suspend fun suppressForScreenshot(suppressed: Boolean)

    /** Covers the display while the phone goes back to its home screen. False when the display did not confirm a new cover. */
    suspend fun holdCover(held: Boolean): Boolean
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
    val accessibilityDisconnect: AccessibilityDisconnect? = null,
    val notificationDisconnect: NotificationDisconnect? = null,
    val screenshotSupported: Boolean = true,
    val screenCovered: Boolean = false,
)

