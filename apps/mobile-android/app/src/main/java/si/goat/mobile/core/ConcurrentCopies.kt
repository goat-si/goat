package si.goat.mobile.core

/**
 * A copy of a collection that other threads change meanwhile, such as the keys of a `ConcurrentHashMap`. Kotlin's
 * `toList()` and `toSet()` read the size first and, when it is one, take that element without asking whether it is
 * still there: they throw when the last entry goes in between.
 */
internal fun <T> Iterable<T>.copyWhileShared(): List<T> {
    val copy = ArrayList<T>()
    for (element in this) copy.add(element)
    return copy
}
