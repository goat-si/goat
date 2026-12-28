package ai.trygoat.bridge

import android.content.Context
import android.content.SharedPreferences
import androidx.test.core.app.ApplicationProvider
import ai.trygoat.bridge.access.BoundedPass
import ai.trygoat.bridge.access.Bounds
import ai.trygoat.bridge.access.PassDeadline
import ai.trygoat.bridge.access.ScreenRead
import ai.trygoat.bridge.access.ScreenSize
import ai.trygoat.bridge.access.SensitivePackageGuard
import ai.trygoat.bridge.access.TouchPath
import ai.trygoat.bridge.access.UiNode
import ai.trygoat.bridge.access.UiWindow
import ai.trygoat.bridge.access.WindowKind
import ai.trygoat.bridge.control.BridgeControlState
import ai.trygoat.bridge.control.ControlStore
import ai.trygoat.bridge.control.PausedBy
import ai.trygoat.bridge.control.TouchFence
import ai.trygoat.bridge.diag.AccessibilityDisconnect
import ai.trygoat.bridge.diag.NotificationDisconnect
import ai.trygoat.bridge.files.IncomingFile
import ai.trygoat.bridge.files.ShareInbox
import ai.trygoat.bridge.notify.KeyedHash
import ai.trygoat.bridge.notify.NotificationItem
import ai.trygoat.bridge.notify.NotificationPort
import ai.trygoat.bridge.notify.OperationIdempotencyStore
import ai.trygoat.bridge.notify.ProtectedTextMatcher
import ai.trygoat.bridge.notify.ReplyAck
import ai.trygoat.bridge.notify.ReplyResult
import ai.trygoat.bridge.pairing.SecretBox
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.BridgeRequest
import ai.trygoat.bridge.rpc.BridgeRpcDispatcher
import ai.trygoat.bridge.rpc.CapturedImage
import ai.trygoat.bridge.rpc.DeviceKey
import ai.trygoat.bridge.rpc.DevicePort
import ai.trygoat.bridge.rpc.FileOperations
import ai.trygoat.bridge.rpc.ErrorCode
import ai.trygoat.bridge.rpc.HealthInfo
import ai.trygoat.bridge.rpc.PresencePort
import ai.trygoat.bridge.rpc.TextResult
import kotlinx.coroutines.Dispatchers
import org.json.JSONObject

val SCREEN = ScreenSize(1080, 2400, 3f)

class FakeNode(
    override var text: CharSequence? = null,
    override val contentDescription: CharSequence? = null,
    override val className: String = "android.widget.TextView",
    override var bounds: Bounds = Bounds(0, 300, 400, 400),
    override val packageName: String? = "com.example.notes",
    override val isVisible: Boolean = true,
    override val isEnabled: Boolean = true,
    override val isClickable: Boolean = false,
    override val isEditable: Boolean = false,
    override val isScrollable: Boolean = false,
    override val isFocused: Boolean = false,
    override val isPassword: Boolean = false,
    override var inputType: Int = 0,
    override val isDataSensitive: Boolean = false,
    private val kids: List<UiNode> = emptyList(),
) : UiNode {
    var gone = false

    override fun children(deadline: PassDeadline): List<UiNode> = kids
    override fun refreshed(): UiNode? = if (gone) null else this
}

fun window(
    packageName: String?,
    root: UiNode? = FakeNode(className = "android.widget.FrameLayout"),
    kind: WindowKind = WindowKind.APPLICATION,
    bounds: Bounds = SCREEN.bounds,
    active: Boolean = true,
    secure: Boolean = false,
    id: Int = 1,
) = UiWindow(id, kind, bounds, active, packageName, secure, root)

class FakeImage(private val blank: Boolean = false) : CapturedImage {
    override val width = SCREEN.width
    override val height = SCREEN.height
    var hidden: List<Bounds>? = null
    var closed = false

    override fun isBlank() = blank

    override fun toJpeg(hiddenAreas: List<Bounds>, maxBytes: Int): ByteArray {
        hidden = hiddenAreas
        return byteArrayOf(1, 2, 3)
    }

    override fun close() {
        closed = true
    }
}

class FakeDevice(var windows: List<UiWindow>) : DevicePort {
    val log = ArrayList<String>()
    var locked = false
    var focused: UiNode? = null
    var image = FakeImage()
    var installed = setOf("com.example.notes")
    var onCapture: () -> Unit = {}
    var onBeforeCommit: () -> Unit = {}
    var typed: String? = null
    var handler: String? = "com.example.notes"
    override var canCapture = true
    override var canCaptureWindows = true

    /** Runs while a finger is down. */
    var onTouch: () -> Unit = {}

    override fun isLocked() = locked
    /** Runs in each read, on the thread of the pass. */
    var onRead: (PassDeadline) -> Unit = {}

    override suspend fun readScreen(checkSecure: Boolean, deadline: PassDeadline): ScreenRead {
        onRead(deadline)
        return ScreenRead(SCREEN, windows, "com.example.notes.Main")
    }

    override suspend fun capture(): CapturedImage {
        log += "capture"
        onCapture()
        return image
    }

    override suspend fun tap(x: Int, y: Int, fence: TouchFence): Boolean {
        log += "tap $x $y"
        onTouch()
        return !fence.isLost
    }

    override suspend fun swipe(x1: Int, y1: Int, x2: Int, y2: Int, durationMs: Int, holdMs: Int, fence: TouchFence): Boolean {
        log += if (holdMs == 0) "swipe" else "hold $holdMs swipe"
        onTouch()
        return !fence.isLost
    }

    override fun handlerOf(url: String) = handler

    override suspend fun captureWindows(read: ScreenRead): CapturedImage {
        log += "capture windows"
        onCapture()
        return image
    }

    override fun listenToVolumeKey(on: Boolean) {
        log += "volume key $on"
    }

    override fun focusedInput() = focused

    override suspend fun enterText(
        node: UiNode,
        text: String,
        submit: Boolean,
        allowPassword: Boolean,
        beforeCommit: () -> Unit,
    ): TextResult {
        onBeforeCommit()
        beforeCommit()
        log += "type"
        typed = text
        return TextResult("ime_commit", submit)
    }

    override fun press(key: DeviceKey): Boolean {
        log += "press " + key.wire
        return true
    }

    override fun open(packageName: String, url: String?): Boolean {
        if (packageName !in installed) return false
        log += "open $packageName"
        windows = listOf(window(packageName))
        return true
    }
}

class FakePresence(private val log: MutableList<String>) : PresencePort {
    override var isScreenCovered = false
    var onGlide: () -> Unit = {}
    var blocked = false

    override suspend fun glideTo(x: Int, y: Int) {
        log += "glide"
        onGlide()
    }

    override suspend fun showTouch(x: Int, y: Int) = Unit
    override suspend fun keepClear(path: TouchPath) {
        if (blocked) throw BridgeException(ErrorCode.INVALID_PARAMS, "no free place")
    }

    override suspend fun suppressForScreenshot(suppressed: Boolean) {
        log += "suppress $suppressed"
    }
}

class FakeNotifications : NotificationPort {
    var item: NotificationItem? = NotificationItem("k1", "00112233aabbccdd", "com.example.chat", "Kim", "Are you there?", null, true, 5)
    var result: ReplyResult = ReplyResult.Sent(ReplyAck.UPDATED)
    val sent = ArrayList<String>()
    var onReply: () -> Unit = {}
    var onReserved: () -> Unit = {}

    override fun items() = listOfNotNull(item)
    override fun find(key: String) = item?.takeIf { it.key == key }

    override suspend fun reply(key: String, identityHash: String, text: String, reserve: () -> Unit, check: () -> Unit): ReplyResult {
        val now = item ?: return ReplyResult.NotFound
        if (now.identityHash != identityHash) return ReplyResult.ConversationChanged
        onReply()
        reserve()
        onReserved()
        check()
        if (result is ReplyResult.Sent) sent += text
        return result
    }
}

class MemoryControlStore : ControlStore {
    var pausedBy = PausedBy.NOBODY
    var revoked = false

    override fun load() = pausedBy to revoked

    override fun save(pausedBy: PausedBy, revoked: Boolean) {
        this.pausedBy = pausedBy
        this.revoked = revoked
    }
}

/** Stands in for the Android Keystore, which does not exist on the build machine. */
class ReversingBox : SecretBox {
    override fun seal(plain: ByteArray) = plain.reversedArray()
    override fun open(sealed: ByteArray) = sealed.reversedArray()
    override fun forget() = Unit
}

fun preferences(name: String): SharedPreferences =
    ApplicationProvider.getApplicationContext<Context>().getSharedPreferences(name, Context.MODE_PRIVATE)

class Rig(
    windows: List<UiWindow> = listOf(window("com.example.notes")),
    /** Without a thread of its own, so that the tests keep their order. */
    passes: BoundedPass = BoundedPass(Dispatchers.Unconfined),
) {
    var nowMs = 1_000_000L
    var allowed = emptySet<String>()
    val control = BridgeControlState(MemoryControlStore())
    val device = FakeDevice(windows)
    val presence = FakePresence(device.log)
    val notifications = FakeNotifications()
    private val hashes = KeyedHash(ByteArray(32) { 7 })
    val matcher = ProtectedTextMatcher(hashes)
    val guard = SensitivePackageGuard("ai.trygoat.bridge") { allowed }
    var hasDevice = true
    var hasListener = true
    var notificationsAllowed = true
    var penConnected = true
    private val folder = kotlin.io.path.createTempDirectory("bridge-files").toFile().apply { deleteOnExit() }
    val inbox = ShareInbox(folder.resolve("inbox"))
    val incoming = IncomingFile(folder.resolve("incoming"), { name, content -> name.also { saved[it] = content.readBytes() } }) { nowMs }
    val saved = LinkedHashMap<String, ByteArray>()
    val dispatcher = BridgeRpcDispatcher(
        control = control,
        guard = guard,
        matcher = matcher,
        hashes = hashes,
        idempotency = OperationIdempotencyStore(preferences("operations")) { nowMs },
        device = { device.takeIf { hasDevice } },
        presence = { presence },
        notifications = { notifications.takeIf { hasListener } },
        health = {
            HealthInfo(
                "d", "Model", "14", 34, "0.1.0", hasDevice, hasListener, true, device.locked, penConnected,
                AccessibilityDisconnect.of(hasDevice, enabled = true, last = AccessibilityDisconnect.UNBOUND),
                NotificationDisconnect.of(hasListener, notificationsAllowed),
            )
        },
        files = FileOperations(inbox, incoming),
        passes = passes,
    )

    suspend fun call(op: String, vararg params: Pair<String, Any>, operationId: String? = null): JSONObject {
        val json = JSONObject()
        params.forEach { (name, value) -> json.put(name, value) }
        return JSONObject(dispatcher.dispatch(BridgeRequest("r", op, operationId, json)))
    }

    /** The gestures and key presses that reached another app. */
    val touches: List<String> get() = device.log.filter { it.startsWith("tap") || it.endsWith("swipe") || it == "type" || it.startsWith("press") }
}

val JSONObject.code: String? get() = optJSONObject("error")?.getString("code")
val JSONObject.result: JSONObject get() = getJSONObject("result")

