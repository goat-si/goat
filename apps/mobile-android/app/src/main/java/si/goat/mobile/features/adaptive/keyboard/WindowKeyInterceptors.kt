package si.goat.mobile.features.adaptive.keyboard

import android.view.KeyEvent
import android.view.Window
import java.util.WeakHashMap

/** A key handler installed on a window; [remove] takes it off. */
fun interface WindowKeyInterceptorRegistration {
    fun remove()
}

/**
 * Installs [handler] in front of [window]'s key dispatch, as RN's GoatKeyboardCommands view intercepts
 * dispatchKeyEvent above the app (GoatKeyboardCommandsCore.kt:64-77). All chord hosts of one window share one
 * wrapper around the window's own callback: the first handler installed sees a key first, and the first to
 * handle it wins. When the last handler leaves, the window gets its own callback back, whatever order the hosts
 * left in (a host disposed before an inner one can never restore a wrapper that is gone).
 */
fun installWindowKeyInterceptor(window: Window, handler: (KeyEvent) -> Boolean): WindowKeyInterceptorRegistration {
    val chain = synchronized(chains) {
        chains[window]?.takeIf { window.callback === it.wrapper } ?: InterceptorChain(window.callback).also { chain ->
            chains[window] = chain
            window.callback = chain.wrapper
        }
    }
    val entry = Entry(handler)
    chain.entries += entry
    return WindowKeyInterceptorRegistration {
        chain.entries -= entry
        if (chain.entries.isEmpty()) {
            synchronized(chains) {
                if (chains[window] === chain) chains.remove(window)
            }
            if (window.callback === chain.wrapper) window.callback = chain.original
        }
    }
}

private val chains = WeakHashMap<Window, InterceptorChain>()

private class Entry(val handler: (KeyEvent) -> Boolean)

private class InterceptorChain(val original: Window.Callback) {
    val entries = mutableListOf<Entry>()
    val wrapper: Window.Callback = KeyInterceptingWindowCallback(original) { event ->
        entries.toList().any { it.handler(event) }
    }
}

/** The window's own callback, except that a key event [intercept] handles never reaches the views. */
private class KeyInterceptingWindowCallback(
    private val delegate: Window.Callback,
    private val intercept: (KeyEvent) -> Boolean,
) : Window.Callback by delegate {
    override fun dispatchKeyEvent(event: KeyEvent): Boolean = intercept(event) || delegate.dispatchKeyEvent(event)
}
