package si.goat.mobile.features.threads.composer

import android.content.Context
import android.content.SharedPreferences
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectSkillRankingUniFfi
import si.goat.mobile.core.ffi.RustMentionUsage

/**
 * What was picked from the `$`, `/` and `@` menus, on this phone. mention_usage.rs says how much a pick counts and what is kept.
 * Nothing is kept before [attach].
 */
internal object MentionPicksStore {
    const val PREFS_NAME = "goat2_mention_picks"
    private const val KEY = "picks_v1"
    private val KINDS = setOf("bot", "capability", "skill", "app", "window", "file", "thread", "tab")

    private val lock = Any()
    private var preferences: SharedPreferences? = null
    private var picks: List<RustMentionUsage> = emptyList()

    fun attach(context: Context) = synchronized(lock) {
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        if (preferences === prefs) return@synchronized
        preferences = prefs
        picks = decode(prefs.getString(KEY, null))
    }

    fun usage(): List<RustMentionUsage> = synchronized(lock) { picks }

    /** The ids to list as recent, the most used lately first. */
    fun recentIds(nowMs: Long = System.currentTimeMillis()): List<String> {
        val usage = usage()
        return if (usage.isEmpty()) emptyList() else DirectSkillRankingUniFfi.rankRecentMentions(usage, nowMs)
    }

    /** Remembers a picked row. Commands and categories do not count. */
    fun record(rowId: String, nowMs: Long = System.currentTimeMillis()) = synchronized(lock) {
        val prefs = preferences ?: return@synchronized
        if (rowId.substringBefore(':') !in KINDS || rowId.length > MAX_ID_CHARS) return@synchronized
        picks = DirectSkillRankingUniFfi.recordMentionPick(picks, rowId, nowMs)
        prefs.edit().putString(KEY, encode(picks)).apply()
    }

    private const val MAX_ID_CHARS = 2_048

    private fun encode(picks: List<RustMentionUsage>): String =
        JSONArray(picks.map { JSONObject().put("id", it.id).put("at", JSONArray(it.pickedAtMs)) }).toString()

    private fun decode(raw: String?): List<RustMentionUsage> = runCatching {
        val rows = JSONArray(raw ?: return emptyList())
        (0 until rows.length()).mapNotNull { index ->
            val row = rows.optJSONObject(index) ?: return@mapNotNull null
            val at = row.optJSONArray("at") ?: return@mapNotNull null
            RustMentionUsage(row.getString("id"), (0 until at.length()).map(at::getLong))
        }
    }.getOrDefault(emptyList())
}
