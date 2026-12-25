package si.goat.mobile.contactsheet

import android.view.View

internal fun removeWindowsExceptShared(ui: ComposeWindowDriver, keep: View?) {
    val globalClass = Class.forName("android.view.WindowManagerGlobal")
    val global = globalClass.getMethod("getInstance").invoke(null)
    val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
    ui.rootViews().filter { it !== keep }.forEach { remove.invoke(global, it, true) }
}

internal fun removeWindowsExceptIgnoringErrors(ui: ComposeWindowDriver, keep: View?) {
    val globalClass = Class.forName("android.view.WindowManagerGlobal")
    val global = globalClass.getMethod("getInstance").invoke(null)
    val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
    ui.rootViews().filter { it !== keep }.forEach { runCatching { remove.invoke(global, it, true) } }
}
