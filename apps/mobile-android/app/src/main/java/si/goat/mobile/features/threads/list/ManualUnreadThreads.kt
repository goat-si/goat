package si.goat.mobile.features.threads.list

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject
import si.goat.mobile.features.threads.ThreadListItemMetadata

/**
 * Threads the person marked unread on this phone, with the time of the mark (web `useReadBaselines.ts:14-108`).
 *
 * The mark stays on the device because a host has no command for it: `mark_read` only moves a read mark forward,
 * so sending an older position changes nothing there. Opening the thread or marking it read removes the mark.
 */
internal object ManualUnreadThreads {
    private const val PREFS_NAME = "goat2_manual_unread_threads"
    private const val KEY = "threads"
    private const val MAX_MARKS = 500

    private val lock = Any()
    private var preferences: SharedPreferences? = null
    private val _marks = MutableStateFlow<Map<String, Long>>(emptyMap())
    val marks: StateFlow<Map<String, Long>> = _marks.asStateFlow()

    fun attach(context: Context) = synchronized(lock) {
        if (preferences != null) return@synchronized
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        preferences = prefs
        _marks.value = decode(prefs.getString(KEY, null)) + _marks.value
    }

    fun mark(threadId: String, atEpochMs: Long) = commit { it + (threadId to atEpochMs) }

    fun clear(threadId: String) = commit { it - threadId }

    /** Drops marks of threads read after they were marked, wherever they were opened from. */
    fun dropRead(metadataByThreadId: Map<String, ThreadListItemMetadata>) = commit { current ->
        current.filterNot { (id, markedAt) -> (metadataByThreadId[id]?.lastVisitedAtEpochMs ?: 0L) > markedAt }
    }

    fun resetForTesting() = synchronized(lock) {
        preferences?.edit()?.clear()?.commit()
        preferences = null
        _marks.value = emptyMap()
    }

    private fun commit(change: (Map<String, Long>) -> Map<String, Long>) = synchronized(lock) {
        val changed = change(_marks.value)
        if (changed == _marks.value) return@synchronized
        val next = if (changed.size <= MAX_MARKS) {
            changed
        } else {
            changed.entries.sortedByDescending { it.value }.take(MAX_MARKS).associate { it.key to it.value }
        }
        _marks.value = next
        preferences?.edit()?.putString(KEY, JSONObject(next).toString())?.apply()
    }

    private fun decode(raw: String?): Map<String, Long> {
        val stored = raw?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return emptyMap()
        return stored.keys().asSequence().associateWith { stored.optLong(it, 0L) }
    }
}

/** The marks, loaded from this phone and kept in step with threads opened elsewhere in the app. */
@Composable
internal fun rememberManualUnreadThreads(metadataByThreadId: Map<String, ThreadListItemMetadata>): Map<String, Long> {
    val context = LocalContext.current
    remember(context) { ManualUnreadThreads.attach(context) }
    LaunchedEffect(metadataByThreadId) { ManualUnreadThreads.dropRead(metadataByThreadId) }
    val marks by ManualUnreadThreads.marks.collectAsStateWithLifecycle()
    return marks
}

/** An unread card shows its title in bold and no time (see `buildThreadRowEntry`). */
internal fun ThreadListV2Entry.ThreadRow.withManualUnread(marks: Map<String, Long>): ThreadListV2Entry.ThreadRow =
    if (isUnread || thread.id !in marks) {
        this
    } else {
        copy(isUnread = true, timeLabel = if (variant == ThreadListV2RowVariant.CARD) "" else timeLabel)
    }
