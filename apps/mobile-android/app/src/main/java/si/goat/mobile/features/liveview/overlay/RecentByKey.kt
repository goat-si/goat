package si.goat.mobile.features.liveview.overlay

import java.lang.ref.WeakReference

/** The [keep] values used last, and each older one that something still holds, so a screen and a frame of the host meet the same value. */
internal class RecentByKey<V : Any>(private val keep: Int) {
    private val recent = LinkedHashMap<String, V>(16, 0.75f, true)
    private val held = HashMap<String, WeakReference<V>>()

    @Synchronized
    fun getOrPut(key: String, create: () -> V): V {
        recent[key]?.let { return it }
        val value = held.remove(key)?.get() ?: create()
        recent[key] = value
        if (recent.size > keep) {
            val (oldKey, oldValue) = recent.entries.iterator().next()
            recent.remove(oldKey)
            held.values.removeAll { it.get() == null }
            held[oldKey] = WeakReference(oldValue)
        }
        return value
    }

    /** All of them, without counting as a use. */
    @Synchronized
    fun entries(): List<Pair<String, V>> =
        recent.entries.map { it.key to it.value } + held.entries.mapNotNull { (key, value) -> value.get()?.let { key to it } }

    @Synchronized
    fun clear() {
        recent.clear()
        held.clear()
    }
}
