package ai.trygoat.bridge.notify

import android.content.SharedPreferences
import org.json.JSONArray
import java.security.SecureRandom
import java.util.Base64

/** One button of one notification, as the session that listed it saw it. */
class ActionTarget(
    val session: String,
    val notificationKey: String,
    val packageName: String,
    val index: Int,
    val contentHash: String,
)

/** Keys that press one button once. They are random, live in memory only, and end with the connection, a pause or a revoke. */
class ActionKeys(private val random: SecureRandom = SecureRandom()) {
    private val targets = LinkedHashMap<String, ActionTarget>()

    /** Replaces an earlier key of the same session for the same button. */
    @Synchronized
    fun issue(target: ActionTarget): String {
        targets.values.removeAll {
            it.session == target.session && it.notificationKey == target.notificationKey && it.index == target.index
        }
        val key = Base64.getUrlEncoder().withoutPadding().encodeToString(ByteArray(KEY_BYTES).also(random::nextBytes))
        targets[key] = target
        if (targets.size > MAX_KEYS) targets.remove(targets.keys.first())
        return key
    }

    /** Takes [key] out for good, also when [session] is not the one that got it. */
    @Synchronized
    fun take(key: String, session: String): ActionTarget? = targets.remove(key)?.takeIf { it.session == session }

    @Synchronized
    fun endSession(session: String) {
        targets.values.removeAll { it.session == session }
    }

    @Synchronized
    fun clear() = targets.clear()

    private companion object {
        const val KEY_BYTES = 32
        const val MAX_KEYS = 500
    }
}

/**
 * Remembers which buttons were pressed, whatever key or connection did it. The mark is on disk before the press goes out, so a button
 * whose answer got lost is never offered again for the same content. It holds hashes only.
 */
class SpentActions(private val preferences: SharedPreferences, private val hashes: KeyedHash, private val limit: Int = 500) {
    enum class Reserved { YES, SPENT, NOT_SAVED }

    private class Mark(val notification: String, val action: String)

    /** What is on disk. Read once, because every button of a list is looked up here. */
    private val marks: ArrayList<Mark> by lazy(::load)

    private fun mark(target: ActionTarget) = Mark(
        notificationHash(target.notificationKey),
        hashes.full("action", target.notificationKey, target.index.toString(), target.contentHash),
    )

    private fun notificationHash(key: String) = hashes.full("notification", key)

    @Synchronized
    fun isSpent(target: ActionTarget): Boolean {
        val wanted = mark(target).action
        return marks.any { it.action == wanted }
    }

    /**
     * Only [Reserved.YES] allows the press. [live] names the notifications that are there now. A full store forgets marks of the others
     * and never one that still counts.
     */
    @Synchronized
    fun reserve(target: ActionTarget, live: Set<String>): Reserved {
        val wanted = mark(target)
        if (marks.any { it.action == wanted.action }) return Reserved.SPENT
        var kept: List<Mark> = marks
        if (kept.size >= limit && live.isNotEmpty()) {
            val there = live.mapTo(HashSet(), ::notificationHash)
            kept = kept.filter { it.notification in there }
        }
        return if (kept.size < limit && save(kept + wanted)) Reserved.YES else Reserved.NOT_SAVED
    }

    /** Only for a press that certainly did not go out. */
    @Synchronized
    fun release(target: ActionTarget) {
        val wanted = mark(target).action
        save(marks.filterNot { it.action == wanted })
    }

    private fun load(): ArrayList<Mark> {
        val array = JSONArray(preferences.getString(KEY, null) ?: return ArrayList())
        return (0 until array.length()).map(array::getString).mapTo(ArrayList()) { Mark(it.substringBefore(':'), it.substringAfter(':')) }
    }

    private fun save(next: List<Mark>): Boolean {
        val saved = preferences.edit().putString(KEY, JSONArray(next.map { it.notification + ":" + it.action }).toString()).commit()
        if (saved) {
            marks.clear()
            marks += next
        }
        return saved
    }

    private companion object {
        const val KEY = "spent"
    }
}
