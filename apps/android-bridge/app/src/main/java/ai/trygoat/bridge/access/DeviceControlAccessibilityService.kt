package ai.trygoat.bridge.access

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityServiceInfo
import android.app.KeyguardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Path
import android.graphics.Rect
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.util.DisplayMetrics
import android.view.Display
import android.view.KeyEvent
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityWindowInfo
import android.view.inputmethod.EditorInfo
import androidx.annotation.RequiresApi
import ai.trygoat.bridge.BridgeApplication
import ai.trygoat.bridge.control.TouchFence
import ai.trygoat.bridge.diag.AccessibilityDisconnect
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.CapturedImage
import ai.trygoat.bridge.rpc.DeviceKey
import ai.trygoat.bridge.rpc.DevicePort
import ai.trygoat.bridge.rpc.ErrorCode
import ai.trygoat.bridge.rpc.TextResult
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asExecutor
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeoutOrNull

/** The hands and eyes of the bridge. It only acts when the dispatcher calls it, and never logs what is on the screen. */
class DeviceControlAccessibilityService : AccessibilityService(), DevicePort {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var overlay: AgentPresenceOverlay? = null
    private var volumeKey: VolumePauseKey? = null
    private val touch = FencedGesture { gesture, callback -> dispatchGesture(gesture, callback, null) }

    @Volatile
    private var activity: Pair<String, String>? = null

    override fun onServiceConnected() {
        super.onServiceConnected()
        val runtime = (application as BridgeApplication).runtime
        val overlay = AgentPresenceOverlay(
            this,
            runtime.control,
            scope,
            covered = runtime.isScreenCovered,
            onCovered = { runtime.isScreenCovered = it },
            held = runtime.isCoverHeld,
            onHeld = { runtime.isCoverHeld = it },
            screenSize = ::screenSize,
        )
        this.overlay = overlay
        volumeKey = VolumePauseKey(runtime.control) { runtime.pausesWithVolumeKey && runtime.isLinked }
        listenToVolumeKey(runtime.pausesWithVolumeKey)
        runtime.attachDevice(this, overlay)
    }

    override fun onKeyEvent(event: KeyEvent): Boolean =
        volumeKey?.onKey(event.keyCode, event.action == KeyEvent.ACTION_DOWN, event.repeatCount) ?: false

    /** Android sends keys to this app only while the person wants that. */
    override fun listenToVolumeKey(on: Boolean) {
        val info = serviceInfo ?: return
        val flag = AccessibilityServiceInfo.FLAG_REQUEST_FILTER_KEY_EVENTS
        info.flags = if (on) info.flags or flag else info.flags and flag.inv()
        serviceInfo = info
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent) {
        if (event.eventType != AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED) return
        val owner = event.packageName?.toString() ?: return
        val name = event.className?.toString() ?: return
        // Dialogs and views also send this event. An activity is named inside its app or at least outside the framework.
        if (!name.startsWith("android.")) activity = owner to name
    }

    override fun onInterrupt() = Unit

    override fun onUnbind(intent: Intent?): Boolean {
        disconnect(AccessibilityDisconnect.UNBOUND)
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        disconnect(AccessibilityDisconnect.DESTROYED)
        scope.cancel()
        super.onDestroy()
    }

    private fun disconnect(reason: AccessibilityDisconnect) {
        overlay?.detach()
        overlay = null
        (application as BridgeApplication).runtime.detachDevice(this, reason)
    }

    override fun isLocked(): Boolean = getSystemService(KeyguardManager::class.java).isKeyguardLocked

    override fun isDisplayOff(): Boolean = !getSystemService(PowerManager::class.java).isInteractive

    override suspend fun readScreen(checkSecure: Boolean, deadline: PassDeadline): ScreenRead {
        val size = screenSize()
        val list = windowsNow(deadline).filter { it.type != AccessibilityWindowInfo.TYPE_ACCESSIBILITY_OVERLAY }
            .map { uiWindow(it, checkSecure, deadline) }
        val read = ScreenRead(size, list, null)
        val name = activity?.takeIf { it.first == read.active?.packageName }?.second
        return ScreenRead(size, list, name)
    }

    /** The list of one pass. Asked for once, so all that a pass decides is about the same windows. */
    private fun windowsNow(deadline: PassDeadline): List<AccessibilityWindowInfo> {
        deadline.check()
        return windows.also { deadline.check() }
    }

    /** The window is asked for its root, and for a protected one Android even takes a picture. */
    private suspend fun uiWindow(info: AccessibilityWindowInfo, checkSecure: Boolean, deadline: PassDeadline): UiWindow {
        deadline.check()
        val root = info.root
        deadline.check()
        val kind = when (info.type) {
            AccessibilityWindowInfo.TYPE_APPLICATION -> WindowKind.APPLICATION
            AccessibilityWindowInfo.TYPE_SYSTEM -> WindowKind.SYSTEM
            AccessibilityWindowInfo.TYPE_INPUT_METHOD -> WindowKind.INPUT_METHOD
            else -> WindowKind.OTHER
        }
        val bounds = Rect().also(info::getBoundsInScreen).let { Bounds(it.left, it.top, it.right, it.bottom) }
        val secure = checkSecure && kind == WindowKind.APPLICATION && isSecure(info.id, deadline)
        return UiWindow(info.id, kind, bounds, info.isActive, root?.packageName?.toString(), secure, root?.let(::AndroidUiNode))
    }

    override suspend fun isHomeInFront(deadline: PassDeadline): Boolean {
        // With the overlays of accessibility services: one of another app can lie above the home screen.
        val list = windowsNow(deadline).map { uiWindow(it, checkSecure = false, deadline) }
        return HomeScreen.isInFront(ScreenRead(screenSize(), list, null), homePackage(), packageName)
    }

    /** Null while the person has not chosen one of several home screens. */
    private fun homePackage(): String? {
        val home = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
        return packageManager.resolveActivity(home, PackageManager.MATCH_DEFAULT_ONLY)?.activityInfo?.packageName?.takeIf { it != "android" }
    }

    private fun screenSize(): ScreenSize {
        val manager = getSystemService(WindowManager::class.java)
        val density = resources.displayMetrics.density
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val bounds = manager.maximumWindowMetrics.bounds
            return ScreenSize(bounds.width(), bounds.height(), density)
        }
        val metrics = DisplayMetrics()
        @Suppress("DEPRECATION") // maximumWindowMetrics needs API 30.
        manager.defaultDisplay.getRealMetrics(metrics)
        return ScreenSize(metrics.widthPixels, metrics.heightPixels, density)
    }

    /** Android 14 refuses to capture a protected window on its own. Older versions cannot be asked. */
    private suspend fun isSecure(windowId: Int, deadline: PassDeadline): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) return false
        var answer = tryWindow(windowId)
        if (answer == ERROR_TAKE_SCREENSHOT_INTERVAL_TIME_SHORT) {
            // An app can turn protection on at any time, so an earlier answer is not good enough.
            delay(CAPTURE_INTERVAL_MS)
            deadline.check()
            answer = tryWindow(windowId)
        }
        return answer != CAPTURED
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private suspend fun tryWindow(windowId: Int): Int? {
        val answer = CompletableDeferred<Int>()
        takeScreenshotOfWindow(
            windowId,
            Dispatchers.Default.asExecutor(),
            object : TakeScreenshotCallback {
                override fun onSuccess(screenshot: ScreenshotResult) {
                    screenshot.hardwareBuffer.close()
                    answer.complete(CAPTURED)
                }

                override fun onFailure(errorCode: Int) {
                    answer.complete(errorCode)
                }
            },
        )
        return withTimeoutOrNull(CAPTURE_TIMEOUT_MS) { answer.await() }
    }

    override val canCapture: Boolean get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
    override val canCaptureWindows: Boolean get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE

    override suspend fun captureWindows(read: ScreenRead): CapturedImage {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            throw BridgeException(ErrorCode.SCREEN_COVERED, "Pictures below the black screen need Android 14.")
        }
        return WindowPicture.compose(read, ::pictureOfWindow)
    }

    /** The check for protected windows just took a picture of this window, and Android makes the next one wait. */
    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private suspend fun pictureOfWindow(windowId: Int): Bitmap? {
        repeat(WINDOW_ATTEMPTS) {
            val (picture, code) = pictureOnce { callback ->
                takeScreenshotOfWindow(windowId, Dispatchers.Default.asExecutor(), callback)
            }
            if (code != ERROR_TAKE_SCREENSHOT_INTERVAL_TIME_SHORT) return picture
            delay(CAPTURE_INTERVAL_MS)
        }
        return null
    }

    override suspend fun capture(): CapturedImage {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            throw BridgeException(ErrorCode.SCREENSHOT_UNSUPPORTED, "Screenshots need Android 11 or later.")
        }
        var outcome = captureOnce()
        if (outcome.second == ERROR_TAKE_SCREENSHOT_INTERVAL_TIME_SHORT) {
            delay(CAPTURE_INTERVAL_MS)
            outcome = captureOnce()
        }
        val bitmap = outcome.first
            ?: throw BridgeException(ErrorCode.SCREENSHOT_FAILED, "Android did not take the picture (" + outcome.second + ").")
        return BitmapImage(bitmap)
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private suspend fun captureOnce(): Pair<Bitmap?, Int> = pictureOnce { callback ->
        takeScreenshot(Display.DEFAULT_DISPLAY, Dispatchers.Default.asExecutor(), callback)
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private suspend fun pictureOnce(take: (TakeScreenshotCallback) -> Unit): Pair<Bitmap?, Int> {
        val answer = CompletableDeferred<Pair<Bitmap?, Int>>()
        take(
            object : TakeScreenshotCallback {
                override fun onSuccess(screenshot: ScreenshotResult) {
                    val copy = screenshot.hardwareBuffer.use { buffer ->
                        val hardware = Bitmap.wrapHardwareBuffer(buffer, screenshot.colorSpace)
                        hardware?.copy(Bitmap.Config.ARGB_8888, true).also { hardware?.recycle() }
                    }
                    if (!answer.complete(copy to CAPTURED)) copy?.recycle()
                }

                override fun onFailure(errorCode: Int) {
                    answer.complete(null to errorCode)
                }
            },
        )
        return withTimeoutOrNull(CAPTURE_TIMEOUT_MS) { answer.await() } ?: (null to ERROR_TAKE_SCREENSHOT_INTERNAL_ERROR)
    }

    override suspend fun tap(x: Int, y: Int, fence: TouchFence): Boolean =
        touch.run(Path().apply { moveTo(x.toFloat(), y.toFloat()) }, TAP_MS, fence)

    override suspend fun swipe(x1: Int, y1: Int, x2: Int, y2: Int, durationMs: Int, holdMs: Int, fence: TouchFence): Boolean {
        val start = Path().apply { moveTo(x1.toFloat(), y1.toFloat()) }
        val path = Path(start).apply { lineTo(x2.toFloat(), y2.toFloat()) }
        if (holdMs == 0) return touch.run(path, durationMs.toLong(), fence)
        return touch.runHeld(start, holdMs.toLong(), path, durationMs.toLong(), fence)
    }

    override suspend fun multiStroke(
        first: List<Pair<Int, Int>>,
        second: List<Pair<Int, Int>>,
        durationMs: Int,
        fence: TouchFence,
    ): Boolean {
        if (first.isEmpty() || second.isEmpty()) return false
        return touch.runMulti(pathOf(first), pathOf(second), durationMs.toLong(), fence)
    }

    private fun pathOf(points: List<Pair<Int, Int>>): Path = Path().apply {
        val head = points.first()
        moveTo(head.first.toFloat(), head.second.toFloat())
        for (index in 1 until points.size) {
            lineTo(points[index].first.toFloat(), points[index].second.toFloat())
        }
    }

    override fun focusedInput(deadline: PassDeadline): UiNode? {
        deadline.check()
        val focused = findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
        deadline.check()
        return focused?.let(::AndroidUiNode)
    }

    override suspend fun enterText(
        node: UiNode,
        text: String,
        submit: Boolean,
        allowPassword: Boolean,
        deadline: PassDeadline,
        beforeCommit: () -> Unit,
    ): TextResult {
        val info = (node as AndroidUiNode).info
        deadline.check()
        if (!info.isFocused) {
            beforeCommit()
            if (!info.performAction(AccessibilityNodeInfo.ACTION_FOCUS)) {
                deadline.check()
                // The app may have taken its time to refuse, and control can have ended meanwhile.
                beforeCommit()
                info.performAction(AccessibilityNodeInfo.ACTION_CLICK)
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            typeWithInputMethod(info, text, submit, allowPassword, deadline, beforeCommit)?.let { return it }
        }
        if (!info.refresh()) throw BridgeException(ErrorCode.STALE_SNAPSHOT, "The text field is gone. Observe again.")
        requirePlainOrAllowed(info, allowPassword)
        // Android never tells what a password field holds, so there the text replaces it.
        val existing = if (info.isPassword || info.isShowingHintText) "" else info.text?.toString().orEmpty()
        val full = TextInsertion.insert(existing, info.textSelectionStart, info.textSelectionEnd, text)
        val arguments = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, full)
        }
        deadline.check()
        beforeCommit()
        if (!info.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, arguments)) {
            throw BridgeException(ErrorCode.INPUT_FAILED, "The text field did not take the text.")
        }
        if (!submit) return TextResult(SET_TEXT, false)
        delay(SUBMIT_DELAY_MS)
        beforeCommit()
        return TextResult(SET_TEXT, imeEnter(info))
    }

    /** Null when no input connection to exactly this field is ready. */
    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private suspend fun typeWithInputMethod(
        info: AccessibilityNodeInfo,
        text: String,
        submit: Boolean,
        allowPassword: Boolean,
        deadline: PassDeadline,
        beforeCommit: () -> Unit,
    ): TextResult? {
        val method = inputMethod ?: return null
        val ready = withTimeoutOrNull(INPUT_TIMEOUT_MS) {
            while (true) {
                val editor = method.currentInputEditorInfo
                val sameApp = editor != null && editor.packageName == info.packageName?.toString()
                if (method.currentInputStarted && sameApp && info.refresh() && info.isFocused) break
                delay(INPUT_POLL_MS)
            }
            true
        }
        if (ready != true) return null
        val connection = method.currentInputConnection ?: return null
        val editor = method.currentInputEditorInfo ?: return null
        // The connection leads to the focused field. If its kind differs from the element, it is another field.
        val editorIsPassword = PasswordFields.isPasswordType(editor.inputType)
        if (editorIsPassword && !allowPassword) {
            throw BridgeException(ErrorCode.PASSWORD_FIELD_PROTECTED, "This field only takes a secret from the vault.")
        }
        if (editorIsPassword != PasswordFields.isPassword(AndroidUiNode(info))) return null
        requirePlainOrAllowed(info, allowPassword)
        deadline.check()
        beforeCommit()
        connection.commitText(text, 1, null)
        if (!submit) return TextResult(IME_COMMIT, false)
        delay(SUBMIT_DELAY_MS)
        beforeCommit()
        val action = editor.imeOptions and EditorInfo.IME_MASK_ACTION
        val hasAction = action != EditorInfo.IME_ACTION_NONE && action != EditorInfo.IME_ACTION_UNSPECIFIED
        if (hasAction && editor.imeOptions and EditorInfo.IME_FLAG_NO_ENTER_ACTION == 0) {
            connection.performEditorAction(action)
            return TextResult(IME_COMMIT, true)
        }
        return TextResult(IME_COMMIT, imeEnter(info))
    }

    private fun requirePlainOrAllowed(info: AccessibilityNodeInfo, allowPassword: Boolean) {
        val node = AndroidUiNode(info)
        if (!allowPassword && (PasswordFields.isPassword(node) || node.isDataSensitive)) {
            throw BridgeException(ErrorCode.PASSWORD_FIELD_PROTECTED, "This field only takes a secret from the vault.")
        }
    }

    private fun imeEnter(info: AccessibilityNodeInfo): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
        info.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.id)

    override fun press(key: DeviceKey, field: UiNode?): Boolean = when (key) {
        DeviceKey.BACK -> performGlobalAction(GLOBAL_ACTION_BACK)
        DeviceKey.HOME -> performGlobalAction(GLOBAL_ACTION_HOME)
        DeviceKey.RECENTS -> performGlobalAction(GLOBAL_ACTION_RECENTS)
        DeviceKey.NOTIFICATIONS -> performGlobalAction(GLOBAL_ACTION_NOTIFICATIONS)
        DeviceKey.ENTER -> (field as? AndroidUiNode)?.info?.let(::imeEnter) ?: false
    }

    override fun open(packageName: String, url: String?): Boolean {
        val intent = if (url == null) {
            packageManager.getLaunchIntentForPackage(packageName)
        } else {
            Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE).setPackage(packageName)
        } ?: return false
        return runCatching { startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }.isSuccess
    }

    override fun handlerOf(url: String): String? {
        val view = Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE)
        val chosen = packageManager.resolveActivity(view, PackageManager.MATCH_DEFAULT_ONLY)?.activityInfo ?: return null
        // Without one clear app Android names its own chooser, which is not among the apps that can open the address.
        return chosen.packageName.takeIf {
            packageManager.queryIntentActivities(view, PackageManager.MATCH_DEFAULT_ONLY).any {
                it.activityInfo.packageName == chosen.packageName && it.activityInfo.name == chosen.name
            }
        }
    }

    /** Without a category and with all matches: an app that leaves BROWSABLE out could take the link as well. */
    override fun appsFor(url: String): List<String> {
        val view = Intent(Intent.ACTION_VIEW, Uri.parse(url))
        return packageManager.queryIntentActivities(view, PackageManager.MATCH_DEFAULT_ONLY or PackageManager.MATCH_ALL)
            .map { it.activityInfo.packageName }.distinct()
    }

    private companion object {
        const val CAPTURED = 0
        const val IME_COMMIT = "ime_commit"
        const val SET_TEXT = "set_text"
        const val TAP_MS = 60L
        const val CAPTURE_TIMEOUT_MS = 3000L
        const val CAPTURE_INTERVAL_MS = 350L
        const val WINDOW_ATTEMPTS = 3
        const val INPUT_TIMEOUT_MS = 600L
        const val INPUT_POLL_MS = 40L
        const val SUBMIT_DELAY_MS = 80L
    }
}

