package si.goat.mobile.core.models

import android.util.Log

/**
 * JVM/Robolectric-safe logger for `M3-INT` startup, Pen transport, and real-hub diagnostics.
 *
 * Emits single-line structured messages under tag [TAG] with ZERO secret material (never logs
 * Noise private keys, invite secrets, tokens, or message bodies).
 */
internal object GoatCoreLog {
    const val TAG: String = "GoatNativeCore"

    @Volatile
    internal var testSink: ((level: Char, message: String) -> Unit)? = null

    fun i(message: String) {
        testSink?.invoke('I', message)
        runCatching { Log.i(TAG, message) }
    }

    fun w(message: String, error: Throwable? = null) {
        val full = if (error != null) "$message (${error::class.java.name}: ${error.message})" else message
        testSink?.invoke('W', full)
        runCatching {
            if (error != null) Log.w(TAG, message, error) else Log.w(TAG, message)
        }
    }

    fun e(message: String, error: Throwable? = null) {
        val full = if (error != null) "$message (${error::class.java.name}: ${error.message})" else message
        testSink?.invoke('E', full)
        runCatching {
            if (error != null) Log.e(TAG, message, error) else Log.e(TAG, message)
        }
    }
}
