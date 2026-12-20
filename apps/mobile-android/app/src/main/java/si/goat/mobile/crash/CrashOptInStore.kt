package si.goat.mobile.crash

import android.content.Context
import android.content.SharedPreferences
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Persistence contract for the strict opt-in crash export preference (OFF by default).
 */
interface CrashOptInStore {
    fun isOptedIn(): Boolean
    fun setOptIn(enabled: Boolean)
}

/**
 * Pure JVM in-memory [CrashOptInStore] defaulting to `optIn = false`.
 */
class InMemoryCrashOptInStore(initialOptIn: Boolean = false) : CrashOptInStore {
    private val optedIn = AtomicBoolean(initialOptIn)

    override fun isOptedIn(): Boolean = optedIn.get()

    override fun setOptIn(enabled: Boolean) {
        optedIn.set(enabled)
    }
}

/**
 * Lazily backed [SharedPreferences] opt-in store (`si.goat.mobile.crash_capture`), excluded from
 * Android Auto Backup and D2D transfer. Construction performs zero main-thread disk I/O.
 */
class SharedPreferencesCrashOptInStore(
    context: Context,
    prefsName: String = PREFS_NAME,
) : CrashOptInStore {
    private val appContext = context.applicationContext
    private val prefs: SharedPreferences by lazy {
        appContext.getSharedPreferences(prefsName, Context.MODE_PRIVATE)
    }

    override fun isOptedIn(): Boolean = runCatching {
        prefs.getBoolean(KEY_OPT_IN, false)
    }.getOrDefault(false)

    override fun setOptIn(enabled: Boolean) {
        runCatching {
            prefs.edit().putBoolean(KEY_OPT_IN, enabled).apply()
        }
    }

    companion object {
        const val PREFS_NAME: String = "si.goat.mobile.crash_capture"
        private const val KEY_OPT_IN: String = "crash_export_opt_in"
    }
}

/**
 * Deduplication watermark tracking which historical `ApplicationExitInfo` records have already
 * been ingested across app restarts.
 */
data class ExitWatermark(
    val lastTimestampMs: Long = 0L,
    val fingerprintsAtWatermark: Set<String> = emptySet(),
)

/**
 * Persistence contract for [ExitWatermark].
 */
interface ExitWatermarkStore {
    fun read(): ExitWatermark
    fun write(watermark: ExitWatermark)
    fun clear()
}

/**
 * Pure JVM in-memory [ExitWatermarkStore] for deterministic unit testing.
 */
class InMemoryExitWatermarkStore : ExitWatermarkStore {
    private val lock = Any()
    private var current = ExitWatermark()

    override fun read(): ExitWatermark = synchronized(lock) { current }

    override fun write(watermark: ExitWatermark) {
        synchronized(lock) { current = watermark }
    }

    override fun clear() {
        synchronized(lock) { current = ExitWatermark() }
    }
}

/**
 * Lazy [SharedPreferences]-backed [ExitWatermarkStore] sharing `si.goat.mobile.crash_capture`
 * (excluded from Auto Backup and D2D). Construction performs zero disk I/O.
 */
class SharedPreferencesExitWatermarkStore(
    context: Context,
    prefsName: String = SharedPreferencesCrashOptInStore.PREFS_NAME,
) : ExitWatermarkStore {
    private val appContext = context.applicationContext
    private val prefs: SharedPreferences by lazy {
        appContext.getSharedPreferences(prefsName, Context.MODE_PRIVATE)
    }

    override fun read(): ExitWatermark = runCatching {
        val ts = prefs.getLong(KEY_WATERMARK_TS, 0L)
        val rawSet = prefs.getStringSet(KEY_WATERMARK_FPS, emptySet()).orEmpty().toSet()
        ExitWatermark(lastTimestampMs = ts, fingerprintsAtWatermark = rawSet)
    }.getOrDefault(ExitWatermark())

    override fun write(watermark: ExitWatermark) {
        runCatching {
            prefs.edit()
                .putLong(KEY_WATERMARK_TS, watermark.lastTimestampMs)
                .putStringSet(KEY_WATERMARK_FPS, watermark.fingerprintsAtWatermark.take(MAX_FINGERPRINTS).toSet())
                .apply()
        }
    }

    override fun clear() {
        runCatching {
            prefs.edit()
                .remove(KEY_WATERMARK_TS)
                .remove(KEY_WATERMARK_FPS)
                .apply()
        }
    }

    companion object {
        private const val KEY_WATERMARK_TS = "exit_watermark_timestamp_ms"
        private const val KEY_WATERMARK_FPS = "exit_watermark_fingerprints"
        private const val MAX_FINGERPRINTS = 16
    }
}
