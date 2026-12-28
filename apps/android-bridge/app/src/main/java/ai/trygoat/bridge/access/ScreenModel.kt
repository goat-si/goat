package ai.trygoat.bridge.access

data class Bounds(val left: Int, val top: Int, val right: Int, val bottom: Int) {
    val width: Int get() = right - left
    val height: Int get() = bottom - top
    val centerX: Int get() = left + width / 2
    val centerY: Int get() = top + height / 2
    val isEmpty: Boolean get() = right <= left || bottom <= top

    fun contains(x: Int, y: Int): Boolean = x in left until right && y in top until bottom

    fun intersect(other: Bounds): Bounds = Bounds(
        maxOf(left, other.left),
        maxOf(top, other.top),
        minOf(right, other.right),
        minOf(bottom, other.bottom),
    )
}

data class ScreenSize(val width: Int, val height: Int, val density: Float) {
    val bounds: Bounds get() = Bounds(0, 0, width, height)
}

/** One element of the accessibility tree. The Android implementation wraps AccessibilityNodeInfo. */
interface UiNode {
    val packageName: String?
    val className: String
    val text: CharSequence?
    val contentDescription: CharSequence?
    val bounds: Bounds
    val isVisible: Boolean
    val isEnabled: Boolean
    val isClickable: Boolean
    val isEditable: Boolean
    val isScrollable: Boolean
    val isFocused: Boolean
    val isPassword: Boolean
    val inputType: Int

    /** The app marked this view as sensitive data (Android 14 and later). */
    val isDataSensitive: Boolean

    /** Asks the app for each child, so [deadline] is checked before each one. */
    fun children(deadline: PassDeadline): List<UiNode>

    /** The element as it is now, or null when it is gone. */
    fun refreshed(deadline: PassDeadline): UiNode?
}

enum class WindowKind { APPLICATION, SYSTEM, INPUT_METHOD, OTHER }

class UiWindow(
    val id: Int,
    val kind: WindowKind,
    val bounds: Bounds,
    val isActive: Boolean,
    val packageName: String?,
    /** Android refuses to capture this window, or could not say. */
    val isSecure: Boolean,
    val root: UiNode?,
)

/** All windows of the main display, top first. */
class ScreenRead(val size: ScreenSize, val windows: List<UiWindow>, val activityName: String?) {
    val active: UiWindow? get() = windows.firstOrNull { it.isActive && it.kind != WindowKind.INPUT_METHOD }
        ?: windows.firstOrNull { it.kind == WindowKind.APPLICATION }

    /** The top of a keyboard that fills the bottom of the screen. A floating one covers only its own area. */
    val inputMethodTop: Int? get() = windows
        .filter { it.kind == WindowKind.INPUT_METHOD && !it.bounds.isEmpty }
        .filter { it.bounds.width >= size.width * 0.9f && it.bounds.bottom >= size.height * 0.9f }
        .minOfOrNull { it.bounds.top }

    fun windowAt(x: Int, y: Int): UiWindow? = windows.firstOrNull { it.bounds.contains(x, y) }
}

