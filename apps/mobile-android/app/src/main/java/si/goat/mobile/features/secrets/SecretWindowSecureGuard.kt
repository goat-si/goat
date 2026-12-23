package si.goat.mobile.features.secrets

import android.app.Activity
import android.content.ContextWrapper
import android.os.Looper
import android.view.Window
import android.view.WindowManager
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext
import java.lang.ref.WeakReference
import java.util.WeakHashMap

class SecretWindowSecureGuard {
    private data class Entry(var count: Int, val alreadySecure: Boolean)
    private val entries = WeakHashMap<Window, Entry>()

    fun acquire(window: Window): AutoCloseable {
        check(Looper.myLooper() == Looper.getMainLooper())
        val entry = entries[window] ?: Entry(0, window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
            .also { entries[window] = it; window.addFlags(WindowManager.LayoutParams.FLAG_SECURE) }
        entry.count++
        val reference = WeakReference(window)
        var closed = false
        return AutoCloseable {
            check(Looper.myLooper() == Looper.getMainLooper())
            if (!closed) {
                closed = true
                reference.get()?.let { target ->
                    val current = entries[target] ?: return@let
                    if (--current.count == 0) {
                        entries.remove(target)
                        if (!current.alreadySecure) target.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
                    }
                }
            }
        }
    }

    fun holders(window: Window): Int {
        check(Looper.myLooper() == Looper.getMainLooper())
        return entries[window]?.count ?: 0
    }
}

private val defaultSecretWindowGuard = SecretWindowSecureGuard()
val LocalSecretWindowGuard = staticCompositionLocalOf { defaultSecretWindowGuard }

@Composable
fun SecureWindowEffect() {
    var context = LocalContext.current
    val guard = LocalSecretWindowGuard.current
    while (context is ContextWrapper && context !is Activity) {
        val next = context.baseContext
        if (next === context) break
        context = next
    }
    val window = (context as? Activity)?.window
    DisposableEffect(window, guard) {
        val holder = window?.let(guard::acquire)
        onDispose { holder?.close() }
    }
}
