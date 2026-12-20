package si.goat.mobile.features.adaptive.shortcuts

import android.content.Context
import android.content.SharedPreferences
import android.util.Log
import java.io.IOException
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

/**
 * Persists the ordered list of recent thread launcher shortcuts across app restarts
 * (`apps/mobile/src/persistence/imperative.ts:55-59`,
 * `apps/mobile/src/persistence/mobile-storage.ts:114-122`).
 */
interface RecentThreadShortcutStore {
    /**
     * Loads persisted recent thread shortcuts. Implementations throw on storage read failure so
     * callers can treat the state as empty and non-persistable without overwriting stored entries
     * (`apps/mobile/src/features/shortcuts/useAppShortcuts.ts:80-91`).
     */
    fun load(): List<RecentThreadShortcut>

    /** Persists [threads] atomically (`apps/mobile/src/persistence/mobile-storage.ts:272`). */
    fun save(threads: List<RecentThreadShortcut>)
}

/**
 * [RecentThreadShortcutStore] backed by a private [SharedPreferences] JSON entry
 * (`apps/mobile/src/persistence/mobile-storage.ts:21, 131-155, 239-255, 272`).
 *
 * Mirrors RN's storage contract:
 * - Missing or blank values return an empty list.
 * - Corrupt JSON throws [IOException] (or propagates storage exceptions) so the sync coordinator
 *   falls back to an empty, non-persistable snapshot (`useAppShortcuts.ts:86-91`) instead of
 *   clobbering stored data before a new thread visit occurs.
 * - Malformed individual array elements (empty `environmentId` / `threadId` or non-string `title`)
 *   are filtered out (`mobile-storage.ts:245-253`).
 */
class SharedPreferencesRecentThreadShortcutStore internal constructor(
    private val prefsProvider: () -> SharedPreferences,
) : RecentThreadShortcutStore {

    constructor(context: Context) : this(
        prefsProvider = {
            (context.applicationContext ?: context)
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        },
    )

    override fun load(): List<RecentThreadShortcut> {
        val raw = prefsProvider().getString(KEY_RECENT_THREAD_SHORTCUTS, null) ?: return emptyList()
        if (raw.isBlank()) return emptyList()
        val root = try {
            JSONObject(raw)
        } catch (error: JSONException) {
            throw IOException("Failed to decode $KEY_RECENT_THREAD_SHORTCUTS JSON", error)
        }
        val array = root.optJSONArray(JSON_THREADS_FIELD) ?: return emptyList()
        return buildList(array.length()) {
            for (index in 0 until array.length()) {
                val item = array.optJSONObject(index) ?: continue
                val environmentId = item.opt(JSON_ENVIRONMENT_ID_FIELD) as? String ?: continue
                val threadId = item.opt(JSON_THREAD_ID_FIELD) as? String ?: continue
                val title = item.opt(JSON_TITLE_FIELD) as? String ?: continue
                if (environmentId.isNotEmpty() && threadId.isNotEmpty()) {
                    add(
                        RecentThreadShortcut(
                            environmentId = environmentId,
                            threadId = threadId,
                            title = title,
                        ),
                    )
                }
            }
        }
    }

    override fun save(threads: List<RecentThreadShortcut>) {
        val array = JSONArray()
        for (thread in threads) {
            array.put(
                JSONObject().apply {
                    put(JSON_ENVIRONMENT_ID_FIELD, thread.environmentId)
                    put(JSON_THREAD_ID_FIELD, thread.threadId)
                    put(JSON_TITLE_FIELD, thread.title)
                },
            )
        }
        val payload = JSONObject().put(JSON_THREADS_FIELD, array).toString()
        val committed = prefsProvider()
            .edit()
            .putString(KEY_RECENT_THREAD_SHORTCUTS, payload)
            .commit()
        if (!committed) {
            throw IOException("Failed to commit $KEY_RECENT_THREAD_SHORTCUTS to SharedPreferences")
        }
    }

    companion object {
        /** Private SharedPreferences file holding launcher shortcut history. */
        const val PREFS_NAME = "goat_recent_thread_shortcuts"

        /** Storage key matching RN `RECENT_THREAD_SHORTCUTS_KEY` (`mobile-storage.ts:21`). */
        const val KEY_RECENT_THREAD_SHORTCUTS = "goat.recent-thread-shortcuts"

        private const val JSON_THREADS_FIELD = "threads"
        private const val JSON_ENVIRONMENT_ID_FIELD = "environmentId"
        private const val JSON_THREAD_ID_FIELD = "threadId"
        private const val JSON_TITLE_FIELD = "title"
    }
}

private const val LOG_TAG = "LauncherShortcuts"

internal fun logLauncherShortcutWarning(message: String, error: Throwable) {
    try {
        Log.w(LOG_TAG, message, error)
    } catch (unmocked: RuntimeException) {
        if (unmocked.message?.contains("not mocked") != true) {
            throw unmocked
        }
    }
}
