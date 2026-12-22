package si.goat.mobile

import androidx.core.content.FileProvider

/**
 * Forgets the folders FileProvider learned in an earlier test. It keeps them in a static map for the life of the
 * process, while Robolectric gives every test its own cache folder, so a second file share would be refused.
 */
fun resetFileProviderFolders() {
    val field = FileProvider::class.java.getDeclaredField("sCache").apply { isAccessible = true }
    val cache = field.get(null) as MutableMap<*, *>
    synchronized(cache) { cache.clear() }
}
