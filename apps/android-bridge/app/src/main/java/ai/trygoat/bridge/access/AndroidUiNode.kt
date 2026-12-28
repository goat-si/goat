package ai.trygoat.bridge.access

import android.graphics.Rect
import android.os.Build
import android.view.accessibility.AccessibilityNodeInfo

class AndroidUiNode(val info: AccessibilityNodeInfo) : UiNode {
    override val packageName: String? get() = info.packageName?.toString()
    override val className: String get() = info.className?.toString().orEmpty()
    override val text: CharSequence? get() = info.text
    override val contentDescription: CharSequence? get() = info.contentDescription
    override val bounds: Bounds = Rect().also(info::getBoundsInScreen).let { Bounds(it.left, it.top, it.right, it.bottom) }
    override val isVisible: Boolean get() = info.isVisibleToUser
    override val isEnabled: Boolean get() = info.isEnabled
    override val isClickable: Boolean get() = info.isClickable
    override val isEditable: Boolean get() = info.isEditable
    override val isScrollable: Boolean get() = info.isScrollable
    override val isFocused: Boolean get() = info.isFocused
    override val isPassword: Boolean get() = info.isPassword
    override val inputType: Int get() = info.inputType
    override val isDataSensitive: Boolean
        get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE && info.isAccessibilityDataSensitive

    override fun children(deadline: PassDeadline): List<UiNode> = (0 until info.childCount).mapNotNull {
        deadline.check()
        val child = info.getChild(it)
        deadline.check()
        child?.let(::AndroidUiNode)
    }

    override fun refreshed(deadline: PassDeadline): UiNode? {
        deadline.check()
        val isThere = info.refresh()
        deadline.check()
        return if (isThere) AndroidUiNode(info) else null
    }
}

