package ai.trygoat.bridge.access

import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode

/** Decides what a host may see of a [ScreenRead]. Unknown windows count as protected. */
class ScreenPolicy(private val guard: SensitivePackageGuard) {
    /** The shade, quick settings and pop-up notifications can show text of any app. The thin bars at the edges cannot. */
    fun isNotificationSurface(window: UiWindow, size: ScreenSize): Boolean =
        window.kind == WindowKind.SYSTEM && (window.packageName == null || window.packageName == SYSTEM_UI) && !isThin(window, size)

    /**
     * The status bar describes each icon with the title of its notification, so none of its elements may be listed. Nobody can say
     * whether a window without an owner is protected, so its title and its elements stay on the phone too.
     */
    fun hidesElements(window: UiWindow): Boolean = window.packageName == null || window.packageName == SYSTEM_UI

    fun isProtected(window: UiWindow, size: ScreenSize): Boolean = when (window.kind) {
        WindowKind.INPUT_METHOD, WindowKind.OTHER -> false
        WindowKind.SYSTEM -> isNotificationSurface(window, size) || window.packageName?.let(guard::isBlocked) == true
        WindowKind.APPLICATION -> window.isSecure || window.packageName == null || guard.isBlocked(window.packageName)
    }

    /** The window the person is in. Android reports none for a moment while apps change. */
    fun requireActive(read: ScreenRead): UiWindow {
        val active = read.active
        if (active?.packageName == null) {
            throw BridgeException(ErrorCode.ACCESSIBILITY_UNAVAILABLE, "The screen is changing. Try again.")
        }
        return active
    }

    fun hidesObserve(read: ScreenRead): Boolean = isProtected(requireActive(read), read.size)

    /** True when a picture of the whole display would show an app the host may not see. */
    fun hidesScreenshot(read: ScreenRead): Boolean =
        hidesObserve(read) || read.windows.any { it.kind == WindowKind.APPLICATION && isProtected(it, read.size) }

    /** Throws unless a host may act in this window. */
    fun requireControl(window: UiWindow, size: ScreenSize) {
        if (window.packageName == null) {
            throw BridgeException(ErrorCode.ACCESSIBILITY_UNAVAILABLE, "The screen is changing. Try again.")
        }
        if (isNotificationSurface(window, size) || guard.isBlocked(window.packageName)) {
            throw BridgeException(ErrorCode.SENSITIVE_APP_BLOCKED, "This app or screen is protected on the phone.")
        }
    }

    companion object {
        const val SYSTEM_UI = "com.android.systemui"
        private const val BAR_DP = 64

        /** The most a system bar at an edge takes. */
        fun barSize(size: ScreenSize): Float = BAR_DP * size.density

        fun isThin(window: UiWindow, size: ScreenSize): Boolean = minOf(window.bounds.width, window.bounds.height) <= barSize(size)
    }
}

